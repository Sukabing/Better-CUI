//! HTTP 和 WebSocket 都在工作线程上运行。一个任务独占一个 client_id，
//! 旧版二进制预览不带 prompt_id，复用连接会把其他任务的图像画到当前文档。
use crate::graph::{key, list, text};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{
    io::Cursor,
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tungstenite::Message;
use ureq::Agent;

pub(crate) mod overall;
pub(crate) mod steps;
pub(crate) mod transport;

/// 测量从收到本条 WebSocket 消息开始，不包含服务器编码和网络传输。
/// 普通构建只传递共享像素，不给每个帧附加计时字段。
pub struct LiveFrame {
    pub image: Arc<egui::ColorImage>,
    #[cfg(all(windows, feature = "metrics"))]
    pub received: Instant,
    #[cfg(all(windows, feature = "metrics"))]
    pub decoded: Instant,
}
impl From<egui::ColorImage> for LiveFrame {
    fn from(image: egui::ColorImage) -> Self {
        #[cfg(all(windows, feature = "metrics"))]
        let now = Instant::now();
        Self {
            image: Arc::new(image),
            #[cfg(all(windows, feature = "metrics"))]
            received: now,
            #[cfg(all(windows, feature = "metrics"))]
            decoded: now,
        }
    }
}

pub enum Event {
    BoxSource(String, Box<crate::boxes::sources::Delivery>),
    // 序号仅用于本窗口的提交顺序，后端 UUID 用于请求，二者不可互换。
    Run(u64, Box<Event>),
    /// 已验证的画布或 API 节点表，与移除 prompt 的历史结果。
    History(V, V, crate::video_edit::reference::Tags),
    Catalog(V),
    /// 静态搜索权重不属于节点声明，不进工作流、目录快照或执行图。
    SearchWeights(u64, SearchWeights),
    // 只读编译拒绝后提供端口选择。携带请求归属和画布路径，防止抢占后来打开的文档。
    OfferPreviews(u64, u64, Option<usize>, Option<String>),
    /// 首次运行刚读到固定版图库声明，尚未向 /prompt 提交。只允许 UI 提供选择。
    OfferGallery(u64, u64),
    /// 只携带本地编译通过的候选方案。接收者仍须检查原标签和提交快照。
    OfferRecovery(u64, u64, Box<crate::app::recovery::CopyPlan>),
    Replacements(V),
    // 同一子图可以有多条实例路径，文档和标签页归属必须一起校验。
    Triggers(u64, Option<usize>, Option<String>, V, V, bool),
    Ready,
    Queued(String),
    /// 非终止事件。部分输出通过校验时同一请求还会继续收到排队回执。
    Issues(Vec<crate::issues::Issue>),
    Seeds(crate::rgseed::History),
    /// 已裁剪的执行图 ID，用于入队后推进种子、收到首张结果时替换相应缓存。
    Branch(std::collections::BTreeSet<String>),
    /// 后端开始执行时的毫秒时间戳。置顶后提交编号不再等于执行顺序。
    Started(u64),
    MaskLoaded(Box<crate::mask::Editor>),
    MaskNotice(String),
    /// 查看器的上传同时绑定点击时的标签、画布和原图，失败也由 UI 线程收尾。
    PreviewInput(Result<Box<crate::app::reuse::Receipt>>),
    Uploaded(
        Option<String>,
        V,
        String,
        egui::ColorImage,
        Option<crate::gallery::Original>,
    ),
    MediaOpened(String, egui::ColorImage, crate::gallery::Original),
    // 本地预览失败不能清除另一个正在运行的后端任务的高亮。
    MediaFailed(String),
    // 总进度独立于采样条。None 表示后端已结束执行，结果还可能在下载。
    Overall(Option<overall::Snapshot>),
    Progress(String, f32, Option<steps::Counts>),
    // 最后一项记录实际收到的协议，便于区分新格式与旧服务器的回退路径。
    // 解码结果在工作线程只分配一次，画布、查看器及可选的像素核对共享只读数据。
    Live(String, LiveFrame, bool),
    Text(String, String),
    // 只有最终输出才进入批次，采样进度图始终覆盖。
    Output(
        String,
        Arc<egui::ColorImage>,
        crate::gallery::Original,
        bool,
    ),
    CompareReady(String, usize, usize),
    Finished(String),
    Error(String),
    Notice(String),
    Notification(String),
}
pub(crate) fn http() -> Agent {
    transport::agent(Duration::from_secs(30))
}
pub(crate) fn get(agent: &Agent, url: &str) -> Result<V> {
    Ok(agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(128 * 1024 * 1024)
        .read_json()?)
}
pub(crate) fn history_start(entry: &V) -> Option<u64> {
    list(&entry["status"]["messages"])
        .iter()
        .find(|e| e[0] == "execution_start")
        .and_then(|e| e[1]["timestamp"].as_u64())
}
/// 只有显式检查升级时才请求此可选接口，旧后端仍可照常读取目录、运行工作流。
pub fn replacements(base: &str) -> Result<V> {
    let rules = get(&http(), &format!("{base}/node_replacements"))?;
    ensure!(rules.is_object(), "后端返回的节点升级规则无效");
    Ok(rules)
}
/// 同源前端提供的公共使用频率。API-only 部署可能没有静态资源，缺失时本地排序仍可用。
/// 原版空白弹窗按 JSON 键顺序取前 64 个已注册类，不能用数值排序重建。
pub type SearchWeights = indexmap::IndexMap<String, f64>;
pub fn search_weights(base: &str) -> Result<SearchWeights> {
    let agent = transport::agent(Duration::from_secs(3));
    let mut weights: SearchWeights = agent
        .get(format!("{base}/assets/sorted-custom-node-map.json"))
        .call()?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()?;
    weights.retain(|_, v| v.is_finite() && *v > 0.);
    Ok(weights)
}
pub fn catalog(base: &str) -> Result<V> {
    let info = get(&http(), &format!("{base}/object_info"))?;
    ensure!(info.is_object(), "无效节点目录");
    Ok(info)
}
/// 任务 ID 会作为单个 URL 路径段使用，拒绝路径和查询分隔符。
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
/// 只取消本次提交的任务。旧服务没有这个接口时明确报错，避免误停其他用户。
pub fn cancel(base: &str, id: &str) -> Result<Event> {
    ensure!(valid_id(id), "无效任务 ID");
    let r: V = http()
        .post(format!("{base}/api/jobs/{id}/cancel"))
        .send_json(json!({}))?
        .body_mut()
        .read_json()?;
    ensure!(r["cancelled"] == true, "任务已经结束或不在队列中");
    Ok(Event::Notice("已请求取消".into()))
}
/// 原版批量接口只返回“是否至少派发了一次取消”，不能据此认定所有任务都已停止。
/// 对于不支持该接口的服务器，保留错误，不重试为清空队列或全局中断。
pub(crate) fn cancel_batch(base: &str, ids: &[String]) -> Result<bool> {
    let mut seen = std::collections::BTreeSet::new();
    ensure!(
        (1..=crate::jobs::LIMIT).contains(&ids.len())
            && ids
                .iter()
                .all(|id| valid_id(id) && uuid::Uuid::try_parse(id).is_ok_and(|u| seen.insert(u))),
        "任务编号无效或重复，未发出请求"
    );
    let response: V = http()
        .post(format!("{base}/api/jobs/cancel"))
        .send_json(json!({"job_ids":ids}))?
        .body_mut()
        .with_config()
        .limit(64 << 10)
        .read_json()?;
    response["cancelled"]
        .as_bool()
        .context("无法确认批量取消结果")
}

pub fn decode(bytes: &[u8]) -> Result<egui::ColorImage> {
    Ok(decode_scaled(bytes, 2048)?.0)
}
pub fn decode_scaled(bytes: &[u8], edge: u32) -> Result<(egui::ColorImage, [usize; 2])> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let img = reader.decode()?;
    let size = [img.width() as usize, img.height() as usize];
    let rgba = if img.width().max(img.height()) > edge {
        img.thumbnail(edge, edge).into_rgba8()
    } else {
        img.into_rgba8()
    };
    Ok((
        egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            &rgba,
        ),
        size,
    ))
}
/// 历史记录只能提供文件描述符。始终从所选后端读取，不接受它返回的外部 URL。
pub fn image_url(base: &str, desc: &V) -> Result<String> {
    let mut url = url::Url::parse(&format!("{base}/view"))?;
    for k in ["filename", "subfolder", "type"] {
        url.query_pairs_mut().append_pair(k, text(&desc[k]));
    }
    Ok(url.into())
}
/// 任务栏和历史查看器的缩略图使用相同的解码上限。
pub(crate) fn job_thumbnail(url: &str) -> Result<egui::ColorImage> {
    scoped_thumbnail(url, "")
}

