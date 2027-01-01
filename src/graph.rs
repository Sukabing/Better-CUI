//! 编辑原始 LiteGraph 文档。只修改用户实际操作的字段，保留扩展节点、子图、
//! reroute 以及未来版本附加的元数据。索引只在当前图内有效，不能跨子图复用。
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::{collections::HashSet, fs, io::Read, path::Path};

mod audio;
mod ebml;
mod isobmff;
pub mod legacy;
mod legacy_prompt;
pub(crate) mod loop_ports;
pub(crate) mod match_switch;
pub(crate) mod presentation;
mod video;
mod webp;

pub fn list(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn key(v: &V) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
/// 浏览器导出的执行图包含界面语言下的标题。保持 type 和端口名为协议值，
/// 只在搜索、显示和 _meta 中使用本地化标题，打开旧文件不会写入 title。
pub fn class_title<'a>(class: &'a str, meta: &'a V) -> &'a str {
    // 原版 1.58.5 简体中文元数据。scripts/compat/picker_filters.py --titles
    // 生成待核对的目录。嵌入程序后离线可用，输入事件及画布逐帧绘制均只查表。
    static LABELS: std::sync::LazyLock<std::collections::HashMap<String, String>> =
        std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("graph/titles.zh-CN.json"))
                .expect("内置节点标题表必须是字符串映射")
        });
    match class {
        legacy::CLASS => "分线节点",
        "Note" => "便签",
        "MarkdownNote" => "Markdown 便签",
        _ => {
            let module = text(&meta["python_module"])
                .split('.')
                .next()
                .unwrap_or_default();
            // 插件可能替换同名核心类。以插件提供的标题为准，缺少目录时仍可显示核心译名。
            if matches!(module, "" | "nodes" | "comfy_extras" | "comfy_api_nodes")
                && let Some(name) = LABELS.get(class)
            {
                return name;
            }
            meta["display_name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(class)
        }
    }
}
pub fn title<'a>(n: &'a V, meta: &'a V) -> &'a str {
    n["title"]
        .as_str()
        .unwrap_or_else(|| class_title(text(&n["type"]), meta))
}
/// 浏览器在复制时会省略等于子图名称的默认标题。显示时从定义恢复，
/// 不把随机分配的类型 UUID 当标题，也不在查看时改写工作流或执行图。
pub fn instance_title<'a>(n: &'a V, defs: &'a [V]) -> Option<&'a str> {
    if n["title"].as_str().is_some_and(|s| !s.is_empty()) {
        return None;
    }
    let def = defs.iter().find(|d| d["id"] == n["type"])?;
    Some(
        def["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("子图"),
    )
}
pub fn num(v: &V) -> f32 {
    v.as_f64().unwrap_or_default() as f32
}
pub fn pair(v: &V) -> [f32; 2] {
    if v.is_object() {
        [num(&v["0"]), num(&v["1"])]
    } else {
        [num(&v[0]), num(&v[1])]
    }
}
pub fn set_pair(v: &mut V, p: [f32; 2]) {
    if v.is_object() {
        v["0"] = json!(p[0]);
        v["1"] = json!(p[1]);
    } else {
        *v = json!(p);
    }
}
pub fn subgraphs(doc: &V) -> &[V] {
    list(&doc["definitions"]["subgraphs"])
}
pub fn graph(doc: &V, sub: Option<usize>) -> &V {
    sub.map_or(doc, |i| &subgraphs(doc)[i])
}
pub fn graph_mut(doc: &mut V, sub: Option<usize>) -> &mut V {
    match sub {
        None => doc,
        Some(i) => &mut doc["definitions"]["subgraphs"][i],
    }
}
const FIELDS: [&str; 6] = [
    "id",
    "origin_id",
    "origin_slot",
    "target_id",
    "target_slot",
    "type",
];
pub fn slot(l: &V, i: usize) -> &V {
    if l.is_object() { &l[FIELDS[i]] } else { &l[i] }
}
/// 修改连线只覆盖端点和类型，保留扩展字段、分线点路径及稳定编号。
pub fn set_slot(l: &mut V, i: usize, value: V) {
    if l.is_object() {
        l[FIELDS[i]] = value;
    } else {
        l[i] = value;
    }
}

/// 只返回完整画布。审计和直接回读不应在没有目录的情况下猜测端口。
pub fn load(path: &Path) -> Result<V> {
    validate(read_data(path)?)
}

/// 打开、拖放、查看器和另存入口共享支持列表。视频按文件头识别，预览缓存不要求扩展名。
pub(crate) fn video_metadata(ext: &str) -> bool {
    ["mp4", "mov", "m4v", "webm", "mkv"]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s))
}
pub(crate) fn audio_metadata(ext: &str) -> bool {
    ["flac", "mp3", "ogg", "opus"]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s))
}
pub(crate) fn metadata_format(ext: &str) -> bool {
    video_metadata(ext)
        || audio_metadata(ext)
        || ext.eq_ignore_ascii_case("png")
        || ext.eq_ignore_ascii_case("webp")
}
pub(crate) fn embedded_source(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(metadata_format)
}

