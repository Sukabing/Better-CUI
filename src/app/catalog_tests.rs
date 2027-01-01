//! 离线目录只描述节点。测试覆盖 UI、快捷键和提交入口，防止旧地址被隐式复用。
//! 真实文件只在显式启用的只读测试中出现，日志只含计数。
use super::tests::{gesture, text_control, tick};
use super::*;
use crate::compat;
use egui::Context;
use std::net::TcpListener;

#[path = "input_order_tests.rs"]
mod order;

fn custom_catalog() -> V {
    json!({"LocalChoice": {
        "name":"LocalChoice","category":"test","output":[], "output_node":true,
        "input":{"required":{"flavor":[["first","second"]]}}
    }})
}

fn refresh_key(ctx: &Context, a: &mut App, modifiers: egui::Modifiers, pressed: bool) {
    tick(
        ctx,
        a,
        vec![egui::Event::Key {
            key: Key::R,
            physical_key: None,
            pressed,
            modifiers,
            // egui 会根据跨帧的按下和松开重新计算 repeat。
            repeat: false,
        }],
    );
}

/// 不依赖已有服务。只有用户明确按下 R 时才允许读目录和搜索权重，不能提交画布。
#[test]
fn refresh_key_reads_catalog_once() -> Result<()> {
    use egui::Modifiers;
    use std::io::{BufRead, BufReader, Write};

    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let ctx = Context::default();
    let base = format!("http://{}", listener.local_addr()?);
    let mut a = App::new(parse(crate::SAMPLE)?, None, base);
    let before = a.doc.clone();
    tick(&ctx, &mut a, vec![]);
    for mods in [Modifiers::SHIFT, Modifiers::CTRL, Modifiers::ALT] {
        refresh_key(&ctx, &mut a, mods, true);
        refresh_key(&ctx, &mut a, mods, false);
    }
    a.widget = Some((0, 0, Pos2::ZERO));
    refresh_key(&ctx, &mut a, Modifiers::NONE, true);
    refresh_key(&ctx, &mut a, Modifiers::NONE, false);
    a.widget = None;
    a.busy = true;
    refresh_key(&ctx, &mut a, Modifiers::NONE, true);
    refresh_key(&ctx, &mut a, Modifiers::NONE, false);
    a.busy = false;
    assert_eq!(a.weight_request, 0);

    refresh_key(&ctx, &mut a, Modifiers::NONE, true);
    assert!(a.busy && a.weight_request == 1);
    let limit = Duration::from_secs(5);
    let deadline = std::time::Instant::now() + limit;
    for (path, body) in [
        ("/object_info", custom_catalog()),
        (
            "/assets/sorted-custom-node-map.json",
            json!({"LocalChoice": 3}),
        ),
    ] {
        let mut socket = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    ensure!(std::time::Instant::now() < deadline, "未收到 {path}");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.into()),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(limit))?;
        let mut lines = BufReader::new(&socket).lines();
        assert_eq!(lines.next().unwrap()?, format!("GET {path} HTTP/1.1"));
        for line in lines {
            if line?.is_empty() {
                break;
            }
        }
        let body = body.to_string();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
    }
    // 刷新完成后仍未松开按键，此时不能靠 busy 标记掩盖重复请求。
    while a.search_weights.is_empty() {
        let event = a.rx.recv_timeout(limit)?;
        a.event(&ctx, event);
    }
    assert_eq!(a.catalog, custom_catalog());
    refresh_key(&ctx, &mut a, Modifiers::NONE, true);
    refresh_key(&ctx, &mut a, Modifiers::NONE, false);
    assert_eq!(a.weight_request, 1);
    assert!(!a.working() && a.serial == 0 && a.doc == before && a.undo.is_empty());
    Ok(())
}

#[test]
fn snapshot_preserves_custom_options_and_all_tabs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let snapshot = tmp.path().join("节点目录.json");
    let source = tmp.path().join("api.json");
    let api = json!({"7":{"class_type":"LocalChoice","inputs":{"flavor":"second"}}});
    write_new_json(&source, &api)?;
    let base = "http://127.0.0.1:8188";
    let mut a = App::new(parse(crate::SAMPLE)?, None, base.into());
    let original = a.doc.clone();
    a.checkpoint();
    a.edit()["nodes"][0]["title"] = json!("未保存");
    a.event(&Context::default(), Event::Catalog(custom_catalog()));
    assert!(write_json_file(&snapshot, &a.catalog, Some(1)).is_err());
    assert!(!snapshot.exists());
    a.save_catalog(&snapshot)?;
    let bytes = std::fs::read(&snapshot)?;
    assert!(a.save_catalog(&snapshot).is_err());
    assert_eq!(std::fs::read(&snapshot)?, bytes);
    assert!(a.use_snapshot(api.clone()).is_err());
    assert_eq!(a.base, base);
    a.use_snapshot(compat::read_catalog(&snapshot)?)?;
    a.open(Some(source.clone()))?;
    assert_eq!(a.tab_count(), 2);
    assert!(a.path.is_none() && a.saved.is_null());
    let recovered = a.doc.clone();
    let restored = prompt::export_graph(&a.doc, &a.catalog)?;
    assert_eq!(restored["7"]["inputs"], api["7"]["inputs"]);
    a.prepare_api()?;
    a.use_snapshot(custom_catalog())?;
    assert!(a.api_dialog.is_none() && a.base.is_empty());
    assert_eq!(a.server_address(), base);
    a.activate(0)?;
    assert_eq!(a.doc["nodes"][0]["title"], "未保存");
    a.history(false);
    assert_eq!(a.doc, original);
    a.activate(1)?;
    assert_eq!(a.doc, recovered);
    assert_eq!(read_data(&source)?, api);
    assert_eq!(a.serial, 0);
    Ok(())
}

