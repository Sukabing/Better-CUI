//! 取上游 tests/simple.json、converted-input.json、batch4x4.json 的载入参数。
//! 使用最小目录快照，不读取视频，不启动插件或提交后端任务。
use super::*;
use crate::vhs::{FFMPEG, LOAD};

const PATH: &str = "VHS_LoadVideoPath";
const FFMPEG_PATH: &str = "VHS_LoadVideoFFmpegPath";

fn catalog(class: &str) -> V {
    let mut required = json!({
        "video":[["leader.webm"]],
        "force_rate":["FLOAT",{"default":0}],
        "custom_width":["INT",{"default":0,"max":8192}],
        "custom_height":["INT",{"default":0,"max":8192}],
        "frame_load_cap":["INT",{"default":0}]
    });
    if matches!(class, PATH | FFMPEG_PATH) {
        required["video"] = json!(["STRING"]);
    }
    let second = if matches!(class, FFMPEG | FFMPEG_PATH) {
        required["start_time"] =
            json!(["FLOAT",{"default":0,"step":0.001,"widgetType":"VHSTIMESTAMP"}]);
        "MASK"
    } else {
        required["skip_first_frames"] = json!(["INT",{"default":0}]);
        required["select_every_nth"] = json!(["INT",{"default":1}]);
        "INT"
    };
    json!({(class):{"input":{
        "required":required,
        "optional":{"meta_batch":["VHS_BatchManager"],"vae":["VAE"],"format":[["AnimateDiff"],{"default":"AnimateDiff"}]},
        "hidden":{"force_size":"STRING","unique_id":"UNIQUE_ID"}
    },"output":["IMAGE",second,"AUDIO","VHS_VIDEOINFO"]}})
}

fn workflow(class: &str, values: V) -> V {
    json!({"version":0.4,"links":[],"nodes":[{"id":1,"type":class,"inputs":[],
        "pos":[10,10],"size":[380,480],"widgets_values":values}]})
}

#[test]
fn upstream_width_edit_save_and_undo() -> Result<()> {
    let values = json!({
        "video":"leader.webm","force_rate":8,"force_size":"Custom Width",
        "custom_width":304,"custom_height":312,"frame_load_cap":16,
        "skip_first_frames":1,"select_every_nth":1,"choose video to upload":"image",
        "videopreview":{"hidden":false,"paused":false,
            "params":{"filename":"leader.webm","force_size":"410.4x?"}}
    });
    let mut doc = workflow(LOAD, values.clone());
    doc["nodes"][0]["widgets_values_named"] = values;
    let mut app = App::new(parse(&doc.to_string())?, None, String::new());
    app.catalog = catalog(LOAD);
    let api = prompt::export_graph(&app.doc, &app.catalog)?;
    assert_eq!(
        api["1"]["inputs"],
        json!({
            "video":"leader.webm","force_rate":8,"custom_width":304,"custom_height":0,
            "frame_load_cap":16,"skip_first_frames":1,"select_every_nth":1,"format":"AnimateDiff"
        })
    );
    let mut candidate = app.doc["nodes"][0].clone();
    let m = &app.catalog[LOAD];
    let keys = prompt::names(&candidate, m);
    prepare_widgets(&mut candidate, m, &keys).unwrap();
    assert_eq!(candidate["widgets_values"]["custom_height"], 0);
    assert_eq!(app.doc, doc);
    candidate["widgets_values"]["custom_height"] = json!(192);
    app.apply_widgets(0, candidate, &keys)?;
    for key in ["widgets_values", "widgets_values_named"] {
        let v = &app.doc["nodes"][0][key];
        assert_eq!(v["custom_height"], 192);
        assert!(v.get("force_size").is_none());
        assert_eq!(v["choose video to upload"], "image");
        assert_eq!(
            v["videopreview"],
            json!({"hidden":false,"paused":false,"params":{"filename":"leader.webm"}})
        );
    }
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("载入视频.json");
    crate::graph::save(&app.doc, &file)?;
    let reopened = parse(&std::fs::read_to_string(file)?)?;
    assert_eq!(reopened, app.doc);
    assert_eq!(
        prompt::export_graph(&reopened, &app.catalog)?["1"]["inputs"]["custom_height"],
        192
    );
    app.history(false);
    assert_eq!(app.doc, doc);
    Ok(())
}