/// 明确区分「纯媒体」与「存在图但恢复失败」。拖放只对前者进入播放器，
/// 否则缺少节点目录、损坏的 JSON 等错误会被静默掩盖。
#[derive(Debug)]
pub(crate) struct NoGraph;
impl std::fmt::Display for NoGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("媒体不含可读的 workflow 或 prompt 元数据")
    }
}
impl std::error::Error for NoGraph {}

#[derive(Debug, PartialEq)]
enum Embedded<T> {
    Workflow(T),
    Prompt(T),
}

impl<T: AsRef<str>> Embedded<T> {
    /// 有完整画布时绝不根据执行图重排，损坏的画布也应明确报错。
    /// 相机描述、普通提示词、任意 JSON 都不能当作可执行节点表。
    fn parse(self) -> Result<V> {
        let (source, api) = match self {
            Self::Workflow(v) => (v, false),
            Self::Prompt(v) => (v, true),
        };
        let raw = source.as_ref().trim_start_matches('\u{feff}');
        let value: V = if api {
            legacy_prompt::parse(raw)
        } else {
            serde_json::from_str(raw)
        }
        .context(if api {
            "媒体 prompt 不是有效 JSON"
        } else {
            "媒体 workflow 不是有效 JSON"
        })?;
        if api {
            ensure!(
                crate::api_import::is_api(&value)
                    && value.as_object().is_some_and(|m| !m.is_empty()),
                "媒体 prompt 不含有效的 API 节点表"
            );
        } else {
            ensure!(value["nodes"].is_array(), "媒体 workflow 缺少节点数组");
        }
        Ok(value)
    }
}

/// tEXt、zTXt 按 Latin-1 读取，iTXt 按 UTF-8 读取。跳过像素流，
/// 仍扫描 IDAT 后面的文本，防止前置 prompt 抢先覆盖后置 workflow。
fn png_graph(bytes: &[u8], keys: &[&str]) -> Result<Embedded<String>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info()?;
    reader.finish()?;
    let info = reader.info();
    for &name in keys {
        let data = if let Some(t) = info
            .uncompressed_latin1_text
            .iter()
            .find(|t| t.keyword == name)
        {
            t.text.clone()
        } else if let Some(t) = info.utf8_text.iter().find(|t| t.keyword == name) {
            t.get_text()?
        } else if let Some(t) = info
            .compressed_latin1_text
            .iter()
            .find(|t| t.keyword == name)
        {
            t.get_text()?
        } else {
            continue;
        };
        return Ok(if name == "workflow" {
            Embedded::Workflow(data)
        } else {
            Embedded::Prompt(data)
        });
    }
    Err(NoGraph.into())
}

