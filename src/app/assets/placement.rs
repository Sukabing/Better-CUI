//! 拖放只在用户松手时解析加载器。索引返回的展示名未必唯一，输入必须使用
//! 服务提供的相对路径。生成结果按原件读取嵌入图，绝不当作同名输入文件。
use super::*;
use crate::upload;
use egui::Rect;

pub(super) fn safe_input(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && name
            .split('/')
            .all(|s| !s.trim().is_empty() && !s.starts_with('.') && !s.ends_with(['.', ' ']))
        && !["[input]", "[output]", "[temp]"]
            .iter()
            .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
}

pub(super) struct Drag {
    asset: Asset,
    inputs: bool,
    loader: Option<String>,
}

impl Drag {
    // 加载下一页时任务封面可能变化，不能到松手时才用卡片下标查找原件。
    pub(super) fn new(item: &Item, inputs: bool) -> Self {
        Self {
            asset: item.asset.clone(),
            inputs,
            loader: item.loader.clone(),
        }
    }
}

struct Target {
    tab: u64,
    scope: Option<String>,
    world: Pos2,
    node: Option<(usize, V)>,
}
struct Ready {
    catalog: Option<V>,
    source: Option<crate::gallery::Original>,
}
pub(super) struct Pending {
    target: Target,
    drag: Drag,
    result: Receiver<Result<Ready>>,
}

fn loader(name: &str) -> Result<&'static str> {
    match crate::media::extension(name) {
        Some("wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus") => Ok("LoadAudio"),
        Some("mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi") => Ok("LoadVideo"),
        Some("gif" | "webp" | "apng") => Ok("LoadImage"),
        _ if name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpeg" | "jpg")
        }) =>
        {
            Ok("LoadImage")
        }
        _ => anyhow::bail!("无法确定素材类型"),
    }
}

impl App {
    pub(in crate::app) fn cancel_asset_drag(&mut self) -> bool {
        self.assets
            .as_mut()
            .is_some_and(|s| s.drag.take().is_some() || s.placement.take().is_some())
    }

    fn attach_input(&mut self, target: Target, name: &str) -> Result<()> {
        ensure!(safe_input(name), "无效的导入路径");
        let class = loader(name)?;
        let field = upload::media_field(class).unwrap_or("image");
        let meta = &self.catalog[class];
        let spec = prompt::spec(meta, field);
        ensure!(
            spec[0].is_array() || spec[0] == "COMBO",
            "后端缺少兼容的 {class}"
        );
        if let Some((idx, original)) = target.node {
            ensure!(
                self.g()["nodes"].get(idx) == Some(&original),
                "目标节点已修改"
            );
            ensure!(original["type"] == class, "请放到空白处或 {class} 节点");
            ensure!(
                !list(&original["inputs"]).iter().any(|slot| {
                    (slot["name"] == field || slot["widget"]["name"] == field)
                        && !slot["link"].is_null()
                }),
                "目标控件已接线"
            );
            if upload::input_name(&original) != name {
                self.checkpoint();
                upload::assign(&mut self.edit()["nodes"][idx], name);
            }
            self.canvas.selected = vec![idx];
        } else {
            let mut node = prompt::create(class, meta, target.world.into());
            upload::assign(&mut node, name);
            self.insert_from_search(node, None)?;
        }
        // LoadImage 的初始下拉框只枚举顶层文件。索引确认的子目录路径也要加入，
        // 否则提交会读到正确文件，画布却因预览白名单拒绝显示。
        if class == "LoadImage" {
            upload::remember_image(&mut self.catalog, name);
        }
        self.status = format!("{class} · {name}");
        Ok(())
    }

    /// 收到原件时仍需确认当前标签和子图。切换账号、关闭侧栏和刷新会直接销毁接收端。
    fn finish_asset(&mut self, ctx: &egui::Context, pending: Pending, ready: Ready) -> Result<()> {
        let target = pending.target;
        ensure!(
            self.tabs.id() == target.tab && self.current_id() == target.scope,
            "已离开原画布"
        );
        ensure!(
            self.canvas_clipboard(ctx) && !self.busy && self.reconnect.is_none(),
            "当前无法放置素材"
        );
        if let Some(c) = ready.catalog {
            self.event(ctx, Event::Catalog(c));
        }
        if let Some(source) = ready.source {
            return self
                .open_preview_graph(&source)
                .context("未能打开嵌入工作流，可从查看器选择原图作为输入");
        }
        self.attach_input(
            target,
            pending
                .drag
                .loader
                .as_deref()
                .context("素材未提供可加载的路径")?,
        )
    }