#[test]
fn path_size_modes_and_six_slots() -> Result<()> {
    for class in [LOAD, PATH] {
        let cat = catalog(class);
        let doc = workflow(class, json!(["test.mp4", 12, "?x480", 8, 1, 2]));
        let api = prompt::export_graph(&doc, &cat)?;
        assert_eq!(
            api["1"]["inputs"],
            json!({
                "video":"test.mp4","force_rate":12,"custom_width":0,"custom_height":480,
                "frame_load_cap":8,"skip_first_frames":1,"select_every_nth":2,"format":"AnimateDiff"
            })
        );
        assert!(doc["nodes"][0]["widgets_values"].is_array());
    }
    let cat = catalog(PATH);
    for (mode, w, h) in [
        ("Disabled", 0, 0),
        ("512x?", 512, 0),
        ("?x256", 0, 256),
        ("256x256", 256, 256),
        ("Custom Width", 384, 0),
        ("Custom Height", 0, 512),
        ("Custom", 384, 512),
    ] {
        let doc = workflow(
            PATH,
            json!({
                "video":"input/bigbuckbunny.mp4","force_rate":8,"force_size":mode,
                "custom_width":384,"custom_height":512,"frame_load_cap":16,
                "skip_first_frames":64,"select_every_nth":1,"videopreview":{"hidden":false}
            }),
        );
        let api = prompt::export_graph(&doc, &cat)?;
        let input = &api["1"]["inputs"];
        assert_eq!(input["custom_width"], w);
        assert_eq!(input["custom_height"], h);
        assert_eq!(input["skip_first_frames"], 64);
        assert!(input.get("force_size").is_none() && input.get("videopreview").is_none());
        let restored = crate::api_import::restore(&api, &cat)?;
        assert_eq!(prompt::export_graph(&restored, &cat)?, api);
    }
    Ok(())
}

#[test]
fn converted_input_keeps_primitive_and_old_catalog() -> Result<()> {
    let mut cat = catalog(PATH);
    let mut doc = workflow(
        PATH,
        json!({
            "video":"input/leader.webm","force_rate":0,"force_size":"Disabled",
            "custom_width":512,"custom_height":512,"frame_load_cap":64,
            "skip_first_frames":0,"select_every_nth":1
        }),
    );
    doc["nodes"][0]["inputs"] = json!([
        {"name":"meta_batch","type":"VHS_BatchManager","link":null},
        {"name":"frame_load_cap","type":"INT","link":23,"widget":{"name":"frame_load_cap"}}
    ]);
    doc["nodes"].as_array_mut().unwrap().push(json!({
        "id":20,"type":"PrimitiveNode","widgets_values":[64,"fixed"],
        "outputs":[{"name":"INT","type":"INT","links":[23],"widget":{"name":"frame_load_cap"}}]
    }));
    doc["links"] = json!([[23, 20, 0, 1, 1, "INT"]]);
    let mut app = App::new(doc.clone(), None, String::new());
    app.catalog = cat.clone();
    let api = prompt::export_graph(&app.doc, &cat)?;
    assert_eq!(api["1"]["inputs"]["custom_width"], 0);
    assert_eq!(api["1"]["inputs"]["custom_height"], 0);
    let mut n = app.doc["nodes"][0].clone();
    let keys = prompt::names(&n, &cat[PATH]);
    prepare_widgets(&mut n, &cat[PATH], &keys);
    n["widgets_values"]["skip_first_frames"] = json!(3);
    app.apply_widgets(0, n, &keys)?;
    assert_eq!(app.doc["links"], doc["links"]);
    assert_eq!(app.doc["nodes"][0]["inputs"], doc["nodes"][0]["inputs"]);
    app.doc["nodes"][1]["widgets_values"][0] = json!(32);
    let api = prompt::export_graph(&app.doc, &cat)?;
    assert_eq!(api["1"]["inputs"]["frame_load_cap"], 32);
    assert_eq!(api["1"]["inputs"]["skip_first_frames"], 3);

    // 若后端仍声明旧控件，保留该后端可以解释的原始尺寸模式。
    cat[PATH]["input"]["required"]["force_size"] = json!([["Disabled", "Custom Width"]]);
    let old = prompt::export_graph(&doc, &cat)?;
    assert_eq!(old["1"]["inputs"]["force_size"], "Disabled");
    assert_eq!(old["1"]["inputs"]["custom_width"], 512);
    Ok(())
}

