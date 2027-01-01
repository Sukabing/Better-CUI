//! Better-CUI 桌面入口。只有主动运行、示例测试或 --queue-probe 会把文档交给后端。
mod api_import;
mod app;
mod autogrow;
mod backend;
mod batch_io;
mod blit;
mod board;
mod boxes;
mod canvas;
mod clipboard;
mod compat;
mod controls;
mod director;
mod dynamic;
mod dynamic_prompt;
mod exposures;
mod extensions;
mod filename;
mod finder;
mod gallery;
mod graph;
mod h3;
mod impact;
mod issues;
mod jobs;
mod kj;
mod layout;
mod loop_video;
mod mask;
mod media;
#[cfg(all(windows, feature = "metrics"))]
mod metrics;
mod migrate;
mod mmaudio;
mod models;
mod moss;
mod multiline;
mod native;
mod notes;
mod notification;
mod primitive;
mod probe;
mod prompt;
mod relink;
mod rgseed;
mod route_view;
mod routes;
mod saved_widgets;
mod subgraph;
mod switches;
mod tag_combiner;
mod upload;
mod vhs;
mod video_edit;
mod video_sr;

use anyhow::{Context, Result, ensure};
use graph::{list, subgraphs};
use std::path::{Path, PathBuf};
const MASK: &str = include_str!("../examples/mask.json");
const VIDEO: &str = include_str!("../examples/video.json");
const BATCH: &str = include_str!("../examples/batch.json");
const COMPARE: &str = include_str!("../examples/image-compare.json");
const SAMPLE: &str = include_str!("../examples/gradient.json");

