//! 节点声明属于窗口。离线时仍可按原插件的字段编辑、搜索和导出，
//! 只有通过连接对话框确认地址后才能恢复请求，快照中的字符串永远不是服务地址。
use super::*;
use crate::compat;
use std::path::Path;

impl App {
    pub(super) fn server_address(&self) -> &str {
        self.reconnect.as_deref().unwrap_or(&self.base)
    }

    pub(super) fn require_server(&self) -> Result<()> {
        ensure!(
            self.reconnect.is_none(),
            "当前使用离线节点目录，请先连接后端"
        );
        Ok(())
    }

    /// 返回 true 时调用方在修改文档、创建任务或启动网络线程之前退出。
    pub(super) fn block_offline(&mut self) -> bool {
        if let Err(err) = self.require_server() {
            self.status = err.to_string();
            true
        } else {
            false
        }
    }

    /// 同号节点在不同服务上的模型、输入乃至端口含义都可能不同。
    /// 释放各标签的派生缓存，保留文档、未保存状态、视口和撤销记录。
    fn reset_source(&mut self) -> Result<()> {
        ensure!(
            !self.working()
                && self.mask.is_none()
                && self.director.is_none()
                && self.story.is_none()
                && self.board_dialog.is_none(),
            "请先结束当前操作再切换节点目录"
        );
        self.server_edit = None;
        self.search = None;
        self.search_placement = None;
        self.widget = None;
        self.inline = None;
        self.api_dialog = None;
        self.preview_choices = None;
        self.recovery = None;
        self.segments = None;
        self.branch_check = None;
        self.path_check = None;
        self.upgrade_rules = None;
        self.sections.invalidate();
        self.node_library = Default::default();
        self.catalog = V::Null;
        self.search_weights = Default::default();
        self.weight_request = self.weight_request.wrapping_add(1);
        self.report = None;
        self.finder = None;
        self.geometry = None;
        self.library = Default::default();
        self.assets = None;
        self.jobs = Default::default();
        self.models = Default::default();
        self.completion = Default::default();
        self.auto_triggers = false;
        self.pending_triggers.clear();
        self.problems = Default::default();
        self.tabs.clear_background(true);
        self.gallery = Default::default();
        self.inputs = Default::default();
        Ok(())
    }

    pub(super) fn connect_to(&mut self, server: &str) -> Result<()> {
        let server = server.trim().trim_end_matches('/');
        ensure!(crate::valid_server(server), "请输入有效的后端地址");
        self.reset_source()?;
        self.base = server.into();
        self.reconnect = None;
        self.start(false);
        Ok(())
    }

    /// 命令行和菜单使用同一路径。验证失败不影响现有连接或已打开的快照。
    pub(crate) fn use_snapshot(&mut self, info: V) -> Result<()> {
        compat::validate_catalog(&info)?;
        self.reset_source()?;
        if self.reconnect.is_none() {
            self.reconnect = Some(std::mem::take(&mut self.base));
        }
        self.status = format!("离线目录 · {} 个节点类型", info.as_object().unwrap().len());
        let offline = info
            .as_object()
            .unwrap()
            .values()
            .filter(|m| m["better_cui_static_only"] == true)
            .count();
        if offline > 0 {
            self.status
                .push_str(&format!("，含 {offline} 个静态声明 · 插件未核实"));
        }
        self.catalog = info;
        Ok(())
    }

    pub(super) fn save_catalog(&self, path: &Path) -> Result<()> {
        compat::validate_catalog(&self.catalog)?;
        write_json_file(path, &self.catalog, Some(compat::CATALOG_LIMIT))
    }

    pub(super) fn catalog_menu(&mut self, ui: &mut Ui) {
        let tip =
            "选择 /object_info JSON。所有标签切换为离线编辑，清除旧预览，保留工作流和撤销记录。";
        if ui
            .add_enabled(
                !self.working() && self.board_dialog.is_none(),
                Button::new("打开离线节点目录…"),
            )
            .on_hover_text(tip)
            .clicked()
        {
            ui.close();
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("节点目录", &["json"])
                .pick_file()
                && let Err(e) = compat::read_catalog(&path).and_then(|info| self.use_snapshot(info))
            {
                self.status = format!("无法打开目录 · {e:#}");
            }
        }
        if ui
            .add_enabled(self.catalog.is_object(), Button::new("另存节点目录…"))
            .on_hover_text("只保存当前的节点声明。可能包含模型和输入文件名，请妥善保管。")
            .clicked()
        {
            ui.close();
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("节点目录", &["json"])
                .set_file_name("object_info.json")
                .save_file()
            {
                self.status = match self.save_catalog(&path) {
                    Ok(()) => "已保存节点目录 · 分享前请检查模型与输入文件名".into(),
                    Err(e) => format!("无法保存目录 · {e:#}"),
                };
            }
        }
    }
}
