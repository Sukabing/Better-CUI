//! 连线拖动期间的拾取和悬停反馈。只读当前图，鼠标释放后才派发一次写操作。
//! 新建端口的加号不属于文档，不能参与类型推断或批量迁移。
use super::*;

impl Port {
    fn end(self) -> Endpoint {
        (self.idx, self.slot)
    }

    pub(super) fn begin(self, g: &V, mods: egui::Modifiers, reverse_enabled: bool) -> LinkStart {
        let e = self.end();
        if self.out {
            if mods.shift && !output_links(g, e).is_empty() {
                LinkStart::MoveOutput(e)
            } else {
                LinkStart::Output(e)
            }
        } else {
            // 原版按住三键仍拔出输入端，只有显式启用扩展才固定该输入。
            // 子图边界没有可克隆节点，保留边界 Alt 单独换源的旧操作。
            let command = mods.command || mods.ctrl;
            let reverse = mods.alt
                && ((reverse_enabled && command && mods.shift) || (!command && self.idx.is_none()));
            if reverse || input_link(g, e).is_null() {
                LinkStart::Input(e)
            } else {
                LinkStart::MoveInput(e)
            }
        }
    }
}

/// 固定分线点，只让被拖的一端跟随指针。判断首段时直接看边表，
/// 避免在有几百条分支时为每一段重扫所有输出引用。
pub(super) fn moving_anchor(
    start: LinkStart,
    g: &V,
    seg: &crate::route_view::Segment,
) -> Option<Pos2> {
    let l = &g["links"][seg.piece.edge];
    match start {
        LinkStart::MoveInput(e) if seg.piece.end.is_none() && input_link(g, e) == slot(l, 0) => {
            Some(seg.a)
        }
        LinkStart::MoveOutput(e)
            if seg.first
                && slot(l, 1) == endpoint_id(g, e, true)
                && slot(l, 2).as_u64() == Some(e.1 as u64) =>
        {
            Some(seg.b)
        }
        _ => None,
    }
}

pub(super) struct Pending<'a> {
    g: &'a V,
    start: LinkStart,
    fixed: Vec<Endpoint>,
}

impl<'a> Pending<'a> {
    pub(super) fn new(g: &'a V, start: LinkStart) -> Self {
        Self {
            g,
            start,
            fixed: start.fixed(g).unwrap_or_default(),
        }
    }
    pub(super) fn add_boundary(&self) -> bool {
        matches!(self.start, LinkStart::Output(e @ (None,_)) | LinkStart::Input(e @ (None,_))
            if endpoint_port(self.g,e,!self.start.want_output()).is_null())
    }

    /// 按原版顺序比较空闲具体类型、空闲通配、已占用具体类型、已占用通配。
    /// 相同优先级保持节点端口的声明顺序。多分支需要同时满足每个目标。
    fn rank(&self, p: Port) -> Option<(bool, bool)> {
        if p.out != self.start.want_output() || self.fixed.is_empty() {
            return None;
        }
        let port = endpoint_port(self.g, p.end(), p.out);
        if !port.is_object() {
            return None;
        }
        let kind = text(&port["type"]);
        let mut wildcard = false;
        for &e in &self.fixed {
            if e.0.is_some() && e.0 == p.idx {
                return None;
            }
            let other = text(&endpoint_port(self.g, e, !p.out)["type"]);
            if !compatible(other, kind) {
                return None;
            }
            wildcard |= matches!(kind, "" | "0" | "*") != matches!(other, "" | "0" | "*");
        }
        let busy = if p.out {
            !output_links(self.g, p.end()).is_empty()
        } else {
            !input_link(self.g, p.end()).is_null()
        };
        Some((busy, wildcard))
    }

    /// 从节点端口拖向圆心时，反过来复用分线点手柄的提交逻辑。
    /// 参数提示、悬停高亮与松手动作共享同一次检查。换源时需要每个下游都兼容，
    /// 不应只把第一条能接的线显示成有效目标，随后才在提交时拒绝。
    pub(super) fn point_drop(
        &self,
        mark: &crate::route_view::Mark,
        at: Pos2,
    ) -> Option<(Port, Action)> {
        let end = match self.start {
            LinkStart::Input(e) | LinkStart::Output(e) | LinkStart::Floating(_, e, _) => e,
            _ => return None,
        };
        if self.add_boundary() {
            return None;
        }
        let out = self.start.want_output();
        // 一个普通输出落在纯悬空输入树上，按圆点而非某条线的 ID 取下游。
        // 末端可能同时连接多个输入，共用根点也可能没有自己的悬空线头。
        let reconnect = mark.branches == 0 && matches!(self.start, LinkStart::Output(_));
        // 两根悬空线接合必须保留各自的完整路径，不能退化为从普通节点新建。
        if let Some(tip @ LinkStart::Floating(id, (idx, slot), side)) = mark.resume
            && side == out
            && !reconnect
        {
            let port = Port { idx, slot, out, at };
            self.rank(port)?;
            let action = if let LinkStart::Floating(other, ..) = self.start {
                Action::Join(id, other, end)
            } else {
                Action::Relink(tip, end)
            };
            return Some((port, action));
        }
        if (mark.branches == 0 && !reconnect) || matches!(self.start, LinkStart::Floating(..)) {
            return None;
        }
        let reverse = if out {
            LinkStart::Branch(mark.piece, true)
        } else {
            if !reconnect && mark.root && crate::routes::origin(self.g, mark.piece).ok()? == end {
                return None;
            }
            LinkStart::Upstream(mark.id)
        };
        let targets = reverse.fixed(self.g).ok()?;
        let mut first = None;
        for (idx, slot) in targets {
            let port = Port { idx, slot, out, at };
            self.rank(port)?;
            first.get_or_insert(port);
        }
        Some((first?, Action::Relink(reverse, end)))
    }

