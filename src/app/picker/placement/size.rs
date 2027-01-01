//! 只计算新建候选的初始尺寸和跟随光标所需的偏移，已有画布不经过此处。
//! 以原版 1.58.5 简体中文 LiteGraph 非 Vue 节点为准。画布仍会在
//! Geometry::new 中单独保证实际控件、端口与多行编辑器的最小可用高度。
use crate::{
    graph::{branch, text},
    prompt,
};
use serde_json::{Value, json};

pub(super) fn fit_search_node(node: &mut Value, meta: &Value) {
    if let Some(size) = initial_size(node, meta) {
        node["size"] = size;
    }
}

/// 插件替换内置节点时不能复用同名节点的尺寸。离线精简目录可能没有
/// name 和 input_order，此时只允许能够直接核对输入、输出数的普通节点。
fn initial_size(node: &Value, meta: &Value) -> Option<Value> {
    let module = meta["python_module"].as_str()?;
    let class = node["type"].as_str()?;
    if module != "nodes" && !module.starts_with("comfy_extras.nodes_")
        || meta["name"].as_str().is_some_and(|name| name != class)
    {
        return None;
    }

    let inputs = node["inputs"].as_array()?;
    let outputs = node["outputs"].as_array()?.len();
    let mut widgets = node["widgets_values"].as_array()?.len();
    // 新旧插件的同名分支不一定使用隐藏数组。复用分支的数据层校验，
    // 仅扣除实际保存在值数组中、没有可见控件的 branch_names。
    if class == branch::CLASS {
        if !branch::schema(meta) || !branch::active(node) {
            return None;
        }
        widgets -= 1;
    }
    let fields = prompt::fields(meta).count();
    let shape = (class, fields, outputs);
    if outputs != meta["output"].as_array()?.len() {
        return None;
    }
    // 专用编辑器的最小尺寸由组件提供，不能按后端声明的插槽数反推。
    // 同时核对目录中的输入输出数量，避免误用到已变更的组件。
    if let Some(size) = editor_size(shape) {
        return Some(json!(size));
    }
    let mut multiline = 0;
    let mut expanded = false;
    let mut socketless = 0;
    for (_, spec) in prompt::fields(meta) {
        let config = &spec[1];
        if spec[0] == "VIDEO_EDIT" && config["socketless"] == true {
            socketless += 1;
        }
        if prompt::widget(spec) && config["multiline"] == true {
            multiline += 1;
        }
        if config["image_upload"] == true
            || config["video_upload"] == true
            || config["audio_upload"] == true
        {
            widgets += 1;
        }
        if matches!(text(&spec[0]), crate::autogrow::TYPE | crate::dynamic::TYPE) {
            expanded = true;
        }
    }
    if (expanded && meta["name"] != class) || (!expanded && inputs.len() + socketless != fields) {
        return None;
    }

    // 动态组合框已经在 create 中展开到选中的分支，种子策略也在
    // widgets_values 里。下列特殊组件只有数据口或独立控制器，不额外
    // 往工作流塞虚假控件，只把原版实际可见的行数计入高度。
    let mut ports = 0;
    for input in inputs.iter().filter(|p| p["widget"].is_null()) {
        // 类型相同也可能只接受连线。按目录中的直属字段决定是否有
        // 控件，例如 GLSLShader 可增长的 CURVE 插口不能当成曲线编辑器。
        let spec = prompt::spec(meta, text(&input["name"]));
        if spec[1]["forceInput"] == true {
            ports += 1;
            continue;
        }
        match text(&spec[0]) {
            "COLOR"
            | "COLORS"
            | "CURVE"
            | "FLOAT,INT"
            | "COMFY_DYNAMICGROUP_V3"
            | "RESOLUTION_PREVIEW" => widgets += 1,
            _ => ports += 1,
        }
    }
    match class {
        "LoadImageOutput" => widgets += 2, // 刷新和刷新后选择策略
        "CustomCombo" | "PadImageNode" => widgets += 1, // 编辑选项或默认分支的拾色器
        "SaveVideo" => widgets = widgets.checked_sub(1)?, // 默认分支与根部的 codec 共用一行
        _ => {}
    }
    // LiteGraph 至少留一行端口。普通控件高 20，行距 4，控件区
    // 额外占 8。多行文本每行再增加 30，整个节点的最小尺寸为 400×200。
    let mut height = 20 * ports.max(outputs).max(1) + 6;
    if widgets != 0 {
        height += 8 + 24 * widgets + 30 * multiline;
    }
    height += match class {
        "LoadAudio" | "SaveAudio" | "SaveAudioMP3" | "SaveAudioOpus" | "SaveAudioAdvanced" => 54,
        "SaveText" => 88,
        _ => 0,
    };
    if multiline != 0 {
        return Some(json!([400, height.max(200)]));
    }
    let minimum = if widgets == 0 { 140 } else { 270 };
    let width = label_width(shape)
        .filter(|w| *w > f64::from(minimum))
        .unwrap_or(f64::from(minimum));
    // 保留原版序列化的整数表示，带小数的宽度必须保持 f64 精度。
    let width = if width.fract() == 0. {
        json!(width as u32)
    } else {
        json!(width)
    };
    Some(json!([width, height]))
}

