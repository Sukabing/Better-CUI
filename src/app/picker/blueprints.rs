//! 子工作流蓝图是可复制的画布片段。虚拟声明只供搜索和预览，永远不写进
//! object_info，也不会把 SubgraphBlueprint.* 当作后端可执行类型发给服务器。
use super::*;
use library::{Profile, blueprints as client};

pub(super) const CATEGORY: &str = "Subgraph Blueprints";
pub(super) struct Blueprint {
    pub(super) warning: bool,
    pub(super) legacy: Option<String>,
    pub(super) meta: V,
    pub(super) fragment: V,
}

impl Entry {
    pub(super) fn description<'a>(&'a self, catalog: &'a V) -> &'a str {
        self.blueprint.as_ref().map_or_else(
            || text(&catalog[&self.class]["description"]),
            |bp| text(&bp.meta["description"]),
        )
    }
}

fn disconnect(node: &mut V) {
    for (side, field) in [("inputs", "link"), ("outputs", "links")] {
        for port in node
            .get_mut(side)
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
        {
            port[field] = if side == "inputs" { V::Null } else { json!([]) };
        }
    }
}

/// 仅整理蓝图副本。部分旧版内置蓝图把同一个端点重复写了多次，原版
/// 反序列化时保留第一条等价输出。普通节点有两条候选时，以输入记录为准。
/// 若边界输出来自不同源，或普通输入没有明确选择，不自动猜测。
fn normalize(g: &mut V) -> Result<bool> {
    if verify_links(g).is_ok() {
        return Ok(false);
    }
    let mut targets = BTreeMap::<(String, usize), Vec<&V>>::new();
    let mut ids = BTreeSet::new();
    for edge in list(&g["links"]) {
        ensure!(ids.insert(key(slot(edge, 0))), "蓝图连线编号重复");
        targets
            .entry((key(slot(edge, 3)), port(edge, 4)?))
            .or_default()
            .push(edge);
    }
    let mut drop = BTreeSet::new();
    let mut outputs = Vec::new();
    for ((id, i), edges) in targets {
        let first = edges[0];
        if id == key(&g["outputNode"]["id"]) {
            ensure!(g["outputs"][i].is_object(), "蓝图缺少输出端口");
            ensure!(
                edges
                    .iter()
                    .all(|e| slot(e, 1) == slot(first, 1) && slot(e, 2) == slot(first, 2)),
                "蓝图边界输出来源不唯一"
            );
            outputs.push((i, slot(first, 0).clone()));
            drop.extend(edges.iter().skip(1).map(|e| key(slot(e, 0))));
        } else if edges.len() > 1 {
            let node = list(&g["nodes"])
                .iter()
                .find(|n| key(&n["id"]) == id)
                .context("蓝图连线缺少目标")?;
            let active = &node["inputs"][i]["link"];
            ensure!(
                edges.iter().any(|e| slot(e, 0) == active),
                "目标端口没有明确来源"
            );
            drop.extend(
                edges
                    .iter()
                    .filter(|e| slot(e, 0) != active)
                    .map(|e| key(slot(e, 0))),
            );
        }
    }
    for (i, id) in outputs {
        g["outputs"][i]["linkIds"] = json!([id]);
    }
    g["links"]
        .as_array_mut()
        .context("蓝图缺少连线表")?
        .retain(|e| !drop.contains(&key(slot(e, 0))));
    // 原版仍保留部分未列入边界 linkIds 的正向边。补回反向索引，不重定向
    // 来源或修改参数。异型连线可能是旧版本的残留，交给用户在执行前核对。
    let mut warning = false;
    let mut additions = Vec::new();
    for e in list(&g["links"]) {
        if slot(e, 1) != &g["inputNode"]["id"] {
            continue;
        }
        let i = port(e, 2)?;
        let p = &g["inputs"][i];
        ensure!(p.is_object(), "蓝图缺少输入端口");
        if !list(&p["linkIds"]).contains(slot(e, 0)) {
            warning |= !compatible(text(&p["type"]), text(slot(e, 5)));
            additions.push((i, slot(e, 0).clone()));
        }
    }
    for (i, id) in additions {
        let v = &mut g["inputs"][i]["linkIds"];
        if v.is_null() {
            *v = json!([]);
        }
        v.as_array_mut().context("无效蓝图输入索引")?.push(id);
    }
    *g = repair_outputs(g)?.0;
    Ok(warning)
}