fn valid_server(base: &str) -> bool {
    // URL 解析器会容忍多余斜杠、反斜杠和换行。原始地址同时供多个网络库
    // 使用，先排除可能被解释成不同主机的写法，禁止在地址里保存认证信息。
    let Some(rest) = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !base.contains('\\')
        && !base.chars().any(|c| c.is_whitespace() || c.is_control())
        && url::Url::parse(base).is_ok_and(|url| {
            url.host().is_some()
                && url.port() != Some(0)
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
}
fn main() -> Result<()> {
    backend::transport::configure()?;
    let mut args = std::env::args().skip(1).peekable();
    // 仅供配对图库子进程。端口 0 表示只抽取已有列表，不提供任意地址入口。
    if args.peek().is_some_and(|s| s == "--gallery-draw") {
        args.next();
        let port = args.next().context("缺少图库端口")?.parse::<u16>()?;
        ensure!(args.next().is_none(), "图库抽取只接受端口号");
        return board::worker::serve(port);
    }
    // 文件名指后端输出根目录下的相对路径。自始至终离线，仅创建一个新工作流。
    if args.peek().is_some_and(|s| s == "--join-clips") {
        args.next();
        ensure!(
            args.next().as_deref() == Some("--catalog"),
            "请指定 --catalog 节点快照"
        );
        let catalog = compat::read_catalog(Path::new(&args.next().context("缺少节点快照")?))?;
        ensure!(
            args.next().as_deref() == Some("--write-copy"),
            "请指定 --write-copy 新工作流路径"
        );
        let out = PathBuf::from(args.next().context("缺少新文件名")?);
        let paths: Vec<_> = args.collect();
        let doc = app::segments::build(&paths, &catalog)?;
        graph::write_new_json(&out, &doc)?;
        println!("join_clips segments={} submitted=0", paths.len());
        return Ok(());
    }
    // 路径按位置传给 FFmpeg，不解释为命令行参数。默认要求时长匹配。
    if args.peek().is_some_and(|s| s == "--mux") {
        args.next();
        let video = PathBuf::from(args.next().context("缺少视频")?);
        let audio = PathBuf::from(args.next().context("缺少音轨")?);
        let out = PathBuf::from(args.next().context("请指定新的 MP4 文件")?);
        let mut options = media::mux::Options::default();
        let mut measure = false;
        for flag in args {
            match flag.as_str() {
                "--keep-original-audio" => options.keep_original = true,
                "--fit-audio" => options.fit_audio = true,
                "--measure" => measure = true,
                _ => anyhow::bail!("混流参数无效"),
            }
        }
        media::mux::write(&video, &audio, &out, options, measure)?;
        println!("mux video=copy audio=aac submitted=0");
        return Ok(());
    }
    // 独立离线入口不接受 --server 或运行指令。输出只允许创建新文件，
    // 旧版图库的历史值和音频备份会随副本一起分享。
    if args.peek().is_some_and(|s| s == "--compat-copy") {
        args.next();
        let path = PathBuf::from(args.next().context("缺少原始工作流")?);
        ensure!(
            args.next().as_deref() == Some("--catalog"),
            "请用 --catalog 指定本地节点目录"
        );
        let catalog = compat::read_catalog(Path::new(&args.next().context("缺少节点目录")?))?;
        let doc = graph::load(&path)?;
        let action = args.next();
        if action.as_deref() == Some("--write-copy") {
            let out = PathBuf::from(args.next().context("请指定新的 JSON 路径")?);
            ensure!(args.next().is_none(), "兼容副本不接受其它操作");
            let plan = app::recovery::prepare(&doc, &catalog)?;
            graph::write_new_json(&out, &plan.doc)?;
            println!("compat_copy created=1 submitted=0");
            return Ok(());
        }
        let mut app = app::App::new(doc, Some(path), String::new());
        app.use_snapshot(catalog)?;
        app.offer_recovery();
        let mut cpu = native::Cpu::new();
        if let Some(action) = action {
            if action == "--probe" {
                ensure!(
                    args.next().as_deref() == Some("--hidden") && args.next().is_none(),
                    "兼容副本测量仅支持 --probe --hidden"
                );
                // 复用正式窗口的绘制和采样路径。没有有效方案时不能把报错页算为验收。
                app.check_recovery_preview()?;
                return native::stress_probe(cpu, app, true);
            }
            ensure!(
                action == "--render",
                "仅支持 --render、--write-copy 或 --probe --hidden"
            );
            let out = PathBuf::from(args.next().context("请指定新的 PNG 路径")?);
            ensure!(
                !out.exists()
                    && out
                        .extension()
                        .is_some_and(|v| v.eq_ignore_ascii_case("png"))
                    && args.next().is_none(),
                "请指定新的 PNG 路径"
            );
            cpu.snapshot(&mut app, Some(&out))?;
            return Ok(());
        }
        return native::run(cpu, app, false);
    }
    if matches!(
        args.peek().map(String::as_str),
        Some("--preview-probe-hidden" | "--preview-probe-visible")
    ) {
        let visible = args.next().as_deref() == Some("--preview-probe-visible");
        ensure!(
            args.next().is_none() && cfg!(all(windows, feature = "metrics")),
            "预览测量仅支持 Windows metrics 构建，不接受其他参数"
        );
        return native::preview_probe(visible);
    }
    if args.peek().is_some_and(|s| s == "--embedded-probe-hidden") {
        args.next();
        let image = args.next().context("缺少媒体文件")?;
        let catalog = args.next().context("缺少本地节点目录")?;
        let execution = args.next_if(|s| s == "--execution").is_some();
        let software = !execution && args.next_if(|s| s == "--allow-software-decoder").is_some();
        ensure!(
            args.next().is_none() && cfg!(all(windows, feature = "metrics")),
            "媒体回放仅支持 Windows metrics 构建与本地媒体和节点目录"
        );
        return native::embedded_probe(Path::new(&image), Path::new(&catalog), software, execution);
    }
    if args.peek().is_some_and(|s| s == "--video-probe-hidden") {
        args.next();
        let path = args.next().context("缺少视频文件")?;
        let full = args.next_if(|s| s == "--full").is_some();
        ensure!(
            args.next().is_none() && cfg!(all(windows, feature = "metrics")),
            "视频测量仅支持 Windows metrics 构建和单个视频文件"
        );
        return native::video_probe(Path::new(&path), full);
    }
    // 历史确认演示只用四条内存样例，禁止指定后端或在可交互窗口运行。
    if args.peek().is_some_and(|s| s == "--history-remove-probe") {
        args.next();
        let mut cpu = native::Cpu::new();
        let mut app = app::App::history_sample()?;
        if args.next_if(|a| a == "--hidden").is_some() {
            ensure!(
                args.next().is_none() && cfg!(all(windows, feature = "metrics")),
                "需要 Windows metrics 构建"
            );
            return native::stress_probe(cpu, app, true);
        }
        ensure!(
            args.next().as_deref() == Some("--render"),
            "请指定 --render 新文件.png 或 --hidden"
        );
        let path = PathBuf::from(args.next().context("缺少截图路径")?);
        ensure!(
            args.next().is_none()
                && !path.exists()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            "请指定新的 .png 路径"
        );
        cpu.snapshot(&mut app, Some(&path))?;
        return app.verify_probe();
    }

    // 固定示例只发给 18189，拒绝用户文件及地址覆盖。
    if args.peek().is_some_and(|a| {
        matches!(a.as_str(), "--video-trim-probe" | "--video-crop-probe")
            || a == "--box-source-probe"
            || a == "--board-search-probe"
            || a == "--board-conversion-probe"
            || a == "--board-run-probe"
            || a == "--board-branch-probe"
    }) {
        let mode = args.next().unwrap();
        let convert = mode == "--board-conversion-probe";
        // 固定合成图中的 2 号预览。测量分支确认窗口时不接收任意文件或输出 ID。
        let branch = ["2".to_string()];
        let targets: Option<&[String]> = match mode.as_str() {
            "--board-run-probe" => Some(&[]),
            "--board-branch-probe" => Some(&branch),
            _ => None,
        };
        let hidden = args.peek().is_some_and(|a| a == "--hidden");
        if hidden {
            args.next();
            ensure!(args.peek().is_none(), "隐藏窗口测量不能同时导出截图");
        }
        let target = if let Some(flag) = args.next() {
            let path = PathBuf::from(args.next().context("需要截图路径")?);
            ensure!(
                flag == "--render"
                    && args.next().is_none()
                    && !path.exists()
                    && path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("png")),
                "示例测量仅支持 --render 新文件.png"
            );
            Some(path)
        } else {
            None
        };
        let mut cpu = native::Cpu::new();
        let boxes = mode == "--box-source-probe";
        let video = mode == "--video-trim-probe" || mode == "--video-crop-probe";
        let mut app = if video {
            app::App::video_edit_sample(&cpu.ctx, mode == "--video-crop-probe")?
        } else if boxes {
            app::App::box_source_sample(&cpu.ctx)?
        } else {
            app::App::board_sample(&cpu.ctx, convert, targets)?
        };
        if hidden && video {
            return native::video_edit_probe(cpu, app);
        }
        if hidden && boxes {
            return native::boxes_probe(cpu, app);
        }
        if hidden {
            return native::board_probe(cpu, app);
        }
        if let Some(path) = target {
            cpu.snapshot(&mut app, Some(&path))?;
            return app.verify_probe();
        }
        return native::run(cpu, app, true);
    }
    if args.peek().is_some_and(|a| a == "--branch-probe") {
        args.next();
        let mut app = app::App::branch_example()?;
        let mut cpu = native::Cpu::new();
        if let Some(flag) = args.next() {
            let path = PathBuf::from(args.next().context("需要截图路径")?);
            ensure!(
                flag == "--render"
                    && args.next().is_none()
                    && !path.exists()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
                "分支示例仅支持 --render 新文件.png"
            );
            app.branch_snapshot(&cpu.ctx)?;
            return cpu.snapshot(&mut app, Some(&path));
        }
        return native::run(cpu, app, true);
    }
    if args.peek().is_some_and(|a| a == "--inference-probe") {
        args.next();
        let device = args.next().context(
            "请指定 cpu、cuda、cuda-subgraph、cuda-nested、checkpoint、checkpoint-subgraph、checkpoint-1024 或 paired-anima",
        )?;
        // 只有内置双层 SDXL 图允许在隔离服务上回传原图。禁止传入文件、节点或服务地址。
        let mut on_demand = false;
        let mut latency_only = false;
        let (reuse, hidden) = match args.next() {
            Some(flag)
                if matches!(flag.as_str(), "--on-demand" | "--latency-only")
                    && matches!(device.as_str(), "cpu" | "cuda") =>
            {
                latency_only = flag == "--latency-only";
                on_demand = true;
                (false, true)
            }
            None => (false, false),
            Some(flag) if flag == "--reuse-input" && device == "checkpoint-1024" => (true, true),
            // 小模型回归可在后台跑，不改变手工检查时默认显示窗口的行为。
            Some(flag) if flag == "--hidden" && matches!(device.as_str(), "cpu" | "cuda") => {
                (false, true)
            }
            _ => anyhow::bail!(
                "仅 checkpoint-1024 可附加 --reuse-input，cpu 或 cuda 可附加 --hidden、--on-demand 或 --latency-only"
            ),
        };
        ensure!(args.next().is_none(), "推理测量不接受其他参数");
        ensure!(
            cfg!(all(windows, feature = "metrics")),
            "推理测量需要 Windows 和 --features metrics"
        );
        let mut app = probe::inference::begin(&device)?;
        if let Some(run) = &mut app.inference {
            run.on_demand = on_demand;
            run.latency_only = latency_only;
        }
        if reuse {
            app.begin_reuse_probe()?;
        }
        if hidden || matches!(device.as_str(), "checkpoint-1024" | "paired-anima") {
            return native::hidden_inference(app, &device);
        }
        return native::run(native::Cpu::new(), app, true);
    }
    // 显式选择服务和任务，仅读取结果。不导入、提交或修改历史工作流。
    if args.peek().is_some_and(|s| s == "--job-output") {
        args.next();
        let id = args.next().context("需要任务 ID")?;
        ensure!(
            args.next().as_deref() == Some("--server"),
            "请指定 --server 和后端地址"
        );
        let base = args
            .next()
            .context("需要服务地址")?
            .trim_end_matches('/')
            .to_owned();
        ensure!(
            valid_server(&base) && backend::valid_id(&id),
            "服务地址或任务编号无效"
        );
        let flag = args.next();
        let path = match flag.as_deref() {
            Some("--render") => {
                let path = PathBuf::from(args.next().context("需要 PNG 路径")?);
                ensure!(
                    !path.exists()
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("png")),
                    "请指定新 PNG 文件"
                );
                Some(path)
            }
            None | Some("--probe-hidden") => None,
            _ => anyhow::bail!("支持 --render 新文件.png 或 --probe-hidden"),
        };
        ensure!(args.next().is_none(), "历史查看器参数多余");
        let mut cpu = native::Cpu::new();
        let mut app = app::App::new(graph::parse(SAMPLE)?, None, base);
        app.jobs.open = true;
        app.jobs.viewer = Some(Box::new(gallery::history::History::from_job(
            &cpu.ctx,
            &app.base,
            &id,
            path.is_some(),
        )?));
        if let Some(path) = path {
            return cpu.snapshot(&mut app, Some(&path));
        }
        if flag.is_some() {
            return native::stress_probe(cpu, app, true);
        }
        return native::run(cpu, app, false);
    }
    // 独立入口不会加载用户图。快照模式只绘制初始状态，不执行回放。
    if args
        .peek()
        .is_some_and(|a| matches!(a.as_str(), "--node-library-probe" | "--batch-grid-probe"))
    {
        let grid = args.peek().is_some_and(|a| a == "--batch-grid-probe");
        args.next();
        let mut app = if grid {
            app::App::batch_grid_example()?
        } else {
            let path = args.next().context("需要 object_info 快照")?;
            let catalog = compat::read_catalog(Path::new(&path))?;
            if args.peek().is_some_and(|arg| arg == "--folders") {
                args.next();
                app::App::folder_example(catalog)?
            } else if args.peek().is_some_and(|arg| arg == "--blueprints") {
                args.next();
                app::App::blueprint_example(catalog)?
            } else {
                app::App::shelf_example(catalog)?
            }
        };
        let mut cpu = native::Cpu::new();
        if let Some(flag) = args.next() {
            let target = PathBuf::from(args.next().context("需要输出 PNG 路径")?);
            ensure!(
                flag == "--render"
                    && args.next().is_none()
                    && !target.exists()
                    && target
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
                "只支持 --render 新文件.png"
            );
            return cpu.snapshot(&mut app, Some(&target));
        }
        return native::stress_probe(cpu, app, true);
    }
    // 只读取本地节点目录，探针不连接服务，也不执行工作流。
    if args.peek().is_some_and(|a| a == "--picker-probe") {
        args.next();
        let path = args.next().context("请指定 object_info 快照路径")?;
        let mut hidden = false;
        let mut filtered = false;
        for arg in args {
            match arg.as_str() {
                "--hidden" => hidden = true,
                "--image-filter" => filtered = true,
                _ => anyhow::bail!("--picker-probe 可附加 --hidden 或 --image-filter"),
            }
        }
        let mut app = app::App::new(graph::parse(SAMPLE)?, None, String::new());
        app.open_picker_probe(compat::read_catalog(Path::new(&path))?)?;
        if filtered {
            app.filter_picker_probe();
        }
        return native::picker_probe(app, hidden);
    }
    if args.peek().is_some_and(|a| a == "--lora-list-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "LoRA 回放只使用内置示例");
        return native::lora_list_probe();
    }
    if args.peek().is_some_and(|a| a == "--trigger-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "触发词回放只使用内置示例");
        return native::trigger_probe();
    }
    if args.peek().is_some_and(|a| a == "--failure-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "错误定位回放只使用内置示例");
        return native::failure_probe();
    }
    if args.peek().is_some_and(|a| a == "--instance-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "子图菜单回放只使用内置示例");
        return native::instance_probe();
    }
    if args.peek().is_some_and(|a| a == "--clipboard-probe") {
        args.next();
        let hidden = args.next_if(|a| a == "--hidden").is_some();
        ensure!(args.next().is_none(), "剪贴板回放仅支持 --hidden");
        return native::clipboard_probe(hidden);
    }
    if args.peek().is_some_and(|a| a == "--unpack-probe") {
        args.next();
        ensure!(args.next().is_none(), "--unpack-probe 只能单独使用");
        return native::run(native::Cpu::new(), app::App::unpack_example()?, true);
    }
    if args
        .peek()
        .is_some_and(|a| a == "--legacy-route-probe-hidden")
    {
        args.next();
        ensure!(args.next().is_none(), "旧分线节点回放只使用内置样本");
        return native::legacy_route_probe();
    }
    if args.peek().is_some_and(|a| a == "--stacked-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "重叠分线回放只使用内置样本");
        return native::stacked_probe();
    }
    if args.peek().is_some_and(|a| a == "--resize-probe") {
        args.next();
        let hidden = args.next_if(|a| a == "--hidden").is_some();
        ensure!(args.next().is_none(), "窗口尺寸回放仅支持 --hidden");
        return native::stress_probe(native::Cpu::new(), app::App::resize_example()?, hidden);
    }
    if args.peek().is_some_and(|a| a == "--hand-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "手形回放仅使用内置示例");
        return native::stress_probe(native::Cpu::new(), app::App::hand_example()?, true);
    }
    if args.peek().is_some_and(|a| a == "--pinch-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "双指回放仅使用内置示例");
        return native::stress_probe(native::Cpu::new(), app::App::pinch_example()?, true);
    }
    if args.peek().is_some_and(|a| a == "--primitive-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "独立参数回放只使用内置示例");
        return native::primitive_probe();
    }
    if args.peek().is_some_and(|a| a == "--badge-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "标签悬停回放仅使用内置示例");
        return native::badge_probe();
    }
    if args.peek().is_some_and(|a| a == "--marquee-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "连线框选回放仅使用内置示例");
        return native::marquee_probe();
    }
    if args.peek().is_some_and(|a| a == "--layout-probe-hidden") {
        args.next();
        ensure!(args.next().is_none(), "排列回放仅使用内置示例");
        return native::layout_probe();
    }
    if args.peek().is_some_and(|a| a == "--fanout-probe") {
        args.next();
        ensure!(args.next().is_none(), "--fanout-probe 只能单独使用");
        return native::run(native::Cpu::new(), app::App::fanout_example()?, true);
    }
    if let Some(mode) = args.next_if(|a| a == "--floating-probe" || a == "--reroute-probe") {
        let hidden = args.next_if(|a| a == "--hidden").is_some();
        ensure!(args.next().is_none(), "分线回放仅支持 --hidden");
        return native::route_probe(hidden, mode == "--reroute-probe");
    }
    if args.peek().is_some_and(|a| a == "--relink-probe") {
        args.next();
        // 连续回放在同一窗口循环执行拖动与撤销，隐藏运行不占用桌面焦点。
        let hidden = args.next_if(|a| a == "--hidden").is_some();
        ensure!(args.next().is_none(), "改线回放仅支持 --hidden");
        return native::stress_probe(native::Cpu::new(), app::App::relink_example()?, hidden);
    }
    // 输入探针只打开内置示例，从不向本地工作流注入键盘事件。
    if args.peek().is_some_and(|a| a == "--text-probe") {
        args.next();
        ensure!(args.next().is_none(), "--text-probe 只能单独使用");
        let mut app = app::App::new(
            graph::parse(include_str!("../examples/prompts.json"))?,
            None,
            String::new(),
        );
        app.text_probe = Some(0);
        return native::run(native::Cpu::new(), app, true);
    }
    // 独立入口只接受目录，避免批测与示例提交、目录联网检查或保存参数混用。
    if args.peek().is_some_and(|a| a == "--probe-dir") {
        args.next();
        let dir = args.next().context("请指定工作流目录")?;
        let mut hidden = false;
        let mut minimap = true;
        let mut link_style = None;
        let mut scene = None;
        let mut inspect = None;
        while let Some(option) = args.next() {
            match option.as_str() {
                "--hidden" if !hidden => hidden = true,
                "--no-minimap" if minimap => minimap = false,
                "--link-mode" if link_style.is_none() => {
                    link_style = Some(canvas::links::Style::parse(
                        &args.next().context("缺少连线模式")?,
                    )?);
                }
                "--inspect" if inspect.is_none() => {
                    inspect = Some(args.next().context("缺少节点 ID")?)
                }
                "--scene" if scene.is_none() => {
                    let file = args.next().context("缺少文件编号")?.parse::<usize>()?;
                    let scope = args.next().context("请指定 root 或子图编号")?;
                    let sub = if scope == "root" {
                        None
                    } else {
                        Some(scope.parse::<usize>()?)
                    };
                    scene = Some((file, sub));
                }
                _ => anyhow::bail!(
                    "--probe-dir 仅支持 --hidden、--scene 文件编号 root|子图编号、--inspect ID、--link-mode 和 --no-minimap"
                ),
            }
        }
        ensure!(
            cfg!(all(windows, feature = "metrics")),
            "真实画布巡检需要 Windows 和 --features metrics"
        );
        // 单个节点 ID 只能对应一张画布。巡检同样不接收工作流保存路径或后端地址。
        ensure!(
            inspect.is_none() || scene.is_some(),
            "--inspect 需同时指定 --scene"
        );
        let (tour, mut app) = if !hidden && minimap && scene.is_none() {
            probe::workflows::Tour::begin(Path::new(&dir))?
        } else {
            probe::workflows::Tour::options(Path::new(&dir), hidden, minimap, scene)?
        };
        if let Some(id) = inspect {
            app.inspect_node(&id)?;
            println!("tour_inspector=true");
        }
        println!("tour_hidden={hidden} minimap={minimap}");
        let cpu = native::Cpu::new();
        if let Some(style) = link_style {
            style.set(&cpu.ctx);
        }
        return native::run_tour(cpu, app, tour);
    }
    let mut base = "http://127.0.0.1:8188".to_owned();
    let mut input = None;
    let mut output = None;
    let mut sub = None;
    let mut ports = false;
    let mut inspect = None;
    let mut inspect_filter = None;
    let mut inspect_all = false;
    let mut inspect_favorites = false;
    let mut tabs = vec![];
    let mut export_api = None;
    let mut import_api = None;
    let mut targets = Vec::new();
    let mut stress = None;
    let mut crossings = false;
    let mut long_crossings = false;
    let mut stress_json = None;
    let mut smoke = false;
    let mut compare = false;
    let mut save_demo = false;
    let mut assist = None;
    let mut board_demo = false;
    let mut io_demo = None;
    let mut rife = false;
    let mut loop_demo = false;
    let mut batch = false;
    let mut video = false;
    let mut viewer = false;
    let mut actual_size = false;
    let mut director = false;
    let mut storyboard = false;
    let mut box_editor = false;
    let mut audio_timing = false;
    let mut audio_copy = false;
    let mut detect_shots = false;
    let mut jobs = false;
    let mut model_view = false;
    let mut library_view = false;
    let mut library_user = None;
    let mut queue_probe = false;
    let mut probe = false;
    let mut audit = None;
    let mut check = false;
    let mut upgrade_view = false;
    let mut choose_outputs = false;
    let mut branch_check = false;
    let mut path_check = false;
    let mut api_preview = false;
    let mut prompt_preview = false;
    let mut hidden_probe = false;
    let mut missing_view = false;
    let mut minimap = None;
    let mut link_style = None;
    let mut catalog_file = None;
    let mut explicit_server = false;
    let mut preview_at = None;
    let mut preview = None;
    let mut additional_previews = Vec::new();
    let mut mask_input = None;
    let mut mask_demo = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--catalog" => {
                catalog_file = Some(PathBuf::from(args.next().context("缺少节点目录快照路径")?))
            }
            "--server" => {
                explicit_server = true;
                base = args
                    .next()
                    .context("缺少 HTTP 或 HTTPS 地址")?
                    .trim_end_matches('/')
                    .to_owned()
            }
            "--import-api" => {
                import_api = Some(PathBuf::from(args.next().context("缺少新画布 JSON 路径")?));
            }
            "--export-api" => {
                export_api = Some(PathBuf::from(args.next().context("缺少 API 输出路径")?));
            }
            "--ports" => ports = true,
            "--tab" => tabs.push(PathBuf::from(args.next().context("缺少工作流路径")?)),
            "--inspect" => inspect = Some(args.next().context("缺少节点 ID")?),
            "--inspect-favorites" if !inspect_favorites => inspect_favorites = true,
            "--inspect-all" if !inspect_all => inspect_all = true,
            "--inspect-filter" if inspect_filter.is_none() => {
                inspect_filter = Some(args.next().context("缺少参数关键词")?)
            }
            "--subgraph" => sub = Some(args.next().context("缺少子图序号")?.parse::<usize>()?),
            "--render" => output = Some(PathBuf::from(args.next().context("缺少 PNG 输出路径")?)),
            "--preview-at" => preview_at = Some(args.next().context("缺少预览节点路径")?),
            "--preview" => {
                let path = PathBuf::from(args.next().context("缺少预览文件路径")?);
                if preview.is_some() {
                    additional_previews.push(path);
                } else {
                    preview = Some(path);
                }
            }
            "--mask-demo" => mask_demo = true,
            "--mask" => mask_input = Some(PathBuf::from(args.next().context("缺少本地原图路径")?)),
            "--smoke" => smoke = true,
            "--assist-smoke" | "--tags-smoke" => {
                ensure!(assist.is_none(), "不能同时指定两个文本示例");
                smoke = true;
                assist = Some(arg == "--tags-smoke");
            }
            "--color-smoke" | "--files-smoke" => {
                ensure!(io_demo.is_none(), "每次仅可测试一个文件或调色示例");
                io_demo = Some(arg == "--color-smoke");
                smoke = true;
            }
            "--loop-smoke" => {
                smoke = true;
                loop_demo = true;
            }
            "--rife-smoke" => {
                smoke = true;
                rife = true;
            }
            "--board-smoke" => {
                smoke = true;
                board_demo = true;
            }
            "--save-smoke" => {
                smoke = true;
                save_demo = true;
            }
            "--compare-smoke" => {
                smoke = true;
                compare = true;
            }
            "--video-smoke" => {
                smoke = true;
                video = true;
            }
            "--batch-smoke" => {
                smoke = true;
                batch = true;
            }
            "--viewer" => viewer = true,
            "--actual-size" => actual_size = true,
            "--director" => director = true,
            "--storyboard" => storyboard = true,
            "--boxes" => box_editor = true,
            "--audio-timing" => audio_timing = true,
            "--audio-copy" => {
                audio_timing = true;
                audio_copy = true;
            }
            "--detect-shots" => detect_shots = true,
            "--jobs" => jobs = true,
            "--models" => model_view = true,
            "--workflows" => library_view = true,
            "--workflow-user" if library_user.is_none() => {
                library_user = Some(args.next().context("请指定工作流用户 ID")?)
            }
            "--queue-probe" => queue_probe = true,
            "--check" => check = true,
            "--only-output" => {
                let id = args.next().context("需要输出节点 ID")?;
                ensure!(!id.is_empty() && !id.starts_with("--"), "无效输出节点 ID");
                targets.push(id);
            }
            "--upgrades" => upgrade_view = true,
            "--preview-ports" => choose_outputs = true,
            "--check-branches" => branch_check = true,
            "--check-models" => path_check = true,
            "--api-preview" => api_preview = true,
            "--prompt-preview" => {
                api_preview = true;
                prompt_preview = true;
            }
            "--hidden" if !hidden_probe => hidden_probe = true,
            "--missing" => missing_view = true,
            "--link-mode" => {
                ensure!(link_style.is_none(), "连线模式只能指定一次");
                link_style = Some(canvas::links::Style::parse(
                    &args.next().context("缺少连线模式")?,
                )?);
            }
            "--minimap" | "--no-minimap" => {
                ensure!(minimap.is_none(), "小地图显示选项只能指定一次");
                minimap = Some(arg == "--minimap");
            }
            "--crossings" => crossings = true,
            "--long-crossings" => long_crossings = true,
            "--stress-json" => {
                stress_json = Some(PathBuf::from(args.next().context("缺少合成图输出路径")?))
            }
            "--stress" => {
                stress = Some(args.next().context("缺少节点数")?.parse::<usize>()?);
                probe = true;
            }
            "--probe" => probe = true,
            "--audit" => audit = Some(PathBuf::from(args.next().context("缺少目录")?)),
            "-h" | "--help" => {
                println!(
                    "Better-CUI [api.json|image.png|image.webp|video.mp4|video.mov|video.m4v|video.webm|video.mkv|audio.flac|audio.mp3|audio.ogg|audio.opus] --import-api new-workflow.json [--catalog object_info.json | --server URL]\nBetter-CUI workflow.json (--api-preview | --prompt-preview) [--render out.png | --probe --hidden]\nBetter-CUI workflow.json --director [--preview clip.mp4 ... [--detect-shots]] [--render out.png | --probe --hidden]\nBetter-CUI --video-trim-probe|--video-crop-probe [--render out.png | --hidden]\nBetter-CUI --box-source-probe [--render out.png | --hidden]\nBetter-CUI --board-search-probe [--render out.png | --hidden]\nBetter-CUI --board-conversion-probe [--render out.png | --hidden]\nBetter-CUI --branch-probe [--render out.png]\nBetter-CUI --inference-probe cpu|cuda|cuda-subgraph|cuda-nested|checkpoint|checkpoint-subgraph|checkpoint-1024 [--reuse-input|--hidden|--on-demand]\nBetter-CUI --stacked-probe-hidden\nBetter-CUI --legacy-route-probe-hidden\nBetter-CUI --pinch-probe-hidden\nBetter-CUI --hand-probe-hidden\nBetter-CUI --resize-probe [--hidden]\nBetter-CUI --layout-probe-hidden\nBetter-CUI --fanout-probe\nBetter-CUI --unpack-probe\nBetter-CUI --instance-probe-hidden\nBetter-CUI --failure-probe-hidden\nBetter-CUI --lora-list-probe-hidden\nBetter-CUI --trigger-probe-hidden\nBetter-CUI --clipboard-probe [--hidden]\nBetter-CUI --floating-probe [--hidden]\nBetter-CUI --reroute-probe [--hidden]\nBetter-CUI --relink-probe\nBetter-CUI --join-clips --catalog object_info.json --write-copy new.json a.mp4 b.mp4 ...\nBetter-CUI --mux video.mp4 audio.wav new.mp4 [--keep-original-audio] [--fit-audio] [--measure]\nBetter-CUI --compat-copy workflow.json --catalog object_info.json [--render out.png | --write-copy new.json]\nBetter-CUI --history-remove-probe (--render out.png | --hidden)\nBetter-CUI --job-output ID --server URL [--render out.png | --probe-hidden]\nBetter-CUI --batch-grid-probe [--render out.png]\nBetter-CUI --node-library-probe object_info.json [--folders|--blueprints] [--render out.png]\nBetter-CUI --picker-probe object_info.json [--image-filter] [--hidden]\nBetter-CUI --preview-probe-hidden|--preview-probe-visible (Windows metrics)\nBetter-CUI --embedded-probe-hidden media object_info.json [--allow-software-decoder|--execution]\nBetter-CUI --video-probe-hidden clip.mp4 [--full]\nBetter-CUI --probe-dir DIR [--hidden] [--scene FILE_NUMBER root|INDEX [--inspect ID]] [--no-minimap]\nBetter-CUI [workflow.json|image.png|image.webp|video.mp4|video.mov|video.m4v|video.webm|video.mkv|audio.flac|audio.mp3|audio.ogg|audio.opus] [--server http://127.0.0.1:8188 | --catalog object_info.json] [--render out.png] [--subgraph INDEX [--ports]] [--inspect ID [--storyboard|--audio-timing|--audio-copy|--boxes]] [--tab workflow.json ...] [--preview image.png|clip.mp4|audio.flac [--preview-at ID]] [--mask image.png|--mask-demo] [--smoke|--batch-smoke|--video-smoke|--compare-smoke|--save-smoke|--assist-smoke|--tags-smoke|--board-smoke|--rife-smoke|--loop-smoke|--files-smoke|--color-smoke] [--minimap|--no-minimap] [--viewer [--actual-size]] [--director] [--jobs] [--models | --workflows [--workflow-user ID]] [--probe --hidden] [--missing|--upgrades|--preview-ports|--check-models|--check-branches|--api-preview] [--probe|--queue-probe|--text-probe] [--link-mode spline|linear|straight|hidden] [--stress N [--crossings|--long-crossings] [--stress-json out.json|--hidden]] [--audit DIR] [--check] [--export-api out.json] [--only-output ID ...]"
                );
                return Ok(());
            }
            p => {
                ensure!(!p.starts_with('-') && input.is_none(), "未知参数 {p}");
                input = Some(PathBuf::from(p));
            }
        }
    }
    ensure!(
        !(audio_timing && box_editor),
        "音频时段选项和 --boxes 不可同时使用"
    );
    ensure!(
        !(audio_timing || box_editor)
            || (!storyboard
                && !director
                && !smoke
                && !queue_probe
                && !check
                && !mask_demo
                && mask_input.is_none()
                && !library_view
                && !upgrade_view
                && !branch_check
                && !path_check
                && !missing_view
                && !api_preview
                && !choose_outputs
                && !ports
                && input.is_some()),
        "音频时段选项和 --boxes 各自只接受已有工作流的单个节点"
    );
    ensure!(
        !(storyboard || audio_timing || box_editor)
            || (inspect.is_some()
                && preview.is_none()
                && !jobs
                && !model_view
                && !batch
                && !video
                && !compare),
        "--storyboard、--audio-timing、--audio-copy 或 --boxes 需要 --inspect 节点编号，可配合 --render 或 --probe"
    );
    ensure!(
        !actual_size
            || (viewer
                && preview.is_some()
                && !smoke
                && !jobs
                && !model_view
                && !mask_demo
                && mask_input.is_none()
                && !check
                && audit.is_none()
                && !director
                && !storyboard
                && !ports
                && preview_at.is_none()),
        "--actual-size 需要 --viewer 和 --preview 静态图片"
    );
    // 只允许显式快照、无媒体和无其他弹层的属性回放。隐藏窗口不会收到
    // 用户输入，不能借此切换服务器、上传文件或把用户文档加入队列。
    ensure!(
        usize::from(inspect_all) + usize::from(inspect_favorites) + usize::from(inspect.is_some())
            <= 1,
        "--inspect、--inspect-all 与 --inspect-favorites 只能选择一个"
    );
    let inspecting = inspect_all || inspect_favorites || inspect.is_some();
    let offline_inspect = hidden_probe
        && probe
        && catalog_file.is_some()
        && inspecting
        && !storyboard
        && !audio_timing
        && !box_editor
        && !upgrade_view
        && preview.is_none()
        && !jobs
        && !library_view;
    ensure!(
        !hidden_probe
            || queue_probe
            || (stress.is_some() && stress_json.is_none() && output.is_none())
            || ((api_preview
                || offline_inspect
                || upgrade_view
                || branch_check
                || path_check
                || director
                || storyboard
                || box_editor
                || audio_timing
                || actual_size
                || model_view
                || library_view)
                && probe
                && output.is_none()),
        "--hidden 可配合 --stress、--queue-probe，或与 --probe 一起用于 --catalog 加 --inspect、--upgrades、--api-preview、--check-models、--check-branches、--director、--storyboard、--audio-timing、--audio-copy、--boxes、--models、--workflows 或 --viewer --actual-size"
    );
    // 同时显式请求 --check 和 --export-api 时先通过运行检查，避免自动化任务
    // 把一份可导出但不能执行的草稿误认为已就绪。
    let strict_check = check;
    ensure!(
        !detect_shots
            || (director
                && input.is_some()
                && preview.is_some()
                && !check
                && export_api.is_none()
                && !smoke),
        "--detect-shots 需要工作流、--director 和 --preview 视频"
    );
    let converting = import_api.is_some();
    ensure!(
        !converting || (input.is_some() && !check && export_api.is_none() && targets.is_empty()),
        "--import-api 需要一份 API 文件和新画布路径，不可与检查或导出混用"
    );
    let check = check || export_api.is_some() || converting;
    ensure!(
        preview_at.is_none()
            || (input.is_some()
                && preview.is_some()
                && sub.is_none()
                && !check
                && !viewer
                && !smoke
                && !jobs
                && !queue_probe
                && !director),
        "--preview-at 需要主图工作流和 --preview 文件，可配合 --inspect、--render 或 --probe"
    );
    // 插件示例可能写入输出目录或请求模型，只允许项目隔离服务和内置图。
    if save_demo || assist.is_some() || board_demo || io_demo.is_some() || rife || loop_demo {
        ensure!(
            usize::from(save_demo)
                + usize::from(assist.is_some())
                + usize::from(board_demo)
                + usize::from(rife)
                + usize::from(loop_demo)
                + usize::from(io_demo.is_some())
                == 1,
            "不能同时运行多个插件示例"
        );
        ensure!(
            base == "http://127.0.0.1:18189"
                && input.is_none()
                && !batch
                && !video
                && !compare
                && preview.is_none()
                && stress.is_none()
                && audit.is_none()
                && !check
                && !queue_probe,
            "插件测试仅可运行内置图和 18189 隔离服务"
        );
    }
    ensure!(valid_server(&base), "请输入 http:// 或 https:// 后端地址");
    // 快照可以驱动交互编辑和本地编译，但没有运行服务。
    // 先排除会主动发请求的模式，不能静默回退到默认地址。
    ensure!(
        catalog_file.is_none()
            || (!explicit_server
                && !smoke
                && !director
                && !jobs
                && !queue_probe
                && !viewer
                && !model_view
                && !upgrade_view
                && stress.is_none()
                && (audit.is_none() || check)
                && (!probe || hidden_probe)),
        "--catalog 仅支持本地编辑、检查、导出和截图，不能指定 --server 或使用在线功能"
    );
    let read_info = |base: &str| match catalog_file.as_deref() {
        Some(path) => compat::read_catalog(path),
        None => backend::catalog(base),
    };
    ensure!(
        targets.is_empty()
            || check && audit.is_none() && !smoke && !probe && !queue_probe && output.is_none(),
        "--only-output 只支持单份工作流的 --check 或 --export-api"
    );
    if export_api.is_some() || converting {
        ensure!(
            audit.is_none()
                && output.is_none()
                && preview.is_none()
                && !smoke
                && !director
                && !jobs
                && !probe
                && !viewer,
            "API 转换仅接受文件路径与节点目录或后端地址"
        );
    }
    ensure!(
        !ports || (sub.is_some() && !viewer && !director && !jobs && !model_view),
        "--ports 需指定 --subgraph，不能同时打开其他面板"
    );
    let edit_mask = mask_input.is_some() || mask_demo;
    // 附加文件按顺序进入独立标签，最后一份成为活动文档。禁止把测试提交
    // 或 API 导出隐式指向最后打开的文件。
    ensure!(
        tabs.is_empty()
            || (input.is_some()
                && !smoke
                && !check
                && audit.is_none()
                && export_api.is_none()
                && !viewer
                && !director
                && !ports
                && !edit_mask
                && !missing_view
                && !branch_check
                && !path_check
                && !choose_outputs
                && !api_preview
                && !queue_probe
                && stress.is_none()
                && preview.is_none()
                && !batch
                && !video
                && !compare),
        "--tab 需要主工作流路径，只能用于查看和编辑"
    );
    ensure!(
        inspect_filter
            .as_ref()
            .is_none_or(|q| inspecting && !q.trim().is_empty() && q.chars().count() <= 256),
        "--inspect-filter 需要 --inspect 节点编号、--inspect-all 或 --inspect-favorites，以及 1 至 256 个字符的参数关键词"
    );
    ensure!(
        !inspecting
            || (input.is_some()
                && !smoke
                && !check
                && audit.is_none()
                && export_api.is_none()
                && !viewer
                && !director
                && !ports
                && !edit_mask
                && !missing_view
                && !branch_check
                && !path_check
                && !choose_outputs
                && !api_preview
                && !queue_probe
                && stress.is_none()),
        "--inspect 需要工作流和节点 ID，可配合 --subgraph、--render 或 --probe"
    );
    ensure!(
        sub.is_none()
            || (input.is_some() && !check && audit.is_none() && !smoke && preview.is_none()),
        "--subgraph 需要本地工作流"
    );
    ensure!(
        library_user.is_none() || library_view,
        "--workflow-user 需配合 --workflows"
    );
    ensure!(
        !library_view
            || (!model_view && !jobs && !director && !storyboard && catalog_file.is_none()),
        "--workflows 需要联网画布且不能与其他侧栏组合"
    );
    ensure!(
        !(model_view || library_view)
            || (!edit_mask
                && !queue_probe
                && !check
                && audit.is_none()
                && stress.is_none()
                && !viewer
                && preview.is_none()
                && !smoke),
        "--models 或 --workflows 需要工作流画布，可配合 --render 或 --probe"
    );
    let dialogs = [
        missing_view,
        upgrade_view,
        choose_outputs,
        api_preview,
        branch_check,
        path_check,
    ]
    .into_iter()
    .filter(|v| *v)
    .count();
    ensure!(dialogs <= 1, "一次只能打开一个检查或预览窗口");
    ensure!(!upgrade_view || catalog_file.is_none(), "升级需要在线目录");
    ensure!(
        dialogs == 0
            || (input.is_some()
                && !ports
                && !edit_mask
                && !director
                && !jobs
                && !model_view
                && !viewer
                && !check
                && !queue_probe
                && !smoke
                && audit.is_none()
                && preview.is_none()
                && stress.is_none()
                && export_api.is_none()),
        "--api-preview、--preview-ports、--check-models、--check-branches、--missing 或 --upgrades 需要本地工作流，可配合 --render 或 --probe。升级需要在线目录"
    );
    if edit_mask {
        ensure!(
            !(mask_input.is_some() && mask_demo)
                && input.is_none()
                && preview.is_none()
                && stress.is_none()
                && !viewer
                && !check
                && audit.is_none()
                && !smoke
                && !queue_probe
                && !director
                && !jobs,
            "遮罩编辑器只能与 --server、--render 或 --probe 一起使用"
        );
    }
    let mut cpu = native::Cpu::new();
    if let Some(style) = link_style {
        style.set(&cpu.ctx);
    }
    if queue_probe {
        ensure!(
            input.is_none()
                && preview.is_none()
                && stress.is_none()
                && !viewer
                && !check
                && audit.is_none()
                && !smoke
                && output.is_none(),
            "--queue-probe 只能使用内置四图示例"
        );
        let mut app = app::App::new(graph::parse(BATCH)?, None, base);
        app.enable_queue_probe();
        return native::stress_probe(cpu, app, hidden_probe);
    }
    ensure!(
        stress.is_some() || (!crossings && !long_crossings && stress_json.is_none()),
        "合成图选项需要 --stress N"
    );
    if let Some(count) = stress {
        ensure!(
            input.is_none()
                && !smoke
                && !check
                && preview.is_none()
                && !viewer
                && !director
                && !jobs
                && audit.is_none(),
            "压力测试使用合成图，不能组合网络操作或工作流输入"
        );
        ensure!(
            !(crossings && long_crossings),
            "相邻交叉和跨行交叉只能选一种"
        );
        let doc = if long_crossings {
            probe::long_crossings(count)?
        } else {
            probe::stress(count, crossings)?
        };
        println!(
            "synthetic nodes={count} edges={}",
            list(&doc["links"]).len()
        );
        // 只导出合成数据，允许另一渲染器读取完全相同的节点坐标和连线。
        if let Some(path) = stress_json {
            ensure!(
                output.is_none()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("json")),
                "合成图导出需要新的 .json 路径，不能同时 --render"
            );
            serde_json::to_writer(std::fs::File::create_new(path)?, &doc)?;
            return Ok(());
        }
        let mut app = app::App::new(doc, None, base);
        if let Some(path) = output {
            ensure!(
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                    && !path.exists(),
                "请指定新的 .png 路径"
            );
            return cpu.snapshot(&mut app, Some(&path));
        }
        return native::stress_probe(cpu, app, hidden_probe);
    }
    if let Some(dir) = audit {
        let info = check.then(|| read_info(&base)).transpose()?;
        return audit_dir(&mut cpu, &dir, info.as_ref());
    }
    ensure!(
        !compare || !(batch || edit_mask || video),
        "对比测试不能混用其它示例"
    );
    // 已知画布不需要连接。API 文件使用显式选择的后端或目录，整个打开流程
    // 最多读取一次目录，避免导入和再次导出之间的插件版本发生变化。
    let mut imported = None;
    let doc = if let Some(p) = &input {
        let data = graph::read_data(p)?;
        if api_import::is_api(&data) {
            ensure!(
                explicit_server || catalog_file.is_some() || check || api_preview,
                "恢复 API 执行图需要 --server 或 --catalog，也可连接后端后从文件菜单打开"
            );
            let catalog = read_info(&base)?;
            let doc = api_import::restore(&data, &catalog)?;
            if let Some(path) = import_api {
                crate::graph::write_new_json(&path, &doc)?;
                println!(
                    "api_import nodes={} links={} submitted=0",
                    list(&doc["nodes"]).len(),
                    list(&doc["links"]).len()
                );
                return Ok(());
            }
            imported = Some(catalog);
            doc
        } else {
            ensure!(!converting, "输入已经是画布，请使用 API 格式的 JSON");
            graph::validate(data)?
        }
    } else {
        graph::parse(if edit_mask {
            MASK
        } else if video {
            VIDEO
        } else if let Some(tags) = assist {
            if tags {
                include_str!("../examples/tags.json")
            } else {
                include_str!("../examples/assistant.json")
            }
        } else if loop_demo {
            include_str!("../examples/loop-video.json")
        } else if rife {
            include_str!("../examples/rife.json")
        } else if let Some(color) = io_demo {
            if color {
                include_str!("../examples/color-match.json")
            } else {
                include_str!("../examples/batch-text.json")
            }
        } else if board_demo {
            include_str!("../examples/board.json")
        } else if save_demo {
            include_str!("../examples/save.json")
        } else if compare {
            COMPARE
        } else if batch {
            BATCH
        } else {
            SAMPLE
        })?
    };
    if check {
        let info = match imported {
            Some(c) => c,
            None => read_info(&base)?,
        };
        let report = compat::Report::scan(&doc, &info);
        let missing = report.missing;
        println!(
            "required_missing={} {:?}",
            report.required.len(),
            report.required
        );
        println!("missing={} {missing:?}", missing.len());
        let result = if targets.is_empty() && !strict_check {
            let api = prompt::export_graph(&doc, &info)?;
            if prompt::output_count(&api, &info) == 0 {
                eprintln!("API 草稿没有可执行的输出节点，运行前请接上预览或其他输出");
            }
            api
        } else if targets.is_empty() {
            prompt::compile(&doc, &info)?
        } else {
            // 上方缺失项仍是整图诊断。分支校验及导出只涉及所选目标。
            let compiled = prompt::compile_outputs(&doc, &info, &targets)?;
            println!("selected_outputs={}", targets.len());
            compiled
        };
        if let Some(path) = export_api {
            crate::graph::write_new_json(&path, &result)?;
        }
        println!(
            "compiled={} · no submission",
            result.as_object().unwrap().len()
        );
        return Ok(());
    }
    let is_import = imported.is_some();
    let source = if is_import { input.take() } else { None };
    let mut app = app::App::new(doc, input, base);
    // 第一份文档和所有附加标签共用同一份声明。API 导入已经读过快照时
    // 不再访问磁盘，以免中途文件被替换导致控件与恢复时的端口不匹配。
    if catalog_file.is_some() {
        let info = match imported {
            Some(info) => info,
            None => read_info(&app.base)?,
        };
        app.use_snapshot(info)?;
    } else if let Some(info) = imported {
        app.event(&cpu.ctx, backend::Event::Catalog(info));
    }
    if is_import && !probe {
        app.mark_imported(source);
    }
    app.minimap.visible = minimap.unwrap_or(output.is_none());
    for path in tabs {
        ensure!(
            path.to_str()
                .and_then(media::extension)
                .is_none_or(|_| graph::embedded_source(&path)),
            "--tab 只接受 JSON、PNG、WebP、MP4、MOV、M4V、WebM 或 MKV 工作流"
        );
        app.open(Some(path))?;
    }
    if let Some(index) = sub {
        ensure!(
            index < subgraphs(&app.doc).len(),
            "子图序号超出范围，从 0 开始"
        );
        app.navigate(Some(index));
        if ports {
            app.open_ports(probe && output.is_none())?;
        }
    }
    if inspecting {
        // 自动截图和窗口测量没有手动刷新目录的机会。仅在显式指定服务时
        // 获取控件声明，默认仍可完全离线打开。这个请求不包含用户工作流。
        if !is_import && explicit_server && (output.is_some() || probe) {
            let info = read_info(&app.base)?;
            app.event(&cpu.ctx, backend::Event::Catalog(info));
        }
        if let Some(id) = inspect {
            app.inspect_node(&id)?;
        } else if inspect_favorites {
            app.inspect_favorites();
        } else {
            app.inspect_all();
        }
        if let Some(query) = inspect_filter {
            app.filter_parameters(query);
        }
        if offline_inspect {
            app.inspect_paints = Some(0);
        }
        if box_editor {
            app.open_selected_boxes()?;
        } else if storyboard {
            app.open_story()?;
        } else if audio_timing {
            if audio_copy {
                app.open_audio_copy()?;
            } else {
                app.open_timing()?;
            }
            app.expect_timing = probe;
        }
    }
    if edit_mask {
        let node = app.doc["nodes"][0].clone();
        app.mask = Some(Box::new(if let Some(path) = mask_input {
            mask::Editor::new(mask::local(&path)?, node, None)
        } else {
            mask::Editor::demo(node)
        }));
    }
    ensure!(
        director || additional_previews.is_empty(),
        "仅导演台可传入多个预览文件"
    );
    let reel = if director { preview.take() } else { None };
    if let Some(p) = preview {
        // 默认仍为内置示例的 #6。显式路径只能落在主图或已公开的叶节点，
        // 不接受模糊的子图定义定位，也不会在工作流中新增临时节点。
        let id = if let Some(key) = preview_at {
            ensure!(
                exposures::visible_path(&app.doc, &key),
                "主图中没有对应的节点或公开的预览来源"
            );
            if probe {
                app.preview_probe = Some((key.clone(), 0))
            }
            key
        } else {
            "6".into()
        };
        // 与文件菜单使用同一条保留原始字节的路径；打开查看器时才按需解码大图。
        let (poster, original) = media::local(&p)?;
        app.event(
            &cpu.ctx,
            backend::Event::Output(id, poster.into(), original, false),
        );
    }
    if smoke {
        ensure!(app.path.is_none(), "--smoke 只执行内置示例");
        let catalog = backend::catalog(&app.base)?;
        if loop_demo {
            loop_video::fixture(&catalog)?;
        }
        if rife {
            video_sr::fixture(&catalog)?;
        }
        if io_demo.is_some() {
            batch_io::check_fixture(&catalog)?;
        }
        if board_demo {
            ensure!(
                catalog[board::CLASS]["python_module"] == "custom_nodes.better_board_fixture",
                "需要隔离图库服务"
            );
        }
        if assist.is_some() {
            ensure!(
                catalog["BCUI_LegacyTags"].is_object()
                    && catalog["PromptExpand"]["python_module"]
                        .as_str()
                        .is_some_and(|s| s.ends_with("better_assist_fixture")),
                "需要项目内的合成服务"
            );
        }
        let prompt = prompt::compile(&app.doc, &catalog)?;
        app.event(&cpu.ctx, backend::Event::Catalog(catalog));
        let base = app.base.clone();
        let mut signatures = std::collections::HashSet::new();
        let mut video_info = None;
        let mut pair = None;
        let mut alerts = 0;
        let mut preview_frames = Vec::new();
        let mut io_images = std::collections::HashMap::new();
        let mut texts = std::collections::HashMap::new();
        let end = backend::execute(&base, &app.doc.clone(), &prompt, |event| {
            if (board_demo || rife || loop_demo)
                && let backend::Event::Output(id, img, _, _) = &event
                && id == if rife || loop_demo { "5" } else { "2" }
            {
                preview_frames.push((img.resolution(), img.pixels()[0]));
            }
            if io_demo.is_some()
                && let backend::Event::Output(id, img, _, _) = &event
            {
                io_images.insert(id.clone(), img.clone());
            }
            if (assist.is_some() || board_demo || io_demo.is_some() || loop_demo)
                && let backend::Event::Text(id, body) = &event
            {
                texts.insert(id.clone(), body.clone());
            }
            if matches!(&event, backend::Event::Notification(_)) {
                alerts += 1;
            }
            if let backend::Event::CompareReady(id, a, b) = &event
                && id == "6"
            {
                pair = Some((*a, *b));
            }
            if let backend::Event::Output(id, _, source, _) = &event
                && id == "13"
            {
                video_info = source.media;
            }
            if let backend::Event::Output(id, img, _, _) = &event
                && id == "6"
                && img.resolution() == [768, 512]
            {
                let data = img.pixels();
                signatures.insert([
                    data[0],
                    data[767],
                    data[data.len() - 768],
                    data[data.len() - 1],
                ]);
            }
            app.event(&cpu.ctx, event);
        })?;
        app.event(&cpu.ctx, end);
        if save_demo {
            ensure!(alerts == 1, "保存通知数量异常");
            // 验收只绘制窗口内的通知，不向桌面发送测试消息。
            app.alerts.silence_desktop();
            println!("save_alerts={alerts}");
        }
        if loop_demo {
            ensure!(
                preview_frames.len() == 4
                    && preview_frames.iter().all(|f| f.0 == [256, 160])
                    && preview_frames[0].1 != preview_frames[2].1
                    && preview_frames[3].1 != preview_frames[0].1
                    && texts.get("9").and_then(|s| s.parse::<f64>().ok()) == Some(48.),
                "循环插帧或帧率异常"
            );
            println!("loop_frames=4 size=256x160 fps=48");
        } else if rife {
            ensure!(
                preview_frames.len() == 5
                    && preview_frames.iter().all(|f| f.0 == [256, 160])
                    && preview_frames[0].1 != preview_frames[4].1,
                "插帧批次不完整"
            );
            println!("rife_frames=5 size=256x160");
        } else if let Some(color) = io_demo {
            ensure!(
                io_images.values().all(|img| img.resolution() == [128, 96]),
                "批量读图尺寸不符"
            );
            if color {
                ensure!(
                    io_images.len() == 3
                        && io_images["4"].pixels() != io_images["6"].pixels()
                        && io_images["5"].pixels() != io_images["6"].pixels(),
                    "调色未生效"
                );
                println!("color_images=3 mkl=changed");
            } else {
                ensure!(
                    io_images.len() == 1
                        && texts
                            .get("8")
                            .is_some_and(|body| body == "01-sky · 蓝调样张"),
                    "批量读图或拼接结果不符"
                );
                println!("batch_images=1 concatenated=match");
            }
        } else if board_demo {
            ensure!(
                preview_frames
                    == [
                        ([64, 48], egui::Color32::from_rgb(80, 141, 204)),
                        ([64, 48], egui::Color32::from_rgb(75, 150, 100))
                    ],
                "图库图像顺序不符"
            );
            ensure!(
                texts
                    .get("3")
                    .is_some_and(|v| v == "蓝天，远山，午后的云层\n绿叶，清晨，树荫下的露珠"),
                "图库文字顺序不符"
            );
            println!("board_images=2 texts=2 order=match");
        } else if let Some(tags) = assist {
            if tags {
                ensure!(
                    texts.get("4").is_some_and(|v| v == "blue_sky, sample"),
                    "标签输出不符"
                );
            } else {
                ensure!(
                    texts.get("4").is_some_and(|v| v.contains("\n---\n"))
                        && texts.get("5").is_some_and(|v| v.contains("图像|1|")),
                    "提示词输出不符"
                );
            }
            println!("assist_tags={tags} text_results={} checked", texts.len());
        } else if compare {
            ensure!(
                signatures.len() == 3 && pair == Some((1, 2)),
                "未收到两批对比图"
            );
            println!("compare_images=3 size=768x512 batches=2");
        } else if video {
            app.expect_inline = probe && !viewer;
            let info = video_info.context("后端未返回测试视频")?;
            ensure!(
                info.video && info.size == [768, 512] && info.seconds >= 2.5,
                "视频的尺寸或时长不符"
            );
            println!("{} · {} · 768×512 OK", app.status, info.label());
        } else {
            let count = if batch { 4 } else { 1 };
            ensure!(
                signatures.len() == count
                    && signatures.iter().all(|c| c.iter().any(|p| *p != c[0])),
                "示例预览的数量、尺寸或渐变像素不符"
            );
            println!("{} · 768×512 OK", app.status);
        }
    }
    if upgrade_view {
        app.upgrades(&cpu.ctx, true)?;
    }
    if missing_view || choose_outputs || api_preview || branch_check || path_check {
        if !is_import && catalog_file.is_none() {
            let info = read_info(&app.base)?;
            app.event(&cpu.ctx, backend::Event::Catalog(info));
        }
        if api_preview {
            app.prepare_api()?;
            if prompt_preview {
                app.reveal_prompt_preview()?;
            }
            app.expect_api = probe;
        } else if path_check {
            app.check_model_paths(probe)?;
        } else if branch_check {
            app.check_branches()?;
            app.expect_branches = probe;
        } else if choose_outputs {
            app.preview_ports();
        } else {
            app.find_missing();
        }
    }
    if library_view {
        app.show_workflows(output.is_some() || probe, probe, library_user)?;
    }
    if model_view {
        app.open_models(&cpu.ctx, output.is_some(), probe)?;
    }
    if jobs {
        if output.is_some() {
            app.jobs.preload(&cpu.ctx, &app.base)?;
        } else {
            app.jobs.open = true;
        }
    }
    if director {
        ensure!(
            !viewer && !jobs && !model_view && !missing_view && app.mask.is_none(),
            "导演台不能与其他独立窗口同时打开"
        );
        app.open_director()?;
        if let Some(path) = reel {
            additional_previews.insert(0, path);
            app.attach_director(&cpu.ctx, &additional_previews, probe)?;
            if detect_shots {
                app.prepare_director_shots(output.is_some())?;
            }
        }
        if explicit_server && (output.is_some() || probe) {
            let info = read_info(&app.base)?;
            app.event(&cpu.ctx, backend::Event::Catalog(info));
            app.preload_director(&cpu.ctx);
        }
    }
    if viewer {
        app.open_viewer()?;
        if actual_size {
            app.actual_pixels(probe)?;
        }
    }
    if let Some(path) = output {
        ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && !path.exists(),
            "请指定新的 .png 路径"
        );
        return cpu.snapshot(&mut app, Some(&path));
    }
    if hidden_probe && (model_view || library_view) {
        return native::model_probe(cpu, app);
    }
    if hidden_probe && actual_size {
        return native::pixels_probe(cpu, app);
    }
    if hidden_probe && box_editor {
        return native::boxes_probe(cpu, app);
    }
    if hidden_probe && storyboard {
        return native::story_probe(cpu, app);
    }
    if hidden_probe && director {
        // open_director 已校验任务及时间线，隐藏诊断不改变正常窗口行为。
        return native::director_probe(cpu, app);
    }
    if offline_inspect {
        return native::stress_probe(cpu, app, true);
    }
    if hidden_probe {
        return native::dialog_probe(cpu, app);
    }
    app.view_overrides(link_style.is_some(), minimap.is_some());
    native::run(cpu, app, probe)
}

