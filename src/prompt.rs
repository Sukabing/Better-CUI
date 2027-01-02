//! 在提交瞬间把界面图编译为 ComfyUI API prompt。画布顺序、节点 order
//! 和执行顺序无关。子图以实例路径命名，同一定义可被多个实例独立引用。
use crate::{extensions, graph::*};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};

pub fn options(spec: &V) -> &[V] {
    if spec[0].is_array() {
        list(&spec[0])
    } else {
        list(&spec[1]["options"])
    }
}
pub fn spec<'a>(meta: &'a V, name: &str) -> &'a V {
    let required = &meta["input"]["required"][name];
    if required.is_null() {
        &meta["input"]["optional"][name]
    } else {
        required
    }
}
const GROUPS: [&str; 2] = ["required", "optional"];

fn raw_fields(input: &V) -> impl Iterator<Item = (&String, &V)> {
    GROUPS
        .into_iter()
        .flat_map(|group| input[group].as_object().into_iter().flatten())
}

/// 与原版 getOrderedInputSpecs 相同，先取声明过的必需项，再取声明过的
/// 可选项，最后追加扩展临时注入的输入。目录快照可能经过 JSON 键排序，
/// 位置数组却仍按原控件顺序保存。只改遍历次序，不改原始目录和已有连线。
pub(crate) fn ordered_fields<'a>(
    input: &'a V,
    order: &V,
) -> impl Iterator<Item = (&'a String, &'a V)> + use<'a> {
    // 常规 /object_info 已按声明顺序生成。画布反复查询名称，不应在这条
    // 路径上复制包含模型列表的声明，也无需为每个节点分配键表。
    let direct = !order.is_object()
        || GROUPS.iter().all(|&group| {
            input[group]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, _)| Some(name.as_str()))
                .eq(list(&order[group]).iter().map(V::as_str))
        });
    let reordered = (!direct).then(|| {
        let mut seen = std::collections::HashSet::new();
        let mut result = Vec::new();
        for group in GROUPS {
            let Some(map) = input[group].as_object() else {
                continue;
            };
            for key in list(&order[group]).iter().filter_map(V::as_str) {
                // 未知或重复的名字不占位置，避免后面的每个值都错一格。
                if let Some((k, spec)) = map.get_key_value(key)
                    && seen.insert(k)
                {
                    result.push((k, spec));
                }
            }
        }
        result.extend(raw_fields(input).filter(|(k, _)| seen.insert(*k)));
        result
    });
    direct
        .then(|| raw_fields(input))
        .into_iter()
        .flatten()
        .chain(reordered.into_iter().flatten())
}