fn editor_size(shape: (&str, usize, usize)) -> Option<[usize; 2]> {
    Some(match shape {
        ("CameraAngle", 5, 2) | ("CreateCameraInfo", 9, 1) => [360, 480],
        ("CreateBoundingBoxes", 6, 3) => [420, 560],
        ("ImageCompare", 3, 0) => [400, 350],
        ("ImageCompositor", 2, 2) => [300, 400],
        ("ImageCropV2", 2, 1) => [300, 450],
        ("Load3D", 4, 8) | ("Load3DAdvanced", 4, 5) => [300, 600],
        ("Painter", 5, 2) => [450, 550],
        ("Preview3D", 3, 0)
        | ("Preview3DAdvanced", 6, 5)
        | ("PreviewGaussianSplat", 6, 5)
        | ("PreviewPointCloud", 6, 5)
        | ("Save3DAdvanced", 7, 5)
        | ("SaveGLB", 2, 0)
        | ("SaveGaussianSplat", 7, 5)
        | ("SavePointCloud", 7, 5) => [400, 550],
        ("PreviewAny", 1, 1) => [210, 122],
        ("PreviewAudio", 1, 1) => [270, 88],
        ("RecordAudio", 1, 1) => [270, 112],
        ("WebcamCapture", 4, 1) => [270, 184],
        _ => return None,
    })
}