/// 仅接收当前后端派生出的 /view 或 /api/assets/{uuid}/content。禁用重定向的
/// agent 保证账号头不会随着远端提供的跳转地址发往别的主机。
pub(crate) fn media_request<B>(
    request: ureq::RequestBuilder<B>,
    owner: &str,
) -> ureq::RequestBuilder<B> {
    if owner.is_empty() {
        request
    } else {
        request.header("Comfy-User", owner)
    }
}
pub(crate) fn scoped_thumbnail(url: &str, owner: &str) -> Result<egui::ColorImage> {
    let bytes = media_request(http().get(url), owner)
        .call()?
        .body_mut()
        .with_config()
        .limit(8 << 20)
        .read_to_vec()?;
    Ok(decode_scaled(&bytes, 160)?.0)
}
/// 历史单项和正常任务使用同一下载、尺寸校验及临时文件路径。调用方
/// 必须用 image_url 构造当前后端的地址，不能直接采用文件元数据中的 URL。
pub(crate) fn load_output(
    agent: &Agent,
    url: &str,
    name: &str,
    edge: u32,
) -> Result<(egui::ColorImage, crate::gallery::Original)> {
    scoped_output(agent, url, name, edge, "")
}
pub(crate) fn scoped_output(
    agent: &Agent,
    url: &str,
    name: &str,
    edge: u32,
    owner: &str,
) -> Result<(egui::ColorImage, crate::gallery::Original)> {
    let mut resp = media_request(agent.get(url), owner).call()?;
    if crate::media::extension(name).is_some() {
        return crate::media::read_with_edge(
            name,
            resp.body_mut().with_config().limit((1 << 30) + 1).reader(),
            edge,
        );
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(64 << 20)
        .read_to_vec()?;
    let (thumb, size) = decode_scaled(&bytes, edge)?;
    Ok((thumb, crate::gallery::Original::store(&bytes, size)?))
}
/// 历史和正常运行共用结果下载路径。只传递必要的布局快照和视频来源摘要。
#[derive(Default)]
pub(crate) struct Sources {
    pub layouts: crate::boxes::sources::Requests,
    pub videos: crate::video_edit::reference::Tags,
}
pub(crate) fn results(
    agent: &Agent,
    base: &str,
    history: &V,
    mut sources: Sources,
    send: &mut impl FnMut(Event),
) -> Result<String> {
    if history["status"]["status_str"] == "error" {
        let messages = list(&history["status"]["messages"]);
        let err = messages.iter().find(|m| m[0] == "execution_error");
        if let Some(m) = err {
            send(Event::Issues(vec![crate::issues::Issue::runtime(&m[1])]));
        }
        bail!(
            "{}",
            err.and_then(|m| m[1]["exception_message"].as_str())
                .unwrap_or("任务中止或执行失败")
        )
    }
    let mut count = 0;
    let mut texts = 0;
    let mut media = 0;
    let mut layouts = 0;
    let mut errors = vec![];
    for (node, out) in history["outputs"].as_object().into_iter().flatten() {
        if let Some(stamp) = sources.layouts.remove(node) {
            // 布局参考图不是 PreviewImage 输出。不加入普通图库，也不在磁盘再存原图。
            let desc = &out["background_images"][0];
            let mut background = None;
            if stamp.background && !desc.is_null() {
                let load = || -> Result<_> {
                    ensure!(
                        !text(&desc["filename"]).is_empty()
                            && matches!(text(&desc["type"]), "temp" | "output"),
                        "无效布局背景描述"
                    );
                    let bytes = agent
                        .get(image_url(base, desc)?)
                        .config()
                        .max_redirects(0)
                        .build()
                        .call()?
                        .body_mut()
                        .with_config()
                        .limit(64 << 20)
                        .read_to_vec()?;
                    decode_scaled(&bytes, 1024)
                };
                match load() {
                    Ok(image) => background = Some(image),
                    Err(e) => errors.push(format!("#{node} 布局背景 · {e:#}")),
                }
            }
            let incoming = (stamp.regions && !list(&out["input_bboxes"]).is_empty())
                .then(|| out["input_bboxes"].clone());
            if incoming.is_some() || background.is_some() {
                send(Event::BoxSource(
                    node.clone(),
                    Box::new(crate::boxes::sources::Delivery {
                        stamp,
                        background,
                        incoming,
                    }),
                ));
                layouts += 1;
            }
        }
        // PreviewAny 和大部分文本节点把输出放在 history.outputs[id].text。
        // 只向界面传递文本，不覆盖原始节点的输入值和工作流元数据。
        if let Some(value) = out.get("text") {
            let body = if let Some(rows) = value.as_array() {
                rows.iter().map(key).collect::<Vec<_>>().join("\n")
            } else {
                key(value)
            };
            send(Event::Text(node.clone(), body));
            texts += 1;
        }
        // 原生 PreviewVideo 复用 images，VideoHelperSuite 还使用 gifs。
        // 合并各字段时按后端路径去重，同一节点的混合输出共享批次顺序。
        let mut seen = std::collections::HashSet::new();
        // 对比节点允许 A/B 指向同一张图，按侧分别去重。以实际成功的下载
        // 数量划分两批，避免一侧有损坏图时把另一侧图片错分给它。
        let compare = out["a_images"].is_array() || out["b_images"].is_array();
        let keys: &[&str] = if compare {
            &["a_images", "b_images"]
        } else {
            &["images", "gifs", "videos", "audio"]
        };
        let mut counts = [0usize; 2];
        let batch: Vec<_> = keys
            .iter()
            .flat_map(|&k| {
                list(&out[k])
                    .iter()
                    .map(move |d| (usize::from(k == "b_images"), d))
            })
            .filter(|(side, d)| {
                d["filename"].is_string()
                    && seen.insert((
                        *side,
                        text(&d["filename"]),
                        text(&d["subfolder"]),
                        text(&d["type"]),
                    ))
            })
            .collect();
        let edge = (2048. / (batch.len().max(1) as f32).sqrt()).clamp(64., 1024.) as u32;
        let single = batch.len() == 1;
        let mut append = false;
        for (side, desc) in batch {
            let name = text(&desc["filename"]);
            let url = image_url(base, desc)?;
            // 个别预览损坏不能阻止读取同一工作流的其余输出。
            match load_output(agent, &url, name, edge) {
                Ok((pixels, mut source)) => {
                    if single && source.media.is_some_and(|m| m.video) {
                        source.video_tag = sources.videos.take(node);
                    }
                    let is_media = source.media.is_some();
                    send(Event::Output(
                        node.clone(),
                        Arc::new(pixels),
                        source,
                        append,
                    ));
                    counts[side] += 1;
                    append = true;
                    if is_media {
                        media += 1;
                    } else {
                        count += 1;
                    }
                }
                Err(e) => errors.push(format!("#{node} {name} · {e:#}")),
            }
        }
        if compare {
            send(Event::CompareReady(node.clone(), counts[0], counts[1]));
        }
    }
    let mut parts = Vec::new();
    if count > 0 {
        parts.push(format!("{count} 张图像"));
    }
    if layouts > 0 {
        parts.push(format!("{layouts} 组布局"));
    }
    if media > 0 {
        parts.push(format!("{media} 个音视频"));
    }
    if texts > 0 {
        parts.push(format!("{texts} 份文本"));
    }
    if !errors.is_empty() {
        ensure!(
            !parts.is_empty(),
            "后端已执行，预览失败 · {}",
            errors.join(" · ")
        );
        parts.push(format!("部分预览失败 · {}", errors.join(" · ")));
    }
    if parts.is_empty() {
        parts.push("无可预览输出".into());
    }
    Ok(parts.join(" · "))
}

/// ComfyUI 用大端 u32 编码事件号。旧格式第二段是图片类型；新格式
/// 则是 JSON 字节数，图片紧跟在 JSON 后面。损坏的预览不能中断最终输出。
fn preview(bytes: &[u8], task: &str, active: &str) -> Option<Event> {
    #[cfg(all(windows, feature = "metrics"))]
    let received = Instant::now();
    let header = bytes.get(..8)?;
    let kind = u32::from_be_bytes(header[..4].try_into().ok()?);
    let field = u32::from_be_bytes(header[4..].try_into().ok()?);
    let body = &bytes[8..];
    let (node, image) = match kind {
        1 if matches!(field, 1 | 2) && !active.is_empty() => (active.to_owned(), body),
        4 if field <= 64 * 1024 => {
            let (info, image) = body.split_at_checked(field as usize)?;
            let meta: V = serde_json::from_slice(info).ok()?;
            if meta["prompt_id"] != task {
                return None;
            }
            // 动态展开的内部节点可能没有对应画布。使用后端指定的展示 ID，
            // 缺失时再使用本条消息自己的节点，不能猜测为最近的 executing。
            let node = ["display_node_id", "node_id"]
                .into_iter()
                .find_map(|name| {
                    let v = &meta[name];
                    (v.is_number() || !text(v).is_empty()).then(|| key(v))
                })?;
            (node, image)
        }
        _ => return None,
    };
    let frame = LiveFrame::from(decode(image).ok()?);
    #[cfg(all(windows, feature = "metrics"))]
    let frame = LiveFrame { received, ..frame };
    Some(Event::Live(node, frame, kind == 4))
}

/// POST 只执行一次。即使 WebSocket 掉线，也只轮询该任务的 history，避免重复排队。
pub fn execute(base: &str, doc: &V, prompt: &V, send: impl FnMut(Event)) -> Result<Event> {
    execute_at(base, doc, prompt, false, &[], send)
}

/// 只在用户选择置顶时发送 front。普通请求省略该字段，让服务端分配顺序。
/// 不删除和重发已有任务，保留所有原任务 ID、预览通道和历史状态。
pub fn execute_at(
    base: &str,
    doc: &V,
    prompt: &V,
    front: bool,
    targets: &[String],
    send: impl FnMut(Event),
) -> Result<Event> {
    execute_filtered(base, doc, prompt, front, targets, None, send)
}

/// 原片编辑只下载目标，避免把无关上游的图像、音频和视频再解码一遍。
/// 过滤发生在服务端执行完成之后，不改任务目标、真实历史和通知。
pub(crate) fn execute_filtered(
    base: &str,
    doc: &V,
    prompt: &V,
    front: bool,
    targets: &[String],
    only: Option<&str>,
    mut send: impl FnMut(Event),
) -> Result<Event> {
    // 同进程内时钟分辨率可能不足以区分相邻两个连接。
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let client = format!(
        "bcui-{}-{}-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    let mut socket = transport::progress(base, &client).ok();
    // 新版要求首条客户端消息声明能力。旧版仍使用事件 1，不要求服务器回执。
    if let Some(s) = &mut socket {
        let flags = json!({"type":"feature_flags","data":{"supports_preview_metadata":true}});
        if s.send(Message::Text(flags.to_string().into())).is_err() {
            socket = None;
        }
    }
    let agent = http();
    let mut body =
        json!({"client_id":client,"prompt":prompt,"extra_data":{"extra_pnginfo":{"workflow":doc}}});
    // 只发送非空列表，空列表在 ComfyUI 中表示没有可执行的输出。
    if !targets.is_empty() {
        body["partial_execution_targets"] = json!(targets);
    }
    if front {
        body["front"] = json!(true);
    }
    let mut resp = agent
        .post(format!("{base}/prompt"))
        .config()
        .http_status_as_error(false)
        .build()
        .send_json(body)?;
    let status = resp.status();
    let r: V = resp.body_mut().read_json()?;
    let issues = crate::issues::Issue::response(&r);
    // 后端可跳过无效输出后正常返回历史。即使用户已经清除了标记，
    // 最后也要明确告知只完成了部分输出。
    let partial = !issues.is_empty();
    if partial {
        let count = issues.len().min(crate::issues::LIMIT);
        send(Event::Issues(issues));
        ensure!(
            status.is_success(),
            "后端拒绝提交 · 请查看 {count} 项节点错误"
        );
    }
    ensure!(status.is_success(), "后端拒绝提交 · {}", r["error"]);
    let id = r["prompt_id"].as_str().context("无任务 ID")?;
    ensure!(valid_id(id), "无效任务 ID");
    send(Event::Queued(id.into()));
    let mut last = Instant::now();
    let started = last;
    let mut current = String::new();
    let mut steps = steps::Clock::default();
    let mut overall = overall::Tracker::new(prompt);
    let mut cancelled_check = false;
    let mut timed = false;
    let mut delivery = crate::notification::Delivery::default();
    loop {
        ensure!(
            started.elapsed() < Duration::from_secs(86400),
            "跟踪任务 {id} 超过 24 小时，已停止轮询"
        );
        let mut done = false;
        if let Some(s) = &mut socket {
            match s.read() {
                Ok(Message::Text(msg)) => {
                    let msg: V = serde_json::from_str(&msg)?;
                    let d = &msg["data"];
                    if d["prompt_id"] == id {
                        match text(&msg["type"]) {
                            "execution_start" => {
                                if let Some(stamp) = d["timestamp"].as_u64() {
                                    timed = true;
                                    send(Event::Started(stamp));
                                }
                                send(Event::Overall(Some(overall.snapshot())));
                            }
                            "execution_cached" => {
                                if let Some(count) = overall.record(list(&d["nodes"])) {
                                    send(Event::Overall(Some(count)));
                                }
                            }
                            "executing" if !d["node"].is_null() => {
                                current = key(&d["node"]);
                                // 同一个节点可在循环里多次执行，不能沿用上一轮的步速。
                                steps = steps::Clock::default();
                                send(Event::Progress(current.clone(), 0., None));
                            }
                            kind @ ("progress" | "progress_state") => {
                                if let Some(event) = steps.message(
                                    kind == "progress_state",
                                    d,
                                    &current,
                                    Instant::now(),
                                ) {
                                    send(event);
                                }
                            }
                            "executed" => {
                                if let Some(count) = overall.record([&d["node"]]) {
                                    send(Event::Overall(Some(count)));
                                }
                                delivery.output(prompt, &key(&d["node"]), &d["output"], &mut send)
                            }
                            "execution_error" => {
                                send(Event::Issues(vec![crate::issues::Issue::runtime(d)]));
                                bail!("{}", text(&d["exception_message"]))
                            }
                            "execution_interrupted" => bail!("任务已中止"),
                            "execution_success" | "executing" => {
                                send(Event::Overall(None));
                                done = true;
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Message::Binary(bytes)) => {
                    if let Some(event) = preview(&bytes, id, &current) {
                        send(event);
                    }
                }
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) | Ok(Message::Close(_)) => socket = None,
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(400));
        }
        if done || last.elapsed() >= Duration::from_secs(2) {
            last = Instant::now();
            let mut history = get(&agent, &format!("{base}/history/{id}"))?;
            if let Some(entry) = history.get_mut(id) {
                // 无 WS 或建连过晚时仍可从完成记录恢复实际的开始时间。
                if !timed && let Some(stamp) = history_start(entry) {
                    send(Event::Started(stamp));
                }
                if entry["status"]["status_str"] != "error" {
                    for (node, out) in entry["outputs"].as_object().into_iter().flatten() {
                        delivery.output(prompt, node, out, &mut send);
                    }
                    delivery.finish(
                        || {
                            let count = agent
                                .get(format!("{base}/prompt"))
                                .config()
                                .timeout_global(Some(Duration::from_secs(2)))
                                .build()
                                .call()
                                .ok()
                                .and_then(|mut r| r.body_mut().read_json::<V>().ok());
                            count.is_some_and(|v| v["exec_info"]["queue_remaining"] == 0)
                        },
                        &mut send,
                    );
                }
                if let Some(only) = only
                    && let Some(outputs) = entry["outputs"].as_object_mut()
                {
                    outputs.retain(|id, _| id == only);
                }
                let sources = Sources {
                    layouts: crate::boxes::sources::requests(doc, entry),
                    videos: crate::video_edit::reference::Tags::read(prompt, entry),
                };
                let summary = results(&agent, base, entry, sources, &mut send)?;
                return Ok(Event::Finished(format!(
                    "{} · {summary} · {:.2} s",
                    if partial {
                        "部分完成 · 有输出未通过校验"
                    } else {
                        "完成"
                    },
                    started.elapsed().as_secs_f32()
                )));
            }
            // 尚未开始的任务被移出队列时不会写 history。连续两次缺席再退出，
            // 覆盖执行完成到 history 可见之间的短暂间隙。
            let q = get(&agent, &format!("{base}/queue"))?;
            let missing = ["queue_running", "queue_pending"]
                .iter()
                .all(|k| list(&q[*k]).iter().all(|e| e[1] != id));
            ensure!(!(missing && cancelled_check), "队列中已无此任务 {id}");
            cancelled_check = missing;
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    fn packet(kind: u32, field: u32, info: &[u8]) -> Vec<u8> {
        [
            &kind.to_be_bytes()[..],
            &field.to_be_bytes()[..],
            info,
            include_bytes!("../examples/alpha-check.png"),
        ]
        .concat()
    }
    #[test]
    fn protocol_selects_task_and_display_node() {
        let meta=json!({"prompt_id":"ours","node_id":"worker","display_node_id":"4:9","image_type":"image/png"}).to_string();
        let msg = packet(4, meta.len() as u32, meta.as_bytes());
        assert!(matches!(preview(&msg,"ours","stale"),Some(Event::Live(id,_,true)) if id=="4:9"));
        assert!(preview(&msg, "other", "4:9").is_none());
        let legacy = packet(1, 2, &[]);
        assert!(matches!(preview(&legacy,"ours","7"),Some(Event::Live(id,_,false)) if id=="7"));
        assert!(preview(&legacy, "ours", "").is_none());
        for n in 0..8 {
            assert!(preview(&msg[..n], "ours", "7").is_none());
        }
        for bad in [
            packet(4, u32::MAX, &[]),
            packet(4, 2, b"{}"),
            packet(4, 1, b"x"),
            packet(3, 2, &[]),
        ] {
            assert!(preview(&bad, "ours", "7").is_none());
        }
    }
}