/// 打开入口需要先区分画布与 API 节点表。对实际读取也设上限，
/// 避免测量文件后它仍在增长。查看器的临时原图不依赖文件扩展名。
pub(crate) fn read_data(path: &Path) -> Result<V> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    // 先识别 EBML 或 ISO 容器头，避免把整个视频读进内存。无后缀的预览缓存也能识别。
    // PNG、WebP 和 JSON 继续走原有读取上限。
    use std::io::Seek;
    if size >= 8 {
        let mut head = [0u8; 8];
        file.read_exact(&mut head)?;
        // MPEG 裸流没有 ID3 头。普通音频应回到播放器，损坏的图则要明确报错。
        if head.starts_with(b"fLaC")
            || head.starts_with(b"ID3")
            || head.starts_with(b"OggS")
            || (head[0] == 255 && head[1] & 0xe0 == 0xe0)
        {
            return audio::read(file, size, &head)?.parse();
        }
        if head.starts_with(b"\x1a\x45\xdf\xa3") {
            return ebml::read(file, size)?.parse();
        }
        // JSON 的首个属性名也可能刚好叫 ftyp。先排除已读到对象起始的文本头。
        if head[..4].iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{')
            && matches!(
                &head[4..],
                b"ftyp"
                    | b"moov"
                    | b"mdat"
                    | b"wide"
                    | b"free"
                    | b"skip"
                    | b"pnot"
                    | b"udta"
                    | b"styp"
            )
        {
            return isobmff::read(file, size)?.parse();
        }
        file.rewind()?;
    }
    let bytes = read_document_bytes(file, size)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png_graph(&bytes, &["workflow", "prompt"])?.parse();
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return webp::workflow(&bytes)?.parse();
    }
    Ok(serde_json::from_str(
        std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}'),
    )?)
}

/// 同一份 PNG 可能同时携带编辑器状态和执行图。仅在显式选择执行图时
/// 读取 prompt，缺少或损坏时直接报错，不用画布反推参数或覆盖原图。
pub(crate) fn read_png_prompt(path: &Path) -> Result<V> {
    let file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let bytes = read_document_bytes(file, size)?;
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "执行图来源需要 PNG 原图"
    );
    match png_graph(&bytes, &["prompt"]) {
        Err(err) if err.is::<NoGraph>() => Err(err.context("PNG 不含执行图 prompt")),
        result => result?.parse(),
    }
}

fn read_document_bytes(file: fs::File, size: u64) -> Result<Vec<u8>> {
    const LIMIT: u64 = 128 << 20;
    ensure!(size <= LIMIT, "工作流文件超过 128 MiB");
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "工作流文件超过 128 MiB");
    Ok(bytes)
}
pub fn parse(data: &str) -> Result<V> {
    validate(serde_json::from_str(data.trim_start_matches('\u{feff}'))?)
}
pub(crate) fn validate(doc: V) -> Result<V> {
    for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
        ensure!(g["nodes"].is_array(), "找不到 nodes，请打开画布格式工作流");
        ensure!(g["links"].is_array() || g["links"].is_null(), "无效 links");
        ensure!(
            g["floatingLinks"].is_null() || g["floatingLinks"].is_array(),
            "无效 floatingLinks"
        );
        let mut ids = HashSet::new();
        for n in list(&g["nodes"]) {
            ensure!(
                n["type"].is_string()
                    && (n["id"].is_string() || n["id"].is_i64() || n["id"].is_u64())
                    && ids.insert(key(&n["id"])),
                "无效或重复的节点 ID"
            );
            for k in ["inputs", "outputs"] {
                ensure!(
                    n[k].is_null() || n[k].is_array() && list(&n[k]).iter().all(V::is_object),
                    "无效端口"
                );
            }
            ensure!(n["flags"].is_null() || n["flags"].is_object(), "无效 flags");
            for a in [pair(&n["pos"]), pair(&n["size"])] {
                ensure!(a.iter().all(|x| x.abs() < 1e8), "坐标或尺寸超出范围");
            }
        }
        ensure!(g["state"].is_null() || g["state"].is_object(), "无效 state");
    }
    Ok(doc)
}

/// 同目录临时文件保证替换发生在同一文件系统，写入失败时旧工作流仍可打开。
pub fn save(doc: &V, path: &Path) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json")),
        "只允许保存为 .json"
    );
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("没有父目录")?)?;
    serde_json::to_writer_pretty(&mut file, doc)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// API 与画布互转时不能覆盖输入文件。临时文件与目标同目录，
/// 最终提交时再由文件系统保证不覆盖，避免选好文件名后出现同名文件。
pub(crate) fn write_new_json(path: &Path, value: &V) -> Result<()> {
    write_json_file(path, value, None)
}

