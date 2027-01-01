//! 工作流标签页。前台文档保留在 App，非活动页独占自己的可编辑数据、
//! 历史、子图路径与结果。后端、任务队列、节点目录和模型库由整个窗口共享。
use super::*;
use std::{mem::swap, path::Path};

#[derive(Default)]
struct Parked {
    doc: V,
    saved: V,
    path: Option<PathBuf>,
    remote: Option<library::Remote>,
    dirty: Option<bool>,
    undo: Vec<V>,
    redo: Vec<V>,
    sub: Option<usize>,
    parents: Vec<(Option<String>, V, Canvas)>,
    canvas: Canvas,
    inspector: bool,
    gallery: crate::gallery::Gallery,
    inputs: crate::upload::InputPreviews,
    pending_triggers: Vec<V>,
    problems: execution::Problems,
    status: String,
    active: String,
    progress: f32,
    overall: Option<crate::backend::overall::Snapshot>,
    repeats: usize,
    first_visible: u64,
    visible: u64,
    visible_start: u64,
    last_output: u64,
}
impl Parked {
    /// 切换只移动容器所有权，避免复制大工作流、纹理和撤销历史。
    /// 后台任务使用同一个交换函数，保证同号节点的进度和输出始终跟随原文档。
    fn exchange(&mut self, app: &mut App) {
        macro_rules! fields {
            ($($name:ident),+ $(,)?) => { $(swap(&mut self.$name,&mut app.$name);)+ };
        }
        fields!(
            doc,
            saved,
            path,
            remote,
            dirty,
            undo,
            redo,
            sub,
            parents,
            canvas,
            inspector,
            gallery,
            inputs,
            pending_triggers,
            problems,
            status,
            active,
            progress,
            overall,
            repeats,
            first_visible,
            visible,
            visible_start,
            last_output
        );
    }
}

struct Slot {
    // 永不复用的窗口内 ID。关闭左侧页会使数组下标变化，任务归属不能跟着改变。
    id: u64,
    parked: Option<Box<Parked>>,
}
/// 拖放只交给 egui 一个窗口内 ID。源页在松开鼠标前被关闭时，直接取消拖放。
struct DragTab(u64);

#[derive(Clone, Copy)]
enum CloseTabs {
    This,
    Left,
    Right,
    Others,
}

pub(super) struct Tabs {
    slots: Vec<Slot>,
    current: usize,
    next: u64,
    owners: BTreeMap<u64, u64>,
    changed: bool,
    probe_switches: usize,
}
impl Default for Tabs {
    fn default() -> Self {
        Self {
            slots: vec![Slot {
                id: 1,
                parked: None,
            }],
            current: 0,
            next: 2,
            owners: Default::default(),
            changed: false,
            probe_switches: 0,
        }
    }
}
impl Tabs {
    pub(super) fn id(&self) -> u64 {
        self.slots[self.current].id
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.slots.iter().position(|s| s.id == id)
    }
    /// 与原版 reorderWorkflows 一致，先取出再插到目标原下标。
    /// 前台仍由 App 持有，只移动槽位，不能切换文档或改变任务归属。
    fn reorder(&mut self, source: u64, target: u64) {
        let (Some(from), Some(to)) = (self.index(source), self.index(target)) else {
            return;
        };
        let active = self.id();
        let moved = self.slots.remove(from);
        self.slots.insert(to, moved);
        self.current = self.index(active).expect("排序保留所有标签");
    }
    pub(super) fn bind(&mut self, seq: u64) {
        self.owners.insert(seq, self.id());
    }
    fn parked_mut(&mut self) -> impl Iterator<Item = &mut Parked> {
        self.slots
            .iter_mut()
            .filter_map(|s| s.parked.as_deref_mut())
    }
    pub(super) fn clear_background(&mut self, disconnect: bool) {
        for p in self.parked_mut() {
            p.inputs = Default::default();
            if disconnect {
                p.problems = Default::default();
                p.gallery = Default::default();
                p.pending_triggers.clear();
            } else {
                p.gallery.clear_media();
            }
        }
    }
    pub(super) fn refresh_inputs(&mut self) {
        for p in self.parked_mut() {
            p.inputs = Default::default();
        }
    }
}

// 重复打开时激活已有标签。规范化仅用于匹配，保留用户选取的路径用于保存。
// 新目标文件尚不存在时仍比对父目录，这也能识别相对路径与绝对路径。
fn identity(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| {
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name())
            && let Ok(root) = parent.canonicalize()
        {
            return root.join(name);
        }
        std::path::absolute(p).unwrap_or_else(|_| p.to_owned())
    })
}
fn short_name(path: Option<&Path>, id: u64) -> String {
    path.and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("工作流 {id}"))
}