#[test]
fn snapshot_blocks_window_actions_and_requires_explicit_reconnect() -> Result<()> {
    // 监听端不回复任何数据，意外请求会留在 accept 队列里。
    let sentinel = TcpListener::bind("127.0.0.1:0")?;
    sentinel.set_nonblocking(true)?;
    let base = format!("http://{}", sentinel.local_addr()?);
    let ctx = Context::default();
    let mut a = App::new(parse(crate::SAMPLE)?, None, base.clone());
    let original = a.doc.clone();
    a.jobs.open = true;
    a.models.open = true;
    a.auto_triggers = true;
    a.pending_triggers.push(json!(7));
    a.use_snapshot(custom_catalog())?;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    for label in ["任务", "模型", "运行   Ctrl+Enter"] {
        let at = text_control(&ctx, &mut a, label, 0.);
        gesture(&ctx, &mut a, at, at);
    }
    assert!(!a.jobs.open && !a.models.open && !a.auto_triggers && a.pending_triggers.is_empty());
    let generation = a.weight_request;
    refresh_key(&ctx, &mut a, egui::Modifiers::NONE, true);
    refresh_key(&ctx, &mut a, egui::Modifiers::NONE, false);
    assert_eq!(a.weight_request, generation);
    assert!(a.server_edit.is_none() && a.base.is_empty() && a.catalog == custom_catalog());
    a.run_shortcut(egui::Modifiers::CTRL);
    assert!(a.status.contains("离线"));
    a.start(false);
    a.enqueue(true);
    a.enqueue_targets(false, vec!["6".into()]);
    a.sync_triggers(0);
    a.focus_models(0, 0);
    assert!(a.open_media("x.mp4".into(), None).is_err());
    assert!(
        a.load_mask(json!({"widgets_values":["x.png"]}), None)
            .is_err()
    );
    assert!(a.upgrades(&ctx, false).is_err());
    assert!(a.run_selected().is_err());
    assert!(a.attach_previews(&[(0, 0)], true).is_err());
    assert!(a.open_models(&ctx, false, false).is_err());
    assert!(a.connect_to("invalid").is_err());
    assert_eq!(a.doc, original);
    assert!(a.undo.is_empty() && !a.working() && a.serial == 0 && !a.models.open);
    for label in ["文件", "打开离线节点目录", "另存节点目录"] {
        let at = text_control(&ctx, &mut a, label, 0.);
        if label == "文件" {
            gesture(&ctx, &mut a, at, at);
        }
    }
    egui::Popup::close_all(&ctx);
    tick(&ctx, &mut a, vec![]);
    let at = text_control(&ctx, &mut a, "连接后端", 100.);
    gesture(&ctx, &mut a, at, at);
    assert_eq!(a.server_edit.as_ref(), Some(&base));
    assert!(a.base.is_empty() && !a.working());
    assert_eq!(
        sentinel.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn snapshot_rejects_switch_during_pending_work() -> Result<()> {
    let mut a = App::new(parse(crate::SAMPLE)?, None, "http://127.0.0.1:8188".into());
    a.runs.insert(1, "running".into());
    assert!(a.use_snapshot(custom_catalog()).is_err());
    assert!(a.reconnect.is_none() && !a.base.is_empty());
    a.runs.clear();
    a.use_snapshot(custom_catalog())?;
    a.busy = true;
    assert!(a.connect_to("http://127.0.0.1:8188").is_err());
    assert!(a.base.is_empty());
    assert_eq!(a.catalog, custom_catalog());
    Ok(())
}

#[test]
#[ignore = "隔离后端只读目录，用户工作流仅在本机编译"]
fn snapshot_server_roundtrip() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(crate::valid_server(&base), "测试地址无效");
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("object_info.json");
    let ctx = Context::default();
    let mut a = App::new(parse(crate::SAMPLE)?, None, base.clone());
    a.use_snapshot(custom_catalog())?;
    a.connect_to(&base)?;
    let stop = std::time::Instant::now() + Duration::from_secs(30);
    while a.busy {
        a.drain_events(&ctx);
        ensure!(std::time::Instant::now() < stop, "读取测试目录超时");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(a.base, base);
    assert!(a.reconnect.is_none() && a.catalog.is_object());
    a.save_catalog(&path)?;
    let live = a.catalog.take();
    a.use_snapshot(compat::read_catalog(&path)?)?;
    assert!(live == a.catalog);
    a.open(Some("examples/api/gradient.png".into()))?;
    a.prepare_api()?;
    let (mut files, mut compiled, mut exported) = (0, 0, 0);
    if let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") {
        for entry in std::fs::read_dir(folder)? {
            let p = entry?.path();
            if !p
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&p)?;
            files += 1;
            // 文件名前缀可按当前时间展开。比较是否能导出及运行，目录本身已逐字段比对。
            let ready = prompt::compile(&doc, &a.catalog).is_ok();
            let draft = prompt::export_graph(&doc, &a.catalog).is_ok();
            assert_eq!(ready, prompt::compile(&doc, &live).is_ok());
            assert_eq!(draft, prompt::export_graph(&doc, &live).is_ok());
            compiled += usize::from(ready);
            exported += usize::from(draft);
        }
    }
    assert_eq!(a.serial, 0);
    println!(
        "snapshot types={} identical=true files={files} compiled={compiled} exported={exported} submitted=0",
        a.catalog.as_object().unwrap().len()
    );
    Ok(())
}