/// 目录以紧凑形式保存。限定最终文件的大小，避免写出超过读取上限的快照。
/// 失败时只析构临时文件，已存在的目标和输入文件不受影响。
pub(crate) fn write_json_file(path: &Path, value: &V, compact_limit: Option<u64>) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json")),
        "文件必须为 JSON"
    );
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("缺少输出目录")?)?;
    {
        // 节点目录有大量短字段，合并细碎写入以免长时间占用窗口线程。
        let mut writer = std::io::BufWriter::new(tmp.as_file_mut());
        if compact_limit.is_some() {
            serde_json::to_writer(&mut writer, value)?;
        } else {
            serde_json::to_writer_pretty(&mut writer, value)?;
        }
        std::io::Write::flush(&mut writer)?;
    }
    if let Some(limit) = compact_limit {
        ensure!(
            tmp.as_file().metadata()?.len() <= limit,
            "节点目录超过读取上限"
        );
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("无法写入新文件，请选择可写目录和未使用的文件名")?;
    Ok(())
}

pub(crate) fn next_id(g: &mut V, node: bool) -> Result<V> {
    let (legacy, modern) = if node {
        ("last_node_id", "lastNodeId")
    } else {
        ("last_link_id", "lastLinkId")
    };
    let mut max = g[legacy]
        .as_u64()
        .unwrap_or(0)
        .max(g["state"][modern].as_u64().unwrap_or(0));
    for item in list(&g[if node { "nodes" } else { "links" }]) {
        if let Ok(id) = key(if node { &item["id"] } else { slot(item, 0) }).parse::<u64>() {
            max = max.max(id);
        }
    }
    if !node {
        // 原版把悬空边和普通边保存在不同的数组中，但共用同一个编号空间。
        for l in list(&g["floatingLinks"]) {
            max = max.max(l["id"].as_u64().unwrap_or(0));
        }
    }
    let id = json!(max.checked_add(1).context("ID 耗尽")?);
    if num(&g["version"]) >= 1. || g["state"].is_object() {
        g["state"][modern] = id.clone();
    } else {
        g[legacy] = id.clone();
    }
    Ok(id)
}
pub fn insert(g: &mut V, mut n: V) -> Result<usize> {
    n["id"] = next_id(g, true)?;
    let nodes = g["nodes"].as_array_mut().context("无节点列表")?;
    let idx = nodes.len();
    n["order"] = json!(idx);
    nodes.push(n);
    Ok(idx)
}

/// 仅清理输入端。移线保留边表和分线点，删除才会清理整条边。
/// KJ 拼接与原版缩放的匹配输入断开后，输出必须回到等待匹配的状态。
pub fn detach_node_input(n: &mut V, i: usize) {
    let p = &n["inputs"][i];
    if ((n["type"] == "ImageConcatMulti" && p["name"] == "image_1") || resize_port(n, i))
        && p["type"] == "IMAGE,MASK"
        && n["outputs"][0].is_object()
    {
        n["outputs"][0]["type"] = json!("*");
    }
    n["inputs"][i]["link"] = V::Null;
    match_switch::update(n, i, None);
}

/// LiteGraph 同一条边存三份。删除和替换都必须同步维护，避免浏览器重新打开后出现幽灵连线。
pub fn disconnect(g: &mut V, id: &V) {
    if id.is_null() {
        return;
    }
    presentation::forget(g, id);
    crate::routes::forget(g, id);
    if let Some(links) = g["links"].as_array_mut() {
        links.retain(|l| slot(l, 0) != id);
    }
    // 某些格式会省略空插槽列表。用 get_mut 避免给无关节点和主图添加 null。
    let mut loop_outputs = Vec::new();
    for (index, n) in g["nodes"].as_array_mut().unwrap().iter_mut().enumerate() {
        for i in 0..list(&n["inputs"]).len() {
            if n["inputs"][i]["link"] == *id {
                detach_node_input(n, i);
                if let Some(output) = loop_ports::output(n, i) {
                    loop_outputs.push((index, output));
                }
            }
        }
        for o in n
            .get_mut("outputs")
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(ids) = o.get_mut("links").and_then(V::as_array_mut) {
                ids.retain(|v| v != id);
            }
        }
    }
    for (index, output) in loop_outputs {
        loop_ports::propagate(g, index, output, &json!("*"));
    }
    for k in ["inputs", "outputs"] {
        for p in g.get_mut(k).and_then(V::as_array_mut).into_iter().flatten() {
            if let Some(ids) = p.get_mut("linkIds").and_then(V::as_array_mut) {
                ids.retain(|v| v != id);
            }
        }
    }
}
pub fn delete(g: &mut V, selection: &[usize]) {
    let ids: Vec<_> = selection
        .iter()
        .map(|i| g["nodes"][*i]["id"].clone())
        .collect();
    crate::routes::floating::detach_nodes(g, &ids);
    let links: Vec<_> = list(&g["links"])
        .iter()
        .filter(|l| ids.contains(slot(l, 1)) || ids.contains(slot(l, 3)))
        .map(|l| slot(l, 0).clone())
        .collect();
    for id in links {
        disconnect(g, &id);
    }
    g["nodes"]
        .as_array_mut()
        .unwrap()
        .retain(|n| !ids.contains(&n["id"]));
}
pub fn compatible(a: &str, b: &str) -> bool {
    [a, b].iter().any(|s| matches!(*s, "" | "*" | "0"))
        || a.split(',').any(|s| {
            b.split(',')
                .any(|t| s.trim().eq_ignore_ascii_case(t.trim()))
        })
}
pub fn connect(g: &mut V, (a, o): (usize, usize), (b, i): (usize, usize)) -> Result<()> {
    wire(g, (Some(a), o), (Some(b), i))
}