/// 只统计目录明确标记、当前启用的根输出。插件缺失时不猜输出类型，
/// 子图定义也不能直接当作运行实例。分支通过不改变整图编译结果。
#[derive(Default)]
struct BranchAudit {
    root_outputs: usize,
    direct: usize,
    awaiting_page: usize,
    files_with_direct: usize,
    additional_files: usize,
    skipped_files: usize,
}

impl BranchAudit {
    fn check(&mut self, doc: &serde_json::Value, catalog: &serde_json::Value, full: bool) {
        let Ok(plan) = switches::Plan::read(doc) else {
            // 开关状态不明时不能退回静态 mode，否则可能把禁用分支算作可运行。
            self.skipped_files += 1;
            return;
        };
        let before = self.direct;
        for node in list(&doc["nodes"]) {
            let class = graph::text(&node["type"]);
            if catalog[class]["output_node"] != true {
                continue;
            }
            let id = graph::key(&node["id"]);
            if !prompt::included(class, catalog, plan.mode(node, || id.clone())) {
                continue;
            }
            self.root_outputs += 1;
            // graph::load 已检查同层 ID 唯一。冒号会被编译器解释成实例路径。
            if id.is_empty() || id.contains(':') {
                continue;
            }
            let target = std::slice::from_ref(&id);
            if prompt::compile_outputs(doc, catalog, target).is_ok() {
                self.direct += 1;
            } else if prompt::plan_outputs(doc, catalog, target, true)
                .is_ok_and(|check| !check.pages.is_empty())
            {
                // 仅预检图库依赖，不填充候选，也不把待确认分支算作编译成功。
                self.awaiting_page += 1;
            }
        }
        if self.direct > before {
            self.files_with_direct += 1;
            self.additional_files += usize::from(!full);
        }
    }
}