    pub(super) fn target(
        &self,
        exact: Option<Port>,
        hit: Option<usize>,
        ports: &[Port],
        rects: &[Rect],
        pos: Pos2,
    ) -> Option<Port> {
        if self.add_boundary() {
            return exact.filter(|p| p.idx.is_some() && p.out == self.start.want_output());
        }
        let out = self.start.want_output();
        if let Some(p) = exact {
            if p.out != out {
                return None;
            }
            if p.idx.is_none() && endpoint_port(self.g, p.end(), out).is_null() {
                // 只有新线可以提升端口，已有连线的迁移不能隐式修改子图接口。
                return matches!(
                    self.start,
                    LinkStart::Input((Some(_), _)) | LinkStart::Output((Some(_), _))
                )
                .then_some(p);
            }
            if self.rank(p).is_some() {
                return Some(p);
            }
            if out || p.idx.is_none() {
                return None;
            }
        }
        let idx = hit?;
        let n = &self.g["nodes"][idx];
        if collapsed(n) {
            // 折叠后未接线的端口没有圆点。按完整端口表匹配，提示环画在标题边缘。
            let r = rects[idx];
            let at = if out {
                r.right_center()
            } else {
                r.left_center()
            };
            return (0..list(&n[if out { "outputs" } else { "inputs" }]).len())
                .filter_map(|slot| {
                    let p = Port {
                        idx: Some(idx),
                        slot,
                        out,
                        at,
                    };
                    self.rank(p).map(|rank| (rank, p))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, p)| p);
        }
        let mut best = None;
        for &p in ports.iter().filter(|p| p.idx == Some(idx) && p.out == out) {
            let Some(rank) = self.rank(p) else { continue };
            // 拖到参数控件时按该行接线，避免 width 和 height 等同类输入串位。
            if !out
                && n["inputs"][p.slot]["widget"].is_object()
                && (p.at.y - pos.y).abs() < 9. * (rects[idx].width() / bounds(n).width())
            {
                return Some(p);
            }
            if exact.is_some() && rank.0 {
                continue;
            }
            if best.is_none_or(|(score, _)| rank < score) {
                best = Some((rank, p));
            }
        }
        best.map(|(_, p)| p)
    }

    /// 用实际命中的圆点作终点，蓝环表示新增，橙环提示将替换占用中的输入。
    pub(super) fn paint(
        &self,
        p: &Painter,
        anchors: &[Pos2],
        pos: Pos2,
        target: Option<Port>,
        z: f32,
        mode: crate::route_view::Mode,
    ) {
        let out = self.start.want_output();
        let at = target.map_or(pos, |port| port.at);
        let tint = if target.is_some_and(|port| !out && !input_link(self.g, port.end()).is_null()) {
            C::from_rgb(255, 182, 94)
        } else {
            BLUE
        };
        for &a in anchors {
            let (from, to) = if out { (at, a) } else { (a, at) };
            // 隐藏的是已建立的连线，拖动预览仍反馈正在连接的端口和替换目标。
            if mode == crate::route_view::Mode::Spline {
                curve(p, from, to, tint, 2.);
            } else {
                links::draw(p, mode.polyline(from, to, z, true, true), 2., tint);
            }
        }
        if let Some(port) = target {
            p.circle_stroke(at, (8. * z).max(6.), (2., tint));
            let info = endpoint_port(self.g, port.end(), out);
            if info.is_object() {
                let name = text(&info["name"]);
                let ty = text(&info["type"]);
                let caption = if name.is_empty() || name == ty {
                    ty.to_owned()
                } else {
                    format!("{name}  ·  {ty}")
                };
                let galley = p.layout_no_wrap(caption, FontId::proportional(13.), FG);
                let pos = pos2(
                    // 靠端口外侧摆放，避免遮住标题和被替换的参数文字。
                    (if out {
                        at.x + 14.
                    } else {
                        at.x - galley.size().x - 14.
                    })
                    .clamp(
                        p.clip_rect().left() + 5.,
                        (p.clip_rect().right() - galley.size().x - 5.)
                            .max(p.clip_rect().left() + 5.),
                    ),
                    (at.y - galley.size().y - 18.).max(p.clip_rect().top() + 4.),
                );
                let bg = Rect::from_min_size(pos, galley.size()).expand(4.);
                p.rect_filled(bg, 4, BG);
                p.rect_stroke(bg, 4, (1., tint), StrokeKind::Inside);
                p.galley(pos, galley, FG);
            }
        }
    }

    pub(super) fn drop_on(&self, p: Port) -> Option<Action> {
        if self.add_boundary() {
            return Some(Action::Promote(p.idx?, p.slot, !self.start.want_output()));
        }
        if p.idx.is_none() && endpoint_port(self.g, p.end(), p.out).is_null() {
            let (idx, slot) = self.fixed[0];
            return Some(Action::Promote(idx?, slot, p.out));
        }
        Some(match self.start {
            LinkStart::Input(e) => Action::Connect(p.end(), e),
            LinkStart::Output(e) => Action::Connect(e, p.end()),
            LinkStart::Branch(piece, include) => Action::Branch(piece, include, p.end()),
            start => Action::Relink(start, p.end()),
        })
    }
}