/// None 表示当前子图的虚拟边界。输入边界能一对多，输出边界与普通输入一样
/// 只有一个上游。先检查两端，再替换旧连接，让无效拖放保持原样。
pub type Endpoint = (Option<usize>, usize);
pub fn endpoint_port(g: &V, (node, i): Endpoint, out: bool) -> &V {
    match (node, out) {
        (Some(n), true) => &g["nodes"][n]["outputs"][i],
        (Some(n), false) => &g["nodes"][n]["inputs"][i],
        (None, true) => &g["inputs"][i],
        (None, false) => &g["outputs"][i],
    }
}
pub fn endpoint_id(g: &V, (node, _): Endpoint, out: bool) -> &V {
    node.map_or(
        &g[if out { "inputNode" } else { "outputNode" }]["id"],
        |n| &g["nodes"][n]["id"],
    )
}
pub fn input_link(g: &V, end: Endpoint) -> &V {
    let p = endpoint_port(g, end, false);
    if end.0.is_some() {
        &p["link"]
    } else {
        &p["linkIds"][0]
    }
}
pub fn output_links(g: &V, end: Endpoint) -> &[V] {
    let p = endpoint_port(g, end, true);
    list(&p[if end.0.is_some() { "links" } else { "linkIds" }])
}

pub fn wire(g: &mut V, (a, o): Endpoint, (b, i): Endpoint) -> Result<()> {
    ensure!(a != b || a.is_none(), "不能连接到自身");
    let from = endpoint_port(g, (a, o), true);
    let to = endpoint_port(g, (b, i), false);
    ensure!(from.is_object() && to.is_object(), "无效端口");
    // 从通配开关先拖往具体目标时，输出与新连线共用目标类型。
    let switch = o == 0
        && a.is_some_and(|i| g["nodes"][i]["type"] == crate::impact::SWITCH)
        && from["type"] == "*"
        && to["type"].is_string();
    legacy::check_cycle(g, (a, o), (b, i))?;
    // 旧分线节点允许先连下游。此时只有新边使用目标类型，输出继续保持通配。
    let loose_route = a.is_some_and(|j| g["nodes"][j]["type"] == legacy::CLASS)
        && from["type"] == "*"
        && to["type"].is_string();
    let ty = if switch || loose_route {
        to["type"].clone()
    } else {
        from["type"].clone()
    };
    ensure!(compatible(text(&ty), text(&to["type"])), "端口类型不匹配");
    if let Some(idx) = b {
        loop_ports::check(g, idx, i, &ty)?;
        match_switch::check(&g["nodes"][idx], i, &ty)?;
    }
    let src = endpoint_id(g, (a, o), true).clone();
    let dst = endpoint_id(g, (b, i), false).clone();
    ensure!(!src.is_null() && !dst.is_null(), "无效子图边界");
    let old = input_link(g, (b, i)).clone();
    let id = next_id(g, false)?;
    disconnect(g, &old);
    let link = if num(&g["version"]) >= 1. || list(&g["links"]).first().is_some_and(V::is_object) {
        json!({"id":id,"origin_id":src,"origin_slot":o,"target_id":dst,"target_slot":i,"type":ty})
    } else {
        json!([id, src, o, dst, i, ty])
    };
    push(&mut g["links"], link);
    if let Some(n) = a {
        if switch {
            crate::impact::specialize(&mut g["nodes"][n], None, &ty);
        }
        push(&mut g["nodes"][n]["outputs"][o]["links"], id.clone())
    } else {
        push(&mut g["inputs"][o]["linkIds"], id.clone())
    }
    attach_input(g, (b, i), id, ty);
    Ok(())
}
fn resize_port(n: &V, i: usize) -> bool {
    n["type"] == "ResizeImageMaskNode"
        && n["inputs"][i]["name"] == "input"
        && n["inputs"][i]["type"] == "IMAGE,MASK"
        && n["outputs"][0].is_object()
}

