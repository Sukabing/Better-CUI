//! 仅执行仓库自带的合成图。真实文件仅做控件布局和连线解析检查。
use super::*;
use crate::batch_io::*;
const FILES: &str = include_str!("../../examples/batch-text.json");
const COLORS: &str = include_str!("../../examples/color-match.json");
const LATENT: &str = include_str!("../../examples/sesqui-test.json");

#[test]
fn batch_io_local_bindings() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut checked, mut linked, mut aliases) = (0, 0, 0);
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if !p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&p)?;
        for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
            let refs = bindings(g, &V::Null);
            for (i, n) in list(&g["nodes"]).iter().enumerate() {
                if !matches!(text(&n["type"]), LOAD | SAVE | JOIN | SCALE | COLOR | PURGE) {
                    continue;
                }
                assert!(known(n));
                let keys = prompt::names(n, crate::controls::editor_meta(n, &V::Null));
                assert_eq!(keys.len(), list(&n["widgets_values"]).len());
                for (slot, k) in keys.iter().enumerate() {
                    if let Some(v) = n["widgets_values_named"].get(k) {
                        assert_eq!(v, &n["widgets_values"][slot]);
                        aliases += 1;
                    }
                    if let Some(port) = list(&n["inputs"])
                        .iter()
                        .find(|p| p["widget"]["name"] == *k && !p["link"].is_null())
                        && matches!(k.as_str(), "path" | "filename_prefix")
                    {
                        let b = &refs[&(i, slot)];
                        let src = &g["nodes"][b.source];
                        assert!(matches!(text(&src["type"]), "PrimitiveString" | LOAD));
                        assert!(!port["link"].is_null());
                        linked += 1;
                    }
                }
                checked += 1;
            }
        }
    }
    println!("batch_local nodes={checked} named={aliases} linked_file_fields={linked} submitted=0");
    Ok(())
}

struct Output {
    images: BTreeMap<String, std::sync::Arc<egui::ColorImage>>,
    text: BTreeMap<String, String>,
}

fn run(doc: &V, catalog: &V) -> Result<Output> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "只运行隔离服务");
    check_fixture(catalog)?;
    verify_links(doc)?;
    let api = prompt::compile(doc, catalog)?;
    let mut output = Output {
        images: BTreeMap::new(),
        text: BTreeMap::new(),
    };
    backend::execute(&base, doc, &api, |event| match event {
        Event::Output(id, img, _, _) => {
            output.images.insert(id, img);
        }
        Event::Text(id, body) => {
            output.text.insert(id, body);
        }
        _ => {}
    })?;
    Ok(output)
}

#[test]
#[ignore = "需要批量读图隔离服务"]
fn batch_io_upstream_files() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "只运行隔离服务");
    let m = backend::catalog(&base)?;
    let mut doc = parse(FILES)?;
    // 每轮使用独立的标签计数器，检验第三次回到首张。比较真实写入的 UTF-8 字节与预览。
    doc["nodes"][1]["widgets_values"][4] = json!(uuid::Uuid::new_v4().to_string());
    let mut colors = vec![];
    for (mode, seed, expected) in [
        ("incremental_image", 0, "01-sky"),
        ("incremental_image", 0, "02-leaf"),
        ("incremental_image", 0, "01-sky"),
        ("random", 1, "01-sky"),
        ("random", 2, "02-leaf"),
        ("single_image", 0, "02-leaf"),
    ] {
        let v = &mut doc["nodes"][1]["widgets_values"];
        v[0] = json!(mode);
        v[1] = json!(seed);
        v[3] = json!(1);
        prompt::sync_named(&mut doc["nodes"][1], &m[LOAD]);
        let out = run(&doc, &m)?;
        colors.push(out.images["7"].pixels()[0]);
        let text = format!("{expected} · 蓝调样张");
        assert_eq!(out.text["8"], text);
        assert_eq!(
            std::fs::read(format!("target/batch-out/{expected}-note.txt"))?,
            text.as_bytes()
        );
    }
    assert_eq!(colors[0], colors[2]);
    assert_ne!(colors[0], colors[1]);
    assert_eq!(colors[1], colors[5]);
    // 改用独立前缀避免覆盖已存在的测试文件，检查两次递增及多行分隔。
    let prefix = format!("case-{}", rand::random::<u64>());
    doc["nodes"][5]["inputs"][2]["link"] = V::Null;
    doc["links"].as_array_mut().unwrap().retain(|l| l[0] != 8);
    doc["nodes"][1]["outputs"][1]["links"] = json!([3]);
    doc["nodes"][5]["widgets_values"][1] = json!(prefix);
    doc["nodes"][5]["widgets_values"][3] = json!(3);
    doc["nodes"][3]["widgets_values"][0] = json!(r"\n");
    for (i, content) in ["甲", "乙"].into_iter().enumerate() {
        doc["nodes"][2]["widgets_values"][0] = json!(content);
        for idx in [2, 3, 5] {
            let n = &mut doc["nodes"][idx];
            let class = text(&n["type"]).to_string();
            prompt::sync_named(n, &m[&class]);
        }
        let out = run(&doc, &m)?;
        let expected = format!("02-leaf\n{content}");
        assert_eq!(out.text["8"], expected);
        let path = format!("target/batch-out/{prefix}_{:03}-note.txt", i + 1);
        assert_eq!(std::fs::read(&path)?, expected.as_bytes());
    }
    println!("batch_files incremental=1,2,1 random=1,2 single=2 utf8=match numbered=001,002");
    Ok(())
}

#[test]
#[ignore = "需要调色及上游潜空间模型"]
fn batch_io_upstream_color_and_latent() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "只运行隔离服务");
    let m = backend::catalog(&base)?;
    let mut doc = parse(COLORS)?;
    for (method, strength) in [
        ("mkl", 0.),
        ("mkl", 0.8),
        ("hm", 0.8),
        ("reinhard_lab_gpu", 0.8),
    ] {
        doc["nodes"][2]["widgets_values"] = json!([method, strength, true]);
        prompt::sync_named(&mut doc["nodes"][2], &m[COLOR]);
        let out = run(&doc, &m)?;
        let pixels = out.images["6"].pixels();
        assert_eq!(pixels.len(), 128 * 96);
        let changed = pixels
            .iter()
            .zip(out.images["4"].pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed == 0, strength == 0.);
        if strength > 0. {
            // 保存固定合成图的解码字节，供原版前端发起的独立执行逐像素对照。
            let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
            std::fs::write(format!("target/bt-{method}.rgb"), rgb)?;
        }
        println!("batch_color method={method} strength={strength} changed={changed}");
    }
    for (class, format, shape) in [
        ("EmptyLatentImage", "SDXL", "[1, 4, 18, 24]"),
        ("EmptyFlux2LatentImage", "Flux2", "[1, 128, 9, 12]"),
    ] {
        let mut doc = parse(LATENT)?;
        doc["nodes"][0]["type"] = json!(class);
        doc["nodes"][1]["widgets_values"][0] = json!(format);
        prompt::sync_named(&mut doc["nodes"][1], &m[SCALE]);
        let out = run(&doc, &m)?;
        assert!(out.text["3"].starts_with(shape), "{}", out.text["3"]);
        std::fs::write(format!("target/bt-{format}.txt"), &out.text["3"])?;
        println!("batch_latent format={format} output={}", out.text["3"]);
    }
    Ok(())
}