pub(crate) fn fields(meta: &V) -> impl Iterator<Item = (&String, &V)> {
    ordered_fields(&meta["input"], &meta["input_order"])
}
pub(crate) fn widget(s: &V) -> bool {
    s[1]["forceInput"] != true
        && (s[0].is_array()
            || matches!(
                text(&s[0]),
                "INT"
                    | "FLOAT"
                    | "STRING"
                    | "BOOLEAN"
                    | "COMBO"
                    | "BOUNDING_BOXES"
                    | "VIDEO_EDIT"
                    | crate::dynamic::TYPE
            ))
}
/// 旧接口用布尔值开关生成策略，V3 也能直接给出策略名称。例如 PrimitiveInt
/// 声明的是字符串 fixed，忽略它会让副本在浏览器重开后多出一个控件。
fn initial_control(name: &str, s: &V) -> Option<&'static str> {
    match &s[1]["control_after_generate"] {
        V::Bool(false) => None,
        V::Bool(true) => Some("randomize"),
        V::String(v) if v == "fixed" => Some("fixed"),
        V::String(v) if v == "increment" => Some("increment"),
        V::String(v) if v == "decrement" => Some("decrement"),
        V::String(v) if v == "randomize" => Some("randomize"),
        _ if matches!(name, "seed" | "noise_seed") => Some("randomize"),
        _ => None,
    }
}
/// 旧工作流没有把普通控件列入 inputs。在线优先使用后端的声明顺序，
/// 离线则读取端口中的 widget 信息。seed 后的生成策略只属于前端。
pub fn names(n: &V, meta: &V) -> Vec<String> {
    if crate::graph::branch::active(n) && (meta.is_null() || crate::graph::branch::schema(meta)) {
        return vec!["branch".into(), "branch_names".into()];
    }
    if n["type"] == crate::primitive::CLASS {
        return crate::primitive::names(n);
    }
    if crate::director::known(n) {
        return crate::director::names();
    }
    if crate::rgseed::known(n) {
        return vec!["seed".into()];
    }
    if let Some(keys) = crate::loop_video::names(n) {
        return keys;
    }
    if n["type"] == crate::board::CLASS
        && let Some(keys) = crate::board::names(n)
    {
        return keys;
    }
    if let Some(keys) = crate::kj::names(n, meta) {
        return keys;
    }
    if let Some(keys) = crate::vhs::names(n, meta) {
        return keys;
    }
    if let Some(keys) = extensions::keys(n) {
        return keys;
    }
    if crate::dynamic::enabled(meta) {
        return crate::dynamic::layout(n, meta)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
    }
    if let Some(map) = n["widgets_values"].as_object() {
        return map.keys().cloned().collect();
    }
    // 原版的精简 PNG 里可能一个控件端口也没有，不能使用对象的遍历顺序。
    if let Some(keys) = crate::saved_widgets::saved_order(n) {
        return keys;
    }
    // 直接同步具名副本的路径可能没有编辑器元数据。优先按核对过的
    // 端口顺序读取，避免 JSON 工具排序后将 verify 写到 delete_sources。
    let meta = if meta.is_null() {
        crate::mmaudio::offline(n)
            .or_else(|| crate::saved_widgets::offline(n))
            .unwrap_or(meta)
    } else {
        meta
    };
    // 原版重存会删除没有外部连线的 widget 插槽。子图实例没有后端声明，
    // 由同时保存的具名控件表恢复键序，值仍以位置数组为准。
    if meta.is_null()
        && let Some(named) = n["widgets_values_named"].as_object()
        && !named.is_empty()
        && named.len() == list(&n["widgets_values"]).len()
    {
        return named.keys().cloned().collect();
    }
    // 未安装插件的 API 占位节点按输入名保存值。保持可读，目录未注册
    // 时编译仍由 compile_node 拒绝，不能将占位输出当作真实声明。
    if meta.is_null() && n["properties"]["better_cui_api_placeholder"] == true {
        return n["widgets_values_named"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.keys().cloned())
            .collect();
    }
    let mut keys: Vec<_> = fields(meta)
        .filter(|(_, s)| widget(s))
        .map(|(k, _)| k.clone())
        .collect();
    if keys.is_empty() {
        keys = list(&n["inputs"])
            .iter()
            .filter_map(|p| p["widget"]["name"].as_str().map(String::from))
            .collect();
    }
    // 新版 TextGenerate 的序列化端口将选择器放在子参数之后，控件值却先写
    // 选择器。离线缺少目录和具名副本时，只有在完整键表与值吻合时才恢复次序。
    if meta.is_null()
        && n["type"] == "TextGenerate"
        && keys.len() == list(&n["widgets_values"]).len()
        && let Some(choice) = keys.iter().position(|k| k == "sampling_mode")
        && let Some(first) = keys.iter().position(|k| k.starts_with("sampling_mode."))
        && first < choice
        && keys[first..choice]
            .iter()
            .all(|k| k.starts_with("sampling_mode."))
        && n["widgets_values"][first] == "on"
    {
        keys[first..=choice].rotate_right(1);
    }
    // v0.4 早期导出只写控件值。内置名称仅供离线显示，不覆盖在线 schema。
    if keys.is_empty() && meta.is_null() {
        let labels = match text(&n["type"]) {
            "KSampler" => "seed steps cfg sampler_name scheduler denoise",
            "KSamplerAdvanced" => {
                "add_noise noise_seed steps cfg sampler_name scheduler start_at_step end_at_step return_with_leftover_noise"
            }
            "CLIPTextEncode" | "Note" | "MarkdownNote" => "text",
            "CreateBoundingBoxes" => "width height editor_state last_incoming",
            "Flux3LayoutPrompt" => "prompt",
            "MOSSImageLayoutPrompt" => "prompt width height character_boxes",
            "CheckpointLoaderSimple" => "ckpt_name",
            "CLIPLoader" => "clip_name type device",
            "UNETLoader" => "unet_name weight_dtype",
            "VAELoader" => "vae_name",
            "SaveImage" => "filename_prefix",
            "LoadImage" => "image upload",
            "LoadVideo" => "file upload",
            "LoadAudio" => "audio upload",
            "SaveAudio" => "filename_prefix",
            "SaveVideo" => "filename_prefix format format.codec codec",
            "VideoTrim" => "trim strict_duration",
            "VideoCrop" => "crop",
            "CreateVideo" => "fps bit_depth color_space chroma_subsampling codec",
            "ModelSamplingAuraFlow" => "shift sampling",
            "TextToList" => "text delimiter",
            "CR Text Input Switch" => "Input",
            "EmptySD3LatentImage" | "EmptyLatentImage" => "width height batch_size",
            "EmptyImage" => "width height batch_size color",
            "ImageScaleBy" => "upscale_method scale_by",
            "ImageScale" => "upscale_method width height crop",
            "LoraLoader" => "lora_name strength_model strength_clip",
            "LoraLoaderModelOnly" => "lora_name strength_model",
            "GetNode" | "SetNode" => "name",
            "PrimitiveString" | "PrimitiveStringMultiline" => "value",
            _ => "",
        };
        keys = labels.split_whitespace().map(String::from).collect();
    }
    let mut out = vec![];
    for k in keys {
        let extra = initial_control(&k, spec(meta, &k)).is_some()
            && matches!(
                text(&n["widgets_values"][out.len() + 1]),
                "fixed" | "randomize" | "increment" | "decrement"
            );
        out.push(k);
        if extra {
            out.push("control_after_generate".to_owned());
        }
    }
    out
}
pub fn create(class: &str, m: &V, pos: [f32; 2]) -> V {
    if class == crate::primitive::CLASS {
        return crate::primitive::empty(pos);
    }
    if class == crate::graph::legacy::CLASS {
        return crate::graph::legacy::create(pos);
    }
    let mut inputs = vec![];
    let mut values = vec![];
    let mut growing = false;
    for (k, s) in fields(m) {
        if class == "ImageCompare" && k == "compare_view" && s[0] == "IMAGECOMPARE" {
            continue;
        }
        if let Some(group) = crate::autogrow::initial(k, s) {
            inputs.extend(group);
            growing = true;
            continue;
        }
        let kind = if s[0].is_array() {
            "COMBO"
        } else {
            text(&s[0])
        };
        let mut p = json!({"name":k,"type":kind,"link":null});
        if widget(s) {
            p["widget"] = json!({"name":k});
            let v = s[1]
                .get("default")
                .cloned()
                .or_else(|| {
                    options(s)
                        .first()
                        .map(|o| crate::dynamic::choice(s, o).clone())
                })
                .unwrap_or_else(|| match kind {
                    // 没有安装放大权重时，原版把空的模型下拉框序列化为 null。
                    // 保留这个状态，避免发送看似文件名的空字符串。
                    "COMBO" if class == crate::video_sr::LOAD && k == "transformer" => V::Null,
                    "COMBO" if crate::mmaudio::model_field(class, k) => V::Null,
                    "COMBO" if class == "CLIPLoaderGGUF" && k == "clip_name" => V::Null,
                    "COMBO"
                        if matches!(class, "SAMLoader" | "UltralyticsDetectorProvider")
                            && k == "model_name" =>
                    {
                        V::Null
                    }
                    "INT" | "FLOAT" => json!(0),
                    "BOOLEAN" => json!(false),
                    _ => json!(""),
                });
            values.push(v);
            if let Some(policy) = initial_control(k, s) {
                values.push(json!(policy));
            }
        }
        // 布局的 last_incoming 和视频编辑对象随控件保存，但没有插座。
        // 不为它添加虚假端口，否则原版重开后后续槽号会错位。
        if !(matches!(kind, "BOUNDING_BOXES" | "VIDEO_EDIT") && s[1]["socketless"] == true) {
            inputs.push(p);
        }
    }
    // V3 先排普通数据口（包括可增长组），再排控件口，和原版重开后的槽号一致。
    // SystemNotification 的后端先声明 message，原版会把普通 any 置于
    // 两个控件之前。只在创建时处理，已有连线的下标必须保持原样。
    // 后端显式声明顺序时，原版 addInputs 对所有类先建纯接线口，再建
    // 带控件的插座。稳定排序保留各组内的 input_order 和种子策略位置。
    if m["input_order"].is_object()
        || growing
        || crate::video_sr::supported(class)
        || crate::impact::supported(class)
        || crate::loop_video::footer(class)
        || crate::h3::supported(class)
        // 可选声码器和图像端口在原版都排在控件前面，旧图不改槽号。
        || crate::mmaudio::supported(class)
        || matches!(
            class,
            crate::filename::NOTIFY
                | "CreateBoundingBoxes"
                | "Flux3LayoutPrompt"
                | "MOSSImageLayoutPrompt"
                | crate::multiline::EXPAND
                | crate::multiline::CAPTION
                | crate::batch_io::JOIN
        )
    {
        inputs.sort_by_key(|p| p["widget"].is_object());
    }
    let outputs:Vec<_>=list(&m["output"]).iter().enumerate().map(|(i,t)|{
        let mut port=json!({"type":t,"name":m["output_name"][i].as_str().or(t.as_str()),"links":[],"slot_index":i});
        // LiteGraph GRID_SHAPE 表示输出列表，离线重开时仍须能区分单项和多项。
        if m["output_is_list"][i]==true {port["shape"]=json!(6);}
        port
    }).collect();
    let rows = (inputs.len() + values.len()
        - inputs.iter().filter(|p| p["widget"].is_object()).count())
    .max(outputs.len());
    let height = 50
        + rows * 24
        + if matches!(
            class,
            "PreviewImage"
                | "SaveImage"
                | crate::filename::LM
                | "LoadImage"
                | "PreviewAny"
                | "ShowText|pysssss"
                | "VideoTrim"
                | "VideoCrop"
                | "SaveVideo"
                | "SaveWEBM"
                | "LoadVideo"
                | "LoadAudio"
                | "SaveAudio"
                | "PreviewAudio"
                | "VHS_VideoCombine"
                | "VHS_LoadVideo"
        ) {
            194
        } else {
            0
        };
    let mut node = json!({"type":class,"pos":pos,"size":[285,height],"inputs":inputs,"outputs":outputs,"widgets_values":values,"properties":{"Node name for S&R":class},"mode":0,"flags":{}});
    if class == crate::impact::WL && crate::impact::weilin(&node) {
        node["widgets_values"]
            .as_array_mut()
            .unwrap()
            .push(json!(""));
        node["size"] = json!([360, 260]);
    }
    if crate::video_sr::supported(class)
        || class == crate::impact::SWITCH
        || crate::loop_video::footer(class)
        || crate::h3::supported(class)
    {
        node["size"] = json!([340, height + 28]);
    }
    if matches!(class, crate::batch_io::LOAD | crate::batch_io::SAVE) {
        node["size"] = json!([330, height + 28]);
    }
    if class == crate::filename::LM {
        node["size"][0] = json!(390);
    }
    if matches!(class, crate::multiline::EXPAND | crate::multiline::CAPTION) {
        node["size"] = json!([400, 390]);
    }
    if class == crate::mmaudio::SAMPLER {
        // 正负提示词分配独立的可滚动正文区，避免掩盖后面的开关。
        node["size"] = json!([395, 490]);
    }
    if class == crate::loop_video::REF {
        node["size"] = json!([395, 420]);
    }
    if class == crate::multiline::TAGGER {
        node["size"] = json!([410, 568]);
    }
    if class == crate::boxes::CLASS {
        node["size"] = json!([420, 560]);
    }
    if class == "ImageCompare" {
        node["size"] = json!([400, 350]);
    }
    if crate::dynamic::enabled(m) {
        let keys = fields(m)
            .filter(|(_, s)| widget(s))
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        // 新建节点尚无连线，初始化所选分支不会改变任何已有接线。
        crate::dynamic::rebuild(&mut node, m, &keys).expect("新节点没有已连接的输入");
    }
    crate::switches::slots(&mut node, &[]);
    crate::moss::refresh(&mut node, m, true);
    if class == crate::board::CLASS {
        crate::board::initialize(&mut node, m);
    }
    crate::director::initialize(&mut node, m);
    crate::rgseed::initialize(&mut node);
    // 目录中的 MatchType 是模板名，不能作为线缆类型保存。只有已核对的
    // 图像/遮罩模板使用以下规则，别的插件可以有多个独立的模板组。
    if class == "ResizeImageMaskNode"
        && m["output"][0] == "COMFY_MATCHTYPE_V3"
        && spec(m, "input")[1]["template"]["allowed_types"] == "IMAGE,MASK"
        && spec(m, "input")[1]["template"]["template_id"] == m["output_matchtypes"][0]
        && let Some(port) = node["inputs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["name"] == "input" && p["type"] == "COMFY_MATCHTYPE_V3")
    {
        port["type"] = json!("IMAGE,MASK");
        node["outputs"][0]["type"] = json!("*");
    }
    crate::graph::branch::initialize(&mut node, m);
    crate::graph::match_switch::initialize(&mut node, m);
    crate::graph::loop_ports::initialize(&mut node, m);
    crate::kj::initialize(&mut node);
    extensions::initialize(&mut node);
    // Easy Use 前端将手动按钮序列化为 null，执行图只读取第一个种子值。
    if crate::controls::easy(&node)
        && let Some(values) = node["widgets_values"].as_array_mut()
        && values.len() == 2
    {
        values.push(V::Null);
    }
    crate::vhs::initialize(&mut node, m);
    node
}
/// 旧画布可能缺少后端后来追加的控件。与前端恢复默认值的行为一致，
/// 只补数组尾部且明确声明了默认值的字段，不跨过未知位置，不覆盖显式 null。
/// Cow 让未编辑文档保留原始长度，离线或布局未变时也不会每帧复制大段文字。
pub fn effective_values<'a>(n: &'a V, meta: &V, fields: &[String]) -> std::borrow::Cow<'a, V> {
    if let Some(values) = crate::vhs::effective(n, meta, fields) {
        return values;
    }
    let mut v = std::borrow::Cow::Borrowed(&n["widgets_values"]);
    if let Some(len) = v.as_array().map(Vec::len)
        && fields.len() > len
    {
        for name in &fields[len..] {
            let s = spec(meta, name);
            let Some(default) = s[1].get("default").filter(|d| !d.is_null() && widget(s)) else {
                break;
            };
            v.to_mut().as_array_mut().unwrap().push(default.clone());
        }
    }
    v
}
pub(crate) fn value(v: &V, idx: usize, name: &str) -> V {
    if v.is_object() {
        v[name].clone()
    } else {
        v[idx].clone()
    }
}