/// 用户把缩放链从图像切换为遮罩时，原版会断开不再兼容的下游，
/// 同类缩放节点则沿线继续传播。用已访问集合终止循环，连线 ID 保持不变。
/// 只响应手动接线，读取工作流或迁移旧节点绝不能隐式断开分支。
fn specialize_resize(g: &mut V, first: usize, ty: &V) {
    let mut stack = vec![first];
    let mut seen = HashSet::new();
    let mut remove = vec![];
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        g["nodes"][i]["outputs"][0]["type"] = ty.clone();
        let ids = list(&g["nodes"][i]["outputs"][0]["links"]).to_vec();
        for id in ids {
            let Some(j) = list(&g["links"]).iter().position(|l| slot(l, 0) == &id) else {
                continue;
            };
            let l = &g["links"][j];
            let Ok(k) = port(l, 4) else { continue };
            let dst = list(&g["nodes"])
                .iter()
                .position(|n| &n["id"] == slot(l, 3));
            let p = endpoint_port(g, (dst, k), false);
            if !p.is_object() {
                continue;
            }
            if !compatible(text(ty), text(&p["type"])) {
                remove.push(id);
                continue;
            }
            if let Some(next) = dst
                && resize_port(&g["nodes"][next], k)
            {
                stack.push(next)
            }
            set_slot(&mut g["links"][j], 5, ty.clone());
        }
    }
    for id in remove {
        disconnect(g, &id)
    }
}

/// 新建与改线共用 MatchType 规则。调用方负责先清理原有连接。
pub fn attach_input(g: &mut V, (b, i): Endpoint, id: V, ty: V) {
    if let Some(n) = b {
        let node = &mut g["nodes"][n];
        crate::impact::specialize(node, Some(i), &ty);
        // MatchType 只由第一个输入决定。额外端口可混用遮罩和图像。
        if node["type"] == "ImageConcatMulti"
            && node["inputs"][i]["name"] == "image_1"
            && node["outputs"][0].is_object()
            && matches!(text(&ty), "IMAGE" | "MASK")
        {
            node["outputs"][0]["type"] = ty.clone();
        }
        node["inputs"][i]["link"] = id;
        match_switch::update(node, i, Some(&ty));
        if let Some(output) = loop_ports::output(node, i) {
            loop_ports::propagate(g, n, output, &ty);
        } else if resize_port(node, i) && matches!(text(&ty), "IMAGE" | "MASK") {
            specialize_resize(g, n, &ty)
        }
    } else {
        g["outputs"][i]["linkIds"] = json!([id]);
    }
}
fn push(v: &mut V, x: V) {
    if let Some(a) = v.as_array_mut() {
        a.push(x)
    } else {
        *v = json!([x]);
    }
}