impl Blueprint {
    fn read(source: client::Source) -> Result<(String, Arc<Self>)> {
        let client::Source {
            key,
            name,
            info,
            doc,
            user,
        } = source;
        ensure!(!name.trim().is_empty() && !key.is_empty(), "蓝图名称为空");
        let [node] = list(&doc["nodes"]) else {
            anyhow::bail!("蓝图根画布应只有一个子图节点")
        };
        let mut node = node.clone();
        let mut defs = subgraphs(&doc).to_vec();
        let mut warning = false;
        for g in &mut defs {
            warning |= normalize(g)?;
        }
        let root = defs
            .iter_mut()
            .find(|d| d["id"] == node["type"])
            .context("蓝图缺少根子图定义")?;
        ensure!(
            root["extra"].is_null() || root["extra"].is_object(),
            "蓝图扩展字段无效"
        );
        // 与原版加载行为一致，文件名决定实例标题，工作流元数据跟随根定义。
        root["name"] = json!(name);
        node["title"] = json!(name);
        for (k, v) in doc["extra"].as_object().into_iter().flatten() {
            if k != "workflowRendererVersion" {
                root["extra"][k] = v.clone();
            }
        }
        disconnect(&mut node);
        // 先转换代理控件，确保端口搜索和实际放置使用同一份输入布局。
        let legacy = crate::subgraph::proxy::prepare_blueprint(root, &mut node)
            .err()
            .map(|err| err.to_string());
        node["pos"] = json!([0, 0]);
        let mut inputs = json!({});
        for p in list(&node["inputs"]) {
            inputs[text(&p["name"])] = json!([p["type"], null]);
        }
        let outputs = list(&node["outputs"])
            .iter()
            .map(|p| p["type"].clone())
            .collect::<Vec<_>>();
        let category = if user {
            format!("{CATEGORY}/User")
        } else {
            let suffix = info["category"]
                .as_str()
                .unwrap_or_else(|| text(&root["category"]))
                .trim_matches('/');
            if suffix.is_empty() {
                CATEGORY.to_owned()
            } else {
                format!("{CATEGORY}/{suffix}")
            }
        };
        let aliases = if info["search_aliases"].is_array() {
            &info["search_aliases"]
        } else {
            &doc["extra"]["BlueprintSearchAliases"]
        };
        let description = doc["extra"]["BlueprintDescription"]
            .as_str()
            .unwrap_or_else(|| text(&root["description"]));
        let class = format!("SubgraphBlueprint.{key}");
        let meta = json!({"name":class,"display_name":name,"category":category,
            "description":description,"search_aliases":aliases,"python_module":"blueprint",
            "input":{"required":inputs},"output":outputs});
        let fragment = json!({"format":"Better-CUI/1","nodes":[node],"links":[],"subgraphs":defs});
        Ok((
            class,
            Arc::new(Self {
                meta,
                fragment,
                warning,
                legacy,
            }),
        ))
    }
}

/// 只提交一个所选实例及其可达定义。断开外部输入、输出，排除同图其他
/// 节点、选区以外的定义和预览历史。发布不改变当前文档或系统剪贴板。
fn extract(app: &App) -> Result<V> {
    let [idx] = app.canvas.selected.as_slice() else {
        anyhow::bail!("请只选择一个子图节点")
    };
    let fragment = crate::clipboard::selection(&app.doc, app.sub, &[*idx])?;
    let mut node = fragment["nodes"][0].clone();
    ensure!(
        list(&fragment["subgraphs"])
            .iter()
            .any(|d| d["id"] == node["type"]),
        "请选择子图节点"
    );
    disconnect(&mut node);
    Ok(
        json!({"version":0.4,"revision":0,"last_node_id":node["id"],"last_link_id":0,
        "nodes":[node],"links":[],"definitions":{"subgraphs":fragment["subgraphs"]}}),
    )
}

// 同分候选沿用 /global_subgraphs 的登记顺序。全局 ID 由服务器路径产生，
// 用 ID 排序会让相同的蓝图安装在不同目录后改变搜索次序。
type Items = indexmap::IndexMap<String, Arc<Blueprint>>;
#[derive(Default)]
struct Batch {
    items: Items,
    errors: Vec<String>,
}

