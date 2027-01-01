//! 拖放只在用户松手时解析加载器。索引返回的展示名未必唯一，输入必须使用
//! 服务提供的相对路径。生成结果先读嵌入图，复用时复制原件，绝不猜测同名输入文件。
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

/// 只有服务返回了完整输出定位信息时才允许直接引用。UUID、展示名以及
/// 画布局部字符串都不能提供此能力，尤其不能将输入字符串里的路径标记当作授权。
#[derive(Clone)]
pub(super) struct OutputPath {
    file: String,
    kind: &'static str,
}
impl OutputPath {
    pub(super) fn read(desc: &V) -> Option<Self> {
        let kind = match text(&desc["type"]) {
            "output" => "output",
            "temp" => "temp",
            _ => return None,
        };
        let folder = desc["subfolder"].as_str()?.replace('\\', "/");
        let name = desc["filename"].as_str()?;
        if name.contains(['/', '\\']) || name.trim() != name || folder.trim() != folder {
            return None;
        }
        let file = if folder.is_empty() {
            name.to_owned()
        } else {
            format!("{folder}/{name}")
        };
        safe_input(&file).then_some(Self { file, kind })
    }
}

pub(super) struct Drag {
    asset: Asset,
    inputs: bool,
    loader: Option<String>,
    output_path: Option<OutputPath>,
}

impl Drag {
    // 加载下一页时任务封面可能变化，不能到松手时才用卡片下标查找原件。
    pub(super) fn new(item: &Item, inputs: bool) -> Self {
        Self {
            asset: item.asset.clone(),
            inputs,
            loader: item.loader.clone(),
            output_path: item.output_path.clone(),
        }
    }
}

struct Target {
    tab: u64,
    scope: Option<String>,
    world: Pos2,
    node: Option<(usize, V)>,
}
type Media = Box<(egui::ColorImage, crate::gallery::Original)>;

// 上传是独立阶段。原件读取期间目标可能已关闭或重新接线，只有 UI 线程
// 再次核实后才可向当前用户的 input 写文件。回执返回后还会做同样检查。
enum Content {
    Existing,
    Graph(V, &'static str),
    Downloaded(Media),
    Copied(String, Media),
}
struct Ready {
    catalog: Option<V>,
    content: Content,
}
pub(super) struct Pending {
    target: Target,
    drag: Drag,
    copying: bool,
    result: Receiver<Result<Ready>>,
}

/// 同一份原件只下载一次。输入项缺少图时直接用服务声明的相对路径，无需本地
/// 可播放；输出项在上传前仍要解码，并在 UI 线程确认加载器和目标没有变化。
fn read_content(f: &Asset, owner: &str, empty: bool, inputs: bool) -> Result<Content> {
    let agent = backend::http();
    let media = if empty && crate::media::extension(&f.name).is_some() {
        let mut resp = backend::media_request(agent.get(&f.url), owner).call()?;
        let cached = crate::media::cache(
            &f.name,
            resp.body_mut().with_config().limit((1 << 30) + 1).reader(),
        )?;
        if let Some(graph) = embedded(&cached.path, cached.extension)? {
            return Ok(graph);
        }
        if inputs {
            return Ok(Content::Existing);
        }
        cached.preview(640)?
    } else {
        let media = backend::scoped_output(&agent, &f.url, &f.name, 640, owner)?;
        if empty && let Some(graph) = embedded(&media.1.path, media.1.extension)? {
            return Ok(graph);
        }
        if inputs {
            return Ok(Content::Existing);
        }
        media
    };
    Ok(Content::Downloaded(Box::new(media)))
}

fn embedded(path: &std::path::Path, ext: &'static str) -> Result<Option<Content>> {
    if !crate::graph::metadata_format(ext) {
        return Ok(None);
    }
    match crate::graph::read_data(path) {
        Ok(data) => Ok(Some(Content::Graph(data, ext))),
        Err(e) if e.is::<crate::graph::NoGraph>() => Ok(None),
        Err(e) => Err(e.context("无法解析嵌入工作流，未复制原件")),
    }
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
        let Some(shelf) = self.assets.as_mut() else {
            return false;
        };
        // 必须同时丢弃手势与接收端，不能因短路留下会启动复制的下载回执。
        let dragged = shelf.drag.take().is_some();
        let pending = shelf.placement.take();
        if !dragged && pending.is_none() {
            return false;
        }
        self.status = if pending.is_some_and(|p| p.copying) {
            "已取消放置 · 已发送的副本可能保留在后端输入目录"
        } else {
            "已取消放置素材"
        }
        .into();
        true
    }

