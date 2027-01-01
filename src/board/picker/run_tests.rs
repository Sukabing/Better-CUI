//! 只使用公开样例、合成文本和内存通道。覆盖手动选图和仅接提示词的运行路径，
//! 精确控制候选返回的那一帧，不依赖实际联网时序。
use super::*;
use crate::{
    board::{CLASS, conversion, draw},
    prompt,
};
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
use serde_json::json;

fn fixture(policy: &str) -> Result<(Picker, V, V)> {
    let mut doc = parse(include_str!("../../../examples/board-branches.json"))?;
    doc["nodes"] = json!([doc["nodes"][0], doc["nodes"][2]]);
    doc["links"] = json!([doc["links"][1]]);
    let mut cat = conversion::tests::catalog(false);
    cat["PreviewAny"] = json!({"output_node":true,"input":{"required":{}}});
    let n = &mut doc["nodes"][0];
    n["outputs"][0]["links"] = V::Null;
    n["widgets_values"] = json!([
        true,
        1,
        42,
        policy,
        "{}",
        "{}",
        "",
        "general,sensitive,questionable,explicit",
        "artist,copyright,character,general",
        "danbooru",
        ""
    ]);
    n["widgets_values_named"] = json!({});
    prompt::sync_named(n, &cat[CLASS]);
    let mut picker = Picker::new("", conversion::SELECTION, n);
    picker.page_draw = true;
    picker.for_run((&doc["nodes"][0], &doc["links"]), 2, false, 1, 1, &[])?;
    assert!(picker.run.as_ref().unwrap().prompts_only);
    assert!(picker.query.unrestricted_tags_and_rating());
    Ok((picker, doc, cat))
}

/// 模拟已授权的工作线程，显式控制发出响应的时机，不能由测试窗口实际访问站点。
fn pending(picker: &mut Picker) -> impl FnOnce() + use<> {
    let (tx, rx) = mpsc::sync_channel(1);
    picker.request = Some(Request {
        rx,
        cancelled: Arc::new(AtomicBool::new(false)),
    });
    picker.automatic = Some(Automatic::Waiting);
    move || {
        tx.send(Message::Candidates(json!({"selections":[
            {"post_id":"11","prompt":"clouds"},{"post_id":"12","prompt":"forest"}
        ]})))
        .unwrap()
    }
}

pub(super) fn frame(
    ctx: &Context,
    picker: &mut Picker,
    events: Vec<Event>,
) -> (Outcome, egui::FullOutput) {
    let mut outcome = Outcome::Pending;
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        events,
        ..Default::default()
    };
    let mut frame = ctx.run_ui(raw, |_| outcome = picker.show(ctx));
    frame.textures_delta.clear();
    (outcome, frame)
}

pub(super) fn click(
    ctx: &Context,
    picker: &mut Picker,
    label: &str,
    on_press: impl FnOnce(),
) -> Outcome {
    for _ in 0..4 {
        assert!(matches!(frame(ctx, picker, vec![]).0, Outcome::Pending));
    }
    let pos = frame(ctx, picker, vec![])
        .1
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.text() == label
            {
                Some(t.pos + t.galley.size() * 0.5)
            } else {
                None
            }
        })
        .expect("测试按钮不可见");
    let press = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    on_press();
    assert!(matches!(
        frame(ctx, picker, vec![Event::PointerMoved(pos), press(true)]).0,
        Outcome::Pending
    ));
    frame(ctx, picker, vec![press(false)]).0
}

