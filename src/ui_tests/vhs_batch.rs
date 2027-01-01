//! 只对照上游 batch4x4.json 的批次节点，不打开视频或提交任务。
use super::*;

const CLASS: &str = "VHS_BatchManager";

fn catalog() -> V {
    json!({(CLASS):{
        "input":{"required":{"frames_per_batch":["INT",{"default":16,"min":1,"max":9007199254740991_u64}]},
            "hidden":{"prompt":"PROMPT","unique_id":"UNIQUE_ID"}},
        "output":["VHS_BatchManager"],"output_name":["meta_batch"]
    }})
}

fn workflow() -> V {
    json!({"version":0.4,"nodes":[{"id":18,"type":CLASS,"pos":[0,0],"size":[230,80],
        "inputs":[],"outputs":[{"type":CLASS,"name":"meta_batch","links":[]}],
        "widgets_values":{"frames_per_batch":4,"count":2}}],"links":[]})
}

#[test]
fn vhs_batch_upstream_roundtrip() -> Result<()> {
    let c = catalog();
    let doc = workflow();
    let api = prompt::export_graph(&doc, &c)?;
    assert_eq!(api["18"]["inputs"], json!({"frames_per_batch":4,"count":2}));
    let restored = crate::api_import::restore(&api, &c)?;
    verify_links(&restored)?;
    assert_eq!(
        restored["nodes"][0]["widgets_values"],
        doc["nodes"][0]["widgets_values"]
    );
    assert_eq!(prompt::export_graph(&restored, &c)?, api);
    Ok(())
}

#[test]
fn vhs_batch_private_fields_edit_and_undo() -> Result<()> {
    let mut doc = workflow();
    let node = &mut doc["nodes"][0];
    node["widgets_values"]["extra"] = json!({"source":"keep"});
    node["widgets_values_named"] = json!({"count":2,"frames_per_batch":4,"note":"named"});
    let c = catalog();
    let keys = prompt::names(node, &c[CLASS]);
    assert_eq!(keys, ["frames_per_batch"]);
    assert_eq!(prompt::names(node, &V::Null), keys);
    let mut a = App::new(doc.clone(), None, String::new());
    a.catalog = c;
    a.canvas.selected = vec![0];
    a.inspector = true;
    let ctx = Context::default();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert!(a.doc == doc && a.undo.is_empty());
    let mut edited = a.doc["nodes"][0].clone();
    edited["widgets_values"]["frames_per_batch"] = json!(8);
    a.apply_widgets(0, edited, &keys)?;
    let n = &a.doc["nodes"][0];
    assert_eq!(n["widgets_values"]["extra"], json!({"source":"keep"}));
    assert_eq!(
        n["widgets_values_named"],
        json!({"count":2,"frames_per_batch":8,"note":"named"})
    );
    let api = prompt::export_graph(&a.doc, &a.catalog)?;
    assert_eq!(api["18"]["inputs"], json!({"frames_per_batch":8,"count":2}));
    a.history(false);
    assert_eq!(a.doc, doc);
    Ok(())
}

#[test]
fn vhs_batch_history_requeue_does_not_resume_backend_state() -> Result<()> {
    let mut c = catalog();
    c["Source"] = json!({"input":{"required":{}},"output":["INT"]});
    let mut api = json!({
        "1":{"class_type":"Source","inputs":{}},
        "18":{"class_type":CLASS,"inputs":{"frames_per_batch":["1",0],"count":8,"requeue":3}}
    });
    let mut doc = crate::api_import::restore(&api, &c)?;
    verify_links(&doc)?;
    let before = doc.clone();
    assert_eq!(doc["nodes"][1]["widgets_values"]["requeue"], 3);
    let input = &prompt::export_graph(&doc, &c)?["18"]["inputs"];
    assert_eq!(input, &json!({"frames_per_batch":["1",0],"count":8}));
    assert_eq!(doc, before);
    assert!(!prompt::advance_seeds(
        &mut doc,
        &c,
        Some(&BTreeSet::from(["1".into()]))
    ));
    assert_eq!(doc, before);
    assert!(prompt::advance_seeds(
        &mut doc,
        &c,
        Some(&BTreeSet::from(["18".into()]))
    ));
    assert_eq!(doc["nodes"][1]["widgets_values"]["count"], 9);
    assert_eq!(doc["links"], before["links"]);
    assert_eq!(
        prompt::export_graph(&doc, &c)?["18"]["inputs"],
        json!({"frames_per_batch":["1",0],"count":9})
    );
    for (name, value) in [
        ("other", json!(1)),
        ("count", json!(-1)),
        ("requeue", json!("0")),
        ("count", json!(["1", 0])),
    ] {
        let original = api["18"]["inputs"].clone();
        api["18"]["inputs"][name] = value;
        assert!(crate::api_import::restore(&api, &c).is_err(), "{name}");
        api["18"]["inputs"] = original;
    }
    Ok(())
}