/// 同时保留具名控件的新版文件在实际编辑后需要更新两份表示。只同步已知键，
/// 不把插件保存在对象中的其他信息或整个具名表从旧工作流中删掉。
pub fn sync_named(n: &mut V, meta: &V) {
    if !n["widgets_values_named"].is_object() {
        return;
    }
    sync_fields(n, &names(n, meta));
}

/// 修改位置数组后，具名副本仍保留编辑前的值。使用编辑前已核对的顺序同步，
/// 不能在这两份数据暂时不一致时重新推断字段位置。
pub fn sync_fields(n: &mut V, fields: &[String]) {
    if !n["widgets_values_named"].is_object() {
        return;
    }
    for (i, k) in fields.iter().enumerate() {
        let v = value(&n["widgets_values"], i, k);
        if !v.is_null() {
            n["widgets_values_named"][k] = v;
        }
    }
}

/// 不向后端发送仅用于界面组织或引线的虚拟节点。
pub(crate) fn virtual_node(class: &str, catalog: &V) -> bool {
    matches!(
        class,
        "Note" | "MarkdownNote" | "Reroute" | "PrimitiveNode" | crate::switches::CLASS
    ) || rg_route::is_virtual(class, catalog)
        || (matches!(class, "SetNode" | "GetNode") && catalog.get(class).is_none())
}

/// 目录诊断和编译共用跳过规则。禁用和旁路仍保留在文档，旁路连线由 source 解析。
pub(crate) fn included(class: &str, catalog: &V, mode: i64) -> bool {
    !matches!(mode, 2 | 4) && !virtual_node(class, catalog)
}

/// 目标按定义寻址，来源按运行时实例解析。同一目标可以出现多次，调用者
/// 必须在所有实例达成一致后才能把结果写回共享的 widgets_values。
pub(crate) struct InputOrigin<'a> {
    pub sub: Option<usize>,
    pub index: usize,
    pub source: Option<Source<'a>>,
}

/// 同一定义可被不同的外层 LoRA 栈驱动。每次追踪都要带上来源实例路径。
pub(crate) struct Source<'a> {
    pub path: Vec<&'a V>,
    pub node: &'a V,
    pub port: usize,
}

pub(crate) struct InputResolver<'a>(Compiler<'a>);

impl<'a> InputResolver<'a> {
    pub fn upstream(&self, path: &[&V], link: &V) -> Result<Option<Source<'a>>> {
        let (id, port) = match self.0.source(path, link, 0)? {
            Some(ResolvedInput::Link(id, port)) => (id, port),
            Some(ResolvedInput::Literal(_)) => bail!("输入来自字面值"),
            None => return Ok(None),
        };
        let (path, node) = self.0.resolve(&id)?;
        list(&node["outputs"]).get(port).context("输出端口不存在")?;
        Ok(Some(Source { path, node, port }))
    }
}

/// 枚举活动实例中的指定输入。复用编译器的边界、压缩端口、旁路和命名引线
/// 规则，不要求其余插件都安装。断线/字面量也占一个位置，避免遗漏共享冲突。
pub(crate) fn input_origins<'a>(
    doc: &'a V,
    catalog: &'a V,
    class: &str,
    input: &str,
) -> Result<(InputResolver<'a>, Vec<InputOrigin<'a>>)> {
    let resolver = InputResolver(Compiler {
        doc,
        catalog,
        result: V::Null,
        switches: crate::switches::Plan::read(doc)?,
    });
    let compiler = &resolver.0;
    let mut origins = Vec::new();
    let mut pending = vec![(None, Vec::new())];
    // 同一定义可以合法地多次实例化。按展开的工作量而非定义个数限制扇出。
    let mut left = 1_000_000usize;
    while let Some((sub, path)) = pending.pop() {
        let g = graph(doc, sub);
        let nodes = list(&g["nodes"]);
        left = left
            .checked_sub(nodes.len() + 1)
            .context("触发词所在图实例过多")?;
        for (index, n) in nodes.iter().enumerate() {
            if !included(
                text(&n["type"]),
                catalog,
                compiler.switches.mode(n, || Compiler::id(&path, n)),
            ) {
                continue;
            }
            if n["type"] == class {
                let source = list(&n["inputs"])
                    .iter()
                    .find(|p| p["name"] == input)
                    .and_then(|p| resolver.upstream(&path, &p["link"]).ok().flatten());
                origins.push(InputOrigin { sub, index, source });
            } else if let Some(child) = subgraphs(doc).iter().position(|d| d["id"] == n["type"]) {
                ensure!(
                    path.len() < 24 && !path.iter().any(|p| p["type"] == n["type"]),
                    "子图嵌套过深或循环引用"
                );
                let mut down = path.clone();
                down.push(n);
                pending.push((Some(child), down));
            }
        }
    }
    Ok((resolver, origins))
}

/// 参数值可能恰好也是 [节点 ID, 端口号]。保留来源类型，直到知道最终
/// 消费节点与字段后才执行插件序列化，避免数组误入依赖队列或被重复包装。
enum ResolvedInput {
    Link(String, usize),
    Literal(V),
}