#[test]
fn gallery_manual_single_multi_and_session() -> Result<()> {
    // 两张无纹理的合成卡片仍能走真实点击路径。模拟重新打开时，旧列表只作为
    // 追加目标；即使偏好已恢复，也不能将上一次尚未确认的待选项带入新窗口。
    let ctx = Context::default();
    let doc = parse(include_str!("../../../examples/board.json"))?;
    let node = &doc["nodes"][0];
    let open = || {
        let mut picker = Picker::new("", 0, node);
        let mut other = Post::tag_fixture();
        other.id = "13".into();
        other.original = "https://cdn.donmai.us/clouds.png".into();
        picker.items = vec![Post::tag_fixture(), other];
        picker.textures = vec![None, None];
        picker
    };
    let mut picker = open();
    let tap = |p: &mut Picker, label: &str| {
        assert!(matches!(click(&ctx, p, label, || {}), Outcome::Pending));
    };
    tap(&mut picker, "#12");
    tap(&mut picker, "#13");
    assert_eq!(picker.chosen.len(), 1);
    assert_eq!(picker.chosen.values().next().unwrap().id, "13");
    tap(&mut picker, "已选  #13");
    assert!(picker.chosen.is_empty());

    tap(&mut picker, "多选");
    tap(&mut picker, "#12");
    assert!(matches!(
        click(&ctx, &mut picker, "取消", || {}),
        Outcome::Cancel
    ));
    let mut picker = open();
    tap(&mut picker, "#13");
    tap(&mut picker, "#12");
    tap(&mut picker, "多选");
    assert_eq!(picker.chosen.len(), 2);
    let mut raw = node["widgets_values"][0].clone();
    let old: V = serde_json::from_str(text(&raw))?;
    assert_eq!(picker.apply(&mut raw, false)?, 2);
    let after: V = serde_json::from_str(text(&raw))?;
    let entries = list(&after["selections"]);
    assert_eq!(&entries[..2], list(&old["selections"]));
    assert_eq!(entries[2]["post_id"], "12");
    assert_eq!(entries[3]["post_id"], "13");
    // 从多选切回单选后点已选项，原版同时清除其余项且反转本图。
    tap(&mut picker, "已选  #12");
    assert!(picker.chosen.is_empty());
    Ok(())
}

#[test]
fn gallery_direct_reset_and_cancel_on_response() -> Result<()> {
    let (mut picker, doc, _) = fixture("randomize")?;
    let ctx = Context::default();
    picker.query.text = "x".repeat(8193);
    assert!(picker.start_draw(&ctx).is_err());
    assert!(picker.request.is_none() && picker.automatic.is_none());
    picker.query.text = "sky".into();
    picker.query.ratings = [true, false, false, false];
    picker.format.categories = [false; 5];
    picker.format.escape = false;
    assert!(matches!(
        click(&ctx, &mut picker, "恢复原始条件", || {}),
        Outcome::Pending
    ));
    assert!(picker.request.is_none() && picker.query.unrestricted_tags_and_rating());
    assert!(picker.format.escape);
    assert!(!picker.save_query(&mut doc["nodes"][0].clone())?);
    let send = pending(&mut picker);
    assert!(matches!(
        click(&ctx, &mut picker, "取消运行", send),
        Outcome::Cancel
    ));
    assert!(fixture("unsupported").is_err());
    Ok(())
}

#[test]
fn gallery_direct_prompt_history_and_batch_seed() -> Result<()> {
    for policy in ["fixed", "increment", "decrement", "randomize"] {
        let (mut picker, mut batch, cat) = fixture(policy)?;
        let ctx = Context::default();
        pending(&mut picker)();
        assert!(matches!(
            frame(&ctx, &mut picker, vec![]).0,
            Outcome::RunPage
        ));
        let mut node = draw::toggle(&batch, 0, &cat[CLASS])?;
        picker.save_query(&mut node)?;
        picker.apply_page(&mut node["widgets_values"][4])?;
        prompt::sync_named(&mut node, &cat[CLASS]);
        let page = draw::Page::capture(0, &node, &batch["links"], &cat[CLASS])?;
        for round in 0..2 {
            let mut history = batch.clone();
            page.apply(&mut history);
            let saved = &history["nodes"][0];
            let seed = saved["widgets_values"][2].as_u64().unwrap();
            assert_eq!(saved["widgets_values_named"]["seed"], seed);
            assert_eq!(batch["nodes"][0]["widgets_values"][2], seed);
            assert_eq!(batch["nodes"][0]["widgets_values"][4], "{}");
            if round == 0 || policy == "fixed" {
                assert_eq!(seed, 42);
            } else if policy == "increment" {
                assert_eq!(seed, 43);
            } else if policy == "decrement" {
                assert_eq!(seed, 41);
            } else {
                assert!(seed < 1 << 53);
            }
            let restored = parse(&history.to_string())?;
            let api = prompt::compile(&restored, &cat)?;
            let candidates: V = serde_json::from_str(text(&saved["widgets_values"][4]))?;
            let sent: V = serde_json::from_str(text(&api["1"]["inputs"]["selection_data"]))?;
            assert_eq!(list(&candidates["selections"]).len(), 2);
            assert_eq!(
                sent["selections"],
                json!([candidates["selections"][draw::indices(seed, 1, 2)[0]]])
            );
            // 模拟排队回执。历史及重编译操作都没有权限更新下轮种子。
            prompt::next_seeds(&mut batch, &cat);
        }
    }
    Ok(())
}