#[test]
fn vhs_batch_confirmed_only_and_concurrent_edit() -> Result<()> {
    let ctx = Context::default();
    for (event, edit, count) in [
        (Event::Error("rejected".into()), false, 2),
        (Event::Queued("approved".into()), false, 3),
        (Event::Queued("late".into()), true, 2),
    ] {
        let mut doc = workflow();
        doc["nodes"][0]["widgets_values_named"] = json!({"count":2,"unknown":"keep"});
        let mut a = App::new(doc.clone(), None, String::new());
        a.catalog = catalog();
        a.runs.insert(1, String::new());
        a.submitting = Some(jobs::Batch {
            pages: vec![],
            targets: vec![],
            doc: doc.clone(),
            remaining: 0,
            front: false,
        });
        if edit {
            a.doc["nodes"][0]["widgets_values"]["frames_per_batch"] = json!(8);
        }
        a.run_event(&ctx, 1, event);
        assert_eq!(a.doc["nodes"][0]["widgets_values"]["count"], count);
        assert_eq!(
            a.doc["nodes"][0]["widgets_values_named"],
            json!({"count":count,"unknown":"keep"})
        );
        assert_eq!(
            a.doc["nodes"][0]["widgets_values"]["frames_per_batch"],
            if edit { 8 } else { 4 }
        );
        if count == 3 {
            assert_eq!(a.undo.len(), 1);
            a.history(false);
            assert_eq!(a.doc, doc);
        } else {
            assert!(a.undo.is_empty());
        }
    }
    Ok(())
}

#[test]
fn vhs_batch_new_legacy_and_foreign_layouts() -> Result<()> {
    let mut c = catalog();
    let new = prompt::create(CLASS, &c[CLASS], [0., 0.]);
    assert_eq!(
        new["widgets_values"],
        json!({"frames_per_batch":16,"count":0})
    );
    for (values, count) in [
        (json!([6]), 0),
        (json!([6, 2]), 2),
        (json!({"frames_per_batch":6}), 0),
    ] {
        let mut doc = workflow();
        doc["nodes"][0]["widgets_values"] = values.clone();
        assert_eq!(
            prompt::export_graph(&doc, &c)?["18"]["inputs"],
            json!({"frames_per_batch":6,"count":count})
        );
        assert_eq!(doc["nodes"][0]["widgets_values"], values);
        assert!(prompt::next_seeds(&mut doc, &c));
        assert_eq!(
            doc["nodes"][0]["widgets_values"],
            json!({"frames_per_batch":6,"count":count+1})
        );
    }
    for values in [
        json!([1, 2, 3]),
        json!({"frames_per_batch":4,"count":"2"}),
        json!({"frames_per_batch":0}),
    ] {
        let mut doc = workflow();
        doc["nodes"][0]["widgets_values"] = values;
        let before = doc.clone();
        assert!(prompt::export_graph(&doc, &c).is_err());
        assert!(!prompt::next_seeds(&mut doc, &c));
        assert_eq!(doc, before);
    }
    let mut doc = workflow();
    for mode in [2, 4] {
        doc["nodes"][0]["mode"] = json!(mode);
        assert!(!prompt::next_seeds(&mut doc, &c));
    }
    doc["nodes"][0]["mode"] = json!(0);
    c[CLASS]["input"]["required"]["count"] = json!(["INT"]);
    assert!(!prompt::next_seeds(&mut doc, &c));
    assert_eq!(
        prompt::names(&doc["nodes"][0], &c[CLASS]),
        ["frames_per_batch", "count"]
    );
    Ok(())
}