struct Compiler<'a> {
    doc: &'a V,
    catalog: &'a V,
    result: V,
    switches: crate::switches::Plan,
}
/// 借用当前画布解析源节点，用于属性定位，不编译或执行其他分支。
/// 共用 Compiler 的 Reroute、旁路和 Set/Get 规则。仅返回同一作用域内的
/// 确切 API 输出，不将字面量或外部子图实例路径误当本图节点号。
pub(crate) fn local_resolver<'a>(
    g: &'a V,
    catalog: &'a V,
) -> impl Fn(&V) -> Option<(usize, usize)> + 'a {
    let c = Compiler {
        doc: g,
        catalog,
        result: V::Null,
        switches: crate::switches::Plan::read(g).unwrap_or_default(),
    };
    move |link| {
        let ResolvedInput::Link(id, port) = c.source(&[], link, 0).ok()?? else {
            return None;
        };
        let idx = list(&g["nodes"])
            .iter()
            .position(|n| key(&n["id"]) == id && list(&n["outputs"]).get(port).is_some())?;
        Some((idx, port))
    }
}

/// 展开子图和提交任务必须以相同规则解析外部连接及提升到父图的控件。
pub enum Boundary {
    Link(V),
    Value(Option<V>),
}
/// 编译和子图展开都需要实例实际槽号，悬空线也使用这个压缩后的序号。
pub(crate) fn instance_input(g: &V, parent: &V, port: usize) -> Option<usize> {
    // 内部 -10 的 origin_slot 是子图定义的输入序号。实例上的 inputs
    // 可能只剩已连接的端口，不能直接用该序号读取压缩后的数组。
    let boundary = text(&g["inputs"][port]["name"]);
    let inputs = list(&parent["inputs"]);
    inputs
        .iter()
        .position(|p| !boundary.is_empty() && p["name"] == boundary)
        .or_else(|| {
            (port < inputs.len()
                && (boundary.is_empty() || inputs.len() == list(&g["inputs"]).len()))
            .then_some(port)
        })
}

/// JSON 对象的键顺序可能被编辑器改变。只有能从定义完整还原每个字段，
/// 且具名值与按定义排列的位置数组逐项相等时，才采用定义顺序。这样既能识别
/// 被排序的对象，也不会把历史版本中另行排列或含插件私有字段的数组重新解释。
fn ordered_instance_fields(g: &V, host: &V) -> Option<Vec<String>> {
    let values = host["widgets_values"].as_array()?;
    let named = host["widgets_values_named"].as_object()?;
    if values.len() < 2
        || values.len() != named.len()
        || !list(&host["properties"]["proxyWidgets"]).is_empty()
        || !list(&g["widgets"]).is_empty()
    {
        return None;
    }
    // 未接线的实例端口可以缺席，显示标签不能用于匹配。只按协议名读取别名，
    // 避免在压缩过的端口表中把同一插槽消费两次。
    let mut aliases = std::collections::HashMap::new();
    for p in list(&host["inputs"]) {
        let name = p["name"].as_str()?;
        if aliases
            .insert(name, p["widget"]["name"].as_str().unwrap_or(name))
            .is_some()
        {
            return None;
        }
    }
    let mut order = Vec::with_capacity(values.len());
    let mut seen = std::collections::HashSet::new();
    for b in list(&g["inputs"]) {
        let name = b["name"].as_str()?;
        let key = aliases.get(name).copied().unwrap_or(name);
        if let Some(value) = named.get(key) {
            if key.is_empty() || !seen.insert(key) || values.get(order.len())? != value {
                return None;
            }
            order.push(key.to_owned());
        }
    }
    (order.len() == values.len()).then_some(order)
}

/// 已知定义的调用者（编译、展开、重排和模型赋值）共享同一份实例键序。
pub fn instance_names(g: &V, host: &V) -> Vec<String> {
    ordered_instance_fields(g, host).unwrap_or_else(|| names(host, &V::Null))
}

/// 普通节点继续使用目录声明。实例还需要定义才能恢复浏览器省略的控件端口。
pub fn editor_names(defs: &[V], n: &V, meta: &V) -> Vec<String> {
    if let Some(g) = defs.iter().find(|g| g["id"] == n["type"]) {
        instance_names(g, n)
    } else {
        names(n, meta)
    }
}

pub fn boundary_input(g: &V, parent: &V, port: usize) -> Boundary {
    let boundary = text(&g["inputs"][port]["name"]);
    let input = instance_input(g, parent, port).map(|i| &parent["inputs"][i]);
    if let Some(p) = input
        && !p["link"].is_null()
    {
        return Boundary::Link(p["link"].clone());
    }
    let name = input
        .and_then(|p| p["widget"]["name"].as_str())
        .unwrap_or(boundary);
    let positional = instance_names(g, parent)
        .iter()
        .position(|k| k == name)
        .map(|i| value(&parent["widgets_values"], i, name))
        .filter(|v| !v.is_null());
    Boundary::Value(positional.or_else(|| parent["widgets_values_named"].get(name).cloned()))
}

