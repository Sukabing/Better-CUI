//! 工作流原图必须按需打开，异步读失败不能误报推理结束。用带有
//! iTXt 的合成小图覆盖普通回归，也可用同一轮 SDXL 的真实文件复测。
use super::tests::{gesture, text_control, tick};
use super::*;
use egui::Context;

fn wait_media(ctx: &Context, app: &mut App) {
    let limit = std::time::Instant::now() + Duration::from_secs(10);
    while app.busy {
        app.drain_events(ctx);
        assert!(std::time::Instant::now() < limit, "本地读取超时");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn original_workflow_click_export_and_clear() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("带工作流的原图.PNG");
    let real = std::env::var_os("BETTER_CUI_SDXL_ORIGINAL").is_some();
    let expected = if real {
        std::fs::copy("target/checkpoint-subgraph-result.png", &path)?;
        [512, 384]
    } else {
        let mut encoder = png::Encoder::new(std::fs::File::create(&path)?, 8, 6);
        encoder.set_color(png::ColorType::Rgba);
        encoder.add_itxt_chunk("workflow".into(), crate::SAMPLE.into())?;
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&[190; 8 * 6 * 4])?;
        writer.finish()?;
        [8, 6]
    };
    let before = std::fs::read(&path)?;
    let doc = load(&path)?;
    let ctx = Context::default();
    let mut app = App::new(doc.clone(), Some(path.clone()), String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    assert!(app.gallery.nodes.is_empty());
    for label in ["文件", "查看工作流原图"] {
        let pos = text_control(&ctx, &mut app, label, 0.);
        gesture(&ctx, &mut app, pos, pos);
        tick(&ctx, &mut app, vec![]);
    }
    wait_media(&ctx, &mut app);
    let (key, i) = app.gallery.test_opened().context("没有显示原图")?;
    let original = app.gallery.nodes[key][i].original.as_ref().unwrap();
    assert_eq!(original.size, expected);
    let cached = original.path.to_path_buf();
    let out = temp.path().join("导出.png");
    original.save(&out)?;
    assert_eq!(std::fs::read(&out)?, before);
    assert_eq!(load(&out)?, doc);
    app.clear_previews()?;
    assert!(!cached.exists() && app.gallery.nodes.is_empty());
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(app.doc, doc);
    assert_eq!(app.serial, 0);
    assert!(app.undo.is_empty());
    println!(
        "original_click source={} size={}x{} export=byte_exact temp=removed submitted=0",
        if real { "sdxl" } else { "fixture" },
        expected[0],
        expected[1]
    );
    Ok(())
}

#[test]
fn original_decode_failure_keeps_running_node() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("错误.png");
    std::fs::write(&path, b"broken image")?;
    let ctx = Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, String::new());
    app.event(&ctx, Event::Progress("3".into(), 0.75, None));
    app.open_media("本地 · 错误.png".into(), Some(path.clone()))?;
    assert!(app.open(None).is_err());
    wait_media(&ctx, &mut app);
    assert!(app.status.contains("媒体读取失败"));
    assert!(app.gallery.nodes.is_empty());
    assert_eq!(app.active, "3");
    assert_eq!(app.progress, 0.75);
    std::fs::File::create(&path)?.set_len((128 << 20) + 1)?;
    assert!(
        crate::media::local(&path)
            .err()
            .unwrap()
            .to_string()
            .contains("128 MiB")
    );
    Ok(())
}

/// 按窗口实际的文件拖入路径送入 egui。应用只应读取路径，
/// 不能把整张大图复制进每帧的 RawInput。
#[derive(Debug)]
struct Dropped(PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("不应复制原始图像")
    }
}
fn drop_image(ctx: &Context, app: &mut App, path: &std::path::Path) {
    let raw = egui::RawInput {
        dropped_files: vec![std::sync::Arc::new(Dropped(path.to_owned()))],
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        ..Default::default()
    };
    ctx.run_ui(raw, |ui| app.ui(ui)).textures_delta.clear();
}

