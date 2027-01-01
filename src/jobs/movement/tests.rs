//! 使用真实任务抽屉和指针事件。离线测试禁止提交，专项只对临时服务提交合成标记。
use super::*;
use anyhow::Context as _;
use egui::{Context, Event as Input, Pos2, RawInput};
use serde_json::json;

type Runs = BTreeMap<u64, String>;

fn frame(
    ctx: &Context,
    d: &mut Drawer,
    runs: &Runs,
    base: &str,
    events: Vec<Input>,
) -> egui::FullOutput {
    let mut input = RawInput {
        events,
        ..Default::default()
    };
    input.screen_rect = Some(egui::Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(326., 800.),
    ));
    ctx.run_ui(input, |ui| {
        assert!(d.show(ui, base, runs, false, 0, "").is_none());
    })
}

fn click(ctx: &Context, d: &mut Drawer, runs: &Runs, base: &str, at: Pos2) {
    for pressed in [true, false] {
        frame(
            ctx,
            d,
            runs,
            base,
            vec![
                Input::PointerMoved(at),
                Input::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

fn press(ctx: &Context, d: &mut Drawer, runs: &Runs, base: &str, name: &str) {
    let output = frame(ctx, d, runs, base, vec![]);
    let at = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == name => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("未显示 {name}"));
    click(ctx, d, runs, base, at);
}

fn row(id: &str, status: &str) -> Row {
    Row {
        id: id.into(),
        status: status.into(),
        detail: Default::default(),
        priority: 1.,
        seconds: None,
        output: String::new(),
        preview: None,
        inspect: None,
    }
}

#[test]
fn changing_order_or_owner_invalidates_selection() {
    let ctx = Context::default();
    let base = "http://127.0.0.1:1";
    let mut d = Drawer::default();
    d.query.scope = Scope::Queue;
    d.page.rows = vec![
        row("active", "in_progress"),
        row("other", "pending"),
        row("mine", "pending"),
    ];
    d.page.order = snapshot(&d.page.rows);
    d.page.total = 3;
    d.updated = Some(Instant::now());
    let runs = Runs::from([(1, "active".into()), (2, "mine".into())]);
    for _ in 0..3 {
        frame(&ctx, &mut d, &runs, base, vec![]);
    }
    assert_eq!(d.movement.hits.len(), 1);
    let at = d.movement.hits["mine"];
    click(&ctx, &mut d, &runs, base, at);
    assert_eq!(d.movement.edit.as_ref().unwrap().position, 2);
    press(&ctx, &mut d, &runs, base, "置顶");
    assert_eq!(d.movement.edit.as_ref().unwrap().position, 1);
    press(&ctx, &mut d, &runs, base, "置底");
    assert_eq!(d.movement.edit.as_ref().unwrap().position, 2);
    press(&ctx, &mut d, &runs, base, "返回队列");
    assert!(d.movement.idle());
    // 确认区收起时行位置会随之上移。等控件按新布局注册后再取点击位置。
    for _ in 0..2 {
        frame(&ctx, &mut d, &runs, base, vec![]);
    }
    let at = d.movement.hits["mine"];
    click(&ctx, &mut d, &runs, base, at);
    assert!(d.movement.edit.is_some());
    d.page.order.push("new".into());
    frame(&ctx, &mut d, &runs, base, vec![]);
    assert!(d.movement.idle() && d.movement.notice.contains("变化"));
    frame(&ctx, &mut d, &runs, base, vec![]);
    let at = d.movement.hits["mine"];
    click(&ctx, &mut d, &runs, base, at);
    assert!(d.movement.edit.is_some());
    frame(&ctx, &mut d, &Runs::new(), base, vec![]);
    assert!(d.movement.idle());
    assert!(snapshot(&[row("dup", "pending"), row("dup", "pending")]).is_empty());
    assert!(!local("https://example.org"));
    assert!(local("http://[::1]:8188"));
}

#[test]
#[ignore = "仅限 scripts/compat/queue_move.py 创建的隔离服务"]
fn live_queue_move() -> Result<()> {
    let base = std::env::var("BETTER_CUI_MOVE_SERVER")?;
    ensure!(local(&base) && std::env::var("BETTER_CUI_MOVE_ISOLATED").as_deref() == Ok("1"));
    let ctx = Context::default();
    let mut d = Drawer::default();
    ensure!(d.test_queue(&ctx, &base)?.is_empty(), "测试队列非空");
    let agent = backend::http();
    let mut ids = Vec::new();
    let workflow = "scope+空 格&flag=1";
    for i in 0..4 {
        let reply: V = agent.post(format!("{base}/prompt")).send_json(json!({
            "extra_data":{"extra_pnginfo":{"workflow":{"id":if i%2==0 {workflow} else {"another"}}}},
            "prompt":{
            "1":{"class_type":"BetterTestQueueMarker","inputs":{"marker":format!("move{i}"),"delay_ms":if i==0 {4000} else {50}}},
            "2":{"class_type":"PreviewAny","inputs":{"source":["1",0]}}
        }}))?.body_mut().read_json()?;
        ids.push(reply["prompt_id"].as_str().context("排队失败")?.to_owned());
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while d.page.order.len() != 3 {
        ensure!(Instant::now() < deadline, "等待首个任务超时");
        d.test_queue(&ctx, &base)?;
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(&d.page.order, &ids[1..]);
    // 只模拟当前窗口跟踪最后一项，其余等待者可以跨过但不允许点选。
    let runs = Runs::from([(4, ids[3].clone())]);
    for _ in 0..3 {
        frame(&ctx, &mut d, &runs, &base, vec![]);
    }
    assert_eq!(d.movement.hits.len(), 1);
    let at = d.movement.hits[&ids[3]];
    click(&ctx, &mut d, &runs, &base, at);
    press(&ctx, &mut d, &runs, &base, "置顶");
    press(&ctx, &mut d, &runs, &base, "确认移动");
    assert!(d.moving());
    d.close();
    let receipt = loop {
        if let Some(message) = d.poll_move(&ctx) {
            break message;
        }
        ensure!(Instant::now() < deadline, "调序未返回");
        std::thread::sleep(Duration::from_millis(8));
    };
    ensure!(receipt.contains("第 1 位"), "{receipt}");
    let mut expected = ids.clone();
    expected[1..].rotate_right(1);
    assert_eq!(d.test_queue(&ctx, &base)?, expected);
    let late = Edit {
        id: ids[2].clone(),
        order: ids[1..].to_vec(),
        position: 1,
    };
    ensure!(
        late.apply(&base)
            .unwrap_err()
            .to_string()
            .contains("队列发生变化")
    );
    assert_eq!(d.test_queue(&ctx, &base)?, expected);
    let deadline = Instant::now() + Duration::from_secs(12);
    while !d.test_queue(&ctx, &base)?.is_empty() {
        ensure!(Instant::now() < deadline, "队列未结束");
        std::thread::sleep(Duration::from_millis(100));
    }
    for (idx, id) in ids.iter().enumerate() {
        let history = backend::get(&agent, &format!("{base}/history/{id}"))?;
        ensure!(
            history[id]["outputs"]["2"]["text"][0] == format!("move{idx}"),
            "输出与原任务不匹配"
        );
    }
    let page = fetch(
        &base,
        0,
        Query {
            scope: Scope::Completed,
            workflow: Some(workflow.to_owned()),
            ..Default::default()
        },
    )?;
    assert_eq!((page.total, page.rows.len()), (2, 2));
    for idx in [0, 2] {
        assert!(page.rows.iter().any(|r| r.id == ids[idx]));
    }
    println!(
        "live_queue_move actions=pointer closed=ack order=1,4,2,3 stale=409 outputs=4 workflow_filtered=2"
    );
    Ok(())
}