/// 每个路径元素是父图中的子图实例。源端遇到 -10 则回到父图，遇到
/// 子图输出则走入其 -20。限制深度，防止循环定义或错误的转接链耗尽栈。
impl<'a> Compiler<'a> {
    fn definition(&self, n: &V) -> Option<&'a V> {
        subgraphs(self.doc).iter().find(|d| d["id"] == n["type"])
    }
    fn scope(&self, path: &[&V]) -> &'a V {
        path.last()
            .and_then(|n| self.definition(n))
            .unwrap_or(self.doc)
    }
    fn id(path: &[&V], n: &V) -> String {
        path.iter()
            .copied()
            .chain([n])
            .map(|x| key(&x["id"]))
            .collect::<Vec<_>>()
            .join(":")
    }
    fn source(&self, path: &[&V], link: &V, depth: usize) -> Result<Option<ResolvedInput>> {
        ensure!(depth < 128, "转接链过深或存在循环");
        if link.is_null() {
            return Ok(None);
        }
        let g = self.scope(path);
        let l = list(&g["links"])
            .iter()
            .find(|l| slot(l, 0) == link)
            .with_context(|| format!("找不到连线 {link}"))?;
        let src = slot(l, 1);
        let port = slot(l, 2).as_u64().context("无效输出序号")? as usize;
        if let Some((parent, up)) = path.split_last()
            && src == &g["inputNode"]["id"]
        {
            return match boundary_input(g, parent, port) {
                Boundary::Link(id) => self.source(up, &id, depth + 1),
                Boundary::Value(v) => Ok(v.map(ResolvedInput::Literal)),
            };
        }
        let n = list(&g["nodes"])
            .iter()
            .find(|n| n["id"] == *src)
            .with_context(|| format!("缺失源节点 {src}"))?;
        let mode = self.switches.mode(n, || Self::id(path, n));
        if mode == 2 {
            return Ok(None);
        }
        let class = text(&n["type"]);
        // KJNodes 的命名引线只在本图内解析。若同名 Set 有多个，不能猜测数据来自哪条分支。
        if matches!(class, "GetNode" | "SetNode") && virtual_node(class, self.catalog) {
            let setter = if class == "GetNode" {
                let name = &n["widgets_values"][0];
                ensure!(!text(name).is_empty(), "GetNode 未指定名称");
                let mut matches = list(&g["nodes"]).iter().filter(|other| {
                    other["type"] == "SetNode"
                        && other["mode"] != 2
                        && other["widgets_values"][0] == *name
                });
                let one = matches.next().context("找不到对应的 SetNode")?;
                ensure!(matches.next().is_none(), "存在重名 SetNode");
                one
            } else {
                n
            };
            return self.source(path, &setter["inputs"][0]["link"], depth + 1);
        }
        if rg_route::is_virtual(class, self.catalog) {
            return self.source(path, rg_route::upstream(g, n, port)?, depth + 1);
        }
        if mode == 4 || class == "Reroute" {
            let inputs = list(&n["inputs"]);
            let ty = text(&n["outputs"][port]["type"]);
            let valid = |p: &&V| !p["link"].is_null() && compatible(text(&p["type"]), ty);
            let p = inputs
                .get(port)
                .filter(valid)
                .or_else(|| inputs.iter().find(valid));
            return match p {
                Some(p) => self.source(path, &p["link"], depth + 1),
                None => Ok(None),
            };
        }
        // 该节点在原版提交前会被剔除。普通布尔消费者需要实际值，不能留下
        // 指向已经移除的节点的 API 连接。
        if class == crate::switches::CLASS {
            ensure!(port == 0, "状态开关输出端口无效");
            return Ok(Some(ResolvedInput::Literal(json!(
                crate::switches::enabled(self.doc, path, n, 0)?
            ))));
        }
        if class == "PrimitiveNode" {
            return Ok(Some(ResolvedInput::Literal(n["widgets_values"][0].clone())));
        }
        if let Some(sub) = self.definition(n) {
            let mut down = path.to_vec();
            down.push(n);
            let edge = list(&sub["links"])
                .iter()
                .find(|e| {
                    slot(e, 3) == &sub["outputNode"]["id"]
                        && slot(e, 4).as_u64() == Some(port as u64)
                })
                .context("子图输出未连接")?;
            return self.source(&down, slot(edge, 0), depth + 1);
        }
        Ok(Some(ResolvedInput::Link(Self::id(path, n), port)))
    }
    fn walk(&mut self, path: &[&V]) -> Result<()> {
        ensure!(path.len() <= 24, "子图嵌套过深或循环引用");
        let g = self.scope(path);
        for n in list(&g["nodes"]) {
            let class = text(&n["type"]);
            if !included(
                class,
                self.catalog,
                self.switches.mode(n, || Self::id(path, n)),
            ) {
                continue;
            }
            if self.definition(n).is_some() {
                ensure!(!path.iter().any(|p| p["type"] == n["type"]), "子图循环引用");
                let mut down = path.to_vec();
                down.push(n);
                self.walk(&down)?;
                continue;
            }
            self.compile_node(path, n, None, None)?;
        }
        Ok(())
    }

    /// 全图和按输出执行共用同一套参数、虚拟节点与输入校验。
    fn compile_node(
        &mut self,
        path: &[&V],
        n: &V,
        pending: Option<&mut Vec<String>>,
        pages: Option<&mut Vec<usize>>,
    ) -> Result<()> {
        // 不从错误字符串反推节点号。保留必填项等更具体的定位，其他编译错误
        // 统一关联当前节点，包含分支编译和虚拟连线解析失败。
        self.compile_inputs(path, n, pending, pages).map_err(|e| {
            if e.is::<crate::issues::Issue>() {
                e
            } else {
                crate::issues::Issue::local(
                    &Self::id(path, n),
                    text(&n["type"]),
                    "",
                    format!("{e:#}"),
                )
                .into()
            }
        })
    }

    fn compile_inputs(
        &mut self,
        path: &[&V],
        n: &V,
        mut pending: Option<&mut Vec<String>>,
        pages: Option<&mut Vec<usize>>,
    ) -> Result<()> {
        let id = Self::id(path, n);
        let class = text(&n["type"]);
        ensure!(self.result.get(&id).is_none(), "实例 ID 冲突 {id}");
        ensure!(
            path.iter()
                .all(|n| list(&n["properties"]["proxyWidgets"]).is_empty()),
            "#{id} 的旧代理控件尚未转换"
        );
        let m = &self.catalog[class];
        ensure!(m.is_object(), "后端缺少节点 #{id} {class}");
        // 刷新目录不会重建占位节点的槽位和值序。即便插件后来可用也不能
        // 按新声明解释旧数组，尤其不能把清单的验证开关误作删除源文件。
        ensure!(
            n["properties"]["better_cui_api_placeholder"] != true,
            "#{id} {class} 仍是占位节点，请在加载匹配目录后重新导入原执行图"
        );
        // 仅复现原版在根图读取既有时间线的行为。保留两个文稿和数字策略，
        // 不修复位置数组，也不为断线的帧率生成默认值。
        let draft_fps = if crate::loop_video::invalid(n) {
            Some(
                path.is_empty()
                    .then(|| crate::loop_video::draft_fps(self.doc, n, self.catalog))
                    .flatten()
                    .with_context(|| format!("#{id} {}", crate::loop_video::INVALID))?,
            )
        } else {
            None
        };
        if let Some(reason) = crate::saved_widgets::conflict(n, m) {
            bail!("#{id} {class} {reason}");
        }
        let mut input = json!({});
        let keys = names(n, m);
        let values = effective_values(n, m, &keys);
        for (i, k) in keys.iter().enumerate() {
            // VHS 会把预览组件的运行状态存入对象控件，不属于执行参数。
            if k == "control_after_generate" || (class.starts_with("VHS_") && k == "videopreview") {
                continue;
            }
            let v = value(&values, i, k);
            // 数组越界仍按缺项处理。只有位置和名称两份记录都显式写了 null
            // 且后端声明了这个控件，才保留原版展开子图时产生的空值。
            let explicit_null = || {
                let saved = &n["widgets_values"];
                let item = if saved.is_object() {
                    saved.get(k)
                } else {
                    saved.get(i)
                };
                item.is_some_and(V::is_null)
                    && n["widgets_values_named"].get(k).is_some_and(V::is_null)
                    && widget(spec(m, k))
            };
            if !v.is_null() || explicit_null() {
                input[k] = extensions::serialize(class, k, v);
            }
        }
        // 分支名称是原版隐藏控件 getter 的实时结果，不能发送过期的序列化副本。
        if crate::graph::branch::active(n) && crate::graph::branch::schema(m) {
            input["branch_names"] = extensions::literal(json!(crate::graph::branch::choices(n)));
        }
        // 原版在加载和切换预设后重算只读摘要。后续的接线仍有最高优先级。
        if let Some(view) = crate::moss::View::read(n, m) {
            input["merge_info"] = json!(view.info);
        }
        // 原版中文插件将按钮随请求一起序列化，保留空串和 null 的区别。
        if crate::impact::weilin(n)
            && keys == ["positive", "auto_random", "temp_str", "random_template"]
        {
            input[crate::impact::BUTTON] = values.get(4).cloned().unwrap_or(json!(""));
        }
        // KJNodes 的按钮虽不接受参数，原版 graphToPrompt 仍显式发送 null。
        // 仅给已识别的类补占位，不能把其他插件或用户输入当成按钮值。
        if crate::kj::multi(class) && text(&m["category"]).starts_with("KJNodes") {
            input[crate::kj::BUTTON] = V::Null;
        }
        for p in list(&n["inputs"]) {
            if !p["link"].is_null() {
                let k = text(&p["name"]);
                if k == crate::kj::BUTTON && crate::kj::multi(class) {
                    continue;
                }
                match self.source(path, &p["link"], 0)? {
                    Some(ResolvedInput::Link(source, port)) => {
                        // 在插件重命名字段前记录真实上游。
                        if let Some(todo) = pending.as_mut() {
                            todo.push(source.clone());
                        }
                        input[k] = json!([source, port]);
                    }
                    Some(ResolvedInput::Literal(v)) => {
                        input[k] = extensions::serialize(class, k, v);
                    }
                    None => {
                        input.as_object_mut().unwrap().remove(k);
                    }
                }
            }
        }
        if let Some(expected) = draft_fps {
            ensure!(
                input["fps"] == expected,
                "#{id} {}",
                crate::loop_video::INVALID
            );
        }
        // 画布 JSON 不存比较器的临时 URL。原版 graphToPrompt 将两个空占位
        // 包成数组字面值，避免被当作 [节点号, 端口号]。
        if class == "ImageCompare" && spec(m, "compare_view")[0] == "IMAGECOMPARE" {
            input["compare_view"] = json!({"__value__":["",""]});
        }
        if class == crate::board::CLASS {
            // 沿分支实际使用的上游收集，不能扫描整图猜测。只有检查入口会传入 pages。
            // 常规编译和 API 导出始终要求候选已经确认。
            if let Some(pages) = pages
                && path.is_empty()
                && crate::board::mismatch(n, m)
                && !crate::board::draw::requested(n)
            {
                let idx = crate::board::check_page(self.doc, n, m, &mut input)
                    .with_context(|| format!("#{id} 图库"))?;
                pages.push(idx);
            } else {
                crate::board::adapt(n, m, &mut input, &self.doc["links"], path.is_empty())
                    .map_err(|e| anyhow::anyhow!("#{id} 图库 · {e}"))?;
            }
        }

        if class == crate::tag_combiner::CLASS {
            crate::tag_combiner::adapt(&mut input, m)
                .with_context(|| format!("#{id} 标签合并输入不兼容"))?;
        }
        self.result[&id] = json!({"class_type":class,"inputs":input,"_meta":{"title":title(n,m)}});
        Ok(())
    }

    /// 用完整实例路径回到画布。不能按末段 ID 查找，共享定义在不同实例中
    /// 可以有不同的外接输入。禁用的父实例也不能绕过父图直接提交。
    fn resolve(&self, id: &str) -> Result<(Vec<&'a V>, &'a V)> {
        let mut path = vec![];
        let mut parts = id.split(':').peekable();
        while let Some(part) = parts.next() {
            ensure!(path.len() <= 24 && !part.is_empty(), "无效实例路径 #{id}");
            let mut matches = list(&self.scope(&path)["nodes"])
                .iter()
                .filter(|n| key(&n["id"]) == part);
            let n = matches
                .next()
                .with_context(|| format!("找不到节点 #{id}"))?;
            ensure!(matches.next().is_none(), "实例 ID 冲突 #{id}");
            ensure!(
                included(
                    text(&n["type"]),
                    self.catalog,
                    self.switches.mode(n, || Self::id(&path, n))
                ),
                "#{id} 未启用，或仅用于画布"
            );
            if parts.peek().is_none() {
                ensure!(self.definition(n).is_none(), "请进入子图选择具体输出节点");
                return Ok((path, n));
            }
            ensure!(self.definition(n).is_some(), "找不到子图实例 #{id}");
            path.push(n);
        }
        bail!("无效实例路径")
    }
}
/// 与服务端 validate_prompt 一致，缺少必填输入只会影响依赖它的输出。
/// 复制后尚未连接的子图仍须保留在 API 中，不能通过删除节点来绕过类型校验。
/// 此时已展开子图、旁路、命名引线和动态端口，直接沿 API 引用逆向遍历。
/// 无输出草稿仍严格检查所有节点，以便报告缺失输入而非误提示只需添加预览。
fn check_inputs(api: &V, catalog: &V) -> Result<()> {
    let nodes = api.as_object().context("执行图格式无效")?;
    let mut pending: Vec<_> = nodes
        .iter()
        .filter_map(|(id, n)| {
            (catalog[text(&n["class_type"])]["output_node"] == true).then_some(id.as_str())
        })
        .collect();
    let draft = pending.is_empty();
    let mut live = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !live.insert(id) {
            continue;
        }
        // ComfyUI 数组字面量放在 __value__ 对象里，不应被当作节点依赖。
        for v in api[id]["inputs"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
        {
            if let [source, port] = list(v)
                && port.is_u64()
                && let Some(source) = source.as_str()
            {
                pending.push(source);
            }
        }
    }
    for (id, node) in nodes {
        let required = draft || live.contains(id.as_str());
        let class = text(&node["class_type"]);
        let m = &catalog[class];
        let input = &node["inputs"];
        // 先展开整份执行图才能核对报告的实际来源、端口和消费者数量。
        if class == crate::h3::MANIFEST && m["category"] == "Better-CUI/compat" {
            crate::h3::check_manifest(api, m, id)?;
        }
        crate::autogrow::check(m, input, id, required)
            .map_err(|e| crate::issues::Issue::local(id, class, "", format!("{e:#}")))?;
        if required {
            // 二人模式的数据端口在目录中均为可选，组合约束由实际接线决定。
            if class == crate::dynamic::talk::CLASS
                && let Some(k) = crate::dynamic::talk::missing(m, input)
            {
                bail!(crate::issues::Issue::local(
                    id,
                    class,
                    k,
                    format!("#{id} {class} 双人音频与遮罩需要配套连接，缺少 {k}")
                ))
            }
            // match 是模式专属的数据输入，顶层 required 不包含它。
            // 未连接到输出的草稿节点仍遵循外层可达性规则。
            if class == "ResizeImageMaskNode"
                && input["resize_type"] == "match size"
                && crate::dynamic::resize_schema(m)
                && input.get("resize_type.match").is_none()
            {
                bail!(crate::issues::Issue::local(
                    id,
                    class,
                    "resize_type.match",
                    format!("#{id} {class} 缺少参考图像或遮罩输入 resize_type.match")
                ))
            }
            if class == "StartLoop"
                && crate::graph::loop_ports::start_schema(m)
                && input["mode"] == "List"
                && input.get("mode.list").is_none()
            {
                bail!(crate::issues::Issue::local(
                    id,
                    class,
                    "mode.list",
                    format!("#{id} StartLoop 缺少输入 mode.list")
                ))
            }
            for (k, spec) in m["input"]["required"].as_object().into_iter().flatten() {
                if spec[0] != crate::autogrow::TYPE && input.get(k).is_none() {
                    bail!(crate::issues::Issue::local(
                        id,
                        class,
                        k,
                        format!("#{id} {class} 缺少输入 {k}")
                    ))
                }
            }
        }
    }
    Ok(())
}

