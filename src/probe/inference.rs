//! 验证采样期间的实际窗口。只提交编译时内置的测试图，固定回环地址，
//! 仅 checkpoint 模式允许显式指定隔离服务目录里的单个权重文件名。
use crate::{app::App, backend::Event, gallery::Gallery, graph};
use anyhow::{Context, Result, ensure};
use egui::{ClippedPrimitive, TextureId, epaint::Primitive};
use serde_json::Value as V;

#[cfg(all(windows, feature = "metrics"))]
mod pixels;

pub const SERVER: &str = "http://127.0.0.1:18190";
pub const GRAPH: &str = include_str!("../../scripts/compat/inference.json");

#[derive(Default)]
pub struct Inference {
    #[cfg(all(windows, feature = "metrics"))]
    live_pixels: pixels::Check,
    #[cfg(all(windows, feature = "metrics"))]
    result_pixels: pixels::Check,
    #[cfg(all(windows, feature = "metrics"))]
    verifier: pixels::Worker,
    #[cfg(all(windows, feature = "metrics"))]
    latency: super::preview_latency::Samples,
    pub(crate) on_demand: bool,
    /// 仅按需小模型对照允许停用同步显存查询，日志不能计作显存证据。
    pub(crate) latency_only: bool,
    cuda: bool,
    paired: bool,
    checkpoint: bool,
    megapixel: bool,
    exposed: bool,
    nested: bool,
    received: usize,
    tagged: usize,
    // 进度消息与预览分开计数。首步和末步都不展示估时。
    counted_steps: u8,
    // 保存最后一条非空计数，另记后端是否撤下进度，便于同一轮对照实际采样步数。
    last_overall: Option<crate::backend::overall::Snapshot>,
    overall_cleared: bool,
    estimates: usize,
    resolution: [usize; 2],
    progress: f32,
    bar_visible: bool,
    bar_frames: usize,
    // 两个数字分别记录提交到光栅器、窗口 present 成功的最新采样序号。
    drawn: usize,
    #[cfg(all(windows, feature = "metrics"))]
    last: usize,
    shown: usize,
    final_image: bool,
    presented_result: bool,
    during_run: usize,
    // 只记第一次入队的编号。回传分支有自己的任务，不能覆盖生成原件的来源。
    pub(crate) first_job: Option<String>,
    ended: bool,
    failed: bool,
}