impl Batch {
    fn fetch(base: &str, user: &Profile) -> Result<Self> {
        let data = client::fetch(base, user)?;
        let mut batch = Self {
            errors: data.errors,
            ..Default::default()
        };
        for source in data.items {
            match Blueprint::read(source) {
                Ok((key, bp)) => {
                    batch.items.insert(key, bp);
                }
                Err(e) => batch.errors.push(e.to_string()),
            }
        }
        Ok(batch)
    }
}

#[derive(Default)]
pub(super) struct Library {
    pub(super) items: Items,
    scope: Option<(String, Profile)>,
    pending: Option<Receiver<Result<Batch>>>,
    writing: bool,
    panel: bool,
    name: String,
    status: String,
    local: Items,
}

impl Library {
    /// 回放只使用同一隔离服务导出的内置蓝图，不访问当前连接或用户蓝图库。
    /// 沿用在线路径的 JSON 解析、边界修复、代理控件与别名，避免伪造简化端口。
    #[cfg(test)]
    pub(super) fn from_reference(rows: &V) -> Result<Self> {
        let mut library = Self::default();
        let items = rows
            .as_object()
            .context("搜索快照缺少内置蓝图，请重新采集")?;
        ensure!(!items.is_empty(), "搜索快照的内置蓝图为空");
        for (id, row) in items {
            let (key, bp) = Blueprint::read(client::Source {
                key: id.clone(),
                name: text(&row["name"]).to_owned(),
                info: row["info"].clone(),
                doc: parse(text(&row["data"]))?,
                user: false,
            })?;
            library.items.insert(key, bp);
        }
        Ok(library)
    }

    fn request(&mut self, save: Option<(String, V)>) {
        let Some((base, user)) = self.scope.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.writing = save.is_some();
        self.status.clear();
        std::thread::spawn(move || {
            let _ = tx.send((|| {
                if let Some((name, doc)) = save {
                    client::publish(&base, &user, &name, &doc)?;
                }
                Batch::fetch(&base, &user)
            })());
        });
    }
    fn import(&mut self, path: &std::path::Path) -> Result<()> {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("文件名无效")?
            .to_owned();
        let doc = load(path)?;
        let (key, bp) = Blueprint::read(client::Source {
            key: format!("local.{name}"),
            name,
            info: V::Null,
            doc,
            user: true,
        })?;
        self.local.insert(key.clone(), bp.clone());
        self.items.insert(key, bp);
        self.status = "已导入本地蓝图，保留在当前窗口".into();
        Ok(())
    }
}

impl App {
    pub(in crate::app) fn blueprint_writing(&self) -> bool {
        self.node_library.blueprints.writing
    }

    fn refresh_blueprints(&mut self) {
        self.node_library.refresh();
        if let Some(p) = &mut self.search {
            p.entries = None;
            p.preview = None;
        }
    }

