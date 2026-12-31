//! 图库搜索框的可选标签补全。只在本窗口明确开启且编辑正文后查当前词。
//! 限制为一个在途请求，不保存查询历史。切换站点、关窗或编辑后丢弃旧结果。
use super::posts::{Format, Query};
use anyhow::{Context as _, Result, ensure};
use egui::{
    Event, ImeEvent, Key, Modifiers, TextEdit, Ui,
    text::{CCursor, CCursorRange},
};
use serde_json::Value as V;
use std::{
    ops::Range,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_millis(200);
const LIMIT: usize = 20;

#[derive(Debug, PartialEq, Clone)]
struct Word {
    source: &'static str,
    term: String,
    bytes: Range<usize>,
}
impl Word {
    /// egui 光标以字符计数。按原版分隔符向前找词，只改光标左侧的字节范围。
    fn at(query: &Query, cursor: usize) -> Option<Self> {
        let end = query
            .text
            .char_indices()
            .nth(cursor)
            .map_or(query.text.len(), |(i, _)| i);
        let term = query.text[..end]
            .rsplit(|c: char| c.is_whitespace() || ",，()（）[]【】{}｛｝".contains(c))
            .next()?;
        if term.len() > 512 || term.encode_utf16().count() < 2 {
            return None;
        }
        Some(Self {
            source: query.source,
            term: term.to_owned(),
            bytes: end - term.len()..end,
        })
    }

    fn url(&self, base: &str) -> Result<url::Url> {
        // 中文界面会为普通标签请求带译名的接口，含汉字的关键词使用中文反查。
        let endpoint = if self
            .term
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
        {
            "search_chinese"
        } else {
            "autocomplete_with_translation"
        };
        let mut url = url::Url::parse(&format!("{base}/danbooru_gallery/{endpoint}"))?;
        url.query_pairs_mut()
            .append_pair("query", &self.term)
            .append_pair("limit", &LIMIT.to_string())
            .append_pair("source", self.source);
        Ok(url)
    }

    fn replace(&self, q: &mut Query, fmt: &Format, tag: &str) -> Option<usize> {
        if q.source != self.source || q.text.get(self.bytes.clone())? != self.term {
            return None;
        }
        let value = format!("{}, ", fmt.tag(tag));
        let next = q.text[..self.bytes.start].chars().count() + value.chars().count();
        q.text.replace_range(self.bytes.clone(), &value);
        Some(next)
    }
}

#[derive(Debug)]
struct Hint {
    tag: String,
    label: String,
}

fn decode(data: &V) -> Result<Vec<Hint>> {
    let rows = if data.is_array() {
        data
    } else {
        ensure!(data["success"] == true, "查询失败");
        &data["results"]
    };
    Ok(rows
        .as_array()
        .context("缺少标签列表")?
        .iter()
        .filter_map(|row| {
            let value = |keys: &[&str]| {
                keys.iter()
                    .find_map(|k| row.get(k)?.as_str().filter(|s| !s.is_empty()))
            };
            let tag = value(&["english", "tag", "name"]).or_else(|| row.as_str())?;
            if tag.trim().is_empty() || tag.len() > 512 || tag.chars().any(char::is_control) {
                return None;
            }
            let mut label = tag.to_owned();
            if let Some(name) = value(&["chinese", "translation", "translation_cn"]) {
                label.push_str("   ·   ");
                label.extend(name.chars().filter(|c| !c.is_control()).take(80));
            }
            if let Some(count) = row
                .get("post_count")
                .or_else(|| row.get("count"))
                .and_then(V::as_u64)
                .filter(|&c| c > 0)
            {
                label.push_str(&format!("   ·   {count}"));
            }
            Some(Hint {
                tag: tag.into(),
                label,
            })
        })
        .take(LIMIT)
        .collect())
}

fn fetch(base: &str, word: &Word) -> Result<Vec<Hint>> {
    // 仅访问配置的后端，不跟随重定向。插件自己可能查询外部站点。
    let agent = crate::backend::http_with_timeout(Duration::from_secs(5));
    let mut response = agent
        .get(word.url(base)?.as_str())
        .header("Accept", "application/json")
        .call()?;
    ensure!(response.status().is_success(), "补全接口不可用");
    decode(
        &response
            .body_mut()
            .with_config()
            .limit(256 << 10)
            .read_json()?,
    )
}

#[derive(Default)]
pub(super) struct Hints {
    enabled: bool,
    composing: bool,
    generation: u64,
    word: Option<Word>,
    due: Option<Instant>,
    rx: Option<Receiver<(u64, Option<Vec<Hint>>)>>,
    rows: Vec<Hint>,
    active: Option<usize>,
    scroll: bool,
    failed: bool,
}

impl Hints {
    #[cfg(test)]
    pub(super) fn state(&self) -> (usize, bool, bool) {
        (
            self.rows.len(),
            self.rx.is_some() || self.due.is_some(),
            self.failed,
        )
    }

    pub(super) fn dismiss(&mut self) {
        // 旧线程最多在网络超时前占用一个槽，返回时按序号丢弃。即使新旧查询
        // 字面相同也不能复用前一轮光标位置或后台响应。
        self.generation = self.generation.wrapping_add(1);
        self.word = None;
        self.rows.clear();
        self.due = None;
        self.active = None;
        self.failed = false;
        self.scroll = false;
    }
    pub(super) fn toggle(&mut self, ui: &mut Ui) {
        if ui
            .checkbox(&mut self.enabled, "标签补全")
            .on_hover_text("开启后，输入的当前词会发送给所连后端，插件可能访问站点。仅本窗口有效。")
            .changed()
        {
            self.dismiss();
        }
    }
    fn poll(&mut self, ctx: &egui::Context, base: &str) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok((id, result)) if id == self.generation => {
                    self.failed = result.is_none();
                    self.rows = result.unwrap_or_default();
                }
                _ => {}
            }
            self.rx = None;
        }
        let (Some(due), Some(word)) = (self.due, &self.word) else {
            return;
        };
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(wait);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.due = None;
        self.rx = Some(rx);
        let (ctx, base, word, id) = (ctx.clone(), base.to_owned(), word.clone(), self.generation);
        std::thread::spawn(move || {
            // 错误消息可能含 URL 及搜索词，不能传入日志或状态栏。
            if tx.send((id, fetch(&base, &word).ok())).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn accept(&mut self, ui: &Ui, query: &mut Query, fmt: &Format, i: usize) {
        let id = egui::Id::unique("gallery-tag-input");
        if let Some(word) = &self.word
            && let Some(row) = self.rows.get(i)
            && let Some(next) = word.replace(query, fmt, &row.tag)
        {
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(next))));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
        self.dismiss();
    }

    /// 返回是否由回车发起图片搜索。已有高亮时先消费按键，避免同时发出两种请求。
    pub(super) fn input(
        &mut self,
        ui: &mut Ui,
        query: &mut Query,
        fmt: &Format,
        width: f32,
    ) -> bool {
        let id = egui::Id::unique("gallery-tag-input");
        let focused = ui.memory(|m| m.has_focus(id));
        let mut ime = self.composing;
        if focused {
            ui.input(|i| {
                for e in &i.events {
                    match e {
                        Event::Ime(ImeEvent::Preedit { text, .. }) => {
                            self.composing = !text.is_empty()
                        }
                        Event::Ime(ImeEvent::Commit(_)) => self.composing = false,
                        _ => continue,
                    }
                    ime = true;
                }
            });
        } else {
            self.composing = false;
        }
        if self.word.as_ref().is_some_and(|w| w.source != query.source) || self.composing {
            self.dismiss();
        }
        // egui 在布局之前就会因 Esc 清除焦点。先让候选列表消费该按键，
        // 再把焦点还给搜索框，避免 Modal::should_close 关闭整个草稿。
        let key = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if self.word.is_some() && !ime && !egui::Popup::is_any_open(ui.ctx()) && key(Key::Escape) {
            self.dismiss();
            ui.memory_mut(|m| m.request_focus(id));
        } else if focused && !ime && self.word.is_some() {
            let n = self.rows.len();
            if n > 0 && key(Key::ArrowDown) {
                self.active = Some(self.active.map_or(0, |i| (i + 1) % n));
                self.scroll = true;
            } else if n > 0 && key(Key::ArrowUp) {
                self.active = Some((self.active.unwrap_or(0) + n - 1) % n);
                self.scroll = true;
            } else if let Some(i) = self.active
                && key(Key::Enter)
            {
                self.accept(ui, query, fmt, i);
            }
        }
        let output = TextEdit::singleline(&mut query.text)
            .id(id)
            .desired_width(width)
            .hint_text("输入标签…")
            .show(ui);
        if self.enabled && !self.composing && output.response.has_focus() {
            let now = output
                .cursor_range
                .filter(|c| c.is_empty())
                .and_then(|c| Word::at(query, c.primary.index.into()));
            if output.response.changed() || (self.word.is_some() && now != self.word) {
                self.dismiss();
                if output.response.changed() && now.is_some() {
                    self.word = now;
                    self.due = Some(Instant::now() + WAIT);
                }
            }
        }
        output.response.lost_focus() && !ime && ui.input(|i| i.key_pressed(Key::Enter))
    }

    /// 候选占用部分缩略图区域，不抬高整个模态框。点击时文本框会先失焦，
    /// 等松开处理完候选再关闭，避免候选消失后点到下方的图片。
    pub(super) fn list(&mut self, ui: &mut Ui, base: &str, query: &mut Query, fmt: &Format) -> f32 {
        let start = ui.cursor().top();
        let id = egui::Id::unique("gallery-tag-input");
        self.poll(ui.ctx(), base);
        if self.word.is_some() {
            if !self.rows.is_empty() {
                let mut selected = None;
                egui::ScrollArea::vertical()
                    .id_salt("gallery-tags")
                    .max_height(104.)
                    .show(ui, |ui| {
                        for (i, row) in self.rows.iter().enumerate() {
                            let active = self.active == Some(i);
                            let r = ui.add(egui::Button::selectable(active, &row.label).truncate());
                            if active && self.scroll {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() {
                                selected = Some(i);
                            }
                        }
                    });
                self.scroll = false;
                if let Some(i) = selected {
                    self.accept(ui, query, fmt, i);
                }
            } else if self.failed {
                ui.weak("标签补全暂不可用，仍可手动搜索。");
            } else if self.due.is_none() && self.rx.is_none() {
                ui.weak("没有匹配的标签");
            }
            if !ui.memory(|m| m.has_focus(id)) && !ui.input(|i| i.pointer.primary_down()) {
                self.dismiss();
            }
        }
        ui.cursor().top() - start
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gallery_hint_cursor_formats_and_url() -> Result<()> {
        let mut q = Query {
            text: "🌿蓝天，tre, 后缀".into(),
            source: "gelbooru",
            ..Default::default()
        };
        let w = Word::at(&q, 7).unwrap();
        assert_eq!(w.term, "tre");
        let url = w.url("http://127.0.0.1:18189")?;
        assert_eq!(
            url.path(),
            "/danbooru_gallery/autocomplete_with_translation"
        );
        assert_eq!(url.query(), Some("query=tre&limit=20&source=gelbooru"));
        assert_eq!(
            w.replace(&mut q, &Format::default(), "tree_(leaf)"),
            Some(r"🌿蓝天，tree \(leaf\), ".chars().count())
        );
        assert_eq!(q.text, r"🌿蓝天，tree \(leaf\), , 后缀");
        let w = Word::at(&q, 3).unwrap();
        assert_eq!(
            w.url("http://localhost")?.path(),
            "/danbooru_gallery/search_chinese"
        );
        q.source = "danbooru";
        assert!(w.replace(&mut q, &Format::default(), "test").is_none());
        assert!(Word::at(&q, 4).is_none() && Word::at(&q, 5).is_none());
        Ok(())
    }

    /// 只导出内置词例。对照脚本将浏览器的 UTF-16 光标转换成字符编号再比较。
    #[test]
    fn gallery_hint_reference() -> Result<()> {
        let mut cases = vec![];
        for source in ["danbooru", "gelbooru"] {
            for (before, after) in [
                ("tre", ""),
                ("🌿蓝天，tre", "后缀"),
                ("blue_sky, 蓝天", "树叶"),
                ("tre (tre", ")"),
                ("蓝天【绿叶", "】"),
                ("sky  tre", " + test"),
                ("abc｛tre", "｝"),
                ("sky, 🌿tre", ""),
            ] {
                for bits in 0..4 {
                    let mut q = Query {
                        text: format!("{before}{after}"),
                        source,
                        ..Default::default()
                    };
                    let w = Word::at(&q, before.chars().count()).unwrap();
                    let fmt = Format {
                        spaces: bits & 1 != 0,
                        escape: bits & 2 != 0,
                        ..Default::default()
                    };
                    let tag = "tree_(leaf)";
                    let cursor = w.replace(&mut q, &fmt, tag).unwrap();
                    let url = w.url("http://localhost")?;
                    cases.push(json!({"before":before,"after":after,"tag":tag,"source":source,"spaces":fmt.spaces,"escape":fmt.escape,"word":w.term,"text":q.text,"cursor":cursor,"url":&url[url::Position::BeforePath..]}));
                }
            }
        }
        assert_eq!(cases.len(), 64);
        if let Some(path) = std::env::var_os("BETTER_CUI_HINT_CASES") {
            let file = std::fs::File::create_new(path)?;
            serde_json::to_writer(file, &cases)?;
        }
        Ok(())
    }

    #[test]
    fn gallery_hint_decode_bounds() -> Result<()> {
        let data = json!({"success":true,"results":[null,{},{"english":"blue_sky","chinese":"蓝天","post_count":9},{"name":"forest"},{"tag":"tree","translation_cn":"树木"},"bad\nname","light"]});
        let rows = decode(&data)?;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].label, "blue_sky   ·   蓝天   ·   9");
        assert!(rows[2].label.contains("树木"));
        assert_eq!(decode(&json!(vec!["ok"; 40]))?.len(), LIMIT);
        assert!(decode(&json!({"success":false,"results":[]})).is_err());
        Ok(())
    }
}
