//! 改键验证同时覆盖原版预设格式、重开和实际输入分发，不访问用户目录。
use super::*;
use crate::app::tests::{gesture, text_control, tick};
use ActionId::*;
use egui::{Context, Event, Modifiers};

fn chord(key: Key, mods: Modifiers) -> Chord {
    Chord::event(key, mods)
}
fn press(ctx: &Context, app: &mut App, key: Key, mods: Modifiers) {
    for pressed in [true, false] {
        tick(
            ctx,
            app,
            vec![
                Event::ModifiersChanged(mods),
                Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: mods,
                },
                Event::ModifiersChanged(Modifiers::NONE),
            ],
        );
    }
}

#[test]
fn defaults_and_overrides_round_trip() -> Result<()> {
    let mut map = Bindings::default();
    assert_eq!(ENTRIES.len(), 24);
    for &(id, c) in &map.0 {
        c.validate()?;
        assert_eq!(map.owner(c), Some(id));
    }
    let v = chord(Key::V, Modifiers::NONE);
    let h = chord(Key::H, Modifiers::NONE);
    map.assign(Hand, Some(h), v)?;
    assert!(map.keys(Select).next().is_none());
    let saved: V = serde_json::from_slice(&map.encode()?)?;
    assert_eq!(
        saved["newBindings"],
        json!([{"commandId":"Comfy.Canvas.Lock","combo":{"ctrl":false,"alt":false,"shift":false,"key":"v"}}])
    );
    assert_eq!(saved["unsetBindings"].as_array().unwrap().len(), 2);
    map = Bindings::decode(&map.encode()?)?;
    assert_eq!(map.owner(v), Some(Hand));
    map.reset(Select);
    map = Bindings::decode(&map.encode()?)?;
    assert_eq!(map.owner(v), Some(Hand));
    let mut deleted = map.clone();
    deleted.remove(Hand, v);
    let restored = Bindings::decode(&deleted.encode()?)?;
    assert_eq!(restored.owner(v), Some(Select));
    map.reset(Hand);
    assert_eq!(map.owner(v), Some(Select));
    assert_eq!(map.owner(h), Some(Hand));

    let x = chord(Key::X, Modifiers::ALT | Modifiers::SHIFT);
    map.assign(Pin, Some(chord(Key::P, Modifiers::NONE)), x)?;
    let data: V = serde_json::from_slice(&map.encode()?)?;
    assert!(data["newBindings"][0].get("targetElementId").is_none());
    assert_eq!(
        data["unsetBindings"][0]["targetElementId"],
        "graph-canvas-container"
    );
    Ok(())
}

#[test]
fn recorded_shortcut_reopens_and_respects_focus() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("keybindings.json");
    let mut bindings = Bindings::default();
    let z = chord(Key::Z, Modifiers::NONE);
    bindings.assign(Hand, Some(chord(Key::H, Modifiers::NONE)), z)?;
    bindings.assign(Hand, None, chord(Key::X, Modifiers::ALT | Modifiers::SHIFT))?;
    let mut panel = Shortcuts::default();
    panel.load(&path)?;
    assert!(!path.exists());
    panel.commit(bindings)?;
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, String::new());
    app.shortcut_panel.load(&path)?;
    tick(&ctx, &mut app, vec![]);
    press(&ctx, &mut app, Key::H, Modifiers::NONE);
    assert!(!Canvas::hand_mode(&ctx));
    press(&ctx, &mut app, Key::Z, Modifiers::NONE);
    assert!(Canvas::hand_mode(&ctx));
    press(&ctx, &mut app, Key::V, Modifiers::NONE);
    assert!(!Canvas::hand_mode(&ctx));
    press(&ctx, &mut app, Key::X, Modifiers::ALT | Modifiers::SHIFT);
    assert!(Canvas::hand_mode(&ctx));
    press(&ctx, &mut app, Key::V, Modifiers::NONE);
    let id = egui::Id::unique("keymap-input");
    let mut text = String::new();
    for events in [
        vec![],
        vec![
            Event::Key {
                key: Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("z".into()),
        ],
    ] {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id))
                    .request_focus();
                app.shortcuts(ui.ctx());
            },
        )
        .textures_delta
        .clear();
    }
    assert_eq!(text, "z");
    assert!(!Canvas::hand_mode(&ctx));
    Ok(())
}

#[test]
fn recording_swallows_commands_and_confirms_conflict() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("keybindings.json");
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, String::new());
    app.shortcut_panel.load(&path)?;
    let original = app.doc.clone();
    tick(&ctx, &mut app, vec![]);
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    press(&ctx, &mut app, Key::Comma, ctrl);
    assert!(!app.shortcut_panel.manager_closed());
    let click = |app: &mut App, label: &str| {
        for _ in 0..3 {
            tick(&ctx, app, vec![]);
        }
        let point = text_control(&ctx, app, label, 0.);
        gesture(&ctx, app, point, point);
    };
    click(&mut app, "快捷键");
    click(&mut app, "编辑");
    press(&ctx, &mut app, Key::Enter, ctrl);
    assert_eq!(app.serial, 0);
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert!(!app.shortcut_panel.manager_closed());
    assert!(!path.exists());
    click(&mut app, "覆盖");
    assert_eq!(app.shortcut_panel.lookup(Key::Enter, ctrl), Some(Open));
    assert_eq!(app.shortcut_panel.lookup(Key::O, ctrl), None);
    assert!(path.is_file());
    click(&mut app, "重置所有");
    click(&mut app, "全部重置");
    click(&mut app, "完成");
    assert_eq!(app.shortcut_panel.lookup(Key::Enter, ctrl), Some(Run));
    assert_eq!(app.doc, original);
    assert!(app.undo.is_empty() && app.serial == 0);
    Ok(())
}

#[test]
fn queue_chord_uses_logical_intent_and_reserved_keys_stay_reserved() {
    let mut map = Bindings::default();
    for chord in [
        chord(Key::W, Modifiers::COMMAND),
        chord(Key::Escape, Modifiers::NONE),
        chord(Key::Space, Modifiers::NONE),
        chord(Key::C, Modifiers::COMMAND),
        chord(Key::Tab, Modifiers::COMMAND),
        chord(Key::Comma, Modifiers::COMMAND),
        chord(Key::F4, Modifiers::ALT),
    ] {
        assert!(map.assign(Hand, None, chord).is_err());
    }
    let alt = chord(Key::K, Modifiers::ALT | Modifiers::COMMAND);
    map.assign(Run, None, alt).unwrap();
    let intent = map.owner(alt).unwrap().run_mods().unwrap();
    assert!(intent.command && !intent.alt && !intent.shift);
    assert!(Interrupt.run_mods().unwrap().alt);
    assert!(Front.run_mods().unwrap().shift);
}

#[test]
fn holding_a_toggle_only_changes_state_once() {
    let ctx = Context::default();
    let mut app = App::new(empty_workflow(), None, String::new());
    tick(&ctx, &mut app, vec![]);
    let mods = Modifiers::COMMAND | Modifiers::SHIFT;
    for repeat in [false, true] {
        tick(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::K,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers: mods,
            }],
        );
        assert!(app.shortcut_panel.open);
    }
}