#[test]
fn embedded_png_viewer_drag_and_priority() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, String::new());
    let api = json!({"3":{"class_type":"PrimitiveStringMultiline","inputs":{"value":"中文 🌅"},"_meta":{"title":"画面"}}});
    let write = |name: &str, prompt: Option<&str>, late: Option<&str>| -> Result<PathBuf> {
        let file = tmp.path().join(name);
        let mut enc = png::Encoder::new(std::fs::File::create(&file)?, 3, 2);
        if let Some(data) = prompt {
            enc.add_itxt_chunk("prompt".into(), data.into())?;
        }
        let mut w = enc.write_header()?;
        w.write_image_data(&[33; 6])?;
        if let Some(workflow) = late {
            w.write_text_chunk(&png::text_metadata::ZTXtChunk::new("workflow", workflow))?;
        }
        w.finish()?;
        Ok(file)
    };
    let api_file = write("带参数.PNG", Some(&api.to_string()), None)?;
    let before = std::fs::read(&api_file)?;
    // zTXt 需要 Latin-1，模拟后端把中文转成 JSON Unicode 转义的写法。
    let canvas = r#"{"nodes":[],"links":[],"extra":{"note":"\u753b\u5e03"}}"#;
    let full = write("画布.png", Some(&api.to_string()), Some(canvas))?;
    assert_eq!(load(&full)?, parse(canvas)?);
    let bad = write("损坏.png", Some(&api.to_string()), Some("{"))?;
    assert!(read_data(&bad).is_err());
    assert!(read_data(&write("无效.png", Some("{}"), None)?).is_err());
    drop_image(&ctx, &mut app, &api_file);
    assert!(
        app.status.contains("连接后端") && app.tab_count() == 1 && !app.working(),
        "{}",
        app.status
    );
    app.catalog = json!({"PrimitiveStringMultiline":{"input":{"required":{"value":["STRING",{"multiline":true}]}},"output":["STRING"]}});
    drop_image(&ctx, &mut app, &api_file);
    assert_eq!(app.tab_count(), 2, "{}", app.status);
    assert_eq!(app.path.as_ref(), Some(&api_file));
    assert!(app.doc != app.saved && app.gallery.nodes.is_empty());
    assert_eq!(prompt::export_graph(&app.doc, &app.catalog)?, api);
    let restored = app.doc.clone();
    drop_image(&ctx, &mut app, &api_file);
    assert_eq!(app.tab_count(), 2);
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    for label in ["文件", "查看工作流原图", "打开工作流"] {
        let at = text_control(&ctx, &mut app, label, 0.);
        gesture(&ctx, &mut app, at, at);
        wait_media(&ctx, &mut app);
        tick(&ctx, &mut app, vec![]);
    }
    assert!(app.tab_count() == 3 && app.path.is_none() && app.doc != app.saved);
    assert_eq!(app.doc, restored);
    app.activate(1)?;
    app.clear_previews()?;
    app.activate(2)?;
    app.write_document(&tmp.path().join("另存.json"))?;
    assert_eq!(app.doc, restored);
    assert_eq!(std::fs::read(&api_file)?, before);
    let blank = write("无元数据.png", None, None)?;
    drop_image(&ctx, &mut app, &blank);
    wait_media(&ctx, &mut app);
    assert!(app.gallery.opened);
    let at = text_control(&ctx, &mut app, "打开工作流", 0.);
    gesture(&ctx, &mut app, at, at);
    assert!(app.gallery.opened && app.gallery.notice.contains("不含"));
    assert!(app.tab_count() == 3 && app.doc == restored && app.serial == 0);
    let at = text_control(&ctx, &mut app, "打开执行图", 0.);
    gesture(&ctx, &mut app, at, at);
    assert!(app.gallery.opened && app.gallery.notice.contains("不含执行图"));
    assert!(app.tab_count() == 3 && app.doc == restored && app.serial == 0);

    // 两条入口读取同一个 PNG。画布特意留空，避免把错误地重读 workflow
    // 当作成功恢复了执行参数。失败和另存时均不能改变原图或来源标签。
    let original = std::fs::read(&full)?;
    let ctx = Context::default();
    let mut dual = App::new(empty_workflow(), None, String::new());
    dual.catalog = app.catalog.clone();
    drop_image(&ctx, &mut dual, &full);
    assert_eq!(dual.doc, parse(canvas)?);
    let malformed = write("损坏执行图.png", Some("{"), Some(canvas))?;
    assert!(dual.open_png_prompt(&malformed).is_err());
    assert_eq!(dual.doc, parse(canvas)?);
    assert_eq!(read_png_prompt(&bad)?, api);
    for (index, labels) in [
        vec!["文件", "打开原图执行图"],
        vec!["文件", "查看工作流原图", "打开执行图"],
    ]
    .iter()
    .enumerate()
    {
        for &label in labels {
            for _ in 0..3 {
                tick(&ctx, &mut dual, vec![]);
            }
            let at = text_control(&ctx, &mut dual, label, 0.);
            gesture(&ctx, &mut dual, at, at);
            wait_media(&ctx, &mut dual);
        }
        assert_eq!(dual.tab_count(), 3 + index);
        assert!(dual.path.is_none() && dual.saved.is_null() && dual.serial == 0);
        assert_eq!(prompt::export_graph(&dual.doc, &dual.catalog)?, api);
        dual.activate(1)?;
        assert_eq!(dual.doc, parse(canvas)?);
        assert_eq!(dual.path.as_ref(), Some(&full));
    }
    assert_eq!(std::fs::read(&full)?, original);
    println!(
        "embedded_ui drag=match late_workflow=preferred disconnected=unchanged viewer=match save=match no_metadata=preview source=unchanged submitted=0"
    );
    Ok(())
}