    /// 与工作流库共用账户选择。目录在后台构建，切换账号后释放旧接收端。
    /// 放置过程中延后替换索引，确保按下和释放引用同一份定义。
    pub(in crate::app) fn poll_blueprints(&mut self, ctx: &egui::Context) {
        let bp = &self.node_library.blueprints;
        if bp.scope.as_ref().is_some_and(|(server, user)| {
            server != &self.base || user.id != self.library.profile.id || self.reconnect.is_some()
        }) {
            self.node_library.blueprints = Library::default();
            self.refresh_blueprints();
        }
        let active = self.node_library.open || self.search.is_some();
        let placing = self.placing_node();
        let bp = &mut self.node_library.blueprints;
        if active
            && bp.scope.is_none()
            && self.reconnect.is_none()
            && self.catalog.is_object()
            && crate::valid_server(&self.base)
        {
            bp.scope = Some((self.base.clone(), self.library.profile.clone()));
            bp.request(None);
        }
        let Some(rx) = &bp.pending else { return };
        if placing {
            return;
        }
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
                return;
            }
            Err(_) => Err(anyhow::anyhow!("蓝图请求已中断")),
        };
        bp.pending = None;
        let saved = std::mem::take(&mut bp.writing);
        match result {
            Ok(batch) => {
                bp.items = batch.items;
                bp.items.extend(bp.local.clone());
                if saved {
                    bp.name.clear();
                }
                bp.status = if let Some(first) = batch.errors.first() {
                    format!("{} 项未加载 · {first}", batch.errors.len())
                } else if saved {
                    "蓝图已保存到当前账号".into()
                } else {
                    String::new()
                };
                if saved {
                    self.status = bp.status.clone();
                }
                self.refresh_blueprints();
            }
            Err(e) => {
                bp.status = e.to_string();
                self.status = bp.status.clone();
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn blueprint_controls(&mut self, ui: &mut Ui) {
        let mut toggle = false;
        ui.horizontal(|ui| {
            ui.heading("节点库");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("关闭").clicked() {
                    self.node_library.open = false;
                }
                toggle = ui
                    .selectable_label(self.node_library.blueprints.panel, "蓝图")
                    .on_hover_text("子工作流蓝图 · 导入、导出、发布")
                    .clicked();
            });
        });
        if toggle {
            let show = !self.node_library.blueprints.panel;
            self.node_library.blueprints.panel = show;
            if show {
                self.node_library.view_blueprints();
            } else {
                self.node_library.exit_blueprints();
            }
        }
        let bp = &mut self.node_library.blueprints;
        if !bp.panel {
            return;
        }
        let mut import = false;
        let mut export = false;
        let mut publish = false;
        let online = bp.scope.is_some();
        ui.horizontal(|ui| {
            import = ui
                .button("导入")
                .on_hover_text("从本机读取蓝图 JSON")
                .clicked();
            export = ui
                .button("导出选中")
                .on_hover_text("导出选中的子图到本机")
                .clicked();
            if ui
                .add_enabled(online && bp.pending.is_none(), Button::new("刷新"))
                .clicked()
            {
                bp.request(None);
            }
            ui.weak(format!("{} 项", bp.items.len()));
        });
        if online {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut bp.name)
                        .hint_text("选中子图 · 新名称")
                        .desired_width((ui.available_width() - 101.).max(85.)),
                );
                publish = ui
                    .add_enabled(
                        bp.pending.is_none() && !bp.name.trim().is_empty(),
                        Button::new("保存到账号"),
                    )
                    .on_hover_text("新建当前账号的蓝图，包含所选子图的全部内容")
                    .clicked();
            });
            if bp.pending.is_some() {
                ui.weak(if bp.writing {
                    "正在保存蓝图…"
                } else {
                    "正在读取蓝图…"
                });
            }
        }
        if !bp.status.is_empty() {
            ui.add(egui::Label::new(&bp.status).wrap());
        }
        if import
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("蓝图", &["json"])
                .pick_file()
        {
            match bp.import(&file) {
                Ok(()) => {
                    self.node_library.view_blueprints();
                    self.refresh_blueprints();
                }
                Err(e) => bp.status = e.to_string(),
            }
        } else if export || publish {
            let result = (|| -> Result<()> {
                let doc = extract(self)?;
                if publish {
                    let bp = &mut self.node_library.blueprints;
                    bp.request(Some((bp.name.trim().to_owned(), doc)));
                } else if let Some(file) = rfd::FileDialog::new()
                    .add_filter("蓝图", &["json"])
                    .set_file_name("blueprint.json")
                    .save_file()
                {
                    save(&doc, &file)?;
                    self.node_library.blueprints.status = "已导出蓝图".into();
                }
                Ok(())
            })();
            if let Err(e) = result {
                self.node_library.blueprints.status = e.to_string();
            }
        }
        ui.separator();
    }
}

/// 合成示例复用“导出选中”路径。只在离线示例中注册，便于检查已有连线被
/// 排除后所选蓝图的根端口、分线点、嵌套画布和撤销记录是否正确。
impl App {
    pub(crate) fn blueprint_example(catalog: V) -> Result<Self> {
        let mut app = Self::shelf_example(catalog)?;
        for (source, index, name) in [
            (
                include_str!("../../../examples/routed-subgraph.json"),
                4,
                "渐变合成",
            ),
            (
                include_str!("../../../examples/subgraph.json"),
                1,
                "反相与缩放",
            ),
        ] {
            let mut source = Self::new(parse(source)?, None, String::new());
            source.canvas.selected = vec![index];
            let doc = extract(&source)?;
            let (key, bp) = Blueprint::read(client::Source {
                key: name.into(),
                name: name.into(),
                info: V::Null,
                doc,
                user: true,
            })?;
            app.node_library.blueprints.items.insert(key, bp);
        }
        app.node_library.blueprints.panel = true;
        app.node_library.blueprint_demo();
        Ok(app)
    }
}

#[cfg(test)]
mod tests;
