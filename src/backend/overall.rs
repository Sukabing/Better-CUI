//! 与原版 executionStore 同步每次提交的节点表。这里统计的是后端明确
//! 报告的节点，并非已花时间或采样步数。普通中间节点可能从不发 executed。
use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub done: usize,
    pub total: usize,
}

impl Snapshot {
    pub fn percent(self) -> u32 {
        (self.done as f64 / self.total.max(1) as f64 * 100.).round() as u32
    }
}

pub(super) struct Tracker<'a> {
    prompt: &'a V,
    seen: HashSet<String>,
    total: usize,
}

impl<'a> Tracker<'a> {
    /// 即使只请求部分输出，原版仍以本次提交的完整 API 图为分母。
    /// 借用已有图避免复制权重参数、长文本和内嵌图片。
    pub(super) fn new(prompt: &'a V) -> Self {
        Self {
            prompt,
            seen: HashSet::new(),
            total: prompt.as_object().map_or(0, |nodes| nodes.len()),
        }
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            done: self.seen.len(),
            total: self.total,
        }
    }

    /// 同一节点可先命中缓存再重放输出。只按执行 ID 去重，动态子节点
    /// 可能共享 display_node，第一次收到它们时分母也要相应增加。
    pub(super) fn record<'b>(&mut self, ids: impl IntoIterator<Item = &'b V>) -> Option<Snapshot> {
        let before = self.seen.len();
        for v in ids {
            let id = match v {
                V::String(s) if !s.is_empty() => s.clone(),
                V::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => continue,
            };
            if !self.seen.contains(&id) {
                self.total += usize::from(self.prompt.get(&id).is_none());
                self.seen.insert(id);
            }
        }
        (before != self.seen.len()).then(|| self.snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_cached_and_expanded_once() {
        // 与 JS 先除再乘的浮点运算顺序一致，避免恰在半个百分点时相差 1%。
        assert_eq!(
            Snapshot {
                done: 23,
                total: 40
            }
            .percent(),
            57
        );
        let prompt = json!({"1":{}, "9:2":{}, "3":{}});
        let mut t = Tracker::new(&prompt);
        assert_eq!(Snapshot::default().percent(), 0);
        assert_eq!(Snapshot { done: 1, total: 8 }.percent(), 13);
        assert_eq!(
            t.record(&[json!(1), json!("1"), json!("9:2")]),
            Some(Snapshot { done: 2, total: 3 })
        );
        assert_eq!(
            t.record(&[json!(null), json!({}), json!(""), json!("9:2")]),
            None
        );
        assert_eq!(
            t.record(&[json!("9:2.1.0"), json!("9:2.1.0")]),
            Some(Snapshot { done: 3, total: 4 })
        );
        assert_eq!(t.snapshot().percent(), 75);
    }

    /// 只允许由 progress_reference.py 创建的本机临时实例，先核对专用测试节点。
    #[test]
    #[ignore = "隔离 ComfyUI 进度对照"]
    fn live_progress() -> Result<()> {
        let base = std::env::var("BCUI_PROGRESS_URL")?;
        let port = base
            .strip_prefix("http://127.0.0.1:")
            .context("非隔离地址")?
            .parse::<u16>()?;
        ensure!(
            port > 0
                && get(&http(), &format!("{base}/object_info/BetterRefSteps"))?["BetterRefSteps"]
                    .is_object()
        );
        let mut prompt = json!({
            "1":{"class_type":"BetterRefSteps","inputs":{"marker":"one"}},
            "2":{"class_type":"PreviewAny","inputs":{"source":["1",0]}},
            "3":{"class_type":"BetterRefSteps","inputs":{"marker":"two"}},
            "4":{"class_type":"PreviewAny","inputs":{"source":["3",0]}}
        });
        let run = |graph: &V,
                   targets: &[String],
                   expected: &[(usize, usize)],
                   steps: usize|
         -> Result<()> {
            let mut seen = vec![];
            let mut cleared = false;
            let mut values = vec![];
            let result = execute_at(
                &base,
                &json!({}),
                graph,
                false,
                targets,
                |event| match event {
                    Event::Overall(Some(v)) => {
                        assert!(!cleared);
                        seen.push((v.done, v.total))
                    }
                    Event::Overall(None) => cleared = true,
                    Event::Progress(_, _, Some(c)) if c.value > 0 => {
                        values.push((c.value, c.total))
                    }
                    _ => {}
                },
            )?;
            assert!(matches!(result, Event::Finished(_)));
            assert_eq!(seen, expected);
            assert!(cleared);
            assert_eq!(values, [(1, 4), (2, 4), (3, 4), (4, 4)].repeat(steps));
            Ok(())
        };
        run(&prompt, &[], &[(0, 4), (1, 4), (2, 4)], 2)?;
        run(&prompt, &[], &[(0, 4), (4, 4)], 0)?;
        prompt["1"]["inputs"]["marker"] = json!("changed");
        run(&prompt, &["2".into()], &[(0, 4), (2, 4), (3, 4)], 1)?;
        let expanded = json!({
            "1":{"class_type":"BetterRefExpand","inputs":{}},
            "2":{"class_type":"PreviewAny","inputs":{"source":["1",0]}}
        });
        run(&expanded, &[], &[(0, 2), (1, 3), (2, 3)], 1)?;
        // 仅通过 progress_state 给出采样步数，不依赖旧版 progress 兜底。
        let state = json!({
            "1":{"class_type":"BetterRefSteps","inputs":{"marker":"state"}},
            "2":{"class_type":"PreviewAny","inputs":{"source":["1",0]}}
        });
        run(&state, &[], &[(0, 2), (1, 2)], 1)
    }
}