/// 真正通过 /prompt 提交一次内置六节点图，刻意不发送 extra_pnginfo。
/// 再从任务面板打开并验证返回原图与新画布可以独立重建同一执行图。
#[test]
fn embedded_history_image_and_output() -> Result<()> {
    const BASE: &str = "http://127.0.0.1:18189";
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let api: V = serde_json::from_str(include_str!("../../examples/api/gradient.json"))?;
    let http = backend::http();
    let reply: V = http
        .post(format!("{BASE}/prompt"))
        .send_json(json!({"prompt":api}))?
        .body_mut()
        .read_json()?;
    let id = reply["prompt_id"].as_str().context("无任务 ID")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let expected = loop {
        let history = backend::get(&http, &format!("{BASE}/history/{id}"))?;
        if let Some(entry) = history.get(id) {
            assert!(entry["prompt"][3]["extra_pnginfo"].is_null());
            break entry["prompt"][2].clone();
        }
        ensure!(std::time::Instant::now() < deadline, "未收到任务结果");
        std::thread::sleep(Duration::from_millis(30));
    };
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, BASE.into());
    app.job_action(jobs::Action::Restore(id.into()));
    while app.working() {
        let event = app.rx.recv_timeout(Duration::from_secs(30))?;
        app.event(&ctx, event);
    }
    assert!(app.status.contains("已恢复 API"), "{}", app.status);
    assert!(app.tab_count() == 2 && app.doc != app.saved && app.path.is_none());
    let frame = app.gallery.nodes["6"][0].original.as_ref().unwrap().clone();
    let data = read_data(&frame.path)?;
    assert_eq!(frame.size, [768, 512]);
    assert_eq!(data, expected);
    let restored = app.doc.clone();
    assert_eq!(prompt::compile(&restored, &app.catalog)?, expected);
    app.open_preview_graph(&frame)?;
    assert!(app.doc == restored && app.serial == 0 && app.tab_count() == 3);
    // 取相同节点的原始文件比较像素，避免仅验证缩略图尺寸与节点数量。
    let pixels = |file: &std::path::Path| -> Result<image::RgbImage> {
        Ok(image::load_from_memory(&std::fs::read(file)?)?.to_rgb8())
    };
    let before = pixels(&frame.path)?;
    app.start(true);
    super::tests::wait_for_preview(&ctx, &mut app);
    let after = pixels(&app.gallery.nodes["6"][0].original.as_ref().unwrap().path)?;
    assert!(before == after);
    println!(
        "embedded_history catalog=loaded outputs=matched api=matched viewer=matched auto_submission=0 explicit_rerun=1 pixels=393216 rgb=match"
    );
    Ok(())
}

/// 独立于真实素材，复用项目的合成短片。只在显式生成了四个变体时运行。
#[test]
#[ignore = "先运行 python scripts/compat/film.py"]
fn embedded_video_drag_play_and_restore() -> Result<()> {
    check_video_roundtrip("filmqa", "mp4", ["MOV", "M4V"])
}

