//! 配对节点的无窗口入口。搜索词、种子、候选与结果只走标准流，命令行只接受
//! 本机 ComfyUI 的数值端口。既不读取工作流中的服务器 URL，也不写磁盘缓存。
use super::{CLASS, decode, draw, posts, settings::Settings};
use crate::{backend, graph::list};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value as V, json};
use std::io::{Read, Write};

const MAX_BYTES: u64 = 8 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    random_count: usize,
    seed: u64,
    selection_data: String,
    filter_data: String,
    search_query: String,
    search_rating: String,
    search_categories: String,
    source: String,
    prompts_only: bool,
}

impl Request {
    /// 非空列表只从已存项中抽取。语法损坏、条目不足或禁用站点查询时均不降级到
    /// 另一种来源。空列表才调用与前端直接抽取完全相同的三页、过滤和去重逻辑。
    fn run(self, port: u16) -> Result<V> {
        ensure!(
            (1..=posts::LIMIT).contains(&self.random_count),
            "抽取数量超出范围"
        );
        let mut data = decode(&V::String(self.selection_data))?;
        if list(&data["selections"]).is_empty() {
            ensure!(port != 0, "当前配对节点未启用站点抽取");
            let request = json!({
                "type": CLASS, "inputs":[{"name":"random_mode"}],
                "widgets_values":[true, self.random_count, self.seed, "fixed", "{}", self.filter_data,
                    self.search_query, self.search_rating, self.search_categories, self.source, ""]
            });
            let settings = Settings::read(&request)?;
            let format = posts::Format {
                categories: settings.categories,
                ..Default::default()
            };
            // 显式禁用代理和重定向的本机连接。后端轮询中断时会终止整个短生命周期子进程。
            data = posts::candidates(
                &backend::http(),
                &format!("http://127.0.0.1:{port}"),
                &settings.query,
                &format,
                self.prompts_only,
                || false,
            )
            .map_err(|_| anyhow::anyhow!("本机图库检索失败，请核对插件、筛选条件与服务端口"))?;
        }
        let items = data["selections"].as_array_mut().context("缺少图库候选")?;
        ensure!(
            items.len() >= self.random_count,
            "图库候选不足，请调整条件或抽取数量"
        );
        // 即使已有候选含图片地址，只有文字消费者时也不能触发上游图片下载。
        // 拒绝不可用条目，不因某一轮种子恰好未选到损坏项而使下次排队随机失败。
        for item in items.iter_mut() {
            let prompt = item["prompt"].as_str().unwrap_or_default().trim();
            if self.prompts_only {
                ensure!(!prompt.is_empty(), "纯文字候选没有提示词");
                item.as_object_mut()
                    .context("无效候选")?
                    .remove("image_url");
            } else {
                ensure!(
                    posts::media(&item["image_url"]).is_some(),
                    "候选缺少支持的图库图片地址"
                );
            }
        }
        let selected: Vec<_> = draw::indices(self.seed, self.random_count, items.len())
            .into_iter()
            .map(|idx| items[idx].take())
            .collect();
        Ok(json!({"selections":selected}))
    }
}

/// 输入、输出均限制为单个 UTF-8 JSON 对象。只回传可公开的状态，不回显用户文本。
pub(crate) fn serve(port: u16) -> Result<()> {
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX_BYTES, "抽取参数过大");
    let request: Request =
        serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("图库抽取参数格式不符"))?;
    let answer = serde_json::to_vec(&request.run(port)?)?;
    ensure!(answer.len() as u64 <= MAX_BYTES, "抽取结果过大");
    std::io::stdout().lock().write_all(&answer)?;
    Ok(())
}

#[cfg(test)]
#[path = "draw_reference.rs"]
mod draw_reference;

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> Request {
        Request {
            random_count: 2,
            seed: 0,
            selection_data: json!({"selections":(0..10).map(|i|
                json!({"prompt":i.to_string(),"image_url":format!("https://cdn.donmai.us/{i}.png")})
            ).collect::<Vec<_>>()})
            .to_string(),
            filter_data: "{}".into(),
            search_query: String::new(),
            search_rating: "general".into(),
            search_categories: "[]".into(),
            source: "danbooru".into(),
            prompts_only: true,
        }
    }

    #[test]
    fn existing_list_never_needs_network_or_persists_unselected_items() -> Result<()> {
        let text = seeded().run(0)?;
        assert_eq!(text, json!({"selections":[{"prompt":"5"},{"prompt":"1"}]}));
        let images = Request {
            prompts_only: false,
            ..seeded()
        }
        .run(0)?;
        assert_eq!(
            images["selections"][1]["image_url"],
            "https://cdn.donmai.us/1.png"
        );
        for raw in ["{}", "[]", "broken", r#"{"selections":[{},{}]}"#] {
            assert!(
                Request {
                    selection_data: raw.into(),
                    ..seeded()
                }
                .run(0)
                .is_err()
            );
        }
        Ok(())
    }
}