/// 只遍历目标的真实上游。后端即使收到 partial_execution_targets 也会先
/// 校验所有 class_type，所以不能先编译整图再删节点。工作流元数据保持完整。
pub fn compile_outputs(doc: &V, catalog: &V, targets: &[String]) -> Result<V> {
    let api = branch_inputs(doc, catalog, targets)?;
    finish_outputs(doc, catalog, targets, api)
}

/// 只交给 UI 节点数量和待确认的图库下标，绝不返回缺少候选的执行图。
/// 成功确认后仍以原目标和本批候选调用严格的 compile_outputs。
pub(crate) struct BranchPlan {
    pub nodes: usize,
    pub pages: Vec<usize>,
}

pub(crate) fn plan_outputs(
    doc: &V,
    catalog: &V,
    targets: &[String],
    allow_pages: bool,
) -> Result<BranchPlan> {
    let mut pages = vec![];
    let inputs = walk_branch(doc, catalog, targets, allow_pages.then_some(&mut pages))?;
    let checked = finish_outputs(doc, catalog, targets, inputs)?;
    // 共享上游在遍历时已去重，按文档顺序逐个确认，不受目标勾选顺序影响。
    pages.sort_unstable();
    Ok(BranchPlan {
        nodes: checked.as_object().map_or(0, |o| o.len()),
        pages,
    })
}

fn finish_outputs(doc: &V, catalog: &V, targets: &[String], mut api: V) -> Result<V> {
    for id in targets {
        let class = text(&api[id]["class_type"]);
        ensure!(
            catalog[class]["output_node"] == true,
            "#{id} {class} 不是输出节点，请先添加预览"
        );
    }
    check_inputs(&api, catalog)?;
    crate::filename::apply(doc, catalog, &mut api)?;
    crate::dynamic_prompt::apply(&mut api, catalog, None)?;
    Ok(api)
}

/// 仅生成结构和控件值，不展开随机表达式，不校验输出声明，不用于提交。
/// 视频编辑器通过这份快照比较实际的上游依赖，不能因此消耗一次动态抽取。
pub(crate) fn branch_inputs(doc: &V, catalog: &V, targets: &[String]) -> Result<V> {
    walk_branch(doc, catalog, targets, None)
}

fn walk_branch(
    doc: &V,
    catalog: &V,
    targets: &[String],
    mut pages: Option<&mut Vec<usize>>,
) -> Result<V> {
    ensure!(!targets.is_empty(), "请选择输出节点");
    // 无关分支缺少代理控件声明时，仍允许执行其余输出。真正进入旧实例时
    // compile_node 会报错，避免使用模板默认值生成错误结果。
    let migrated = crate::subgraph::proxy::migrate(doc, catalog).ok();
    let doc = migrated.as_deref().unwrap_or(doc);
    let mut c = Compiler {
        doc,
        catalog,
        result: json!({}),
        switches: crate::switches::Plan::read(doc)?,
    };
    let mut pending = targets.to_vec();
    while let Some(id) = pending.pop() {
        if c.result.get(&id).is_some() {
            continue;
        }
        let (path, n) = c.resolve(&id)?;
        c.compile_node(&path, n, Some(&mut pending), pages.as_deref_mut())?;
    }
    Ok(c.result)
}