/// 工作流读取本身不需 FFmpeg，下面还点击播放器，显式启用软件解码。
#[test]
#[ignore = "用 film.py --ebml 生成合成短片并允许 FFmpeg 播放"]
fn embedded_ebml_drag_play_and_restore() -> Result<()> {
    check_video_roundtrip("ebmlqa", "webm", ["WEBM", "webm"])?;
    check_video_roundtrip("ebmlqa", "mkv", ["MKV", "mkv"])
}

fn check_video_roundtrip(prefix: &str, format: &str, extensions: [&str; 2]) -> Result<()> {
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, String::new());
    let dir = tempfile::tempdir()?;
    let copy = |mode: &str, ext: &str| -> Result<PathBuf> {
        let dst = dir.path().join(format!("短片-{mode}.{ext}"));
        std::fs::copy(format!("target/{prefix}-{mode}.{format}"), &dst)?;
        Ok(dst)
    };
    let path = copy("both", extensions[0])?;
    let doc = load(std::path::Path::new("examples/gradient.json"))?;
    let before = std::fs::read(&path)?;
    for _ in 0..2 {
        drop_image(&ctx, &mut app, &path);
    }
    assert_eq!(app.tab_count(), 2, "{}", app.status);
    assert_eq!(app.doc, doc);
    assert!(app.gallery.nodes.is_empty());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    for label in ["文件", "查看工作流原视频", "打开工作流"] {
        let pos = text_control(&ctx, &mut app, label, 0.);
        gesture(&ctx, &mut app, pos, pos);
        wait_media(&ctx, &mut app);
        tick(&ctx, &mut app, vec![]);
    }
    assert!(app.tab_count() == 3 && app.path.is_none() && app.saved.is_null());
    assert_eq!(app.doc, doc);
    app.activate(1)?;
    app.clear_previews()?;
    app.activate(2)?;
    app.write_document(&dir.path().join("画布.json"))?;
    assert_eq!(std::fs::read(&path)?, before);
    drop_image(&ctx, &mut app, &copy("invalid", format)?);
    assert!(app.status.contains("workflow") && app.tab_count() == 3 && app.doc == doc);
    drop_image(&ctx, &mut app, &copy("api", extensions[1])?);
    assert!(app.status.contains("连接后端") && app.tab_count() == 3);
    drop_image(&ctx, &mut app, &copy("plain", format)?);
    wait_media(&ctx, &mut app);
    assert!(app.gallery.opened && app.serial == 0 && app.doc == doc);
    println!(
        "embedded_video type={format} drag=match duplicate=focus viewer=match source=unchanged invalid=unchanged disconnected=unchanged plain=preview submitted=0"
    );
    Ok(())
}

/// 只处理用户显式指定的本地输出目录，用独立的 FFprobe 核对完整 JSON。
/// 不解码帧，不启动后端，不保存画布或截图，失败信息只含序号。
#[test]
#[ignore = "设置 BETTER_CUI_TEST_VIDEO_HISTORY 并安装 ffprobe"]
fn embedded_video_history() -> Result<()> {
    let root =
        PathBuf::from(std::env::var_os("BETTER_CUI_TEST_VIDEO_HISTORY").context("未指定输出目录")?);
    let mut dirs = vec![root];
    let mut files = vec![];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
            {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    ensure!(!files.is_empty(), "没有 MP4 文件");
    let (mut canvas, mut api, mut plain) = (0, 0, 0);
    // 快照缺少插件时沿用导入逻辑的占位节点。只验证可查看，不能算可执行。
    let catalog = if let Some(path) = std::env::var_os("BETTER_CUI_TEST_VIDEO_CATALOG") {
        crate::compat::read_catalog(std::path::Path::new(&path))?
    } else {
        json!({})
    };
    let mut placeholders = 0;
    let mut cpu = crate::native::Cpu::new();
    for (index, path) in files.iter().enumerate() {
        let mut probe = std::process::Command::new("ffprobe");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            probe.creation_flags(0x08000000);
        }
        let output = probe
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-f",
                "mov",
                "-show_entries",
                "format_tags=workflow,prompt",
                "-of",
                "json",
            ])
            .arg(path)
            .output()?;
        ensure!(output.status.success(), "样本 {index} 探测失败");
        let meta: V = serde_json::from_slice(&output.stdout)?;
        let tags = &meta["format"]["tags"];
        let result = read_data(path);
        let Some(text) = tags["workflow"]
            .as_str()
            .or_else(|| tags["prompt"].as_str())
        else {
            ensure!(
                result.is_err_and(|e| e.is::<NoGraph>()),
                "样本 {index} 纯视频识别失败"
            );
            plain += 1;
            continue;
        };
        let actual = result?;
        ensure!(
            actual == serde_json::from_str::<V>(text)?,
            "样本 {index} 元数据差异"
        );
        if crate::api_import::is_api(&actual) {
            let doc = crate::api_import::restore(&actual, &catalog)?;
            verify_links(&doc)?;
            let nodes = list(&doc["nodes"]);
            ensure!(
                nodes.len() == actual.as_object().unwrap().len(),
                "样本 {index} 节点丢失"
            );
            placeholders += nodes
                .iter()
                .filter(|n| n["properties"]["better_cui_api_placeholder"] == true)
                .count();
            let mut app = App::new(doc, None, String::new());
            cpu.snapshot(&mut app, None)?;
            ensure!(app.serial == 0, "样本 {index} 意外运行");
            api += 1;
        } else {
            let mut app = App::new(validate(actual)?, None, String::new());
            cpu.snapshot(&mut app, None)?;
            ensure!(
                app.serial == 0 && app.doc == serde_json::from_str::<V>(text)?,
                "样本 {index} 渲染修改了源图"
            );
            canvas += 1;
        }
    }
    println!(
        "embedded_history_video files={} canvas_rendered={canvas} api_rendered={api} placeholders={placeholders} plain={plain} ffprobe=match submitted=0",
        files.len()
    );
    Ok(())
}

