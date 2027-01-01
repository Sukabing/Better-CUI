//! 每条 WebSocket 连接只跟踪自己提交的任务。用收到进度时的单调时钟计时，
//! 不把排队、首次加载权重或前端线程处理积压消息的时间算成平均步长。
use super::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counts {
    pub value: u32,
    pub total: u32,
    pub remaining: Option<u32>,
}

impl Counts {
    /// 节点可以分阶段执行，100% 也可能仍有解码和下载。始终标明这是节点级估算。
    pub(crate) fn label(self, id: &str) -> String {
        let percent = (100. * self.value as f64 / self.total as f64).round() as u32;
        let percent = if self.value < self.total {
            percent.min(99)
        } else {
            100
        };
        let mut s = format!(
            "执行中 · #{id}   {}/{}   {percent}%",
            self.value, self.total
        );
        if let Some(t) = self.remaining {
            s.push_str("  ·  本节点约剩 ");
            if t >= 3600 {
                s.push_str(&format!("{} 小时 {} 分", t / 3600, t % 3600 / 60));
            } else if t >= 60 {
                s.push_str(&format!("{} 分 {} 秒", t / 60, t % 60));
            } else {
                s.push_str(&format!("{t} 秒"));
            }
        }
        s
    }
}

struct Series {
    node: String,
    first: u32,
    since: Instant,
    latest: Counts,
}

#[derive(Default)]
pub(super) struct Clock {
    series: Option<Series>,
    last: Option<(String, f64, f64)>,
}

/// 还原浏览器 Object.entries 的顺序。数组索引键先按数值排序，复合 ID 再按
/// 原始插入顺序。只遍历运行中的节点，避免给已完成的节点重放 100%。
fn running(data: &V) -> Option<(&str, &V)> {
    let (id, state) = data["nodes"]
        .as_object()?
        .iter()
        .filter(|(_, v)| v["state"] == "running")
        .min_by_key(|(k, _)| {
            if k.len() > 1 && k.starts_with('0') || k.starts_with('+') {
                u32::MAX
            } else {
                k.parse::<u32>().unwrap_or(u32::MAX)
            }
        })?;
    Some((id, state))
}

impl Clock {
    /// 只有正整数总量和合法计数可以用于估时。部分插件上报浮点百分比，
    /// 继续走原有比例条。节点切换、重启、回退或总量变化均开启新的一段。
    fn advance(&mut self, node: &str, value: u32, total: u32, now: Instant) -> Counts {
        if let Some(s) = self.series.as_mut()
            && s.node == node
            && s.latest.total == total
            && value >= s.latest.value
            && s.latest.value != 0
        {
            // 重发同一步时保留原估算，跳步按实际增量折算，不能按消息数量计。
            if value != s.latest.value {
                let elapsed = now.saturating_duration_since(s.since).as_secs_f64();
                let seconds = elapsed * (total - value) as f64 / (value - s.first) as f64;
                s.latest.value = value;
                // 很快的节点和批量补发的进度没有可读的秒级趋势。
                s.latest.remaining = (elapsed >= 0.25 && (1.0..=86400.0).contains(&seconds))
                    .then(|| seconds.ceil() as u32);
            }
            s.latest
        } else {
            let latest = Counts {
                value,
                total,
                remaining: None,
            };
            self.series = Some(Series {
                node: node.to_owned(),
                first: value,
                since: now,
                latest,
            });
            latest
        }
    }

    /// 后端可能对同一步同时发送 progress_state 与 progress，中间还会夹预览帧。
    /// 用原始执行 ID 合并相同读数，展开节点在画布上定位到可见的父节点。
    pub(super) fn message(
        &mut self,
        state: bool,
        data: &V,
        current: &str,
        now: Instant,
    ) -> Option<Event> {
        let (id, visible, data) = if state {
            let (key_id, node) = running(data)?;
            let id = text(&node["node_id"]);
            let id = if id.is_empty() { key_id } else { id };
            let display = text(&node["display_node_id"]);
            (
                id.to_owned(),
                if display.is_empty() { id } else { display },
                node,
            )
        } else {
            let id = if data["node"].is_null() {
                current.to_owned()
            } else {
                key(&data["node"])
            };
            (id, current, data)
        };
        if let (Some(value), Some(max)) = (data["value"].as_f64(), data["max"].as_f64()) {
            let reading = (id, value, max);
            if self.last.as_ref() == Some(&reading) {
                return None;
            }
            self.last = Some(reading);
        } else if state {
            return None;
        } else {
            self.last = None;
        }
        Some(self.event(data, visible, now))
    }