/// 仅遍历用户指定目录的 JSON 文件，结果不包含提示词，也不会执行工作流。
fn audit_dir(cpu: &mut native::Cpu, dir: &Path, info: Option<&serde_json::Value>) -> Result<()> {
    let mut unknown = std::collections::BTreeSet::new();
    let mut ok = 0;
    let mut drafts = 0;
    let mut required = std::collections::BTreeSet::new();
    let (mut blocked, mut no_output, mut incompatible, mut other) = (0, 0, 0, 0);
    let mut count = [0; 4];
    // 插件缺失也可能同时存在旧版时间线错位。独立统计文档问题，
    // 不依赖在线目录，也不输出文件名、提示词或旧稿。
    let mut invalid_timelines = 0;
    let mut saved_drafts = 0;
    let mut port_audit = subgraph::ports::Audit::default();
    let mut model_audit = models::Audit::default();
    let mut branches = BranchAudit::default();
    let mut copies = 0usize;
    let (mut repaired, mut ports) = (0, 0);
    let (mut migrated, mut points) = (0, 0);
    let (mut instances, mut expanded, mut repacked) = (0, 0, 0);
    let temp = tempfile::tempdir()?;
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if !p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = graph::load(&p).with_context(|| p.display().to_string())?;
        if let Some(info) = info {
            let report = compat::Report::scan(&doc, info);
            model_audit.check(&doc, info)?;
            // 只打印聚合数。即使同时存在多个问题，每个文件也只进一个桶。
            let compiled = prompt::compile(&doc, info).map(drop);
            branches.check(&doc, info, compiled.is_ok());
            // 只计入整图未通过、但经用户确认可生成完整副本的一项。
            // 保持原图的统计与错误归类，且不保存或提交派生文档。
            if compiled.is_err() && app::recovery::prepare(&doc, info).is_ok() {
                copies += 1;
            }
            match compiled {
                Ok(()) => ok += 1,
                Err(error) if error.is::<prompt::NoOutput>() => {
                    // 只有全部序列化步骤成功、单独缺输出才属于可导出的草稿。
                    // 不写入 API 文件，更不能将目录报告中所有无输出文件都视为通过。
                    drafts += 1;
                    no_output += 1;
                }
                Err(_) if !report.required.is_empty() => blocked += 1,
                Err(_) if report.incompatible > 0 => incompatible += 1,
                Err(_) if !report.has_output => no_output += 1,
                Err(_) => other += 1,
            }
            required.extend(report.required);
            unknown.extend(report.missing);
        }
        let dst = temp.path().join("check.json");
        graph::save(&doc, &dst)?;
        ensure!(graph::load(&dst)? == doc, "回读不一致 {}", p.display());
        // 原文件回读、编译和渲染仍基于原图。仅为后续结构校验生成修正输出索引的临时副本。
        let mut structural = doc.clone();
        for scope in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            let g = graph::graph(&structural, scope);
            for node in list(&g["nodes"]).iter().filter(|n| loop_video::invalid(n)) {
                invalid_timelines += 1;
                saved_drafts += usize::from(loop_video::old_draft(node).is_some());
            }
            if graph::verify_links(g).is_err() {
                let (fixed, changed) = graph::repair_outputs(g)?;
                *graph::graph_mut(&mut structural, scope) = fixed;
                repaired += 1;
                ports += changed;
            }
        }
        port_audit.check(&structural);
        let mut app = app::App::new(doc, Some(p), String::new());
        count[0] += 1;
        for sub in std::iter::once(None).chain((0..subgraphs(&app.doc).len()).map(Some)) {
            app.navigate(sub);
            let g = graph::graph(&app.doc, sub);
            count[1] += 1;
            count[2] += list(&g["nodes"]).len();
            count[3] += list(&g["links"]).len();
            // 对每个实例单独执行一次结构变换，只处理内存副本。插件缺失时
            // 仍能检查节点编号、边界、引用与重新序列化，不据此推断模型结果。
            for (idx, n) in list(&g["nodes"]).iter().enumerate() {
                if !subgraphs(&app.doc).iter().any(|d| d["id"] == n["type"]) {
                    continue;
                }
                instances += 1;
                let result = subgraph::unpack(
                    &structural,
                    sub,
                    &[idx],
                    info.unwrap_or(&serde_json::Value::Null),
                );
                if let Err(e) = &result {
                    // 错误详情可能含插件输入名，只输出固定类别。
                    let message = e.to_string();
                    let reason = [
                        "不能展开",
                        "暂不支持",
                        "连线含",
                        "父图有同名",
                        "无法定位",
                        "无法写回",
                        "外部控件",
                        "端口类型",
                        "没有可转换",
                        "无效端口",
                        "子图输入缺少",
                        "外部使用",
                        "连线指向",
                    ]
                    .into_iter()
                    .find(|k| message.starts_with(k))
                    .unwrap_or("其他");
                    println!("subgraph_skip={reason}");
                }
                if let Ok((flat, selection)) = result {
                    graph::parse(&flat.to_string())?;
                    expanded += 1;
                    let scope =
                        sub.and_then(|_| subgraphs(&flat).iter().position(|d| d["id"] == g["id"]));
                    graph::verify_links(graph::graph(&flat, scope))?;
                    if let Ok((again, _)) =
                        subgraph::pack(&flat, scope, &selection, &Default::default())
                    {
                        graph::verify_links(graph::graph(&again, scope))?;
                        graph::verify_links(subgraphs(&again).last().context("缺少打包后的子图")?)?;
                        graph::parse(&again.to_string())?;
                        repacked += 1;
                        let added = routes::transfer::audit(
                            &flat,
                            scope,
                            &selection,
                            info.unwrap_or(&serde_json::Value::Null),
                        )?;
                        points += added;
                        migrated += usize::from(added > 0);
                    }
                }
            }
            cpu.snapshot(&mut app, None)?;
        }
    }
    if info.is_some() {
        model_audit.report();
        println!(
            "compat_copies additional={copies} original_or_copy={}/{} submitted=0",
            ok + copies,
            count[0]
        );
        println!(
            "branch_audit root_outputs={} direct={} awaiting_page={} files_with_direct={}/{} additional_files={} skipped_files={}",
            branches.root_outputs,
            branches.direct,
            branches.awaiting_page,
            branches.files_with_direct,
            count[0],
            branches.additional_files,
            branches.skipped_files
        );
        println!(
            "api_exportable={}/{} drafts={drafts}",
            ok + drafts,
            count[0]
        );
        println!(
            "catalog_audit blocked={blocked} no_output={no_output} other_errors={other} incompatible={incompatible} required_types={} inactive_only_types={}",
            required.len(),
            unknown.difference(&required).count()
        );
        println!(
            "compiled={ok}/{} missing={} {unknown:?}",
            count[0],
            unknown.len()
        );
    }
    println!("timeline_audit invalid={invalid_timelines} distinct_drafts={saved_drafts}");
    port_audit.report();
    println!("output_index_audit repaired_copies={repaired} ports={ports}");
    println!("route_audit roundtrips={migrated} inserted_points={points}");
    println!("subgraph_audit instances={instances} expanded={expanded} repacked={repacked}");
    ensure!(count[0] > 0, "目录中没有工作流");
    println!(
        "PASS files={} graphs={} nodes={} links={}",
        count[0], count[1], count[2], count[3]
    );
    Ok(())
}

#[test]
fn branch_audit_keeps_pending_outputs_separate() -> Result<()> {
    let mut doc = graph::parse(include_str!("../examples/board-branches.json"))?;
    let catalog =
        serde_json::from_str(include_str!("../scripts/compat/board-branch-catalog.json"))?;
    let mut audit = BranchAudit::default();
    let original = doc.clone();
    assert!(prompt::compile(&doc, &catalog).is_err());
    audit.check(&doc, &catalog, false);
    assert_eq!(doc, original);
    assert_eq!(
        (audit.root_outputs, audit.direct, audit.awaiting_page),
        (4, 1, 3)
    );
    assert_eq!((audit.files_with_direct, audit.additional_files), (1, 1));

    // 禁用图库及两个下游，只留下独立预览。整图通过不应再计入额外覆盖。
    for node in &mut doc["nodes"].as_array_mut().unwrap()[..3] {
        node["mode"] = 2.into();
    }
    prompt::compile(&doc, &catalog)?;
    audit.check(&doc, &catalog, true);
    assert_eq!(
        (audit.root_outputs, audit.direct, audit.awaiting_page),
        (5, 2, 3)
    );
    assert_eq!((audit.files_with_direct, audit.additional_files), (2, 1));
    Ok(())
}