/// 拖入的图片比查看器的缩略图大。先上传并执行，再把后端输出作为替换来源，
/// 同时验证第二次提交保留第一轮的内嵌元数据。只向显式指定的隔离服务发送合成图。
#[test]
#[ignore = "两次上传和两次隔离 CPU 后端执行"]
fn preview_input_roundtrip() -> Result<()> {
    use super::tests::wait_for_preview;
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "需要隔离后端");
    let mut a = App::new(empty_workflow(), None, base.clone());
    let ctx = Context::default();
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("测试原图.png");
    let image = image::RgbaImage::from_fn(2153, 129, |x, y| {
        image::Rgba([x as u8, y as u8, (x + y) as u8, (x * y) as u8])
    });
    image.save(&path)?;
    let bytes = std::fs::read(&path)?;
    let read_input = |name: &str| -> Result<Vec<u8>> {
        let url = backend::image_url(&base, &mask::descriptor(name)?)?;
        Ok(backend::http()
            .get(url.as_str())
            .call()?
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_vec()?)
    };
    let click = |app: &mut App, label: &str| {
        for _ in 0..2 {
            tick(&ctx, app, vec![]);
        }
        let pos = text_control(&ctx, app, label, 0.);
        gesture(&ctx, app, pos, pos);
    };
    let before = a.doc.clone();
    drop_image(&ctx, &mut a, &path);
    wait_media(&ctx, &mut a);
    let (source, i) = a.gallery.test_opened().context("未打开本地图片")?;
    assert!(a.gallery.nodes[source][i].thumb.resolution()[0] < 2153);
    // 后续读取必须来自点击时的临时副本。
    std::fs::remove_file(&path)?;
    click(&mut a, "用作输入");
    assert!(!a.working() && a.doc == before && a.catalog.is_null());
    click(&mut a, "上传并新建");
    wait_media(&ctx, &mut a);
    assert!(!a.gallery.opened && a.undo.len() == 1, "{}", a.status);
    let name = mask::filename(&a.g()["nodes"][0]).to_owned();
    assert!(read_input(&name)? == bytes);
    // 不刷新目录就清缓存。必须能从原服务重新取回输入预览，不能依赖仍在内存的原图。
    a.clear_previews()?;
    let key_input = crate::gallery::input_key(&name);
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while !a.gallery.nodes.contains_key(&key_input) {
        tick(&ctx, &mut a, vec![]);
        ensure!(std::time::Instant::now() < until, "清理后未能恢复输入预览");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.gallery.nodes[&key_input][0].thumb.resolution()[0], 1024);
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(true);
    a.add_preview(0, 0)?;
    let output = key(&a.g()["nodes"][1]["id"]);
    let linked = a.doc.clone();
    let expected = image::DynamicImage::ImageRgba8(image).to_rgb8();
    for pass in 0..2 {
        a.start(true);
        wait_for_preview(&ctx, &mut a);
        let original = a.gallery.nodes[&output][0]
            .original
            .clone()
            .context("执行结果缺原图")?;
        let png = std::fs::read(&original.path)?;
        assert!(image::load_from_memory(&png)?.to_rgb8() == expected);
        if pass == 0 {
            assert!(read_data(&original.path).is_ok());
            a.canvas.selected = vec![0];
            a.gallery.open(&output, 0);
            click(&mut a, "用作输入");
            click(&mut a, "上传并替换");
            wait_media(&ctx, &mut a);
            let next = mask::filename(&a.g()["nodes"][0]);
            assert_ne!(next, name, "{}", a.status);
            assert!(read_input(next)? == png);
            assert_eq!(a.doc["links"], linked["links"]);
            let cached = &a.gallery.nodes[&crate::gallery::input_key(next)][0];
            assert!(std::sync::Arc::ptr_eq(
                &original,
                cached.original.as_ref().unwrap()
            ));
            a.history(false);
            assert_eq!(a.doc, linked);
            a.history(true);
        }
    }
    println!(
        "preview_input uploads=2 exact_bytes=2 reloaded=1 rgb_exact_pixels={} executions=2 undo_redo=2",
        2153 * 129 * 2
    );
    Ok(())
}