/// 两套内置图使用相同的采样链。深层用例再把采样器封装一层，
/// 让实时预览与最终图片具有不同深度，种子和设备报告都留在根图。
pub(crate) fn pack_sample(doc: &V, deep: bool) -> Result<V> {
    use serde_json::json;
    let (mut packed, indices) = crate::subgraph::pack(doc, None, &[2, 3, 4], &Default::default())?;
    let host = &mut packed["nodes"][indices[0]];
    ensure!(
        host["id"] == if deep { 11 } else { 7 },
        "采样示例的实例编号已改变"
    );
    host["title"] = json!("子图 · 采样与解码");
    host["size"] = if deep {
        json!([420, 790])
    } else {
        json!([415, 650])
    };
    host["pos"] = if deep {
        json!([670, 0])
    } else {
        json!([375, 0])
    };
    if deep {
        let report = packed["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == 6)
            .context("缺少设备报告")?;
        report["pos"] = json!([1140, 465]);
        let sampler = graph::list(&graph::graph(&packed, Some(0))["nodes"])
            .iter()
            .position(|n| n["id"] == 3)
            .context("缺少内层采样器")?;
        (packed, _) = crate::subgraph::pack(&packed, Some(0), &[sampler], &Default::default())?;
        let host = &packed["nodes"][indices[0]];
        ensure!(
            crate::exposures::paths(host, graph::subgraphs(&packed), "11") == ["11:12:3", "11:5"],
            "嵌套预览未映射到正确来源"
        );
    }
    Ok(packed)
}

/// 配对脚本向临时后端注册一次性节点名。两个类必须来自同一轮，
/// 避免端口上碰巧有普通 ComfyUI 时触发真实图库查询。
fn paired_doc(catalog: &V, nonce: &str) -> Result<V> {
    ensure!(
        nonce.len() == 32 && nonce.bytes().all(|c| c.is_ascii_hexdigit()),
        "缺少配对标识"
    );
    let module = format!("custom_nodes.paired_gallery_{nonce}");
    ensure!(
        ["DanbooruGalleryNode", "ShowText|pysssss"]
            .iter()
            .all(|key| catalog[*key]["python_module"] == module),
        "配对服务已变化"
    );
    // 禁止把用户路径、工作流或提示词拼进诊断提交。导入后按正式编译器回读一次，
    // 只有展示标题允许有差异。真实入队后的历史由 Python 再独立核对。
    let api: V = serde_json::from_str(include_str!("../../scripts/compat/paired_anima.json"))?;
    let doc = crate::api_import::restore(&api, catalog)?;
    let mut compiled = crate::prompt::compile(&doc, catalog)?;
    for node in compiled
        .as_object_mut()
        .context("未导出执行图")?
        .values_mut()
    {
        node.as_object_mut()
            .context("执行节点无效")?
            .remove("_meta");
    }
    ensure!(compiled == api, "脱敏图库回读不符");
    Ok(doc)
}

pub fn begin(device: &str) -> Result<App> {
    if device == "paired-anima" {
        let nonce = std::env::var("BETTER_CUI_GALLERY_NONCE")
            .context("请使用 board_real.py --paired --window")?;
        let server = "http://127.0.0.1:18226";
        let doc = paired_doc(&crate::backend::catalog(server)?, &nonce)?;
        let mut app = App::new(doc, None, server.into());
        app.inference = Some(Inference {
            paired: true,
            cuda: true,
            ..Default::default()
        });
        return Ok(app);
    }
    ensure!(
        matches!(
            device,
            "cpu"
                | "cuda"
                | "cuda-subgraph"
                | "cuda-nested"
                | "checkpoint"
                | "checkpoint-subgraph"
                | "checkpoint-1024"
        ),
        "请选择 cpu、cuda、cuda-subgraph、cuda-nested、checkpoint、checkpoint-subgraph、checkpoint-1024 或 paired-anima"
    );
    let checkpoint = device.starts_with("checkpoint");
    let megapixel = device == "checkpoint-1024";
    let mut doc = graph::parse(if checkpoint {
        include_str!("../../scripts/compat/checkpoint.json")
    } else {
        GRAPH
    })?;
    if checkpoint {
        let name =
            std::env::var("BETTER_CUI_TEST_CHECKPOINT").context("须显式选择隔离测试权重文件名")?;
        ensure!(
            !name.contains(['/', '\\', ':']) && name.ends_with(".safetensors"),
            "仅接受 safetensors 文件名"
        );
        let catalog = crate::backend::catalog(SERVER)?;
        ensure!(
            catalog["BCUI_TrackCheckpoint"]["python_module"]
                == "custom_nodes.better_checkpoint_fixture"
                && catalog[crate::rgseed::CLASS]["python_module"]
                    == "custom_nodes.better_rg_fixture"
                && graph::list(
                    &catalog["CheckpointLoaderSimple"]["input"]["required"]["ckpt_name"][0]
                )
                .iter()
                .any(|v| v == &name),
            "隔离目录或测试节点不符"
        );
        doc["nodes"][0]["widgets_values"][0] = V::String(name);
    }
    // 固定的正方形 SDXL 样本单独校验，避免误读另一轮 512×384 的结果。
    if megapixel {
        ensure!(
            doc["nodes"][1]["type"] == "EmptyLatentImage",
            "测试图缺少初始潜变量"
        );
        doc["nodes"][1]["widgets_values"] = serde_json::json!([1024, 1024, 1]);
    }
    let nested = megapixel || matches!(device, "cuda-nested" | "checkpoint-subgraph");
    let exposed = device == "cuda-subgraph" || nested;
    if exposed {
        if nested && !checkpoint {
            // 模拟删除过节点的工作流，留出 7..10 的编号间隙。两套图
            // 使用相同路径，也验证原版与 Rust 不会重用已删除节点的 ID。
            doc["last_node_id"] = V::from(10);
        }
        doc = pack_sample(&doc, nested)?;
        if nested {
            // 保留本轮独立打包的图供原版浏览器回读，只写入隔离测试目录。
            let path = std::path::Path::new(if megapixel {
                "target/checkpoint-1024-workflow.json"
            } else if checkpoint {
                "target/checkpoint-subgraph-workflow.json"
            } else {
                "target/tiny-cuda-nested-workflow.json"
            });
            ensure!(!path.exists(), "请先移走旧的嵌套诊断工作流");
            graph::save(&doc, path)?;
        }
    }
    let mut app = App::new(doc, None, SERVER.into());
    app.inference = Some(Inference {
        cuda: device != "cpu",
        exposed,
        nested,
        checkpoint,
        megapixel,
        ..Default::default()
    });
    Ok(app)
}

impl Inference {
    pub(crate) fn camera_time(&self, elapsed: f32) -> f32 {
        if self.paired || self.on_demand {
            0.
        } else {
            elapsed
        }
    }
    fn steps(&self) -> u8 {
        if self.paired { 3 } else { 8 }
    }
    fn sampler(&self) -> &'static str {
        match (self.exposed, self.nested) {
            (true, true) => "11:12:3",
            (true, false) => "7:3",
            _ if self.paired => "7",
            _ => "3",
        }
    }
    fn output(&self) -> &'static str {
        match (self.exposed, self.nested) {
            (true, true) => "11:5",
            (true, false) => "7:5",
            _ if self.paired => "10",
            _ => "5",
        }
    }
    // 低显存模式下的首次加载可能超过 90 秒。最终帧到达后还要经历一次实际窗口提交。
    pub fn deadline(&self) -> f32 {
        // 慢盘冷启动实测超过 900 秒。仅延长独立诊断窗口，普通队列保持原有时限。
        if self.checkpoint || self.paired {
            2400.
        } else {
            90.
        }
    }
    pub fn pending_frame(&self) -> bool {
        // 最后一步之后 VAE 仍可能失败，此时永远等不到成图，不必耗完整个冷启动时限。
        self.ended
            && !self.failed
            && self.received == usize::from(self.steps())
            && !self.presented_result
    }
    /// 只计入已归属本次提交的消息。后端历史里可能仍有旧图，不能据此通过验收。
    pub fn observe(&mut self, event: &Event) {
        match event {
            Event::Queued(id) => {
                self.first_job.get_or_insert_with(|| id.clone());
            }
            Event::Overall(Some(value)) => {
                self.last_overall = Some(*value);
                self.overall_cleared = false;
            }
            Event::Overall(None) => self.overall_cleared = true,
            Event::Finished(_) => self.ended = true,
            Event::Error(_) => {
                self.failed = true;
                self.ended = true;
            }
            Event::Progress(id, value, counts) if id == self.sampler() => {
                if let Some(step) = counts
                    && step.total == u32::from(self.steps())
                    && (1..=step.total).contains(&step.value)
                {
                    self.counted_steps |= 1 << (step.value - 1);
                    self.estimates += usize::from(step.remaining.is_some());
                }
                self.progress = self.progress.max(*value)
            }
            Event::Live(id, image, tagged) if id == self.sampler() => {
                // 后端按 --preview-size 放大 JPEG。不能把潜空间尺寸当作传输图片尺寸。
                #[cfg(all(windows, feature = "metrics"))]
                {
                    self.latency.observe(image);
                    self.live_pixels.received(&image.image);
                }
                self.resolution = image.image.resolution();
                self.received += 1;
                self.tagged += usize::from(*tagged);
            }
            #[cfg(all(windows, feature = "metrics"))]
            Event::Output(id, image, _, _) if id == self.output() => {
                self.result_pixels.received(image)
            }
            _ => {}
        }
    }

    /// 收到图片并不等于已绘制。检查最终裁剪后的纹理网格，避免窗口在其他面板上也通过。
    pub fn meshes(&mut self, jobs: &[ClippedPrimitive], gallery: &Gallery) {
        let visible = |texture: TextureId| {
            jobs.iter().find_map(|job| {
                let Primitive::Mesh(mesh) = &job.primitive else {
                    return None;
                };
                if mesh.texture_id != texture || mesh.indices.is_empty() {
                    return None;
                }
                let bounds = mesh.calc_bounds();
                job.clip_rect
                    .intersects(bounds)
                    .then_some((bounds, job.clip_rect))
            })
        };
        let shown = |id: &str| {
            gallery
                .nodes
                .get(id)
                .and_then(|f| f.first())
                .and_then(|f| visible(f.thumb.id()))
        };
        let live = shown(self.sampler());
        let final_area = shown(self.output());
        #[cfg(all(windows, feature = "metrics"))]
        {
            self.live_pixels.visible(live);
            self.result_pixels.visible(final_area);
        }
        // 独立窗口始终停在根图。只计入采样中的可见色条顶点，完成后
        // 遗留的图库纹理或单纯收到 WebSocket 进度不会被算作绘制。
        self.bar_visible = self.exposed && self.first_job.is_some() && !self.ended && self.progress > 0. && jobs.iter().any(|job| {
            matches!(&job.primitive, Primitive::Mesh(m) if m.vertices.iter().any(|v| v.color == crate::canvas::EXECUTION_FILL && job.clip_rect.contains(v.pos)))
        });
        if live.is_some() {
            self.drawn = self.received;
        }
        self.final_image = final_area.is_some() && (!self.exposed || live.is_some());
    }

    /// 双层子图可能显示来源标签。只能排除同一路径在本帧实际绘制的标签。
    #[cfg(all(windows, feature = "metrics"))]
    pub fn source_badges(&mut self, badges: &std::collections::HashMap<String, egui::Rect>) {
        self.live_pixels.badge = badges.get(self.sampler()).copied();
        self.result_pixels.badge = badges.get(self.output()).copied();
    }

    /// 此时窗口仍由 CPU 持有。提交后可能拿到另一块底图，无法再校验本帧。
    #[cfg(all(windows, feature = "metrics"))]
    pub fn inspect_buffer(&mut self, dpi: f32, width: usize, buffer: &[[u8; 4]]) {
        self.live_pixels.inspect(dpi, width, buffer);
        self.result_pixels.inspect(dpi, width, buffer);
    }

    #[cfg(all(test, windows, feature = "metrics"))]
    pub(crate) fn nested_fixture() -> Self {
        Self {
            exposed: true,
            nested: true,
            checkpoint: true,
            megapixel: true,
            ..Self::default()
        }
    }
    #[cfg(all(test, windows, feature = "metrics"))]
    pub(crate) fn checked_images(&self) -> (usize, usize) {
        let report = self.verifier.flush().expect("推理像素校验未通过");
        (report.live.frames, report.result.frames)
    }

    /// 仅在窗口缓冲提交成功、DXGI 已完成本帧采样后调用。
    #[cfg(all(windows, feature = "metrics"))]
    pub fn presented(&mut self, submitted: std::time::Instant) -> Result<()> {
        self.live_pixels
            .presented(&mut self.verifier, pixels::Kind::Live)
            .context("实时预览")?;
        self.result_pixels
            .presented(&mut self.verifier, pixels::Kind::Final)
            .context("成图缩略图")?;
        self.during_run += usize::from(self.first_job.is_some() && !self.ended);
        if self.last != self.drawn {
            self.latency.submitted(submitted);
            self.last = self.drawn;
            self.shown += 1;
        }
        self.bar_frames += usize::from(self.bar_visible);
        self.presented_result |= self.final_image;
        Ok(())
    }

    pub fn verify(&self, gallery: &Gallery, status: &str) -> Result<()> {
        // 先排空后台校验，包括成图及最后一个预览，避免任务结束早于像素错误反馈。
        #[cfg(all(windows, feature = "metrics"))]
        let report = self.verifier.flush().context("推理窗口像素核对")?;
        #[cfg(all(windows, feature = "metrics"))]
        self.latency
            .report(self.received, self.shown, self.on_demand)?;
        println!(
            "sampling_frames={} received={} metadata={} presented_previews={} progress={} final_visible={}",
            self.during_run,
            self.received,
            self.tagged,
            self.shown,
            self.progress,
            self.presented_result
        );
        ensure!(
            self.ended && !self.failed && self.first_job.is_some() && self.during_run > 0,
            "采样未完成 · {status}"
        );
        println!(
            "numbered_steps={} node_estimates={}",
            self.counted_steps.count_ones(),
            self.estimates
        );
        if let Some(v) = self.last_overall {
            println!(
                "overall={}/{} overall_cleared={}",
                v.done, v.total, self.overall_cleared
            );
        }
        let [w, h] = self.resolution;
        println!("preview_size={w}x{h}");
        if self.exposed {
            println!(
                "exposed_parent={} live={} final={} both_presented={} progress_frames={}",
                if self.nested { 11 } else { 7 },
                self.sampler(),
                self.output(),
                self.presented_result,
                self.bar_frames
            );
            if self.nested {
                ensure!(self.bar_frames > 0, "嵌套采样期间未显示父节点进度");
            }
        }
        ensure!(
            w > 0
                && h > 0
                && if self.megapixel || self.paired {
                    w == h
                } else {
                    w * 3 == h * 4
                },
            "预览宽高比不符"
        );
        if self.paired {
            // 此图没有插入设备报告节点，服务设备由启动脚本核对。
            ensure!(gallery.text.get("12").is_some_and(|text| text.trim() ==
                "landscape, blue sky, white clouds, green meadow, distant hills, daytime, no humans"),
                "ShowText 未收到合成风景标签");
            ensure!(
                self.counted_steps.count_ones() == u32::from(self.steps()),
                "未收到全部采样步骤"
            );
            println!("paired_show_text=match");
        } else {
            self.verify_device(gallery, status)?;
        }
        let steps = usize::from(self.steps());
        ensure!(
            self.received == steps
                && self.tagged == steps
                && self.shown >= 2
                && self.progress == 1.,
            "未覆盖完整的采样预览协议"
        );
        let frame = gallery
            .nodes
            .get(self.output())
            .and_then(|frames| frames.first())
            .and_then(|f| f.original.as_ref())
            .context("缺少解码结果")?;
        ensure!(
            self.presented_result
                && frame.size
                    == if self.megapixel {
                        [1024, 1024]
                    } else if self.paired {
                        [256, 256]
                    } else if self.checkpoint {
                        [512, 384]
                    } else {
                        [256, 192]
                    },
            "最终图片未显示或尺寸不符"
        );
        #[cfg(all(windows, feature = "metrics"))]
        {
            self.verifier.timings(&report);
            let live = report.live;
            let result = report.result;
            ensure!(
                live.frames == self.shown && result.frames == 1,
                "窗口像素与提交的预览帧数不符"
            );
            println!(
                "preview_window_pixels exact_rgb=true live_frames={} live_pixels={} final_frames={} final_pixels={} badge_excluded={}",
                live.frames,
                live.pixels,
                result.frames,
                result.pixels,
                live.excluded + result.excluded
            );
        }
        if self.nested && !self.checkpoint {
            frame.save(std::path::Path::new("target/tiny-cuda-nested-result.png"))?;
        } else if self.checkpoint {
            frame.save(std::path::Path::new(if self.megapixel {
                "target/checkpoint-1024-result.png"
            } else if self.exposed {
                "target/checkpoint-subgraph-result.png"
            } else {
                "target/checkpoint-result.png"
            }))?;
        }
        Ok(())
    }
}