impl App {
    fn document_path(&self, i: usize) -> Option<&Path> {
        match &self.tabs.slots[i].parked {
            Some(p) => p.path.as_deref(),
            None => self.path.as_deref(),
        }
    }
    fn remote_at(&self, i: usize) -> Option<&library::Remote> {
        match &self.tabs.slots[i].parked {
            Some(p) => p.remote.as_ref(),
            None => self.remote.as_ref(),
        }
    }
    pub(super) fn existing_remote(&self, base: &str, name: &str) -> Option<usize> {
        (0..self.tab_count()).find(|&i| {
            self.remote_at(i).is_some_and(|r| {
                r.base == base && r.profile.id == self.library.profile.id && r.name == name
            })
        })
    }
    fn tab_name(&self, i: usize) -> String {
        self.remote_at(i)
            .map(|r| {
                if r.profile.name.is_empty() {
                    r.title().to_owned()
                } else {
                    format!("{} · {}", r.profile.name, r.title())
                }
            })
            .unwrap_or_else(|| short_name(self.document_path(i), self.tabs.slots[i].id))
    }
    fn tab_location(&self, i: usize) -> Option<String> {
        self.remote_at(i)
            .map(|r| {
                format!(
                    "{} · {}workflows/{}",
                    r.base,
                    if r.profile.id.is_empty() {
                        String::new()
                    } else {
                        format!("{} · ", r.profile.name)
                    },
                    r.name
                )
            })
            .or_else(|| self.document_path(i).map(|p| p.display().to_string()))
    }
    pub(super) fn existing(&self, path: &Path) -> Option<usize> {
        let needle = identity(path);
        (0..self.tabs.slots.len())
            .find(|&i| self.document_path(i).is_some_and(|p| identity(p) == needle))
    }
    pub(super) fn owned_by_other(&self, path: &Path) -> bool {
        self.existing(path).is_some_and(|i| i != self.tabs.current)
    }
    fn unsaved(&self, i: usize) -> bool {
        match &self.tabs.slots[i].parked {
            Some(p) => p.doc != p.saved,
            None => self.doc != self.saved,
        }
    }
    pub(super) fn confirm_exit(&self) -> bool {
        let changed: Vec<_> = self
            .tabs
            .slots
            .iter()
            .enumerate()
            .filter(|(i, _)| self.unsaved(*i))
            .map(|(i, _)| self.tab_name(i))
            .collect();
        if changed.is_empty() {
            return true;
        }
        let shown = changed
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        rfd::MessageDialog::new()
            .set_title("退出 Better-CUI")
            .set_description(format!(
                "有 {} 份工作流尚未保存，确定放弃这些修改并退出？\n\n{shown}",
                changed.len()
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show()
            == rfd::MessageDialogResult::Yes
    }
    fn switch_to(&mut self, i: usize) {
        let previous = self.tabs.current;
        if previous == i {
            return;
        }
        self.canvas.suspend();
        self.gallery.close();
        self.jobs.viewer = None;
        self.gallery.text_open = None;
        self.gallery.blit = None;
        self.models.cancel_drag();
        self.node_library.cancel();
        self.widget = None;
        self.inline = None;
        self.group_edit = None;
        self.search = None;
        self.search_placement = None;
        self.finder = None;
        self.path_check = None;
        self.ports = None;
        self.report = None;
        self.geometry = None;
        // 不保留旧布局和播放器。后台图可以收到图像，回到该页再按当前目录构建布局。
        let mut page = self.tabs.slots[i]
            .parked
            .take()
            .expect("非当前标签必须有文档");
        page.exchange(self);
        self.tabs.slots[previous].parked = Some(page);
        self.tabs.current = i;
        self.tabs.changed = true;
    }
    pub(super) fn activate(&mut self, i: usize) -> Result<()> {
        ensure!(i < self.tabs.slots.len(), "标签页不存在");
        ensure!(!self.busy, "请等待当前请求完成");
        self.switch_to(i);
        Ok(())
    }
    /// 只在读取成功后插入新页。历史恢复本身占有 busy，后续图片会先交付
    /// 给该页再允许切换。原文档与历史恢复出来的副本没有共享的保存路径。
    pub(super) fn add_document(&mut self, doc: V, path: Option<PathBuf>) {
        let id = self.tabs.next;
        self.tabs.next += 1;
        let start = self.serial + 1;
        let (doc, status) = crate::subgraph::proxy::prepare(doc, &self.catalog, "工作流已打开");
        let new = Parked {
            saved: doc.clone(),
            doc,
            path,
            dirty: Some(false),
            repeats: 1,
            visible: start,
            first_visible: start,
            status,
            ..Default::default()
        };
        self.tabs.slots.push(Slot {
            id,
            parked: Some(Box::new(new)),
        });
        self.switch_to(self.tabs.slots.len() - 1);
    }
    /// 关闭标签不取消任何已经入队的任务。迟到的事件按永久 ID 丢弃，
    /// 即使新页重新打开同一个文件，也不会收到上一次运行的旧输出。
    fn remove_page(&mut self, i: usize) {
        if self.tabs.slots.len() == 1 {
            self.add_document(super::empty_workflow(), None);
        } else if i == self.tabs.current {
            self.switch_to(if i + 1 < self.tabs.slots.len() {
                i + 1
            } else {
                i - 1
            });
        }
        self.tabs.slots.remove(i);
        if i < self.tabs.current {
            self.tabs.current -= 1;
        }
    }
    fn close_page(&mut self, i: usize) {
        if self.busy || i >= self.tabs.slots.len() {
            return;
        }
        if self.unsaved(i) {
            let name = self.tab_name(i);
            let answer = rfd::MessageDialog::new()
                .set_title("关闭工作流")
                .set_description(format!(
                    "「{name}」尚未保存，关闭前保存修改吗？\n选择“否”将放弃该标签中的修改。"
                ))
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .show();
            match answer {
                rfd::MessageDialogResult::Yes => {
                    self.switch_to(i);
                    if self.remote.is_some() {
                        if let Err(e) = self.library_save(None, true) {
                            self.library_error(e);
                        }
                        return;
                    }
                    self.save(false);
                    if self.unsaved(i) {
                        return;
                    }
                }
                rfd::MessageDialogResult::No => {}
                _ => return,
            }
        }
        self.remove_page(i);
    }
    /// 右键菜单以被点击的标签为锚点。和原版一样，关闭其他页先从右侧开始。
    /// 只记录本次选中的 ID，逐页走普通关闭流程。取消、保存失败、等待后端
    /// 保存回执都会留下当前槽位，此时立即停止，不在未来的某一帧继续关页。
    fn close_tabs(&mut self, i: usize, scope: CloseTabs) {
        if self.busy || i >= self.tab_count() {
            return;
        }
        if matches!(scope, CloseTabs::This) {
            self.close_page(i);
            return;
        }
        let slots = &self.tabs.slots;
        let mut targets = Vec::new();
        if matches!(scope, CloseTabs::Right | CloseTabs::Others) {
            targets.extend(slots[i + 1..].iter().map(|s| s.id));
        }
        if matches!(scope, CloseTabs::Left | CloseTabs::Others) {
            targets.extend(slots[..i].iter().map(|s| s.id));
        }
        for id in targets {
            let Some(index) = self.tabs.index(id) else {
                break;
            };
            self.close_page(index);
            if self.tabs.index(id).is_some() {
                break;
            }
        }
    }
    /// 队列按后端 ID 共享，但进度、批次、种子历史与最终预览都按提交页路由。
    /// 等待 POST、上传、遮罩及恢复期间不能换页；允许在确认排队后自由切换。
    pub(super) fn run_event(&mut self, ctx: &egui::Context, seq: u64, event: Event) {
        if !self.runs.contains_key(&seq) {
            return;
        }
        let owner = self
            .tabs
            .owners
            .get(&seq)
            .copied()
            .unwrap_or(self.tabs.id());
        let terminal = matches!(event, Event::Finished(_) | Event::Error(_));
        if terminal {
            self.tabs.owners.remove(&seq);
            self.branches.remove(&seq);
        }
        if owner == self.tabs.id() {
            self.deliver_run(ctx, seq, event);
        } else if let Some(i) = self.tabs.index(owner) {
            // 临时交换只发生在同步分发期间，不触发 UI 焦点、文档切换或视口清理。
            let geometry = self.geometry.take();
            let mut page = self.tabs.slots[i].parked.take().expect("任务来自后台标签");
            page.exchange(self);
            self.deliver_run(ctx, seq, event);
            page.exchange(self);
            self.tabs.slots[i].parked = Some(page);
            self.geometry = geometry;
        } else if terminal {
            self.runs.remove(&seq);
            self.jobs.refresh();
        } else if let Event::Notification(body) = event {
            self.alerts.push(body);
        }
    }
    pub(super) fn tab_shortcut(&mut self, ctx: &egui::Context) -> bool {
        // 不让按住 Ctrl+W 的自动重复连续关闭多页。Ctrl+Tab 从事件中消费，
        // 避免同一按键又把新文档的文本框选中。
        let Some((key, shift)) = ctx.input_mut(|input| {
            let index = input.events.iter().position(|e| {
                matches!(e,
                egui::Event::Key{pressed:true,repeat:false,key:Key::N|Key::W|Key::Tab,modifiers,..}
                if modifiers.command && !modifiers.alt)
            })?;
            if let egui::Event::Key { key, modifiers, .. } = input.events.remove(index) {
                Some((key, modifiers.shift))
            } else {
                None
            }
        }) else {
            return false;
        };
        if self.busy {
            self.status = "请等待当前请求完成后再切换工作流".into();
            return true;
        }
        match key {
            Key::N if !shift => self.add_document(super::empty_workflow(), None),
            Key::W if !shift => self.close_page(self.tabs.current),
            Key::Tab => {
                let len = self.tabs.slots.len();
                let step = if shift { len - 1 } else { 1 };
                self.switch_to((self.tabs.current + step) % len);
            }
            _ => {}
        }
        true
    }
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.slots.len()
    }
    pub(super) fn close_current(&mut self) {
        self.close_page(self.tabs.current);
    }
    /// 文档发生切换时清除上一页弹窗和键盘焦点。只在多页时额外占一行，
    /// 让原有单页工作流保持同样的画布空间和鼠标坐标。
    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let previous = self.tabs.id();
        if self.tab_count() > 1 {
            Panel::top("workflow-tabs")
                .exact_size(36.)
                .show(ui, |ui| self.draw_tabs(ui));
        }
        // 菜单选中的远端标签要等下一帧才有机会滚动到可视区域。
        if previous != self.tabs.id() || std::mem::take(&mut self.tabs.changed) {
            egui::Popup::close_all(ui.ctx());
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id)
                }
            });
            ui.ctx().request_repaint();
        }
    }

    /// 仅 --probe 时驱动，真实窗口每半秒换页。正常窗口不自动调整选区或写盘。
    pub(super) fn animate_tabs(&mut self, seconds: f32) {
        if self.tab_count() > 1 && !self.busy && (seconds * 2.) as usize > self.tabs.probe_switches
        {
            self.switch_to((self.tabs.current + 1) % self.tab_count());
            self.tabs.probe_switches += 1;
        }
    }
    pub(super) fn verify_tabs(&self) -> Result<()> {
        if self.tab_count() > 1 {
            println!(
                "workflow_tabs={} switches={}",
                self.tab_count(),
                self.tabs.probe_switches
            );
            ensure!(self.tabs.probe_switches >= 2, "未完成工作流切换");
        }
        Ok(())
    }

    fn draw_tabs(&mut self, ui: &mut Ui) {
        let mut reorder = None;
        let mut pick = None;
        let mut close = None;
        let mut new = false;
        ui.horizontal_centered(|ui| {
            ui.add_space(5.);
            new = ui
                .add_enabled(!self.busy, Button::new("+").min_size(vec2(26., 26.)))
                .on_hover_text("新建工作流   Ctrl+N")
                .clicked();
            // 标签过多时，鼠标也能直达滚动区外的文档。菜单保留完整文件名，
            // 同名文件可悬停查看目录。三个以内保持精简布局。
            if self.tab_count() > 3 {
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.menu_button(format!("全部 ({})", self.tab_count()), |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.)
                            .show(ui, |ui| {
                                for i in 0..self.tab_count() {
                                    let label = self.tab_name(i);
                                    let item = ui.selectable_label(i == self.tabs.current, label);
                                    if item.clicked() {
                                        pick = Some(i);
                                        ui.close();
                                    }
                                    if let Some(p) = self.tab_location(i) {
                                        item.on_hover_text(p);
                                    }
                                }
                            });
                    });
                });
            }
            ui.separator();
            // 仅在标签滚动区将纵向主导的滚轮转换为横移，保留触控板的原生
            // 横向输入和 Ctrl/Command 缩放。菜单浮层上的滚轮仍交给浮层。
            if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
                ui.input_mut(|input| {
                    let delta = input.smooth_scroll_delta();
                    if !input.modifiers.command
                        && !input.modifiers.ctrl
                        && delta.y.abs() > delta.x.abs()
                    {
                        input.smooth_scroll_delta = vec2(delta.y, 0.);
                    }
                });
            }
            egui::ScrollArea::horizontal()
                .id_salt("workflows")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        for i in 0..self.tab_count() {
                            let active = i == self.tabs.current;
                            let id = self.tabs.slots[i].id;
                            let title = self.tab_name(i);
                            let tooltip = self.tab_location(i).unwrap_or_else(|| title.clone());
                            let dirty = match self.tabs.slots[i].parked.as_mut() {
                                Some(p) => *p.dirty.get_or_insert_with(|| p.doc != p.saved),
                                None => *self.dirty.get_or_insert_with(|| self.doc != self.saved),
                            };
                            let running = self.tabs.owners.values().any(|&v| v == id);
                            let marker = if running { "●  " } else { "" };
                            let name = if title.chars().count() > 22 {
                                format!("{}…", title.chars().take(21).collect::<String>())
                            } else {
                                title
                            };
                            let label = format!("{marker}{name}{}", if dirty { " *" } else { "" });
                            let fg = if active { C::WHITE } else { C::from_gray(198) };
                            let fill = if active {
                                C::from_rgb(44, 63, 88)
                            } else {
                                C::from_rgb(40, 42, 49)
                            };
                            let frame = egui::Frame::new()
                                .fill(fill)
                                .corner_radius(5.)
                                .inner_margin(egui::Margin::symmetric(2, 1));
                            let response = ui
                                .push_id(("document", id), |ui| {
                                    frame.show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.;
                                            let button = ui
                                                .add_enabled(
                                                    !self.busy,
                                                    Button::new(RichText::new(label).color(fg))
                                                        .sense(egui::Sense::click_and_drag())
                                                        .frame(false)
                                                        .min_size(vec2(55., 25.)),
                                                )
                                                .on_hover_text(tooltip);
                                            if button.clicked() {
                                                pick = Some(i);
                                            }
                                            if button.drag_started_by(egui::PointerButton::Primary)
                                            {
                                                // 原版按住后台标签拖动时也会选中它。通过普通
                                                // 切页路径收起旧弹窗，排序本身留到松开时。
                                                pick = Some(i);
                                                egui::DragAndDrop::set_payload(
                                                    ui.ctx(),
                                                    DragTab(id),
                                                );
                                            }
                                            if !self.busy {
                                                button.context_menu(|ui| {
                                                    if let Some(scope) =
                                                        tab_menu(ui, i, self.tab_count())
                                                    {
                                                        close = Some((i, scope));
                                                    }
                                                });
                                            }
                                            let cross = ui
                                                .add_enabled(
                                                    !self.busy,
                                                    Button::new("×")
                                                        .frame(false)
                                                        .min_size(vec2(22., 25.)),
                                                )
                                                .on_hover_text("关闭工作流   Ctrl+W");
                                            if cross.clicked()
                                                || cross.middle_clicked()
                                                || button.middle_clicked()
                                            {
                                                close = Some((i, CloseTabs::This));
                                            }
                                        });
                                    })
                                })
                                .inner
                                .response;
                            // 包含整个标签和关闭按钮，拖动时普通 hovered() 会返回 false。
                            if !self.busy
                                && response.container_contains_pointer()
                                && let Some(drag) = egui::DragAndDrop::payload::<DragTab>(ui.ctx())
                                && let Some(from) = self.tabs.index(drag.0)
                                && from != i
                            {
                                let r = response.rect;
                                let x = if from < i { r.right() } else { r.left() };
                                ui.painter()
                                    .vline(x, r.y_range(), egui::Stroke::new(3., BLUE));
                                if ui.input(|input| input.pointer.primary_released()) {
                                    reorder = Some((drag.0, id));
                                }
                            }
                            if active {
                                let r = response.rect;
                                ui.painter().line_segment(
                                    [r.left_bottom(), r.right_bottom()],
                                    egui::Stroke::new(2., BLUE),
                                );
                                if self.tabs.changed {
                                    response.scroll_to_me(Some(Align::Center));
                                }
                            }
                        }
                    });
                });
        });
        if new {
            self.add_document(super::empty_workflow(), None);
        } else if let Some((i, scope)) = close {
            self.close_tabs(i, scope);
        } else if let Some((source, target)) = reorder {
            self.tabs.reorder(source, target);
            ui.ctx().request_repaint();
        } else if let Some(i) = pick {
            self.switch_to(i);
        }
    }
}

fn tab_menu(ui: &mut Ui, i: usize, count: usize) -> Option<CloseTabs> {
    for (label, scope, enabled) in [
        ("关闭标签页", CloseTabs::This, true),
        ("关闭左侧标签页", CloseTabs::Left, i > 0),
        ("关闭右侧标签页", CloseTabs::Right, i + 1 < count),
        ("关闭其他标签页", CloseTabs::Others, count > 1),
    ] {
        if ui.add_enabled(enabled, Button::new(label)).clicked() {
            ui.close();
            return Some(scope);
        }
    }
    None
}
