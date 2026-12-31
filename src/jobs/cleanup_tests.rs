use super::*;
use egui::{Context as UiContext, Event as Input, Modifiers, PointerButton};
use std::io::{BufRead, BufReader, Read, Write};

fn page(entries: &[(&str, &str)]) -> Page {
    Page {
        rows: entries
            .iter()
            .map(|&(id, status)| Row {
                id: id.into(),
                status: status.into(),
                priority: 0.,
                seconds: None,
                output: String::new(),
                preview: None,
                inspect: None,
            })
            .collect(),
        total: entries.len(),
        legacy: false,
    }
}

fn click(ctx: &UiContext, s: &mut Selection, base: &str, page: &Page, name: &str) {
    let mut frame = |events| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(275.);
                s.controls(ui, base, page, Scope::All, false);
            },
        );
        out.textures_delta.clear();
        out.shapes
    };
    frame(vec![]);
    let pos = frame(vec![])
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.text() == name
            {
                return Some(t.pos + t.galley.size() * 0.5);
            }
            None
        })
        .unwrap_or_else(|| panic!("找不到 {name}"));
    let button = |pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Input::PointerMoved(pos), button(true)]);
    frame(vec![button(false)]);
}

#[test]
fn selection_follows_id_but_invalidates_confirmation_on_change() {
    let base = "http://localhost:0";
    let ctx = UiContext::default();
    let mut p = page(&[
        ("a", "completed"),
        ("b", "failed"),
        ("c", "cancelled"),
        ("x", "pending"),
        ("y", "in_progress"),
        ("z", "unknown"),
    ]);
    let mut s = Selection::default();
    for name in ["管理历史…", "全选本页历史", "删除所选 3 条…"] {
        click(&ctx, &mut s, base, &p, name);
    }
    assert!(s.pending.is_none());
    assert_eq!(
        s.selected.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    p.rows.reverse();
    s.reconcile(base, &p, Scope::All);
    assert!(matches!(s.confirm, Some(Confirm::Selected)));
    p.rows.last_mut().unwrap().status = "failed".into();
    s.dispatch(base, &p, Scope::All);
    assert!(s.confirm.is_none() && s.pending.is_none());
    assert!(!s.selected.contains_key("a"));
    click(&ctx, &mut s, base, &p, "删除所选 2 条…");
    s.dispatch("http://localhost:1", &p, Scope::All);
    assert!(s.pending.is_none() && s.source.is_none() && s.selected.is_empty());
}

#[test]
fn clear_requires_explicit_acknowledgement_and_stable_page() {
    let base = "http://localhost:0";
    let ctx = UiContext::default();
    let mut p = page(&[("one", "completed")]);
    let mut s = Selection::default();
    assert!(!can_clear(&p, Scope::Completed));
    p.legacy = true;
    assert!(!can_clear(&p, Scope::All));
    p.legacy = false;
    for name in ["管理历史…", "清空全部历史…", "确认全部清空"] {
        click(&ctx, &mut s, base, &p, name);
    }
    assert!(s.pending.is_none());
    click(&ctx, &mut s, base, &p, "我确认可以清空整个后端的历史");
    assert!(matches!(
        s.confirm,
        Some(Confirm::All {
            acknowledged: true,
            ..
        })
    ));
    p.total += 1;
    s.dispatch(base, &p, Scope::All);
    assert!(s.pending.is_none() && s.confirm.is_none());
    click(&ctx, &mut s, base, &p, "清空全部历史…");
    click(&ctx, &mut s, base, &p, "返回选择");
    assert!(s.pending.is_none() && s.confirm.is_none());
}

#[test]
fn navigation_drops_selection_but_preserves_outstanding_request() {
    let ctx = UiContext::default();
    let mut d = Drawer::default();
    d.cleanup.source = Some("http://localhost:0".into());
    d.cleanup.selected.insert("x".into(), "failed".into());
    d.cleanup.confirm = Some(Confirm::Selected);
    d.change_page(PAGE);
    assert!(d.cleanup.source.is_none() && d.cleanup.confirm.is_none());
    let (tx, rx) = mpsc::channel();
    d.cleanup.pending = Some(rx);
    d.close();
    d.select(Query::default());
    assert!(d.poll_history(&ctx).is_none());
    tx.send(Err(anyhow::anyhow!("拒绝请求"))).unwrap();
    assert!(d.poll_history(&ctx).is_some());
    assert!(d.cleanup.notice.contains("拒绝请求"));
    assert!(d.poll_history(&ctx).is_none());
}

#[test]
fn escape_leaves_confirmation_then_selection_without_a_request() -> Result<()> {
    let sentinel = std::net::TcpListener::bind("127.0.0.1:0")?;
    sentinel.set_nonblocking(true)?;
    let base = format!("http://{}", sentinel.local_addr()?);
    let mut app = crate::app::App::new(graph::parse(crate::SAMPLE)?, None, base.clone());
    let ctx = UiContext::default();
    app.jobs.open = true;
    app.jobs.page = page(&[("a", "failed")]);
    app.jobs.cleanup.source = Some(base);
    app.jobs
        .cleanup
        .selected
        .insert("a".into(), "failed".into());
    app.jobs.cleanup.confirm = Some(Confirm::Selected);
    let escape = |app: &mut crate::app::App| {
        let key = |pressed| Input::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        app.jobs.updated = Some(Instant::now());
        ctx.run_ui(
            egui::RawInput {
                events: vec![key(true), key(false)],
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440., 900.),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui),
        )
        .textures_delta
        .clear();
    };
    escape(&mut app);
    assert!(app.jobs.cleanup.confirm.is_none() && app.jobs.cleanup.selected.contains_key("a"));
    escape(&mut app);
    assert!(app.jobs.cleanup.source.is_none() && app.jobs.cleanup.selected.is_empty());
    assert!(app.jobs.open && !app.working());
    assert_eq!(
        sentinel.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn closed_drawer_drains_receipt_before_backend_change_and_discards_stale_page() -> Result<()> {
    let sentinel = std::net::TcpListener::bind("127.0.0.1:0")?;
    sentinel.set_nonblocking(true)?;
    let base = format!("http://{}", sentinel.local_addr()?);
    let mut app = crate::app::App::new(graph::parse(crate::SAMPLE)?, None, base.clone());
    let original = app.doc.clone();
    let catalog = json!({"Preview": {
        "name": "Preview", "category": "test", "output": [], "output_node": true,
        "input": {"required": {}}
    }});
    let (stale, page_rx) = mpsc::channel();
    let (receipt, rx) = mpsc::channel();
    app.jobs.page = page(&[("old", "completed")]);
    app.jobs.pending = Some(page_rx);
    app.jobs.cleanup.pending = Some(rx);
    app.jobs.close();
    assert!(app.working());
    assert!(app.use_snapshot(catalog.clone()).is_err());
    assert_eq!(app.base, base);
    receipt.send(Ok(()))?;
    let ctx = UiContext::default();
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440., 900.),
            )),
            ..Default::default()
        },
        |ui| app.ui(ui),
    )
    .textures_delta
    .clear();
    assert!(!app.working() && !app.jobs.open);
    assert!(app.status.contains("已请求删除历史"));
    assert!(app.jobs.page.rows.is_empty() && stale.send(Ok(Page::default())).is_err());
    app.use_snapshot(catalog)?;
    assert!(app.base.is_empty() && app.doc == original);
    assert_eq!(
        sentinel.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn explicit_history_posts_use_only_selected_backend_and_never_retry() -> Result<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let base = format!("http://{addr}/prefix");
    let worker = std::thread::spawn(move || -> Result<()> {
        for (code, expected, reply) in [
            (200, json!({"delete": ["a", "b"]}), ""),
            (200, json!({"clear": true}), ""),
            (307, json!({"delete": ["x"]}), ""),
            (403, json!({"delete": ["z"]}), ""),
            (200, json!({"delete": ["login"]}), "<html>Login</html>"),
        ] {
            let (mut socket, _) = listener.accept()?;
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            assert_eq!(line.trim(), "POST /prefix/history HTTP/1.1");
            let mut len = 0;
            loop {
                line.clear();
                reader.read_line(&mut line)?;
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse::<usize>()?;
                }
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes)?;
            assert_eq!(serde_json::from_slice::<V>(&bytes)?, expected);
            write!(
                socket,
                "HTTP/1.1 {code} test\r\nLocation: http://{addr}/other\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.len()
            )?;
        }
        Ok(())
    });
    for invalid in [
        vec![],
        vec!["../bad".into()],
        vec!["a".into(), "a".into()],
        (0..=PAGE).map(|i| i.to_string()).collect(),
    ] {
        assert!(Removal::Selected(invalid).post(&base).is_err());
    }
    let p = page(&[("b", "failed"), ("a", "completed")]);
    let ctx = UiContext::default();
    let mut s = Selection::default();
    for names in [
        ["管理历史…", "全选本页历史", "删除所选 2 条…", "确认删除"],
        [
            "管理历史…",
            "清空全部历史…",
            "我确认可以清空整个后端的历史",
            "确认全部清空",
        ],
    ] {
        for name in names {
            click(&ctx, &mut s, &base, &p, name);
        }
        s.pending
            .take()
            .context("没有发送历史操作")?
            .recv_timeout(Duration::from_secs(5))??;
    }
    assert!(Removal::Selected(vec!["x".into()]).post(&base).is_err());
    assert!(Removal::Selected(vec!["z".into()]).post(&base).is_err());
    assert!(Removal::Selected(vec!["login".into()]).post(&base).is_err());
    worker.join().unwrap()?;
    Ok(())
}

