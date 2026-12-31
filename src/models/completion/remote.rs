//! 可选的 LoRA Manager 索引。只向当前已连接的服务发送光标前的查询片段，
//! 选择候选后才请求该文件的权重。工作线程不持有文档、草稿或 UI 控件。
use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
enum Request {
    Paths(String, bool),
    Tips(String),
}

impl Request {
    fn url(&self, base: &str) -> anyhow::Result<url::Url> {
        let endpoint = match self {
            Self::Paths(..) => "relative-paths",
            Self::Tips(_) => "usage-tips-by-path",
        };
        let mut url = url::Url::parse(&format!("{base}/api/lm/loras/{endpoint}"))?;
        match self {
            Self::Paths(term, filters) => {
                let mut params = url.query_pairs_mut();
                params
                    .append_pair("search", term)
                    .append_pair("limit", "100");
                if *filters {
                    params.append_pair("use_active_filters", "true");
                }
            }
            Self::Tips(path) => {
                url.query_pairs_mut().append_pair("relative_path", path);
            }
        }
        Ok(url)
    }

    fn get(&self, base: &str) -> anyhow::Result<V> {
        let agent = crate::backend::http_with_timeout(Duration::from_secs(2));
        let response: V = agent
            .get(self.url(base)?.as_str())
            .call()?
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_json()?;
        anyhow::ensure!(response["success"] == true);
        Ok(response)
    }
}

/// JS parseFloat 接受带单位的数值前缀，遇到不完整的指数则停在 e 之前。
/// 单次扫描，避免对异常长的响应反复尝试解析所有前缀。
fn numeric(v: &V) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n);
    }
    let s = v
        .as_str()?
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let b = s.as_bytes();
    let sign = |i| usize::from(matches!(b.get(i), Some(b'+' | b'-')));
    let digits = |i: usize| i + b[i..].iter().take_while(|d| d.is_ascii_digit()).count();
    let mut end = digits(sign(0));
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let first = end + 1 + sign(end + 1);
        let last = digits(first);
        if last > first {
            end = last;
        }
    }
    s[..end].parse::<f64>().ok().filter(|v| v.is_finite())
}

pub(super) fn weights(tips: &V) -> String {
    let fmt = |n: f64| {
        if n == 0. {
            "0".to_owned()
        } else {
            n.to_string()
        }
    };
    let mut weight = fmt(numeric(&tips["strength"]).unwrap_or(1.));
    let clip = if tips["clip_strength"].is_null() {
        &tips["clipStrength"]
    } else {
        &tips["clip_strength"]
    };
    if let Some(n) = numeric(clip) {
        weight.push(':');
        weight.push_str(&fmt(n));
    }
    weight
}

struct Pending {
    id: Id,
    draft: Id,
    span: Range<usize>,
    frame: u64,
    request: Request,
    ready: Instant,
    rx: Option<mpsc::Receiver<V>>,
}

pub(super) enum Reply {
    Candidates(Vec<Item>, Range<usize>),
    Insert(String, String, Range<usize>),
}

#[derive(Default)]
pub(super) struct Remote {
    base: String,
    pub(super) enabled: bool,
    filters: bool,
    pending: Option<Pending>,
    busy: Arc<AtomicBool>,
    notice: Option<(Id, &'static str)>,
}

impl Remote {
    pub(super) fn online(base: &str) -> Self {
        Self {
            base: base.to_owned(),
            ..Default::default()
        }
    }

    pub(super) fn controls(&mut self, ui: &mut Ui) -> bool {
        if self.base.is_empty() {
            return false;
        }
        let changed = ui
            .horizontal(|ui| {
                let mut changed = ui
                    .checkbox(&mut self.enabled, "插件搜索")
                    .on_hover_text("向当前 LoRA Manager 发送新输入的搜索词，选中后读取推荐权重")
                    .changed();
                if self.enabled {
                    changed |= ui
                        .checkbox(&mut self.filters, "沿用筛选")
                        .on_hover_text("请服务器使用 LoRA Manager 页面保存的筛选条件")
                        .changed();
                }
                changed
            })
            .inner;
        if changed {
            self.clear();
        }
        changed
    }