    fn drop_asset(
        &mut self,
        ctx: &egui::Context,
        shelf: &mut Shelf,
        drag: Drag,
        world: Pos2,
    ) -> Result<()> {
        ensure!(
            shelf.placement.is_none()
                && self.canvas_clipboard(ctx)
                && !self.busy
                && self.reconnect.is_none()
                && !egui::Popup::is_any_open(ctx),
            "当前无法放置素材"
        );
        let node = self
            .geometry
            .as_ref()
            .and_then(|g| g.rects.iter().rposition(|r| r.contains(world)))
            .and_then(|idx| self.g()["nodes"].get(idx).map(|n| (idx, n.clone())));
        let target = Target {
            tab: self.tabs.id(),
            scope: self.current_id(),
            world,
            node,
        };
        let fetch = self.catalog.is_null();
        if drag.inputs {
            let path = drag.loader.as_deref().context("素材未提供可加载的路径")?;
            if !fetch {
                return self.attach_input(target, path);
            }
        } else {
            ensure!(target.node.is_none(), "请放到空白处打开嵌入工作流");
        }
        let base = self.base.clone();
        let owner = shelf.owner.clone();
        let file = (!drag.inputs).then(|| drag.asset.clone());
        let (tx, result) = mpsc::channel();
        shelf.placement = Some(Pending {
            target,
            drag,
            result,
        });
        self.status = "正在读取素材…".into();
        std::thread::spawn(move || {
            let _ = tx.send((|| {
                let catalog = fetch.then(|| backend::catalog(&base)).transpose()?;
                let source = file
                    .map(|f| {
                        backend::scoped_output(&backend::http(), &f.url, &f.name, 160, &owner)
                            .map(|(_, s)| s)
                    })
                    .transpose()?;
                Ok(Ready { catalog, source })
            })());
        });
        Ok(())
    }

    pub(in crate::app) fn place_asset(&mut self, ui: &mut Ui, viewport: Rect) {
        let Some(mut shelf) = self.assets.take() else {
            return;
        };
        let ctx = ui.ctx();
        if let Some(pending) = shelf.placement.take() {
            match pending.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    shelf.placement = Some(pending);
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                Err(_) => self.status = "素材请求已停止".into(),
                Ok(result) => {
                    if let Err(e) = result.and_then(|ready| self.finish_asset(ctx, pending, ready))
                    {
                        self.status = format!("{e:#}");
                    }
                    ctx.request_repaint();
                }
            }
        }
        if let Some(drag) = shelf.drag.take() {
            let (down, up, pos) = ui.input(|i| {
                (
                    i.pointer.primary_down(),
                    i.pointer.primary_released(),
                    i.pointer.interact_pos(),
                )
            });
            let point = pos.filter(|p| viewport.contains(*p) && !self.minimap.covers(viewport, *p));
            if up {
                if let Some(p) = point
                    && let Err(e) = self.drop_asset(ctx, &mut shelf, drag, self.canvas.world(p))
                {
                    self.status = format!("{e:#}");
                }
                ctx.request_repaint();
            } else if down {
                ctx.set_cursor_icon(if point.is_some() {
                    egui::CursorIcon::Copy
                } else {
                    egui::CursorIcon::Grabbing
                });
                shelf.drag = Some(drag);
            }
        }
        self.assets = Some(shelf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_scope_and_loader_kinds() {
        assert!(safe_input("镜头/动作 1.png"));
        for name in [
            "../bad",
            "a/../b",
            "/dir/a",
            "a//b",
            "a\\b",
            "C:a",
            "x [output]",
            "x [TEMP]",
            "x [input]",
            "",
        ] {
            assert!(!safe_input(name), "{name}");
        }
        assert_eq!(loader("a.WAV").unwrap(), "LoadAudio");
        assert_eq!(loader("b.MP4").unwrap(), "LoadVideo");
        assert_eq!(loader("c.png").unwrap(), "LoadImage");
        assert!(loader("ignore.json").is_err());
    }

    #[test]
    fn media_replacement_is_atomic_and_respects_wires() -> Result<()> {
        for (class, field, name) in [
            ("LoadAudio", "audio", "a.wav"),
            ("LoadVideo", "file", "a.mp4"),
            ("LoadImage", "image", "a.png"),
        ] {
            let mut a = App::new(
                json!({"nodes":[],"links":[],"version":0.4}),
                None,
                String::new(),
            );
            a.catalog = json!({(class):{"input":{"required":{(field):[[name,"other"]]}},"output":[],"output_name":[]}});
            let target = |node| Target {
                tab: 0,
                scope: None,
                world: egui::pos2(106., 49.),
                node,
            };
            a.attach_input(target(None), name)?;
            let added = a.doc.clone();
            let first = &added["nodes"][0];
            assert_eq!(upload::input_name(first), name);
            assert_eq!(first["pos"], json!([106., 49.]));
            a.attach_input(target(Some((0, first.clone()))), name)?;
            assert_eq!(a.undo.len(), 1);
            a.edit()["nodes"][0]["inputs"] = json!([{"widget":{"name":field},"link":0}]);
            let changed = a.g()["nodes"][0].clone();
            for node in [first.clone(), changed.clone()] {
                assert!(a.attach_input(target(Some((0, node))), name).is_err());
            }
            assert_eq!(a.g()["nodes"][0], changed);
            assert_eq!(a.undo.len(), 1);
        }
        Ok(())
    }
}
