//! 节点目录搜索。发现候选时枚举动态控件的所有分支，真正连线仍由画布默认
//! 实例的可见插槽校验。不能把隐藏或互斥的端口直接当作可连接目标。
use super::*;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Default)]
pub(super) struct Info {
    pub names: search::Names,
    pub hidden: bool,
    pub category: String,
    pub source: String,
    pub aliases: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// 兼容原版来源标签。插件目录可含版本后缀，显示和筛选时取插件名。
fn source(meta: &V, class: &str) -> String {
    let module = text(&meta["python_module"]);
    let mut path = module.split('.');
    let root = path.next().unwrap_or_default();
    let name = path.next();
    if root.is_empty() {
        return "Unknown".into();
    }
    // 原版 1.58.5 的常用节点面板额外登记了一组核心类。它们没有后端
    // essentials_category 字段，但原版来源筛选使用各自模块名，不能统一并到 Core。
    let builtin_essential = matches!(root, "nodes" | "comfy_extras" | "comfy_api_nodes")
        && matches!(
            class,
            "SaveAudioAdvanced"
                | "PreviewAny"
                | "ImageStitch"
                | "GLSLShader"
                | "GeminiImageNode"
                | "GeminiNode"
                | "GrokImageEditNodeV2"
                | "GrokVideoNode"
                | "ByteDanceSeedreamNode"
                | "ByteDance2ReferenceNode"
                | "KlingImage2VideoNode"
                | "ElevenLabsTextToSpeech"
                | "ElevenLabsInstantVoiceClone"
                | "TopazVideoEnhanceV2"
                | "TencentModelTo3DUVNode"
                | "Tencent3DPartNode"
        );
    if !builtin_essential && text(&meta["essentials_category"]).is_empty() {
        match root {
            "nodes" | "comfy_extras" | "comfy_api_nodes" => return "Comfy Core".into(),
            "blueprint" => return "Blueprint".into(),
            "custom_nodes" if name.is_some() => {}
            _ => return "Unknown".into(),
        }
    }
    let name = name.unwrap_or(root).split('@').next().unwrap_or_default();
    let name = ["ComfyUI-", "ComfyUI_", "Comfy-", "Comfy_"]
        .iter()
        .find_map(|s| name.strip_prefix(s))
        .unwrap_or(name);
    ["-ComfyUI", "_ComfyUI", "-Comfy", "_Comfy"]
        .iter()
        .find_map(|s| name.strip_suffix(s))
        .unwrap_or(name)
        .to_string()
}

/// 只收集类型，组合框选项可能包含模型文件路径，不能把这些选项当作类型或搜索词。
fn split(dest: &mut Vec<String>, s: &str) {
    for part in s.split(',').map(str::trim).filter(|part| !part.is_empty()) {
        if !dest.iter().any(|k| k == part) {
            dest.push(part.to_owned());
        }
    }
}
const MATCH: &str = "COMFY_MATCHTYPE_V3";
fn collect(schema: &V, types: &mut Vec<String>, templates: &mut HashMap<String, Vec<String>>) {
    for field in ["required", "optional"]
        .into_iter()
        .flat_map(|k| schema[k].as_object().into_iter().flat_map(|o| o.values()))
    {
        let spec = &field[1];
        let template = &spec["template"];
        match text(&field[0]) {
            crate::dynamic::TYPE => {
                for branch in list(&spec["options"]) {
                    collect(&branch["inputs"], types, templates);
                }
            }
            crate::autogrow::TYPE => collect(&template["input"], types, templates),
            // 重复行模板本身就是 required/optional，不像 Autogrow 还有一层 input。
            "COMFY_DYNAMICGROUP_V3" => collect(template, types, templates),
            MATCH => {
                let allowed = text(&template["allowed_types"]);
                split(types, allowed);
                if let Some(id) = template["template_id"].as_str() {
                    split(templates.entry(id.into()).or_default(), allowed);
                }
            }
            _ if field[0].is_array() => split(types, "COMBO"),
            ty => split(types, ty),
        }
    }
}
impl Info {
    pub fn new(meta: &V, category: &str, class: &str) -> Self {
        let mut info = Self {
            hidden: meta["deprecated"] == true
                || meta["dev_only"] == true
                || (meta["deprecated"].is_null() && meta["category"] == ""),
            category: category.trim_matches('/').to_owned(),
            source: if meta.is_null() || class == crate::primitive::CLASS {
                "本地".into()
            } else {
                source(meta, class)
            },
            aliases: list(&meta["search_aliases"])
                .iter()
                .filter_map(V::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            ..Default::default()
        };
        let mut templates = HashMap::new();
        collect(&meta["input"], &mut info.inputs, &mut templates);
        // 这些控件由浏览器注册阶段追加。只影响发现与筛选，不写入执行参数，
        // 也不允许将不存在的上传控件用作拖线目标。
        for (_, definition) in prompt::fields(meta) {
            if !(definition[0] == "COMBO" || definition[0].is_array()) {
                continue;
            }
            let field = &definition[1];
            if field["image_upload"] == true || field["video_upload"] == true {
                split(&mut info.inputs, "IMAGEUPLOAD");
            }
            if field["audio_upload"] == true {
                split(&mut info.inputs, "AUDIOUPLOAD");
            }
        }
        match class {
            "LoadAudio" | "PreviewAudio" | "SaveAudio" | "SaveAudioMP3" | "SaveAudioOpus"
            | "SaveAudioAdvanced" => split(&mut info.inputs, "AUDIO_UI"),
            "SaveGLB" | "Preview3D" => split(&mut info.inputs, "PREVIEW_3D"),
            "Load3DAdvanced" => {
                for ty in &mut info.inputs {
                    if ty == "LOAD_3D" {
                        *ty = "LOAD_3D_ADVANCED".into();
                    }
                }
            }
            _ => {}
        }
        for (i, out) in list(&meta["output"]).iter().enumerate() {
            if out == MATCH {
                if let Some(allowed) = templates.get(text(&meta["output_matchtypes"][i])) {
                    for ty in allowed {
                        split(&mut info.outputs, ty);
                    }
                }
            } else {
                split(&mut info.outputs, text(out));
            }
        }
        // 共用参数只有一个通配输出，首次接线后才继承目标控件的类型。
        if class == crate::primitive::CLASS {
            split(&mut info.outputs, "*");
        }
        if class == legacy::CLASS {
            split(&mut info.inputs, "*");
            split(&mut info.outputs, "*");
        }
        info
    }
}

/// 同一节点的多个可选端口引用一份 Info。筛选项只在目录改变时构造。
#[derive(Default)]
pub(super) struct Filters {
    pub values: [String; 3],
    pub options: [Vec<String>; 3],
    pub category: String,
    pub tree: BTreeMap<String, usize>,
    pub filter_text: [String; 3],
    pub browse: bool,
    pub include_hidden: bool,
    pub expanded: bool,
    pub count: usize,
}
impl Filters {
    pub fn index(&mut self, entries: &[Entry]) {
        let mut sets: [BTreeSet<String>; 3] = Default::default();
        self.tree.clear();
        self.count = 0;
        let mut last_class = None;
        for entry in entries {
            let n = &entry.info;
            if n.hidden && !self.include_hidden {
                continue;
            }
            // 同一个类的端口在索引里连续排列。默认按类计数，扩展检索才按端口分行。
            if !self.expanded && last_class == Some(&entry.class) {
                continue;
            }
            last_class = Some(&entry.class);
            self.count += 1;
            sets[0].extend(n.inputs.iter().cloned());
            sets[1].extend(n.outputs.iter().cloned());
            sets[2].insert(n.source.clone());
            let mut category = n.category.as_str();
            while !category.is_empty() {
                *self.tree.entry(category.into()).or_default() += 1;
                category = category.rsplit_once('/').map_or("", |p| p.0);
            }
        }
        self.options = sets.map(|v| v.into_iter().collect());
        // 异步重连时保留原筛选条件。若新服务器没有此类别，明确显示空结果，
        // 等待用户清除条件，避免按 Enter 意外添加其他节点。
    }

