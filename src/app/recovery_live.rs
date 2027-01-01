//! 仅通过 scripts/compat/recovery_live.py 启动，对真实 CPU 后端回放快捷键和鼠标。
//! 窗口先从空目录状态运行公开草稿，取消后再从已连接状态运行，始终只提交副本。
use super::{output_tests::click, tests::tick, *};
use egui::{Context, Event as Input, Modifiers};

const BASE: &str = "http://127.0.0.1:18221";

/// 真实按键带有释放沿。否则第二次 Ctrl+Enter 会被识别为长按并被忽略。
fn run(ctx: &Context, app: &mut App) {
    for (pressed, modifiers) in [(true, Modifiers::COMMAND), (false, Modifiers::NONE)] {
        tick(
            ctx,
            app,
            vec![
                Input::ModifiersChanged(modifiers),
                Input::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                },
            ],
        );
    }
}

fn settle(ctx: &Context, app: &mut App) -> Result<()> {
    while app.working() {
        let event = app.rx.recv_timeout(Duration::from_secs(30))?;
        app.event(ctx, event);
    }
    Ok(())
}

#[test]
#[ignore = "需要 recovery_live.py 启动的隔离 CPU ComfyUI"]
fn cancel_then_run_copy() -> Result<()> {
    // 只向本轮随机模块所在的服务提交。核对目录不写入 App，覆盖首次连接路径。
    let module = std::env::var("BETTER_CUI_RECOVERY_MODULE")?;
    ensure!(module.starts_with("custom_nodes.recovery_"));
    let check = |catalog: &V| {
        assert_eq!(catalog["CR Text Input Switch"]["python_module"], module);
    };
    check(&backend::catalog(BASE)?);
    let get = |route: &str| backend::get(&backend::http(), &format!("{BASE}/{route}"));
    let before = get("history")?;
    let source = parse(include_str!("../../examples/compat-text.json"))?;
    let mut app = App::new(source.clone(), None, BASE.into());
    let ctx = Context::default();
    tick(&ctx, &mut app, vec![]);
    assert!(app.catalog.is_null());
    for action in ["关闭", "在新标签运行一次"] {
        run(&ctx, &mut app);
        settle(&ctx, &mut app)?;
        ensure!(app.recovery.is_some(), "缺少兼容预览 · {}", app.status);
        check(&app.catalog);
        assert!(app.preview_choices.is_none());
        assert_eq!(app.tab_count(), 1);
        assert_eq!(app.doc, source);
        assert_eq!(get("history")?, before);
        click(&ctx, &mut app, action);
        settle(&ctx, &mut app)?;
        assert!(app.recovery.is_none());
        // 配合历史差集检查，防止额外排队但尚未完成的任务漏算。
        let queue = get("queue")?;
        assert_eq!(queue["queue_pending"], json!([]));
        assert_eq!(queue["queue_running"], json!([]));
        if action == "关闭" {
            assert_eq!(get("history")?, before);
            assert_eq!(app.tab_count(), 1);
            assert!(app.doc == source && app.undo.is_empty());
        }
    }
    assert_eq!(app.tab_count(), 2);
    assert!(app.path.is_none() && app.saved.is_null());
    assert_eq!(
        app.gallery.text["4"],
        source["nodes"][1]["widgets_values"][0]
    );
    let history = get("history")?;
    let added: Vec<_> = history
        .as_object()
        .unwrap()
        .iter()
        .filter(|(id, _)| before.get(*id).is_none())
        .collect();
    assert_eq!(added.len(), 1);
    let (_, item) = added[0];
    assert_eq!(item["status"]["status_str"], "success");
    assert_eq!(item["prompt"][3]["extra_pnginfo"]["workflow"], app.doc);
    app.activate(0)?;
    assert_eq!(app.doc, source);
    assert_eq!(app.saved, source);
    assert!(app.undo.is_empty() && app.gallery.text.is_empty());
    println!("recovery_ui canceled=1 submitted=1 source_unchanged=1 text=exact");
    Ok(())
}