/// 预期数据来自发给原版后端的请求，不能由待测读取器反推。还要经过缓存副本、
/// 查看器入口和正式执行图导出，覆盖无扩展名临时文件和只存 prompt 的情况。
#[test]
#[ignore = "由 scripts/compat/audio_workflow.py 提供原版 ComfyUI 输出"]
fn audio_metadata_live() -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("BETTER_CUI_AUDIO_CASES").context("缺少音频样本")?,
    );
    let read =
        |name: &str| -> Result<V> { Ok(serde_json::from_slice(&std::fs::read(root.join(name))?)?) };
    let cases = read("cases.json")?;
    let catalog = read("catalog.json")?;
    let mut seen = std::collections::BTreeSet::new();
    for c in list(&cases) {
        let file = text(&c["file"]);
        let path = root.join(file);
        let bytes = std::fs::read(&path)?;
        let canvas = !c["workflow"].is_null();
        let expected = if canvas { &c["workflow"] } else { &c["prompt"] };
        assert_eq!(&read_data(&path)?, expected, "{file}");
        let (_, source) = crate::media::local(&path)?;
        assert!(source.media.is_some_and(|info| info.has_audio()));
        assert_eq!(std::fs::read(&source.path)?, bytes);
        assert!(seen.insert((source.extension, canvas)));
        let mut app = App::new(empty_workflow(), None, String::new());
        app.event(&Context::default(), Event::Catalog(catalog.clone()));
        app.open_preview_graph(&source)?;
        verify_links(&app.doc)?;
        assert!(
            app.tab_count() == 2 && app.path.is_none() && app.serial == 0 && app.saved.is_null()
        );
        if canvas {
            assert_eq!(&app.doc, expected, "{file}");
        }
        assert_eq!(
            prompt::export_graph(&app.doc, &catalog)?,
            c["prompt"],
            "{file}"
        );
        if file == "workflow.flac" {
            let ctx = Context::default();
            let mut editor = App::new(empty_workflow(), None, String::new());
            for _ in 0..3 {
                tick(&ctx, &mut editor, vec![]);
            }
            for _ in 0..2 {
                drop_image(&ctx, &mut editor, &path);
            }
            assert_eq!(editor.tab_count(), 2);
            for label in ["文件", "查看工作流原音频", "打开工作流"] {
                let pos = text_control(&ctx, &mut editor, label, 0.);
                gesture(&ctx, &mut editor, pos, pos);
                wait_media(&ctx, &mut editor);
                tick(&ctx, &mut editor, vec![]);
            }
            assert!(
                editor.tab_count() == 3
                    && editor.path.is_none()
                    && editor.saved.is_null()
                    && editor.serial == 0
            );
            assert_eq!(&editor.doc, expected);
        }
        assert_eq!(std::fs::read(path)?, bytes);
    }
    assert_eq!(seen.len(), 6);
    println!("audio_metadata_live files=6 graphs=6 submitted=0");
    Ok(())
}