/// Canvas.measureText 使用浏览器中的本地字体。同样的字串在 Rust 系统字库
/// 中度量会移动插入中心，因此仅记录超过常规最小值的标题或端口宽度。
/// 用 scripts/compat/search_rank_reference.py --sizes 采集 1.58.5 zh-CN。
/// 匹配键为类名、目录 required + optional 项数、输出数，不含本地路径或控件值。
fn label_width(shape: (&str, usize, usize)) -> Option<f64> {
    Some(match shape {
        ("ApplyTextureToMesh", 6, 1) => 151.9,
        ("AudioEncoderEncode", 2, 1) => 189.0,
        ("BatchCameras", 1, 1) => 191.8359375,
        ("BuildPoseFile", 6, 1) => 289.794921875,
        ("CheckpointLoader", 2, 3) => 286.5484375,
        ("CheckpointLoaderSimple", 1, 3) => 273.4576171875,
        ("ConditioningLoader", 1, 1) => 271.080078125,
        ("ConditioningSetDefaultCombine", 3, 1) => 151.9,
        ("ContextWindowsManual", 13, 1) => 299.9609375,
        ("ControlNetApplyAdvanced", 8, 2) => 283.4859375,
        ("ControlNetInpaintingAliMamaApply", 9, 2) => 339.4859375,
        ("CosmosImageToVideoLatent", 7, 1) => 293.19296875,
        ("CosmosPredict2ImageToVideoLatent", 7, 1) => 348.413671875,
        ("CreateHookModelAsLoraModelOnly", 3, 1) => 302.8794921875,
        ("DA3GeometryToMesh", 7, 1) => 294.294921875,
        ("DiffControlNetLoader", 2, 1) => 277.265234375,
        ("DifferentialDiffusion", 2, 1) => 286.6919921875,
        ("EmptyAceStep1.5LatentAudio", 2, 1) => 301.437109375,
        ("EmptyChromaRadianceLatentImage", 3, 1) => 324.25546875,
        ("EmptyHiDreamO1LatentImage", 3, 1) => 271.97421875,
        ("EmptyHunyuanLatentVideo", 4, 1) => 287.0611328125,
        ("EmptyHunyuanVideo15Latent", 4, 1) => 286.6919921875,
        ("EmptyMiniMaxMusic3LatentAudio", 2, 1) => 299.9126953125,
        ("EmptyQwenImageLayeredLatentImage", 4, 1) => 335.0494140625,
        ("FluxKontextImageScale", 1, 1) => 187.7818359375,
        ("FluxKontextMultiReferenceLatentMethod", 2, 1) => 275.7818359375,
        ("GetAudioLatentSize", 1, 3) => 168.861328125,
        ("GetICLoRAParameters", 1, 1) => 218.572265625,
        ("GetLatentSize", 1, 4) => 198.944921875,
        ("HiDreamO1ReferenceImages", 3, 2) => 180.03671875,
        ("Hunyuan3Dv2Conditioning", 1, 2) => 162.085546875,
        ("Hunyuan3Dv2ConditioningMultiView", 4, 2) => 204.085546875,
        ("HunyuanVideo15ImageToVideo", 9, 3) => 320.91953125,
        ("HunyuanVideo15LatentUpscaleWithModel", 6, 1) => 356.6919921875,
        ("HunyuanVideo15SuperResolution", 7, 3) => 274.98203125,
        ("HypernetworkLoader", 3, 1) => 270.998046875,
        ("ImageOnlyCheckpointLoader", 1, 3) => 287.4576171875,
        ("ImageOnlyCheckpointSave", 4, 0) => 273.4576171875,
        ("ImageRGBToYUV", 1, 3) => 140.0943359375,
        ("ImageUpscaleWithModel", 2, 1) => 151.9,
        ("ImageYUVToRGB", 3, 1) => 140.0943359375,
        ("InstructPixToPixConditioning", 4, 3) => 173.4400390625,
        ("Kandinsky5ImageToVideo", 8, 4) => 274.9205078125,
        ("LTXAVTextEncoderLoader", 3, 1) => 274.7154296875,
        ("LTXVAudioVAEDecode", 2, 1) => 157.491796875,
        ("LTXVAudioVAEEncode", 2, 1) => 157.491796875,
        ("LTXVConcatAVLatent", 2, 1) => 145.08984375,
        ("LTXVContextWindows", 10, 1) => 299.9609375,
        ("LTXVCropGuides", 3, 3) => 141.0,
        ("LTXVFreezeLatent", 1, 1) => 148.6529296875,
        ("LTXVGeneratedKeyframesToGuides", 7, 3) => 296.046875,
        ("LTXVLatentUpsampler", 3, 1) => 172.7154296875,
        ("LTXVModalityGuidance", 4, 1) => 292.6529296875,
        ("LTXVReferenceAudio", 8, 3) => 298.408203125,
        ("LTXVSeparateAVLatent", 1, 2) => 185.625,
        ("LTXVSeparateGeneratedKeyframes", 4, 4) => 277.853515625,
        ("LatentOperationTonemapReinhard", 1, 1) => 283.51328125,
        ("LoadMediaPipeFaceLandmarker", 1, 1) => 275.47421875,
        ("LoadVideoTextDataSetFromFolder", 1, 2) => 288.339453125,
        ("LoraLoaderBypass", 5, 2) => 302.8794921875,
        ("LoraLoaderBypassModelOnly", 3, 1) => 358.8794921875,
        ("MOSSImageControl", 8, 2) => 281.27109375,
        ("Mahiro", 1, 1) => 402.327734375,
        ("MediaPipeFaceLandmarker", 6, 2) => 318.94921875,
        ("MediaPipeFaceMeshVisualize", 6, 1) => 271.53671875,
        ("MeshToFile3D", 1, 1) => 206.5259765625,
        ("MiniMaxH3ContextWindows", 6, 1) => 299.9609375,
        ("MiniMaxH3FunControlNetApply", 9, 1) => 314.480078125,
        ("MiniMaxH3LatentUpscaleWithModel", 4, 1) => 340.6138671875,
        ("MoGeGeometryToFOV", 3, 2) => 273.4234375,
        ("MoGePointMapToMesh", 5, 1) => 294.294921875,
        ("ModelMergeCosmosPredict2_14B", 43, 1) => 321.9517578125,
        ("ModelMergeCosmosPredict2_2B", 35, 1) => 317.2623046875,
        ("ModelMergeKrea2", 40, 1) => 327.48828125,
        ("ModelMergeLTXV", 35, 1) => 295.2734375,
        ("ModelMergeQwenImage", 68, 1) => 295.736328125,
        ("ModelSamplingStableCascade", 2, 1) => 287.6626953125,
        ("PairConditioningCombine", 4, 2) => 154.751953125,
        ("PairConditioningSetDefaultCombine", 5, 2) => 165.9,
        ("PatchModelAddDownscale", 8, 1) => 348.1880859375,
        ("PerpNeg", 3, 1) => 379.230078125,
        ("PhotoMakerLoader", 1, 1) => 279.72265625,
        ("QwenImageDiffsynthControlnet", 8, 1) => 307.5689453125,
        ("ReferenceTimbreAudio", 2, 1) => 190.6255859375,
        ("RelayVSRConditioning", 2, 2) => 187.1734375,
        ("RemeshMesh", 9, 1) => 323.298828125,
        ("RemoveBackground", 2, 1) => 147.169921875,
        ("ResizeImagesByShorterEdge", 2, 1) => 306.030859375,
        ("SAM3DBody_FaceExpression", 9, 1) => 327.365234375,
        ("SAM3DBody_Predict", 7, 1) => 303.955078125,
        ("SAM3DBody_Smooth", 5, 1) => 307.8150390625,
        ("SamplerARVideo", 1, 1) => 288.880859375,
        ("SamplerCustomAdvanced", 5, 2) => 179.9,
        ("SamplerDPMPP_2S_Ancestral", 2, 1) => 284.347265625,
        ("SamplerEulerAncestralCFGPP", 2, 1) => 284.9078125,
        ("SeedVR2Conditioning", 2, 2) => 189.28125,
        ("SeedVR2PostProcessing", 3, 1) => 305.134765625,
        ("SeedVR2Preprocess", 1, 1) => 178.8609375,
        ("SeedVR2TemporalMerge", 2, 1) => 174.123046875,
        ("SetLatentNoiseMask", 2, 1) => 165.134375,
        ("StableCascade_EmptyLatentImage", 4, 2) => 295.5376953125,
        ("StableCascade_StageB_Conditioning", 2, 1) => 222.0640625,
        ("StableCascade_StageC_VAEEncode", 3, 2) => 312.415625,
        ("StableCascade_SuperResolutionControlnet", 2, 3) => 277.6333984375,
        ("StableZero123_Conditioning_Batched", 10, 3) => 270.7095703125,
        ("StartLoop", 4, 5) => 349.177734375,
        ("TrainLoraNode", 21, 3) => 281.64453125,
        ("Trellis2Conditioning", 2, 2) => 167.548828125,
        ("Trellis2ShapeStage", 3, 3) => 147.3814453125,
        ("Trellis2TextureStage", 3, 3) => 152.197265625,
        ("TripoSplatConditioning", 3, 3) => 167.2330078125,
        ("USOStyleReference", 3, 1) => 143.4375,
        ("VAEDecodeAudio", 2, 1) => 150.6763671875,
        ("VAEEncodeAudio", 2, 1) => 150.6763671875,
        ("VOIDQuadmaskPreprocess", 2, 1) => 279.35703125,
        ("VOIDWarpedNoiseSource", 1, 1) => 210.1353515625,
        ("VaeDecodeShapeTrellis", 2, 2) => 178.0953125,
        ("VaeDecodeTextureTrellis", 3, 1) => 178.0953125,
        ("WanAnimate2ToVideo", 18, 6) => 346.458984375,
        ("WanContextWindowsManual", 10, 1) => 299.9609375,
        ("WanDancerPadKeyframes", 4, 3) => 273.3208984375,
        ("WanDancerPadKeyframesList", 4, 3) => 296.597265625,
        ("WanMoveConcatTrack", 2, 1) => 161.6412109375,
        ("WanMoveTracksFromCoords", 2, 2) => 175.6412109375,
        ("WanSCAILToVideo", 19, 4) => 344.02734375,
        ("WanSoundImageToVideoExtend", 8, 3) => 297.6158203125,
        ("WanUni3CControlnetApply", 7, 1) => 281.4693359375,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_rows_and_upload_button_only_change_initial_size() {
        for (class, module, inputs, outputs, size) in [
            (
                "ImageInvert",
                "nodes",
                json!({"image":["IMAGE"]}),
                json!(["IMAGE"]),
                [140, 26],
            ),
            (
                "GetImageSize",
                "comfy_extras.nodes_images",
                json!({"image":["IMAGE"]}),
                json!(["INT", "INT", "INT"]),
                [140, 66],
            ),
            (
                "LoadImage",
                "nodes",
                json!({"image":[[],{"image_upload":true}]}),
                json!(["IMAGE", "MASK"]),
                [270, 102],
            ),
            (
                "ImageScaleBy",
                "nodes",
                json!({"image":["IMAGE"],"upscale_method":[["bicubic"]],"scale_by":["FLOAT"]}),
                json!(["IMAGE"]),
                [270, 82],
            ),
        ] {
            let meta =
                json!({"python_module":module, "input":{"required":inputs}, "output":outputs});
            let mut node = crate::prompt::create(class, &meta, [12., 34.]);
            let mut expected = node.clone();
            expected["size"] = json!(size);
            fit_search_node(&mut node, &meta);
            assert_eq!(node, expected, "{class}");
        }
    }

    #[test]
    fn seed_control_occupies_a_row_without_an_input_socket() {
        let meta = json!({
            "python_module":"nodes", "output":["LATENT"],
            "input":{"required":{
                "model":["MODEL"],"positive":["CONDITIONING"],"negative":["CONDITIONING"],
                "latent_image":["LATENT"],"seed":["INT",{"control_after_generate":true}],
                "steps":["INT"],"cfg":["FLOAT"],"sampler_name":[["euler"]],
                "scheduler":[["normal"]],"denoise":["FLOAT"]
            }}
        });
        let mut node = crate::prompt::create("KSampler", &meta, [0., 0.]);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([270, 262]));
    }

    #[test]
    fn custom_or_changed_layout_keeps_creator_size() {
        let mut meta = json!({"python_module":"nodes_custom", "input":{"required":{"image":["IMAGE"]}}, "output":["IMAGE"]});
        let mut node = crate::prompt::create("ImageInvert", &meta, [0., 0.]);
        node["size"] = json!([370, 150]);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([370, 150]));
        meta["python_module"] = json!("nodes");
        node["inputs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"MASK"}));
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([370, 150]));
    }

    #[test]
    fn hidden_branch_names_do_not_add_a_widget_row() {
        let mut node = crate::prompt::create(branch::CLASS, &branch::META, [0., 0.]);
        node["size"] = json!([999, 999]);
        fit_search_node(&mut node, &branch::META);
        assert_eq!(node["size"], json!([270, 78]));
    }

    #[test]
    fn forced_curve_is_a_socket_even_when_curve_editor_has_a_widget() {
        let mut meta = json!({
            "python_module": "comfy_extras.nodes_curve",
            "input":{"required":{"curve":["CURVE", {"forceInput":true}]}},
            "output":["IMAGE"]
        });
        let mut node = crate::prompt::create("CurveEditor", &meta, [0., 0.]);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([140, 26]));
        meta["input"]["required"]["curve"][1]["forceInput"] = json!(false);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([270, 58]));
    }

    #[test]
    fn text_rows_keep_their_own_minimum_and_labels_can_widen_a_node() {
        // 单行文本不应套用多行高度。多行编辑区的 200 最小值在所有
        // 控件加总之后再取，两个编辑器不能各自单独抬高到 200。
        let meta = json!({
            "python_module": "comfy_extras.nodes_string",
            "input":{"required":{
                "string":["STRING",{"multiline":true}],
                "regex_pattern":["STRING",{"multiline":true}],
                "case_insensitive":["BOOLEAN"],
                "multiline":["BOOLEAN"],
                "dotall":["BOOLEAN"]
            }},
            "output":["BOOLEAN"]
        });
        let mut node = crate::prompt::create("RegexMatch", &meta, [0., 0.]);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([400, 214]));

        let meta = json!({
            "python_module":"comfy_extras.nodes_upscale_model",
            "input":{"required":{"upscale_model":["UPSCALE_MODEL"],"image":["IMAGE"]}},
            "output":["IMAGE"]
        });
        let mut node = crate::prompt::create("ImageUpscaleWithModel", &meta, [0., 0.]);
        fit_search_node(&mut node, &meta);
        assert_eq!(node["size"], json!([151.9, 46]));
    }

    /// 只用隔离服务生成的目录和尺寸记录。快照可含本机文件名，不嵌入二进制，
    /// 不输出节点内容，也不要求常规测试具备后端或浏览器。
    #[test]
    #[ignore = "由 BETTER_CUI_SEARCH_SIZES_DIR 提供 sizes.json 和 rank.json"]
    fn search_sizes_reference() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("BETTER_CUI_SEARCH_SIZES_DIR")?);
        let read = |name: &str| -> anyhow::Result<Value> {
            Ok(serde_json::from_slice(&std::fs::read(dir.join(name))?)?)
        };
        let rank = read("rank.json")?;
        let sizes = read("sizes.json")?;
        let mut checked = 0;
        let mut ranked = 0;
        let mut mismatches = vec![];
        let mut nodes = vec![];
        for (class, meta) in rank["catalog"].as_object().unwrap() {
            let mut node = crate::prompt::create(class, meta, [0., 0.]);
            fit_search_node(&mut node, meta);
            if node["size"] != sizes[class] {
                mismatches.push(format!("{class}: {} != {}", node["size"], sizes[class]));
            }
            node["id"] = json!(checked + 1);
            checked += 1;
            if !rank["sizes"][class].is_null() {
                assert_eq!(node["size"], rank["sizes"][class], "{class}");
                ranked += 1;
            }
            nodes.push(node);
        }
        // 用生成的节点构造真实几何，检查可见端口仍落在各自的节点内部。
        // 这里有意保留 Rust 为多行编辑器增加的显示高度，不回写 size。
        let graph = json!({"nodes":nodes,"links":[]});
        let layout = crate::canvas::Geometry::new(&graph, &rank["catalog"], &[]);
        let mut sockets = 0;
        let mut near_bottom = vec![];
        for (index, node) in nodes.iter().enumerate() {
            let class = text(&node["type"]);
            let rect = layout.rects[index];
            for (out, name) in [(false, "inputs"), (true, "outputs")] {
                for (i, port) in node[name].as_array().unwrap().iter().enumerate() {
                    if let Some(at) = layout.socket_position(index, out, i) {
                        sockets += 1;
                        assert!(rect.contains(at), "{class} {name} {i} {at:?} {rect:?}");
                        if port["widget"].is_object() && rect.bottom() - at.y < 10. {
                            near_bottom.push((class, i, rect.bottom() - at.y));
                        }
                    }
                }
            }
        }
        // 控件插口中心与正文底边至少相距半行，否则点击末行时容易
        // 命中画布。仅核对位置，不用容易受隐藏控件影响的固定端口总数。
        assert!(near_bottom.is_empty(), "末行控件空间不足 {near_bottom:?}");
        assert!(sockets > checked, "未找到足够的可见插口");
        println!("search_sizes_reference sockets={sockets}");
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
        assert_eq!(checked, 698);
        assert_eq!(sizes.as_object().unwrap().len(), checked);
        assert_eq!(ranked, 26);
        println!("search_sizes_reference checked={checked} ranked={ranked}");
        Ok(())
    }
}