    fn check_asset_target(&self, target: &Target, class: &str) -> Result<()> {
        let field = upload::media_field(class).unwrap_or("image");
        let meta = &self.catalog[class];
        let spec = prompt::spec(meta, field);
        ensure!(
            spec[0].is_array() || spec[0] == "COMBO",
            "后端缺少兼容的 {class}"
        );
        if let Some((idx, original)) = &target.node {
            ensure!(
                self.g()["nodes"].get(*idx) == Some(original),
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
        }
        Ok(())
    }

    fn attach_input(&mut self, target: Target, name: &str) -> Result<()> {
        ensure!(safe_input(name), "无效的导入路径");
        self.attach_loader(target, loader(name)?, name)
    }

    fn attach_loader(&mut self, target: Target, class: &str, name: &str) -> Result<()> {
        self.check_asset_target(&target, class)?;
        if let Some((idx, original)) = target.node {
            if upload::input_name(&original) != name {
                self.checkpoint();
                upload::assign(&mut self.edit()["nodes"][idx], name);
            }
            self.canvas.selected = vec![idx];
        } else {
            let mut node = prompt::create(class, &self.catalog[class], target.world.into());
            upload::assign(&mut node, name);
            self.insert_from_search(node, None)?;
        }
        // LoadImage 的初始下拉框只枚举顶层文件。索引确认的子目录路径也要加入，
        // 否则提交会读到正确文件，画布却因预览白名单拒绝显示。
        upload::remember_file(&mut self.catalog, class, name);
        self.status = format!("{class} · {name}");
        Ok(())
    }

    /// 收到原件时仍需确认当前标签和子图。切换账号、关闭侧栏和刷新会直接销毁接收端。
    fn finish_asset(
        &mut self,
        ctx: &egui::Context,
        shelf: &mut Shelf,
        pending: Pending,
        ready: Ready,
    ) -> Result<()> {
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
        let drag = pending.drag;
        match ready.content {
            Content::Graph(data, ext) => self.open_embedded_graph(data, ext),
            Content::Existing => self.attach_input(
                target,
                drag.loader.as_deref().context("素材未提供可加载的路径")?,
            ),
            Content::Copied(name, media) => {
                self.attach_input(target, &name)?;
                let (pixels, source) = *media;
                self.gallery.input_file(ctx, &name, pixels, Some(source));
                Ok(())
            }
            Content::Downloaded(media) => {
                // 已有图片和视频加载器支持后端的 [output] / [temp] 引用，直接复用
                // 可避免重复上传。同一节点读回时仍然使用服务原来的路径与类型。
                if target.node.is_some()
                    && let Some(path) = &drag.output_path
                {
                    let class = loader(&path.file)?;
                    if matches!(class, "LoadImage" | "LoadVideo") {
                        let (pixels, source) = *media;
                        ensure!(
                            class == "LoadImage" || source.media.is_some_and(|i| i.video),
                            "没有视频流"
                        );
                        let name = format!("{} [{}]", path.file, path.kind);
                        self.attach_loader(target, class, &name)?;
                        self.gallery.input_file(ctx, &name, pixels, Some(source));
                        return Ok(());
                    }
                }
                let source = &media.1;
                // 从已解码的原件决定扩展名。复用动画和带音轨视频时不重编码缩略图。
                let name = format!("Better-CUI-{}.{}", uuid::Uuid::new_v4(), source.extension);
                let class = loader(&name)?;
                self.check_asset_target(&target, class)?;
                ensure!(
                    match class {
                        "LoadAudio" => source.media.is_some_and(|i| i.has_audio()),
                        "LoadVideo" => source.media.is_some_and(|i| i.video),
                        _ => true,
                    },
                    "没有可加载的媒体流"
                );
                let base = self.base.clone();
                let owner = shelf.owner.clone();
                let (tx, result) = mpsc::channel();
                shelf.placement = Some(Pending {
                    target,
                    drag,
                    result,
                    copying: true,
                });
                self.status = "正在复制原件到后端输入目录 · 取消后可能保留副本".into();
                std::thread::spawn(move || {
                    let _ = tx.send((|| {
                        let file = std::fs::File::open(&media.1.path)?;
                        let actual = upload::scoped_post(
                            &base,
                            &owner,
                            &name,
                            "application/octet-stream",
                            file,
                        )?;
                        ensure!(
                            safe_input(&actual)
                                && actual.rsplit_once('.').is_some_and(
                                    |(_, ext)| ext.eq_ignore_ascii_case(media.1.extension)
                                ),
                            "后端返回的输入路径或格式有误"
                        );
                        Ok(Ready {
                            catalog: None,
                            content: Content::Copied(actual, media),
                        })
                    })());
                });
                Ok(())
            }
        }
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
        // 指定加载器优先于媒体中的嵌入图。已有输入路径由服务确认，不重复上传。
        let empty = target.node.is_none();
        let inspect =
            empty && crate::graph::embedded_source(std::path::Path::new(&drag.asset.name));
        if drag.inputs {
            let path = drag.loader.as_deref().context("素材未提供可加载的路径")?;
            if !fetch && !inspect {
                return self.attach_input(target, path);
            }
        } else if !fetch && !empty {
            self.check_asset_target(&target, loader(&drag.asset.name)?)?;
        }
        let base = self.base.clone();
        let owner = shelf.owner.clone();
        let inputs = drag.inputs;
        let file = (!inputs || inspect).then(|| drag.asset.clone());
        let (tx, result) = mpsc::channel();
        shelf.placement = Some(Pending {
            target,
            drag,
            result,
            copying: false,
        });
        self.status = "正在读取素材…".into();
        std::thread::spawn(move || {
            let _ = tx.send((|| {
                let catalog = fetch.then(|| backend::catalog(&base)).transpose()?;
                let content = match file {
                    Some(f) => read_content(&f, &owner, empty, inputs)?,
                    None => Content::Existing,
                };
                Ok(Ready { catalog, content })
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
                    if let Err(e) =
                        result.and_then(|ready| self.finish_asset(ctx, &mut shelf, pending, ready))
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
    fn escape_drops_both_gesture_and_late_asset_receipt() {
        let mut a = App::new(empty_workflow(), None, String::new());
        let item = Item::input("http://127.0.0.1:8188", "asset.png", 0).unwrap();
        for copying in [false, true] {
            let (tx, result) = mpsc::channel();
            let target = Target {
                tab: a.tabs.id(),
                scope: None,
                world: Pos2::ZERO,
                node: None,
            };
            a.assets = Some(Shelf {
                drag: Some(Drag::new(&item, false)),
                placement: Some(Pending {
                    drag: Drag::new(&item, false),
                    target,
                    result,
                    copying,
                }),
                ..Default::default()
            });
            assert!(a.cancel_asset_drag());
            assert_eq!(a.status.contains("保留"), copying);
            assert!(!a.cancel_asset_drag());
            assert!(
                tx.send(Ok(Ready {
                    catalog: None,
                    content: Content::Existing
                }))
                .is_err()
            );
        }
    }

    /// 本测试子进程明确禁用外部解码。请求真实历史原件，不能误用播放组件承担解析。
    #[test]
    #[ignore = "由 audio_workflow.py 供应真实的原版输出"]
    fn metadata_without_player() -> Result<()> {
        let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
        ensure!(
            base == "http://127.0.0.1:18239" && std::env::var("BETTER_CUI_INTERNAL_ONLY")? == "1"
        );
        let folder = std::path::PathBuf::from(
            std::env::var_os("BETTER_CUI_AUDIO_CASES").context("音频样本")?,
        );
        let data: V = serde_json::from_slice(&std::fs::read(folder.join("cases.json"))?)?;
        let mut count = 0;
        for case in list(&data) {
            let file = Asset::read(&base, "audio", &case["asset"]).context("音频描述")?;
            let Content::Graph(actual, ext) = read_content(&file, "", true, false)? else {
                anyhow::bail!("未读到图")
            };
            assert!(text(&case["file"]).ends_with(ext));
            assert_eq!(
                actual,
                case[if case["workflow"].is_null() {
                    "prompt"
                } else {
                    "workflow"
                }]
            );
            count += 1;
        }
        assert_eq!(count, 6);
        println!("assets_audio graphs=6 external_decoder=disabled submitted=0");
        Ok(())
    }

    #[test]
    fn annotated_output_requires_trusted_components() {
        let path = |typ: &str, dir: &str, name: &str| {
            OutputPath::read(&json!({"type":typ,"subfolder":dir,"filename":name}))
        };
        for (typ, dir, file) in [
            ("input", "", "a.png"),
            ("temp", "../sub", "a.mp4"),
            ("output", "C:/dir", "a.png"),
            ("output", "", "a/b.png"),
            ("temp", "a", "a.png [input]"),
        ] {
            assert!(path(typ, dir, file).is_none());
        }
        let good = path("temp", "ab\\cd", "画面.mp4").unwrap();
        assert_eq!(good.file, "ab/cd/画面.mp4");
        assert_eq!(good.kind, "temp");
    }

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