#[test]
fn ffmpeg_time_and_upload_scope() -> Result<()> {
    for class in [LOAD, PATH, FFMPEG, FFMPEG_PATH] {
        let cat = catalog(class);
        let m = &cat[class];
        let mut n = prompt::create(class, m, [0., 0.]);
        assert!(n["widgets_values"].is_object());
        let ffmpeg = matches!(class, FFMPEG | FFMPEG_PATH);
        let upload = matches!(class, LOAD | FFMPEG);
        assert_eq!(crate::upload::media_field(class), upload.then_some("video"));
        n["widgets_values"]["videopreview"] =
            json!({"paused":true,"params":{"filename":"old.mp4"}});
        n["widgets_values"]["private"] = json!({"keep":true});
        if upload {
            crate::upload::assign(&mut n, "new.mp4");
            assert_eq!(crate::upload::input_name(&n), "new.mp4");
        } else {
            let old = n.clone();
            n["widgets_values"]["video"] = json!("new.mp4");
            crate::vhs::changed(&mut n, m, &old)?;
        }
        assert_eq!(n["widgets_values"]["videopreview"], json!({"paused":true}));
        assert!(n.get("widgets_values_named").is_none());
        if ffmpeg {
            n["widgets_values"]["start_time"] = json!(1.125);
        }
        let doc = workflow(class, n["widgets_values"].clone());
        let api = prompt::export_graph(&doc, &cat)?;
        let input = &api["1"]["inputs"];
        assert_eq!(input["video"], "new.mp4");
        assert!(input.get("private").is_none() && input.get("videopreview").is_none());
        assert_eq!(input.get("skip_first_frames").is_none(), ffmpeg);
        let a = if ffmpeg {
            assert_eq!(input["start_time"], 1.125);
            json!(["new.mp4", 0, 0, 0, 0, 1.125, "AnimateDiff"])
        } else {
            json!(["new.mp4", 0, 0, 0, 0, 0, 1, "AnimateDiff"])
        };
        assert_eq!(prompt::export_graph(&workflow(class, a), &cat)?, api);
        let restored = crate::api_import::restore(&api, &cat)?;
        assert_eq!(prompt::export_graph(&restored, &cat)?, api);
    }
    Ok(())
}

#[test]
fn api_preserves_wired_dimensions_and_rejects_unknown_fields() -> Result<()> {
    let mut cat = catalog(PATH);
    cat["Source"] = json!({"input":{"required":{}},"output":["INT"]});
    let mut api = json!({
        "1":{"class_type":PATH,"inputs":{
            "video":"input/leader.webm","force_size":"Disabled","custom_width":["2",0],"custom_height":512}},
        "2":{"class_type":"Source","inputs":{}}
    });
    let restored = crate::api_import::restore(&api, &cat)?;
    let result = prompt::export_graph(&restored, &cat)?;
    assert_eq!(result["1"]["inputs"]["custom_width"], json!(["2", 0]));
    assert_eq!(result["1"]["inputs"]["custom_height"], 0);
    assert!(result["1"]["inputs"].get("force_size").is_none());
    api["1"]["inputs"]["unknown"] = json!(1);
    assert!(crate::api_import::restore(&api, &cat).is_err());
    Ok(())
}

#[test]
fn invalid_loader_never_silently_changes_values() {
    let cat = catalog(PATH);
    for values in [
        json!(["v", 0, "512x?", 10, 0]),
        json!(["v", 0, "512x?", 10, 0, 0]),
        json!(["v", 0, "512x?", 10, 0, 1, "unexpected"]),
        json!(["v", 0, "512x?", 10, false, 1]),
        json!(["v", 0, "512x?", 10, 0, 1, 2, 3]),
        json!({"force_size":"Custom Width"}),
        json!({"force_size":12}),
        json!({"force_size":"?x-2"}),
        json!({"force_size":"99999x?"}),
        json!({"force_size":"?x12x10"}),
        json!({"force_size":"?x?"}),
        json!({"force_size":"unknown"}),
        json!({"video":"v","custom_width":"512"}),
        json!({"video":"v","frame_load_cap":-3}),
        json!({"video":"v","select_every_nth":false}),
    ] {
        let doc = workflow(PATH, values);
        let n = &doc["nodes"][0];
        assert!(crate::saved_widgets::conflict(n, &cat[PATH]).is_some());
        assert_eq!(crate::compat::Report::scan(&doc, &cat).incompatible, 1);
        assert!(crate::vhs::changed(&mut n.clone(), &cat[PATH], n).is_err());
        let err = prompt::export_graph(&doc, &cat).unwrap_err();
        assert!(format!("{err:#}").contains("#1 VHS_LoadVideoPath"));
    }
    let mut doc = workflow(PATH, json!({"video":"v","force_size":"512x?"}));
    doc["nodes"][0]["inputs"] = json!([{"name":"force_size","link":1}]);
    assert!(format!("{:#}", prompt::export_graph(&doc, &cat).unwrap_err()).contains("force_size"));
}