    fn event(&mut self, data: &V, current: &str, now: Instant) -> Event {
        let node = if data["node"].is_null() {
            current.to_owned()
        } else {
            key(&data["node"])
        };
        let ratio = (crate::graph::num(&data["value"]) / crate::graph::num(&data["max"]).max(1.))
            .clamp(0., 1.);
        let integer = |field: &str| data[field].as_u64().and_then(|v| u32::try_from(v).ok());
        let counts = match (integer("value"), integer("max")) {
            (Some(value), Some(total)) if total > 0 && value <= total && !node.is_empty() => {
                Some(self.advance(&node, value, total, now))
            }
            _ => {
                self.series = None;
                None
            }
        };
        Event::Progress(node, ratio, counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_and_legacy_share_a_step_even_for_dynamic_nodes() {
        let mut clock = Clock::default();
        let now = Instant::now();
        let data = json!({"nodes":{
            "1":{"state":"finished","value":1,"max":1},
            "10":{"state":"running","value":0.0,"max":1.0},
            "2":{"state":"running","node_id":"2","display_node_id":"7:3","value":1,"max":4}
        }});
        let Some(Event::Progress(id, f, Some(counts))) = clock.message(true, &data, "", now) else {
            panic!("缺少状态进度")
        };
        assert_eq!((id.as_str(), f, counts.value), ("7:3", 0.25, 1));
        assert!(
            clock
                .message(false, &json!({"node":"2","value":1,"max":4}), "", now)
                .is_none()
        );
        let other = json!({"nodes":{"9:7":{"state":"running","value":0.0,"max":1.0},"1:2":{"state":"running","value":1,"max":1}}});
        assert!(
            matches!(clock.message(true,&other,"",now),Some(Event::Progress(id,0.,None)) if id=="9:7")
        );
        assert!(
            clock
                .message(true, &json!({"nodes":{"1":{"state":"finished"}}}), "", now)
                .is_none()
        );
    }

    #[test]
    fn node_eta_skips_startup_handles_duplicate_jump_and_restart() {
        let mut c = Clock::default();
        let start = Instant::now();
        let mut step = |v, total, t| c.advance("11:12:3", v, total, start + Duration::from_secs(t));
        assert_eq!(step(0, 8, 0).remaining, None);
        assert_eq!(step(1, 8, 120).remaining, None);
        assert_eq!(step(3, 8, 132).remaining, Some(30));
        assert_eq!(step(3, 8, 156).remaining, Some(30));
        assert_eq!(step(4, 8, 162).remaining, Some(56));
        assert_eq!(step(1, 8, 164).remaining, None);
        assert_eq!(step(2, 12, 165).remaining, None);
        assert_eq!(step(12, 12, 185).remaining, None);
    }

    #[test]
    fn node_eta_routes_explicit_id_and_keeps_fractional_fallback() {
        let mut c = Clock::default();
        let start = Instant::now();
        let mut progress = |data, t| {
            let Event::Progress(id, ratio, counts) =
                c.event(&data, "3", start + Duration::from_secs(t))
            else {
                unreachable!()
            };
            (id, ratio, counts)
        };
        assert_eq!(progress(json!({"value":1,"max":8}), 0).0, "3");
        let (id, _, counts) = progress(json!({"node":"11:3","value":2,"max":8}), 1);
        assert_eq!(id, "11:3");
        assert!(counts.unwrap().remaining.is_none());
        let (_, _, counts) = progress(json!({"node":"11:3","value":3,"max":8}), 41);
        assert!(counts.unwrap().label("11:3").contains("3 分 20 秒"));
        assert_eq!(
            progress(json!({"value":0.5,"max":1}), 42),
            ("3".into(), 0.5, None)
        );
        assert!(progress(json!({"value":3,"max":0}), 43).2.is_none());
        assert!(progress(json!({"value":9,"max":8}), 44).2.is_none());
        let almost = progress(json!({"value":999,"max":1000}), 45).2.unwrap();
        assert!(almost.label("3").contains("99%"));
    }
}