    pub fn active(&self) -> bool {
        !self.category.is_empty() || self.values.iter().any(|v| !v.is_empty())
    }

    pub fn reset(&mut self) {
        self.category.clear();
        self.values = Default::default();
        self.filter_text = Default::default();
    }
}

fn within(category: &str, parent: &str) -> bool {
    parent.is_empty()
        || category == parent
        || category
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

/// 与原版一样先列出明确声明的端口类型，最后列出仅凭通配符命中的节点。
fn kind(types: &[String], query: &str) -> Option<bool> {
    if query.is_empty()
        || types
            .iter()
            .any(|s| query.split(',').any(|part| s.eq_ignore_ascii_case(part)))
    {
        Some(false)
    } else {
        (query == "*" || types.iter().any(|s| s == "*")).then_some(true)
    }
}

impl Entry {
    /// 先做严格的元数据筛选。模糊匹配只针对节点文字，不放宽类型约束。
    fn rank(
        &self,
        filters: &Filters,
        query: &search::Query,
    ) -> Option<(bool, search::Score, bool)> {
        let info = &self.info;
        if info.hidden && !filters.include_hidden {
            return None;
        }
        if !within(&info.category, &filters.category)
            || (!filters.values[2].is_empty() && filters.values[2] != info.source)
        {
            return None;
        }
        let mut weak =
            kind(&info.inputs, &filters.values[0])? | kind(&info.outputs, &filters.values[1])?;
        for (key, v) in &query.facets {
            match key {
                'i' => weak |= kind(&info.inputs, v)?,
                'o' => weak |= kind(&info.outputs, v)?,
                'c' if !within(&info.category.to_lowercase(), v) => return None,
                's' if !info.source.to_lowercase().contains(v) => return None,
                _ => {}
            }
        }
        // 原版查类名、标题和别名。端口和分类仅在主动展开时匹配，
        // 否则查 destination 会把 ImageCompositeMasked 的输入名误作节点名。
        let use_metadata = filters.expanded || self.info.source == "本地";
        let mut score = info.names.rank(
            query,
            use_metadata.then_some(self.keywords.as_str()),
            self.frequency,
        )?;
        if query.empty() && self.info.source == "本地" && self.frequency == 0. {
            // 离线目录没有权重时，仍能从默认列表找到本地节点。
            score.3 = 0;
        }
        // 拖线等价于原版隐式类型筛选。仅凭 * 兼容的类排在所有显式命中之后，
        // 即使它的名字完全匹配，也不能抢在有真实同类型端口的类之前。
        Some((weak || self.wildcard, score, self.wildcard))
    }
}

impl Picker {
    pub(super) fn filter(&mut self) {
        let entries = self.entries.as_deref().unwrap_or_default();
        let query = search::Query::new(&self.query.trim().to_lowercase());
        self.row = 0;
        self.scroll = true;
        let default_list = self.modal
            && !self.filters.expanded
            && !self.filters.include_hidden
            && !self.filters.active()
            && query.facets.is_empty();
        // 已输入关键词或拖线自带类型过滤时，默认列表最多显示 64 项。
        // 双击空白尚未输入时优先使用后端常用表，表中没有已注册类时
        // 退回完整的本地目录，确保离线键盘浏览也能到达最后一项。
        let browse_catalog = self.source.is_none() && query.empty();
        if default_list && browse_catalog {
            let mut top: Vec<_> = entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.top_index.map(|pos| (pos, i)))
                .collect();
            if !top.is_empty() {
                top.sort_unstable();
                self.matches = top.into_iter().take(64).map(|(_, i)| i).collect();
                return;
            }
        }
        // 在筛选时一次计算排序键，避免排序比较函数重复扫描目录与动态类型。
        let mut ranked: Vec<_> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.rank(&self.filters, &query).map(|r| (r, i)))
            .collect();
        ranked.sort_unstable();
        // 同类同分保留声明顺序的第一个兼容端口，通配不会遮住后面的精确端口。
        // 先合并再限制行数，避免多输入节点挤走其他结果。
        let merge = self.modal && self.source.is_some() && !self.filters.expanded;
        let mut seen = HashSet::new();
        self.matches = ranked
            .into_iter()
            .map(|(_, i)| i)
            .filter(|&i| !merge || seen.insert(entries[i].class.as_str()))
            .take(if default_list && !browse_catalog {
                64
            } else {
                usize::MAX
            })
            .collect();
    }
}

/// 仅本地化展示与自由搜索的路径。分类树保留原始键，c: 则对原始路径做忽略大小写的匹配，
/// 如 preprocessors 和 pre-processors 的显示名相同，也不能合并成同一目录。
pub(super) fn category_label(name: &str) -> &str {
    match name {
        "Subgraph Blueprints" => "子工作流蓝图",
        "User" => "用户",
        "model" => "模型",
        "sampling" => "采样",
        "loaders" => "加载器",
        "conditioning" => "条件",
        "latent" => "Latent",
        "batch" => "批处理",
        "image" => "图像",
        "upscaling" => "放大",
        "color" => "颜色",
        "transform" => "变换",
        "experimental" => "实验性",
        "controlnet" => "ControlNet",
        "gligen" => "GLIGEN",
        "advanced" => "高级",
        "operations" => "操作",
        "filters" => "滤镜",
        "mask" => "遮罩",
        "compositing" => "合成",
        "merging" => "合并",
        "patch" => "补丁",
        "unet" => "U-Net",
        "custom" => "自定义",
        "guiders" => "引导器",
        "schedulers" => "调度器",
        "samplers" => "采样器",
        "sigmas" => "Sigmas",
        "noise" => "噪波",
        "flux" => "Flux",
        "debug" => "调试",
        "utilities" => "实用工具",
        "primitive" => "基础",
        "text" => "文本",
        "training" => "训练",
        "video" => "视频",
        "adjustments" => "调整",
        "stable video 3d" => "stable video 3D",
        "stable diffusion upscaler" => "stable diffusion 放大器",
        "photomaker" => "PhotoMaker",
        "instructpix2pix" => "InstructPix2Pix",
        "model specific" => "模型专用",
        "attention_experiments" => "注意力实验",
        "audio" => "音频",
        "guidance" => "引导",
        "hunyuan image" => "混元图像",
        "hunyuan video" => "混元视频",
        "ltxv" => "LTXV",
        "minimax music" => "minimax 音乐",
        "preprocessors" | "pre-processors" => "预处理器",
        "hooks" => "约束",
        "create" => "创建",
        "scheduling" => "调度",
        "combine" => "组合",
        "cond single" => "条件单",
        "cond pair" => "条件对",
        "clip" => "CLIP",
        "multigpu" => "多GPU",
        "fun control" => "趣味控制",
        "fun inpaint" => "趣味修复",
        "camera" => "相机",
        "phantom subject" => "幻影主体",
        "sound" => "声音",
        "animate" => "动画",
        "infinite talk" => "无限对话",
        "hunyuan 3d" => "混元3D",
        "hidream" => "HiDream",
        "post-processors" => "后处理器",
        "qwen image" => "qwen 图像",
        "qwen" => "Qwen千问",
        "ming image" => "ming 图像",
        "logic" => "逻辑",
        "autoregressive" => "自回归",
        "mesh" => "网格",
        "texturing" => "纹理",
        "detection" => "检测",
        "background removal" => "背景移除",
        "dancer" => "舞者",
        "geometry estimation" => "几何估算",
        "looping" => "循环",
        "partner" => "合作伙伴",
        "ByteDance" => "字节跳动",
        "Meta" => "元数据",
        "Wan" => "Wan万相",
        _ => name,
    }
}