/// 只使用此测试刚提交的两个编号。即使端口误配，也不接受其他任务的历史。
#[test]
#[ignore = "仅限 18189 隔离测试服务，提交两份合成示例并删除第一份历史"]
fn isolated_history_delete() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅限专用隔离后端");
    let mut doc = graph::parse(crate::SAMPLE)?;
    let prompt = crate::prompt::export_graph(&doc, &backend::catalog(&base)?)?;
    let mut submit = || -> Result<(String, String)> {
        let marker = uuid::Uuid::new_v4().to_string();
        doc["extra"]["history_test"] = json!(marker);
        let mut queued = None;
        backend::execute(&base, &doc, &prompt, |event| {
            if let Event::Queued(id) = event {
                queued = Some(id);
            }
        })?;
        let id = queued.context("没有收到提交编号")?;
        let Event::History(restored, entry, _) = history(&base, &id)? else {
            anyhow::bail!("无法恢复历史");
        };
        ensure!(restored["extra"]["history_test"] == marker, "历史归属不符");
        let asset = Asset::outputs(&base, &entry["outputs"])
            .into_iter()
            .find(Asset::still)
            .context("缺少渐变图")?;
        Ok((id, asset.url))
    };
    let (remove, url) = submit()?;
    let (keep, _) = submit()?;
    ensure!(remove != keep, "后端返回了重复编号");
    let before = backend::job_thumbnail(&url)?;
    Removal::Selected(vec![remove.clone()]).post(&base)?;
    let check = backend::get(&backend::http(), &format!("{base}/history/{remove}"))?;
    assert_eq!(check, json!({}));
    assert!(matches!(history(&base, &keep)?, Event::History(..)));
    let after = backend::job_thumbnail(&url)?;
    assert_eq!(before.resolution(), after.resolution());
    assert!(before.pixels() == after.pixels());
    Ok(())
}