#[test]
fn last_step_failure_does_not_wait_for_nonexistent_image() {
    let mut probe = Inference {
        received: 8,
        ..Default::default()
    };
    probe.observe(&Event::Error("decoder failed".into()));
    assert!(!probe.pending_frame());
    assert!(probe.verify(&Gallery::default(), "failed").is_err());
}

impl Inference {
    fn verify_device(&self, gallery: &Gallery, status: &str) -> Result<()> {
        let raw = gallery
            .text
            .get("6")
            .with_context(|| format!("未收到后端设备记录 · {status}"))?;
        let data: V = serde_json::from_str(raw)?;
        let device = if self.cuda { "cuda" } else { "cpu" };
        let matches = |k: &str| graph::text(&data[k]).split(':').next() == Some(device);
        println!("backend={data}");
        ensure!(
            matches("device")
                && matches("unet_device")
                && matches("decoder_device")
                // 显存不足时 CFG 正负分支分开前向，但采样事件仍必须恰好 8 个。
                && data["unet"].as_u64().is_some_and(|n| n==8 || self.checkpoint && (9..=16).contains(&n))
                && data["decoder"] == 1
                && data["cuda_allocated"]
                    .as_u64()
                    .is_some_and(|n| (n > 0) == self.cuda),
            "推理设备或前向计算次数不符"
        );
        Ok(())
    }
}

#[test]
fn paired_probe_requires_matching_modules_and_three_steps() {
    use serde_json::json;
    let nonce = "a".repeat(32);
    let mixed = json!({"DanbooruGalleryNode":{"python_module":format!("custom_nodes.paired_gallery_{nonce}")},
                       "ShowText|pysssss":{"python_module":"custom_nodes.other"}});
    assert!(
        paired_doc(&mixed, &nonce)
            .unwrap_err()
            .to_string()
            .contains("服务已变化")
    );
    assert!(paired_doc(&mixed, "").is_err());
    let mut run = Inference {
        paired: true,
        ended: true,
        received: 3,
        ..Default::default()
    };
    assert!(run.pending_frame());
    assert_eq!(run.camera_time(1.5), 0.);
    assert_eq!(Inference::default().camera_time(1.5), 1.5);
    assert_eq!((run.sampler(), run.output()), ("7", "10"));
    run.presented_result = true;
    assert!(!run.pending_frame());
}
