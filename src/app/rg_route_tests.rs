use super::*;
use crate::canvas::Geometry;
use egui::pos2;

fn sample() -> (V, V) {
    let doc = json!({"nodes":[
        {"id":1,"type":"Pair","outputs":[{"type":"MASK"},{"type":"IMAGE","links":[1]}]},
        {"id":2,"type":rg_route::CLASS,"pos":[90,50],"size":[40,30],
         "inputs":[{"name":"","type":"*","link":1}],
         "outputs":[{"name":"","type":"IMAGE","links":[2,3]}],
         "properties":{"size":[40,30],"connections_layout":["Left","Right"],"keep":true}},
        {"id":3,"type":"Preview","inputs":[{"name":"images","type":"IMAGE","link":2}]},
        {"id":4,"type":"Preview","inputs":[{"name":"images","type":"IMAGE","link":3}]}
    ],"links":[[1,1,1,2,0,"IMAGE"],[2,2,0,3,0,"IMAGE"],[3,2,0,4,0,"IMAGE"]]});
    (
        doc,
        json!({"Pair":{"output":["MASK","IMAGE"]},
        "Preview":{"output_node":true,"input":{"required":{"images":["IMAGE"]}}}}),
    )
}

#[test]
fn rg_route_branches_and_catalog() -> Result<()> {
    let (doc, mut m) = sample();
    let original = doc.clone();
    verify_links(&doc)?;
    assert!(crate::compat::Report::scan(&doc, &m).missing.is_empty());
    let api = prompt::compile(&doc, &m)?;
    assert!(api.get("2").is_none());
    for k in ["3", "4"] {
        assert_eq!(api[k]["inputs"]["images"], json!(["1", 1]));
    }
    let one = prompt::compile_outputs(&doc, &m, &["4".into()])?;
    assert!(one.get("3").is_none());
    assert_eq!(one["4"]["inputs"], api["4"]["inputs"]);
    assert_eq!(doc, original);
    m[rg_route::CLASS] = json!({"output":["IMAGE"]});
    let real = prompt::compile(&doc, &m)?;
    assert_eq!(real["2"]["class_type"], rg_route::CLASS);
    assert_eq!(real["4"]["inputs"]["images"], json!(["2", 0]));
    Ok(())
}

#[test]
fn rg_route_nested_and_mixed() -> Result<()> {
    let (_, m) = sample();
    let doc = json!({"nodes":[{"id":1,"type":"Pair"},{"id":2,"type":"S","inputs":[{"link":1}]},
        {"id":3,"type":"Preview","inputs":[{"name":"images","link":2}]}],
        "links":[[1,1,1,2,0,"IMAGE"],[2,2,0,3,0,"IMAGE"]],
        "definitions":{"subgraphs":[{"id":"S","inputNode":{"id":-10},"outputNode":{"id":-20},
            "inputs":[{"name":"in","type":"IMAGE"}],"outputs":[{"name":"out","type":"IMAGE"}],
            "nodes":[{"id":1,"type":rg_route::CLASS,"inputs":[{"type":"*","link":1}],"outputs":[{"type":"IMAGE","links":[2]}]},
                     {"id":2,"type":"Reroute","inputs":[{"type":"*","link":2}],"outputs":[{"type":"IMAGE","links":[3]}]}],
            "links":[{"id":1,"origin_id":-10,"origin_slot":0,"target_id":1,"target_slot":0,"type":"IMAGE"},
                     [2,1,0,2,0,"IMAGE"],[3,2,0,-20,0,"IMAGE"]]}]}});
    assert_eq!(
        prompt::compile(&doc, &m)?["3"]["inputs"]["images"],
        json!(["1", 1])
    );
    Ok(())
}

#[test]
fn rg_route_rejects_corrupt_inputs_and_mute() {
    let (doc, m) = sample();
    for (path, value) in [
        ("/nodes/1/inputs/0/link", json!(3)),
        ("/nodes/1/inputs", json!([{"link":1},{"link":2}])),
        ("/links/0/4", json!(1)),
        ("/links/1/2", json!(1)),
        ("/nodes/1/inputs/0/link", V::Null),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(prompt::compile(&bad, &m).is_err(), "{path}");
    }
    let mut muted = doc.clone();
    muted["nodes"][1]["mode"] = json!(2);
    assert!(prompt::compile(&muted, &m).is_err());
    let mut cyclic = doc;
    cyclic["links"][0] = json!([1, 2, 0, 2, 0, "IMAGE"]);
    assert!(prompt::compile(&cyclic, &m).is_err());
}

#[test]
fn rg_route_layout_and_resize() -> Result<()> {
    let (mut doc, m) = sample();
    for (sides, input, output) in [
        (json!(["Left", "Right"]), pos2(95., 65.), pos2(126., 65.)),
        (json!(["Top", "Bottom"]), pos2(110., 55.), pos2(110., 75.)),
        (json!(["Bottom", "Left"]), pos2(110., 75.), pos2(95., 65.)),
    ] {
        doc["nodes"][1]["properties"]["connections_layout"] = sides;
        let g = Geometry::new(&doc, &m, &[]);
        assert_eq!(g.socket_position(1, false, 0), Some(input));
        assert_eq!(g.socket_position(1, true, 0), Some(output));
    }
    let mut app = App::new(doc, None, String::new());
    app.catalog = m;
    app.action(Action::Resize(1, pos2(90., 50.), vec2(80., 40.)))?;
    let n = &app.doc["nodes"][1];
    assert_eq!(n["size"], n["properties"]["size"]);
    assert_eq!(rg_route::size(n), [80., 40.]);
    assert_eq!(n["properties"]["keep"], true);
    assert_eq!(
        n["properties"]["connections_layout"],
        json!(["Bottom", "Left"])
    );
    Ok(())
}
