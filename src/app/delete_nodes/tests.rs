//! 与离线原版键盘回放共用同一份拓扑和预期端点，不依赖新分配的连线编号。
use super::*;
use crate::app::tests::tick;
use egui::{Context, Event as Input, Modifiers, pos2};

fn sample(data: &V, case: &V, modern: bool) -> Result<V> {
    let mut doc = json!({"nodes":[],"links":[],"groups":[],"version":0.4,"last_link_id":0});
    if modern {
        doc["version"] = json!(1);
        doc["state"] = json!({"lastLinkId":0});
    }
    for (i, name) in list(&case[1]).iter().enumerate() {
        let spec = &data["types"][text(name)];
        let inputs: Vec<_> = list(&spec[0])
            .iter()
            .enumerate()
            .map(|(j, t)| json!({"name":format!("in{j}"),"type":t,"link":null}))
            .collect();
        let outputs: Vec<_> = list(&spec[1])
            .iter()
            .enumerate()
            .map(|(j, t)| json!({"name":format!("out{j}"),"type":t,"links":[]}))
            .collect();
        let mut n = json!({"id":i+1,"type":name,"pos":[80+i*240,250],"size":[160,120],"inputs":inputs,"outputs":outputs,"widgets_values":[]});
        if i == 1 && case[5] == false {
            n["flags"] = json!({"keepAllLinksOnBypass":false});
        }
        doc["nodes"].as_array_mut().unwrap().push(n);
    }
    for e in list(&case[2]) {
        connect(
            &mut doc,
            (num(&e[0]) as usize - 1, num(&e[1]) as usize),
            (num(&e[2]) as usize - 1, num(&e[3]) as usize),
        )?;
    }
    Ok(doc)
}

fn edges(g: &V) -> Vec<String> {
    let mut result: Vec<_> = list(&g["links"])
        .iter()
        .map(|e| json!([slot(e, 1), slot(e, 2), slot(e, 3), slot(e, 4)]).to_string())
        .collect();
    result.sort();
    result
}

#[test]
fn delete_and_backspace_reconnect_then_undo() -> Result<()> {
    let data: V = serde_json::from_str(include_str!("../../../scripts/compat/delete_nodes.json"))?;
    for case in list(&data["cases"]) {
        let mut expected: Vec<_> = list(&case[4]).iter().map(V::to_string).collect();
        expected.sort();
        for modern in [false, true] {
            for key in [Key::Delete, Key::Backspace] {
                let doc = sample(&data, case, modern)?;
                let mut app = App::new(doc.clone(), None, String::new());
                let ctx = Context::default();
                tick(&ctx, &mut app, vec![]);
                app.canvas.selected = list(&case[3])
                    .iter()
                    .map(|id| num(id) as usize - 1)
                    .collect();
                tick(
                    &ctx,
                    &mut app,
                    vec![Input::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
                verify_links(app.g())?;
                assert_eq!(
                    edges(app.g()),
                    expected,
                    "{} {key:?} modern={modern}",
                    case[0]
                );
                assert_eq!(
                    list(&app.g()["nodes"]).len() + list(&case[3]).len(),
                    list(&case[1]).len()
                );
                assert_eq!(app.undo.len(), 1);
                let changed = app.doc.clone();
                app.history(false);
                assert_eq!(app.doc, doc);
                app.history(true);
                assert_eq!(app.doc, changed);
            }
        }
    }
    Ok(())
}

#[test]
fn delete_preserves_incoming_reroute_and_cut_stays_detached() -> Result<()> {
    let data: V = serde_json::from_str(include_str!("../../../scripts/compat/delete_nodes.json"))?;
    for modern in [false, true] {
        let doc = sample(&data, &data["cases"][1], modern)?;
        let (doc, id) = routes::insert(&doc, None, Piece { edge: 0, end: None }, pos2(244., 220.))?;
        let (doc, _) = routes::insert(&doc, None, Piece { edge: 1, end: None }, pos2(530., 220.))?;
        let mut app = App::new(doc.clone(), None, String::new());
        app.canvas.selected = vec![1];
        app.action(Action::Delete)?;
        verify_links(app.g())?;
        assert_eq!(routes::Routes::read(app.g())?.paths, [vec![id], vec![id]]);
        app.history(false);
        assert_eq!(app.doc, doc);
        app.canvas.selected = vec![1];
        app.action(Action::Cut)?;
        assert!(list(&app.g()["links"]).is_empty());
        verify_links(app.g())?;
    }
    Ok(())
}