    pub(super) fn clear(&mut self) {
        self.pending = None;
        self.notice = None;
    }
    pub(super) fn owner(&self, frame: u64) -> Option<Id> {
        self.pending
            .as_ref()
            .filter(|p| frame <= p.frame + 1)
            .map(|p| p.id)
    }
    pub(super) fn cancel(&mut self, id: Id) {
        if self.pending.as_ref().is_some_and(|p| p.id == id) {
            self.pending = None;
        }
        if self.notice.is_some_and(|(i, _)| i == id) {
            self.notice = None;
        }
    }
    pub(super) fn waiting(&self, id: Id) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.id == id && matches!(p.request, Request::Tips(_)))
    }
    pub(super) fn schedule(
        &mut self,
        ctx: &Context,
        id: Id,
        draft: &str,
        span: Range<usize>,
        item: Option<&Item>,
        term: &str,
    ) {
        self.notice = None;
        let (request, delay) = match item {
            None => (
                Request::Paths(term.to_owned(), self.filters),
                Duration::from_millis(200),
            ),
            Some(i) => (Request::Tips(i.path.clone()), Duration::ZERO),
        };
        self.pending = Some(Pending {
            id,
            draft: Id::unique(draft),
            span,
            frame: ctx.cumulative_frame_nr(),
            request,
            ready: Instant::now() + delay,
            rx: None,
        });
        ctx.request_repaint_after(delay);
    }

    /// 每个请求独占一个回信通道。切换文本框或编辑后直接释放接收端，
    /// 即使服务迟到也无法覆盖新输入。上次请求结束前只保留最新查询。
    pub(super) fn poll(&mut self, ui: &mut Ui, id: Id, draft: &str) -> Option<Reply> {
        if let Some((owner, msg)) = self.notice
            && owner == id
        {
            ui.weak(msg);
        }
        let p = self.pending.as_mut().filter(|p| p.id == id)?;
        let frame = ui.ctx().cumulative_frame_nr();
        if p.draft != Id::unique(draft) || frame > p.frame + 1 || !ui.memory(|m| m.has_focus(id)) {
            self.clear();
            return None;
        }
        p.frame = frame;
        let ctx = ui.ctx().clone();
        if p.rx.is_none() {
            let delay = p.ready.saturating_duration_since(Instant::now());
            if !delay.is_zero() {
                ctx.request_repaint_after(delay);
                return None;
            }
            if !self.busy.swap(true, Ordering::AcqRel) {
                let (tx, rx) = mpsc::sync_channel(1);
                let busy = self.busy.clone();
                let request = p.request.clone();
                let base = self.base.clone();
                if std::thread::Builder::new()
                    .name("lora-manager".into())
                    .spawn(move || {
                        let _ = tx.send(request.get(&base).unwrap_or(V::Null));
                        busy.store(false, Ordering::Release);
                        ctx.request_repaint();
                    })
                    .is_err()
                {
                    self.busy.store(false, Ordering::Release);
                }
                p.rx = Some(rx);
            }
        }
        let data = match p.rx.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(v)) => v,
            Some(Err(mpsc::TryRecvError::Disconnected)) => V::Null,
            _ => {
                ui.weak(match p.request {
                    Request::Paths(..) => "正在搜索插件索引…",
                    Request::Tips(_) => "正在读取推荐权重…",
                });
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return None;
            }
        };
        let p = self.pending.take()?;
        ui.ctx().request_repaint();
        match p.request {
            Request::Paths(..) => {
                let Some(paths) = data["relative_paths"].as_array().filter(|v| v.len() <= 100)
                else {
                    self.notice = Some((id, "插件搜索不可用，可关闭插件搜索后重试"));
                    return None;
                };
                Some(Reply::Candidates(
                    paths
                        .iter()
                        .filter_map(|v| Item::new(v.as_str()?))
                        .collect(),
                    p.span,
                ))
            }
            Request::Tips(path) => {
                // 插件把 usage_tips 保存为 JSON 字符串。无记录、超时或旧版接口均沿用默认值。
                let tips = data["usage_tips"]
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(V::Null);
                Some(Reply::Insert(
                    Item::new(&path)?.name,
                    weights(&tips),
                    p.span,
                ))
            }
        }
    }
    pub(super) fn empty(&mut self, id: Id) {
        self.notice = Some((id, "没有可用的匹配项"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lora_completion_query_encoding_and_filters() -> anyhow::Result<()> {
        let base = "http://127.0.0.1:18189/sub";
        let term = "蓝 #2&x=? +";
        let u = Request::Paths(term.into(), true).url(base)?;
        assert_eq!(u.path(), "/sub/api/lm/loras/relative-paths");
        let q = u.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(q.len(), 3);
        assert_eq!(q["search"], term);
        assert_eq!(q["use_active_filters"], "true");
        assert_eq!(q["limit"], "100");
        assert_eq!(
            Request::Paths(term.into(), false)
                .url(base)?
                .query_pairs()
                .count(),
            2
        );
        let mut c = Completion::default();
        let meta = json!({"LoraLoader":{"input":{"required":{"lora_name":[["one/Name.pt"]]}}}});
        let files = [
            "z.pt",
            "two/name.pt",
            "a/m.pt",
            "b/M.pt",
            "z.pt",
            "../x.pt",
            "b.pt",
        ];
        let rows = files.iter().filter_map(|p| Item::new(p)).collect();
        let found = c.plugin_hits(&meta, "z", &(0..1), rows);
        assert_eq!(
            found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["z", "b"]
        );
        Ok(())
    }

    /// 注入已到达的回信，确定性覆盖“回信和手工编辑发生在同一帧”的情况。
    #[test]
    fn lora_completion_stale_and_missing_tips() {
        let ctx = Context::default();
        let id = Id::unique("editor");
        let item = Item::new("Ink.pt").unwrap();
        for (text, cancel, valid) in [
            ("In", true, false),
            ("Ink", false, false),
            ("In", false, true),
        ] {
            let mut r = Remote::default();
            r.schedule(&ctx, id, "In", 0..2, Some(&item), "");
            let (tx, rx) = mpsc::sync_channel(1);
            tx.send(json!({"usage_tips":"bad data"})).unwrap();
            r.pending.as_mut().unwrap().rx = Some(rx);
            if cancel {
                r.cancel(id);
            }
            let mut result = None;
            ctx.run_ui(Default::default(), |ui| {
                ui.memory_mut(|m| m.request_focus(id));
                result = r.poll(ui, id, text);
            })
            .textures_delta
            .clear();
            assert_eq!(result.is_some(), valid);
            if let Some(Reply::Insert(name, weight, _)) = result {
                assert_eq!((name, weight), ("Ink".into(), "1".into()));
            }
            assert!(r.pending.is_none());
        }
    }
}