pub fn port(l: &V, k: usize) -> Result<usize> {
    Ok(slot(l, k).as_u64().context("无效端口序号")?.try_into()?)
}
/// 校验 links 与两端反向引用完全相等，能查出遗留在节点上的旧引用、
/// 边界缺边和重复目标。仅在审计和显式修复时调用，旧文档仍允许只读查看。
pub fn verify_links(g: &V) -> Result<()> {
    let mut starts = HashSet::new();
    let mut ends = HashSet::new();
    let mut used = HashSet::new();
    for l in list(&g["links"]) {
        let id = key(slot(l, 0));
        ensure!(
            !slot(l, 0).is_null() && used.insert(id.clone()),
            "无效或重复的边 ID"
        );
        starts.insert((id.clone(), key(slot(l, 1)), port(l, 2)?));
        ends.insert((id, key(slot(l, 3)), port(l, 4)?));
    }
    for n in list(&g["nodes"]) {
        let id = key(&n["id"]);
        for (i, p) in list(&n["inputs"]).iter().enumerate() {
            if !p["link"].is_null() {
                ensure!(
                    ends.remove(&(key(&p["link"]), id.clone(), i)),
                    "节点输入引用不符"
                );
            }
        }
        for (i, p) in list(&n["outputs"]).iter().enumerate() {
            for link in list(&p["links"]) {
                ensure!(
                    starts.remove(&(key(link), id.clone(), i)),
                    "节点输出引用不符"
                );
            }
        }
    }
    for (side, name, refs) in [
        ("inputs", "inputNode", &mut starts),
        ("outputs", "outputNode", &mut ends),
    ] {
        let id = key(&g[name]["id"]);
        for (i, p) in list(&g[side]).iter().enumerate() {
            let links = list(&p["linkIds"]);
            ensure!(
                side == "inputs" || links.len() <= 1,
                "边界输出引用了多个来源"
            );
            for link in links {
                ensure!(refs.remove(&(key(link), id.clone(), i)), "边界引用不符");
            }
        }
    }
    ensure!(starts.is_empty() && ends.is_empty(), "存在没有反向引用的边");
    Ok(())
}

/// 只修复普通输出端口的反向索引。以 links 表为候选，必须通过目标输入、
/// 边界和编号的交叉检查才允许写回。保留有效端口上的分支顺序及 null 表示。
pub fn repair_outputs(g: &V) -> Result<(V, usize)> {
    let mut by_port = std::collections::HashMap::<_, Vec<V>>::new();
    for l in list(&g["links"]) {
        let id = slot(l, 0);
        ensure!(id.is_number() || id.is_string(), "无效边 ID");
        by_port
            .entry((key(slot(l, 1)), port(l, 2)?))
            .or_default()
            .push(id.clone());
    }
    let mut fixed = g.clone();
    let mut changes = 0;
    for n in fixed["nodes"].as_array_mut().context("无效节点列表")? {
        let id = key(&n["id"]);
        for (i, p) in n
            .get_mut("outputs")
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let mut expected = by_port.remove(&(id.clone(), i)).unwrap_or_default();
            ensure!(
                p["links"].is_null() || p["links"].is_array(),
                "不支持该输出索引格式"
            );
            let old = list(&p["links"]);
            let mut kept = Vec::new();
            for edge in old {
                if let Some(i) = expected.iter().position(|id| id == edge) {
                    kept.push(expected.remove(i));
                }
            }
            kept.extend(expected);
            if kept != old {
                p["links"] = V::Array(kept);
                changes += 1;
            }
        }
    }
    verify_links(&fixed)?;
    Ok((fixed, changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_and_delete_links() {
        for version in [0.4, 1.] {
            let mut g = json!({"nodes":[],"version":version});
            for _ in 0..3 {
                insert(
                    &mut g,
                    json!({"inputs":[{"type":"IMAGE"}],"outputs":[{"type":"IMAGE"}]}),
                )
                .unwrap();
            }
            connect(&mut g, (0, 0), (1, 0)).unwrap();
            assert!(connect(&mut g, (1, 0), (1, 0)).is_err());
            connect(&mut g, (2, 0), (1, 0)).unwrap();
            assert_eq!(g["links"][0].is_object(), version == 1.);
            assert_eq!(g["nodes"][0]["outputs"][0]["links"], json!([]));
            assert_eq!(g["nodes"][1]["inputs"][0]["link"], 2);
            delete(&mut g, &[2]);
            assert!(g["nodes"][1]["inputs"][0]["link"].is_null());
            assert_eq!(g["links"], json!([]));
        }
    }
    #[test]
    fn round_trip() {
        let g=parse(r#"{"nodes":[{"id":"a","type":"插件","pos":{"0":1,"1":2},"properties":{"x":true},"widgets_values":[18446744073709551615]}],"extra":{"z":3}}"#).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("中文.json");
        save(&g, &p).unwrap();
        assert_eq!(load(&p).unwrap(), g);
        assert!(save(&g, &p.with_extension("png")).is_err());
    }
}