/// 用具体错误类型区分“图可编译但没有输出”和缺少输入等问题。
/// 只有前者才适合在用户点击运行时提示接入预览。
#[derive(Debug)]
pub(crate) struct NoOutput;
impl std::fmt::Display for NoOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("没有可执行的输出节点")
    }
}
impl std::error::Error for NoOutput {}

/// 复现前端的 graphToPrompt。草稿可以没有输出，仍要完整验证节点、
/// 接线、子图和自定义参数。有输出时仅对其依赖链要求输入齐全。
pub(crate) fn export_graph(doc: &V, catalog: &V) -> Result<V> {
    export_with_prompts(doc, catalog, None)
}

/// 导出窗口额外记录动态提示词的来源，复制、另存共用同一次编译。
/// 常规入队和命令行不保留模板副本。
pub(crate) fn export_with_prompts(
    doc: &V,
    catalog: &V,
    preview: Option<&mut Vec<crate::dynamic_prompt::Field>>,
) -> Result<V> {
    let migrated = crate::subgraph::proxy::migrate(doc, catalog)?;
    let doc = migrated.as_ref();
    let mut api = compile_nodes(doc, catalog)?;
    crate::filename::apply(doc, catalog, &mut api)?;
    crate::dynamic_prompt::apply(&mut api, catalog, preview)?;
    Ok(api)
}

/// 在文件名和提示词展开前构造确定的节点参数，便于核对两个目录的映射。
/// 传入的文档应已完成旧代理迁移，以便后续展开也能读取同一份文档。
pub(crate) fn compile_nodes(doc: &V, catalog: &V) -> Result<V> {
    let mut c = Compiler {
        doc,
        catalog,
        result: json!({}),
        switches: crate::switches::Plan::read(doc)?,
    };
    c.walk(&[])?;
    check_inputs(&c.result, catalog)?;
    Ok(c.result)
}

/// 以展开后的实例与实际启用的节点为准，不能只检查根画布或未使用的定义。
pub(crate) fn output_count(api: &V, catalog: &V) -> usize {
    api.as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|n| catalog[text(&n["class_type"])]["output_node"] == true)
        .count()
}

/// 入队、运行检查与预览建议都必须经过此处。无输出标记保留给端口选择器。
pub fn compile(doc: &V, catalog: &V) -> Result<V> {
    let api = export_graph(doc, catalog)?;
    ensure!(output_count(&api, catalog) > 0, NoOutput);
    Ok(api)
}

/// 只推进明确带 control_after_generate 的本地种子。输入被连线替代时
/// 保留控件的离线值。随机值限制在浏览器也能无损表示的整数范围。
pub fn next_seeds(doc: &mut V, catalog: &V) -> bool {
    advance_seeds(doc, catalog, None)
}

