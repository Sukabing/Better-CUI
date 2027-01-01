//! 用小型目录独立验证 API 恢复、预检和切换模式的端口重排。
use super::*;
use crate::{
    api_import,
    graph::{connect, disconnect, verify_links},
};

fn catalog() -> V {
    json!({
        "Source":{"input":{"required":{}},"output":["AUDIO_ENCODER_OUTPUT","MASK","INT"]},
        "WanInfiniteTalkToVideo":{
            "input":{"required":{
                "mode":[TYPE,{"options":[
                    {"key":"single_speaker","inputs":{"required":{}}},
                    {"key":"two_speakers","inputs":{"optional":{
                        "audio_encoder_output_2":["AUDIO_ENCODER_OUTPUT",{}],
                        "mask_1":["MASK",{}],"mask_2":["MASK",{}]
                    }}}
                ]}],
                "audio_encoder_output_1":["AUDIO_ENCODER_OUTPUT",{}],
                "width":["INT",{"default":832}],"height":["INT",{"default":480}]
            }},
            "input_order":{"required":["mode","width","height","audio_encoder_output_1"]},
            "output":["LATENT"]
        },
        "Sink":{"input":{"required":{"source":["LATENT",{}]}},"output_node":true,"output":[]}
    })
}

#[test]
fn talk_ports_roundtrip_and_switch() -> Result<()> {
    let cat = catalog();
    let meta = &cat[CLASS];
    let api = json!({
        "1":{"class_type":"Source","inputs":{}},
        "2":{"class_type":CLASS,"inputs":{"mode":"two_speakers","audio_encoder_output_1":["1",0],
            "mode.audio_encoder_output_2":["1",0],"mode.mask_1":["1",1],"mode.mask_2":["1",1],
            "width":["1",2],"height":384}},
        "3":{"class_type":"Sink","inputs":{"source":["2",0]}}
    });
    let mut g = api_import::restore(&api, &cat)?;
    verify_links(&g)?;
    assert_eq!(
        prompt::compile(&g, &cat)?["2"]["inputs"],
        api["2"]["inputs"]
    );
    let change = |g: &V, mode: &str| {
        let mut n = g["nodes"][1].clone();
        let keys = prompt::names(&n, meta);
        n["widgets_values"][0] = json!(mode);
        changed(g, 1, n, meta, &keys)
    };
    for (i, (name, kind)) in PORTS.into_iter().enumerate() {
        let p = &g["nodes"][1]["inputs"][i + 2];
        assert_eq!(p["name"], name);
        assert_eq!(p["type"], kind);
        assert!(p["widget"].is_null());
        assert!(change(&g, "single_speaker").is_err());
        let id = p["link"].clone();
        disconnect(&mut g, &id);
        if i == 0 {
            assert!(
                prompt::compile(&g, &cat)
                    .unwrap_err()
                    .to_string()
                    .contains(AUDIO)
            );
        }
    }
    for (mode, width) in [("single_speaker", 2usize), ("two_speakers", 5)] {
        g = change(&g, mode)?;
        verify_links(&g)?;
        let n = &g["nodes"][1];
        assert_eq!(n["inputs"][width]["name"], "width");
        assert_eq!(n["widgets_values"], json!([mode, 832, 384]));
        assert_eq!(
            prompt::compile(&g, &cat)?["2"]["inputs"]["width"],
            json!(["1", 2])
        );
    }
    for (i, source) in [0, 1, 1].into_iter().enumerate() {
        connect(&mut g, (0, source), (1, 2 + i))?;
        if i < 2 {
            let error = prompt::compile(&g, &cat).unwrap_err().to_string();
            assert!(error.contains([FIRST, SECOND][i]), "{error}");
        }
    }
    verify_links(&g)?;
    assert_eq!(
        prompt::compile(&g, &cat)?["2"]["inputs"],
        api["2"]["inputs"]
    );
    Ok(())
}

#[test]
fn talk_optional_inputs_and_older_schemas() {
    let mut cat = catalog();
    let mut input = json!({"mode":"two_speakers"});
    assert_eq!(missing(&cat[CLASS], &input), None);
    input[FIRST] = json!(["1", 1]);
    assert_eq!(missing(&cat[CLASS], &input), None);
    input[SECOND] = json!(["1", 1]);
    assert_eq!(missing(&cat[CLASS], &input), Some(AUDIO));
    cat[CLASS]["input"]["required"]["mode"][1]["options"][1]["inputs"]["optional"]["mask_2"][0] =
        json!("IMAGE");
    assert!(!schema(&cat[CLASS]));
    assert_eq!(missing(&cat[CLASS], &input), None);
}

#[test]
fn talk_parked_inputs_protect_masks_and_follow_width() -> Result<()> {
    let cat = catalog();
    let meta = &cat[CLASS];
    let mut n = prompt::create(CLASS, meta, [0., 0.]);
    n["id"] = json!(1);
    let mut g = json!({"version":0.4,"nodes":[n],"links":[],"last_node_id":1,"last_link_id":0});
    let switch = |g: &V, mode: &str| {
        let mut n = g["nodes"][0].clone();
        let keys = prompt::names(&n, meta);
        n["widgets_values"][0] = json!(mode);
        changed(g, 0, n, meta, &keys)
    };
    let park = |g: &V, slot| {
        crate::routes::floating::park(
            g,
            None,
            crate::relink::LinkStart::Input((Some(0), slot)),
            egui::pos2(-50., 60.),
        )
    };
    (g, _) = park(&g, 2)?;
    g = switch(&g, "two_speakers")?;
    assert_eq!(g["floatingLinks"][0]["target_slot"], 5);
    let only_width = switch(&g, "single_speaker")?;
    assert_eq!(only_width["floatingLinks"][0]["target_slot"], 2);
    // 参考遮罩没有普通连线，仍然不能丢掉已从它反向起拖的悬空输入。
    let (with_mask, _) = park(&g, 3)?;
    let error = switch(&with_mask, "single_speaker").unwrap_err();
    assert!(error.to_string().contains("悬空线"), "{error}");
    Ok(())
}
