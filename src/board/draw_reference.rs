//! 与独立生成的 list-v1 序列核对。标准输入只有种子、候选数和期望位置，
//! 合成图保留仓库样例的端口与连线。禁止站点查询，也不启动 ComfyUI。
use super::*;
use crate::board::{EXTENDED, conversion};

#[test]
#[ignore = "由 scripts/compat/gallery_draw_reference.py 从标准输入提供参考序列"]
fn list_v1() -> Result<()> {
    let cases: Vec<(usize, u64, Vec<usize>)> = serde_json::from_reader(std::io::stdin().lock())?;
    ensure!(!cases.is_empty(), "缺少抽取样本");
    let doc: V = serde_json::from_str(include_str!("../../examples/board-draw.json"))?;
    let mut node = doc["nodes"][0].clone();
    let meta = &conversion::tests::catalog(false)[CLASS];
    let mut total = 0;
    for (len, seed, order) in &cases {
        // 故意复用提示词，按独立编号检查重复内容是否仍能在不同位置入选。
        let items = (0..*len)
            .map(|i| {
                json!({"post_id": i, "prompt": format!("label-{}", i % 2),
                "image_url": format!("https://cdn.donmai.us/fixture/{i}.png")})
            })
            .collect::<Vec<_>>();
        let raw = json!({"selections": items}).to_string();
        let count = order.len();
        for (index, value) in [(1, json!(count)), (2, json!(seed)), (4, json!(raw))] {
            node["widgets_values"][index] = value.clone();
            node["widgets_values_named"][EXTENDED[index]] = value;
        }
        let mut inputs = node["widgets_values_named"].clone();
        draw::apply(&node, &doc["links"], meta, true, &mut inputs)?;
        let mut expected =
            json!({"selections": order.iter().map(|&i| &items[i]).collect::<Vec<_>>()});
        assert_eq!(
            decode(&inputs["selection_data"])?,
            expected,
            "frontend {len}/{seed}"
        );

        // 对同一任务分别检查图文和纯文字。后者必须去掉所有图片地址且保持顺序。
        let run = |random_count, prompts_only| {
            Request {
                random_count,
                seed: *seed,
                selection_data: raw.clone(),
                filter_data: "{}".into(),
                search_query: String::new(),
                search_rating: "general".into(),
                search_categories: "[]".into(),
                source: "danbooru".into(),
                prompts_only,
            }
            .run(0)
        };
        assert_eq!(run(count, false)?, expected, "worker {len}/{seed}");
        for item in expected["selections"].as_array_mut().unwrap() {
            item.as_object_mut().unwrap().remove("image_url");
        }
        assert_eq!(run(count, true)?, expected, "text {len}/{seed}");
        if *len == 41 && *seed == 0 {
            // 候选数足够，单独验证配对接口的数量上限。
            assert!(run(41, true).is_err());
            assert!(run(0, true).is_err());
        }
        total += count;
    }
    println!("gallery_draw cases={} positions={total}", cases.len());
    Ok(())
}