/// 批次只推进确实进入执行图的种子。共享子图在文档里只有一个控件，
/// 多个实例使用同一字段时也只推进一次。
pub fn advance_seeds(
    doc: &mut V,
    catalog: &V,
    branch: Option<&std::collections::BTreeSet<String>>,
) -> bool {
    let used = branch.map(|ids| {
        ids.iter()
            .filter_map(|id| crate::rgseed::locate(doc, id))
            .collect::<std::collections::BTreeSet<_>>()
    });
    let switches = crate::switches::Plan::read(doc).unwrap_or_default();
    let mut changed = false;
    for sub in std::iter::once(None).chain((0..subgraphs(doc).len()).map(Some)) {
        changed |= crate::primitive::advance(graph_mut(doc, sub), catalog, |i, n| {
            !matches!(switches.reported(sub, i, n), 2 | 4)
                && used.as_ref().is_none_or(|set| set.contains(&(sub, i)))
        });
        for (idx, n) in graph_mut(doc, sub)["nodes"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if n["type"] == crate::primitive::CLASS
                || used.as_ref().is_some_and(|set| !set.contains(&(sub, idx)))
                || matches!(switches.reported(sub, idx, n), 2 | 4)
                || !n["widgets_values"].is_array()
            {
                continue;
            }
            let meta = &catalog[text(&n["type"])];
            let fields = names(n, meta);
            for (i, pair) in fields.windows(2).enumerate() {
                let k = &pair[0];
                if pair[1] != "control_after_generate"
                    || list(&n["inputs"])
                        .iter()
                        .any(|p| p["name"] == *k && !p["link"].is_null())
                {
                    continue;
                }
                let Some(seed) = n["widgets_values"][i].as_u64() else {
                    continue;
                };
                let options = &spec(meta, k)[1];
                let min = options["min"].as_u64().unwrap_or(0);
                let max = options["max"].as_u64().unwrap_or(u64::MAX);
                if min > max {
                    continue;
                }
                let next = match text(&n["widgets_values"][i + 1]) {
                    "increment" => {
                        if seed >= max {
                            min
                        } else {
                            seed + 1
                        }
                    }
                    "decrement" => {
                        if seed <= min {
                            max
                        } else {
                            seed - 1
                        }
                    }
                    "randomize" => rand::random_range(min..=max.min((1 << 53) - 1).max(min)),
                    _ => continue,
                };
                changed |= seed != next;
                n["widgets_values"][i] = json!(next);
                if n["widgets_values_named"].is_object() {
                    n["widgets_values_named"][k] = json!(next);
                }
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 复刻原版打开六控件样例后的图。只有 fps 的输出反向索引过期，
    /// 输入仍与根边表一致。重复编译和入队后的种子推进都不应改写两份文稿。
    fn wired_timeline() -> (V, V) {
        let mut doc: V =
            serde_json::from_str(include_str!("../examples/timeline-recovery.json")).unwrap();
        let n = &mut doc["nodes"][0];
        n["inputs"][3]["link"] = json!(7);
        let mut meta = crate::loop_video::offline(n).unwrap().clone();
        meta["category"] = json!("Better-CUI/compat");
        meta["output_node"] = json!(true);
        doc["links"] = json!([[7, 2, 0, 1, 3, "FLOAT"]]);
        doc["nodes"].as_array_mut().unwrap().push(json!({
            "id":2,"type":"Rate","outputs":[{"name":"fps","type":"FLOAT","links":[]}]
        }));
        (
            doc,
            json!({(crate::loop_video::TIMELINE):meta, "Rate":{"output":["FLOAT"]}}),
        )
    }

    #[test]
    fn wired_timeline_preserves_drafts() -> Result<()> {
        let (mut doc, catalog) = wired_timeline();
        let original = doc.clone();
        let expected = json!({"fps":["2",0],"timeline":doc["nodes"][0]["widgets_values"][1],
            "seed":42,"steps":20,"cfg":4.5});
        assert!(crate::loop_video::invalid(&doc["nodes"][0]));
        assert_eq!(crate::compat::Report::scan(&doc, &catalog).incompatible, 0);
        let api = compile(&doc, &catalog)?;
        assert_eq!(api["1"]["inputs"], expected);
        assert_eq!(compile_outputs(&doc, &catalog, &["1".into()])?, api);
        assert!(!next_seeds(&mut doc, &catalog));
        assert_eq!(original, doc);
        let (fixed, changes) = repair_outputs(&doc)?;
        assert_eq!(changes, 1);
        assert_eq!(compile(&fixed, &catalog)?, api);
        Ok(())
    }

    #[test]
    fn wired_timeline_edits_and_links() -> Result<()> {
        let (mut doc, mut catalog) = wired_timeline();
        let n = &mut doc["nodes"][0];
        let old = n["widgets_values"][0].clone();
        n["widgets_values"][1] = json!("0-8: snow");
        n["widgets_values"][5] = json!(7);
        sync_named(n, &catalog[crate::loop_video::TIMELINE]);
        let api = compile(&doc, &catalog)?;
        assert_eq!(api["1"]["inputs"]["cfg"], 7);
        assert_eq!(api["1"]["inputs"]["timeline"], "0-8: snow");
        assert!(!next_seeds(&mut doc, &catalog));
        // 当正文也由接线提供时，本地两份稿件都留在画布，不送入后端。
        doc["nodes"][0]["inputs"][4]["link"] = json!(8);
        doc["links"]
            .as_array_mut()
            .unwrap()
            .push(json!([8, 2, 1, 1, 4, "STRING"]));
        doc["nodes"][1]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"STRING","links":[8]}));
        catalog["Rate"]["output"] = json!(["FLOAT", "STRING"]);
        let api = compile(&doc, &catalog)?;
        assert_eq!(api["1"]["inputs"]["timeline"], json!(["2", 1]));
        let n = &mut doc["nodes"][0];
        n["widgets_values"][3] = json!("increment");
        sync_named(n, &catalog[crate::loop_video::TIMELINE]);
        assert!(next_seeds(&mut doc, &catalog));
        assert_eq!(compile(&doc, &catalog)?["1"]["inputs"]["seed"], 43);
        assert_eq!(doc["nodes"][0]["widgets_values"][0], old);
        assert_eq!(doc["nodes"][0]["widgets_values"][1], "0-8: snow");
        Ok(())
    }

    #[test]
    fn wired_timeline_rejects_ambiguous_inputs() {
        for (path, value) in [
            ("/links/0/4", json!(4)),
            ("/links/0/5", json!("INT")),
            (
                "/links",
                json!([[7, 2, 0, 1, 3, "FLOAT"], [8, 2, 0, 1, 3, "FLOAT"]]),
            ),
            (
                "/links",
                json!([[7, 2, 0, 1, 3, "FLOAT"], [7, 2, 0, 1, 4, "FLOAT"]]),
            ),
            ("/nodes/0/inputs/3/link", V::Null),
            ("/nodes/0/inputs/3/widget/name", json!("steps")),
            ("/nodes/0/widgets_values_named/timeline", json!("conflict")),
            ("/nodes/0/widgets_values_named", V::Null),
            ("/nodes/1/outputs/0/type", json!("STRING")),
        ] {
            let (mut doc, catalog) = wired_timeline();
            *doc.pointer_mut(path).unwrap() = value;
            assert!(compile(&doc, &catalog).is_err(), "{path}");
            assert!(
                compile_outputs(&doc, &catalog, &["1".into()]).is_err(),
                "{path}"
            );
            assert_eq!(
                crate::compat::Report::scan(&doc, &catalog).incompatible,
                1,
                "{path}"
            );
        }
        let (mut doc, mut catalog) = wired_timeline();
        doc["nodes"][1]["mode"] = json!(2);
        assert!(compile(&doc, &catalog).is_err());
        doc["nodes"][1]["mode"] = json!(0);
        catalog["Rate"]["output"][0] = json!("INT");
        assert!(compile(&doc, &catalog).is_err());
        catalog["Rate"]["output"][0] = json!("FLOAT");
        catalog[crate::loop_video::TIMELINE]["category"] = json!("unverified");
        assert!(compile(&doc, &catalog).is_err());
    }

    #[test]
    fn disconnected_copy_required_only_after_reconnect() -> Result<()> {
        let mut doc = json!({"nodes":[{"id":1,"type":"Source"},{"id":2,"type":"Copy","inputs":[{"name":"image","link":null}]},
            {"id":3,"type":"Preview","inputs":[{"name":"images","link":10}]}],"links":[[10,1,0,3,0,"IMAGE"]]});
        let mut m = json!({"Source":{},"Copy":{"input":{"required":{"image":["IMAGE"]}}},"Preview":{"output_node":true,"input":{"required":{"images":["IMAGE"]}}}});
        let api = compile(&doc, &m)?;
        assert_eq!(api["2"]["class_type"], "Copy");
        assert_eq!(api["2"]["inputs"], json!({}));
        // 一旦接回任一输出就必须恢复定位，局部执行也不能跳过必填项。
        doc["links"][0][1] = json!(2);
        for e in [
            compile(&doc, &m).unwrap_err(),
            compile_outputs(&doc, &m, &["3".into()]).unwrap_err(),
        ] {
            let issue = e.downcast_ref::<crate::issues::Issue>().unwrap();
            assert_eq!((issue.path.as_str(), issue.input.as_str()), ("2", "image"));
        }
        doc["links"][0][1] = json!(1);
        m["Preview"]["output_node"] = json!(false);
        assert!(export_graph(&doc, &m).is_err());
        m["Preview"]["output_node"] = json!(true);
        m["Copy"] = V::Null;
        assert!(compile(&doc, &m).is_err());
        Ok(())
    }
    #[test]
    fn named_link_and_ambiguity() {
        let mut doc = json!({"nodes":[{"id":1,"type":"A"},{"id":2,"type":"SetNode","inputs":[{"link":10}],"widgets_values":["source"]},
        {"id":3,"type":"GetNode","widgets_values":["source"]},{"id":4,"type":"B","inputs":[{"name":"image","link":11}]}],
        "links":[[10,1,0,2,0,"IMAGE"],[11,3,0,4,0,"IMAGE"]]});
        let m = json!({"A":{},"B":{"output_node":true}});
        assert!(crate::compat::Report::scan(&doc, &m).missing.is_empty());
        assert_eq!(
            compile(&doc, &m).unwrap()["4"]["inputs"]["image"],
            json!(["1", 0])
        );
        doc["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":5,"type":"SetNode","widgets_values":["source"]}));
        assert!(compile(&doc, &m).is_err());
    }
    #[test]
    fn seed_control_is_not_an_input() {
        let m =
            json!({"input":{"required":{"seed":["INT",{}],"steps":["INT",{}]}},"output_node":true});
        let doc = json!({"nodes":[{"id":"k","type":"K","widgets_values":[99,"fixed",20]}]});
        let p = compile(&doc, &json!({"K":m})).unwrap();
        assert_eq!(p["k"]["inputs"], json!({"seed":99,"steps":20}));
    }
    #[test]
    fn seed_policy_wraps_and_respects_links() {
        let m = json!({"K":{"input":{"required":{"seed":["INT",{"min":0,"max":100}]}}}});
        let mut doc = json!({"nodes":[{"type":"K","widgets_values":[100,"increment"]},{"type":"K","inputs":[{"name":"seed","link":3}],"widgets_values":[4,"decrement"]}]});
        assert!(next_seeds(&mut doc, &m));
        assert_eq!(doc["nodes"][0]["widgets_values"][0], 0);
        assert_eq!(doc["nodes"][1]["widgets_values"][0], 4);
    }
    #[test]
    fn nested_bypass() {
        let doc = json!({"nodes":[{"id":1,"type":"A"},{"id":2,"type":"S","inputs":[{"link":1}]},{"id":3,"type":"B","inputs":[{"name":"x","link":2}]}],
        "links":[[1,1,0,2,0,"*"],[2,2,0,3,0,"*"]],
        "definitions":{"subgraphs":[{"id":"S","inputNode":{"id":-10},"outputNode":{"id":-20},
        "nodes":[{"id":7,"type":"Unused","mode":4,"inputs":[{"link":9}]}],
        "links":[[9,-10,0,7,0,"*"],[10,7,0,-20,0,"*"]]}]}});
        let p = compile(&doc, &json!({"A":{},"B":{"output_node":true}})).unwrap();
        assert_eq!(p["3"]["inputs"]["x"], json!(["1", 0]));
    }

    #[test]
    fn compressed_instance_uses_boundary_name_and_updates_named_values() {
        let mut doc = crate::graph::parse(include_str!("../examples/subgraph.json")).unwrap();
        let instance = &mut doc["nodes"][1];
        instance["inputs"].as_array_mut().unwrap().remove(1);
        // 模拟浏览器重存：width 仍在第二个边界槽，但从实例端口列表中移除了。
        instance["widgets_values_named"] = json!({"width":432});
        let catalog = json!({"EmptyImage":{},"ImageScale":{},"PreviewImage":{"output_node":true},"RandomNoise":{}});
        let api = compile(&doc, &catalog).unwrap();
        assert_eq!(api["2:6"]["inputs"]["width"], 384);
        assert_eq!(api["2:6"]["inputs"]["image"], json!(["1", 0]));
        let instance = &mut doc["nodes"][1];
        instance["widgets_values"][0] = json!(640);
        sync_named(instance, &V::Null);
        assert_eq!(instance["widgets_values_named"]["width"], 640);
        assert_eq!(
            compile(&doc, &catalog).unwrap()["2:6"]["inputs"]["width"],
            640
        );
    }
}
