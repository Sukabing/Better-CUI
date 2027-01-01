//! 对齐 1.58.5 的 useMediaAssetFiltering。只在到页、输入停顿或选项变动时
//! 重新计算索引，始终保留原始条目和下载地址，翻页不会丢失筛选条件。
use super::*;
use jiff::{Timestamp, Zoned, civil::DateTime, tz::TimeZone};
use std::cmp::Ordering;

mod fuzzy;

#[derive(Clone, Default)]
pub(super) struct Meta {
    pub(super) created: i64,
    create_time: Option<i64>,
    duration: f64,
    display: String,
    alias: String,
}

/// Date.parse 对带偏移的时刻和无偏移的本地日期时间分别处理。
/// 索引服务可能返回微秒，比较时统一截取到浏览器使用的毫秒。
fn timestamp(raw: &str, zone: &TimeZone) -> i64 {
    raw.parse::<Timestamp>()
        .or_else(|_| {
            raw.parse::<DateTime>()?
                .to_zoned(zone.clone())
                .map(|v| v.timestamp())
        })
        .map_or(0, |ts| ts.as_millisecond())
}

impl Meta {
    pub(super) fn indexed(v: &V) -> Self {
        let user = &v["user_metadata"];
        Self {
            created: timestamp(text(&v["created_at"]), &TimeZone::system()),
            create_time: user["create_time"].as_f64().map(|t| t as i64),
            duration: user["executionTimeInSeconds"].as_f64().unwrap_or(0.),
            display: text(&v["display_name"]).into(),
            alias: user["name"]
                .as_str()
                .unwrap_or_else(|| text(&v["metadata"]["name"]))
                .into(),
        }
    }

    pub(super) fn job(job: &V) -> Self {
        let start = job["execution_start_time"].as_f64().filter(|v| *v != 0.);
        let end = job["execution_end_time"].as_f64().filter(|v| *v != 0.);
        Self {
            created: start.map_or_else(|| Timestamp::now().as_millisecond(), |t| t as i64),
            create_time: job["create_time"].as_f64().map(|t| t as i64),
            duration: start.zip(end).map_or(0., |(s, e)| (e - s) / 1000.),
            display: text(&job["preview_output"]["display_name"]).into(),
            alias: String::new(),
        }
    }

    fn time(&self) -> i64 {
        self.create_time.unwrap_or(self.created)
    }
}

const IMAGE: u8 = 1;
const VIDEO: u8 = 2;
const AUDIO: u8 = 4;
const TEXT: u8 = 8;

impl Item {
    /// 别名只用于显示和排序，不能作为可下载或可拖放的文件路径。
    pub(super) fn label(&self) -> &str {
        [&self.meta.alias, &self.meta.display, &self.asset.name]
            .into_iter()
            .find(|v| !v.is_empty())
            .map_or("", String::as_str)
    }

    fn media_kind(&self) -> u8 {
        if self.asset.textual() {
            return TEXT;
        }
        match crate::media::extension(&self.asset.name) {
            Some("mp3" | "wav" | "ogg" | "flac" | "opus" | "m4a" | "aac") => AUDIO,
            Some("mp4" | "m4v" | "webm" | "mov" | "avi" | "mkv") => VIDEO,
            _ => IMAGE, // GIF、动画 WebP 也归到图片。
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
    Year,
}
impl Period {
    const LIST: [(Self, &'static str); 5] = [
        (Self::All, "全部日期"),
        (Self::Today, "今天"),
        (Self::Week, "近 7 天"),
        (Self::Month, "近 30 天"),
        (Self::Year, "今年"),
    ];

    fn since(self, now: &Zoned) -> i64 {
        const DAY: i64 = 86_400_000;
        // 今天、今年取所在地的日历边界。近 7/30 天是滚动时长，跨夏令时也按 24 小时计算。
        let day = match self {
            Self::All => return i64::MIN,
            Self::Today => now.date(),
            Self::Week => return now.timestamp().as_millisecond() - 7 * DAY,
            Self::Month => return now.timestamp().as_millisecond() - 30 * DAY,
            Self::Year => now.date().first_of_year(),
        };
        day.to_zoned(now.time_zone().clone())
            .map_or(i64::MIN, |d| d.timestamp().as_millisecond())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Order {
    #[default]
    Newest,
    Oldest,
    Az,
    Za,
    Longest,
    Fastest,
}
impl Order {
    const LIST: [(Self, &'static str); 6] = [
        (Self::Newest, "最新优先"),
        (Self::Oldest, "最早优先"),
        (Self::Az, "名称 A-Z"),
        (Self::Za, "名称 Z-A"),
        (Self::Longest, "耗时最长"),
        (Self::Fastest, "耗时最短"),
    ];
    fn compare(self, a: &Item, b: &Item) -> Ordering {
        match self {
            Self::Newest => b.meta.time().cmp(&a.meta.time()),
            Self::Oldest => a.meta.time().cmp(&b.meta.time()),
            Self::Longest => b.meta.duration.total_cmp(&a.meta.duration),
            Self::Fastest => a.meta.duration.total_cmp(&b.meta.duration),
            Self::Az => natural(a.label(), b.label()),
            Self::Za => natural(b.label(), a.label()),
        }
    }
}

/// Windows 使用当前用户的语言环境，对应浏览器的 numeric + base。
/// 其他平台按小写文本与数字段交替比较，连续数字不转整数，避免溢出。
fn natural(left: &str, right: &str) -> Ordering {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CompareStringEx(
                locale: *const u16,
                flags: u32,
                a: *const u16,
                an: i32,
                b: *const u16,
                bn: i32,
                version: *const (),
                reserved: *const (),
                sort: isize,
            ) -> i32;
        }
        let a: Vec<_> = left.encode_utf16().collect();
        let b: Vec<_> = right.encode_utf16().collect();
        // SAFETY: 空区域名指针表示用户默认值；两个 UTF-16 缓冲区在同步调用期间
        // 有效，显式传入长度，不依赖 NUL 结尾。保留参数均为零。
        let flags = 1 | 2 | 8; // NORM_IGNORECASE | NORM_IGNORENONSPACE | SORT_DIGITSASNUMBERS
        let null = std::ptr::null();
        let result = unsafe {
            CompareStringEx(
                std::ptr::null(),
                flags,
                a.as_ptr(),
                a.len() as i32,
                b.as_ptr(),
                b.len() as i32,
                null,
                null,
                0,
            )
        };
        if result != 0 {
            return result.cmp(&2);
        }
    }
    let (a, b) = (left.to_lowercase(), right.to_lowercase());
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        let cmp = if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |s: &[u8]| s.iter().take_while(|n| n.is_ascii_digit()).count();
            let (n, m) = (digits(a), digits(b));
            let (x, y) = (&a[..n], &b[..m]);
            (a, b) = (&a[n..], &b[m..]);
            let trim = |s: &[u8]| s.iter().take_while(|n| **n == b'0').count();
            let (x, y) = (&x[trim(x)..], &y[trim(y)..]);
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            (a, b) = (&a[1..], &b[1..]);
            x.cmp(y)
        };
        if cmp != Ordering::Equal {
            return cmp;
        }
    }
    a.len().cmp(&b.len())
}

impl Shelf {
    pub(super) fn filter(&mut self) {
        self.search_due = None;
        let since = self.period.since(&Zoned::now());
        let query = fuzzy::Query::new(&self.query);
        let mut matches: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                if item.meta.time() < since
                    || (self.kind != 0 && self.kind & item.media_kind() == 0)
                {
                    return None;
                }
                query.score(item).map(|score| (index, score))
            })
            .collect();
        // 原版先搜索后稳定排序，只有时间、耗时或名称相同时相关度才打破平局。
        matches.sort_by(|(i, x), (j, y)| {
            self.order
                .compare(&self.items[*i], &self.items[*j])
                .then_with(|| x.total_cmp(y))
        });
        self.view = matches.into_iter().map(|(i, _)| i).collect();
        self.selection.reconcile(&self.view);
    }

    pub(super) fn search_controls(&mut self, ui: &mut Ui) {
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .char_limit(512)
                    .hint_text("搜索已加载的文件名"),
            )
            .changed()
        {
            self.search_due = Some(std::time::Instant::now() + Duration::from_millis(50));
        }
        let before = (self.kind, self.period, self.order);
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.kind == 0, "全部").clicked() {
                self.kind = 0;
            }
            for (mask, label) in [
                (IMAGE, "图片"),
                (VIDEO, "视频"),
                (AUDIO, "音频"),
                (TEXT, "文本"),
            ] {
                if ui.selectable_label(self.kind & mask != 0, label).clicked() {
                    self.kind ^= mask;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("asset-period")
                .width(96.)
                .selected_text(Period::LIST[self.period as usize].1)
                .show_ui(ui, |ui| {
                    for (period, label) in Period::LIST {
                        ui.selectable_value(&mut self.period, period, label);
                    }
                });
            egui::ComboBox::from_id_salt("asset-order")
                .width(100.)
                .selected_text(Order::LIST[self.order as usize].1)
                .show_ui(ui, |ui| {
                    for (order, label) in Order::LIST {
                        if !self.inputs || !matches!(order, Order::Longest | Order::Fastest) {
                            ui.selectable_value(&mut self.order, order, label);
                        }
                    }
                });
        });
        if before != (self.kind, self.period, self.order) {
            self.filter();
        } else if let Some(due) = self.search_due {
            if let Some(wait) = due.checked_duration_since(std::time::Instant::now()) {
                ui.ctx().request_repaint_after(wait);
            } else {
                self.filter();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_use_local_boundaries_and_rolling_windows() {
        let zone = TimeZone::fixed(jiff::tz::offset(8));
        let ms = |s| timestamp(s, &zone);
        let now = "2028-02-29T12:34:56.789"
            .parse::<DateTime>()
            .unwrap()
            .to_zoned(zone.clone())
            .unwrap();
        assert_eq!(Period::Today.since(&now), ms("2028-02-28T16:00:00Z"));
        assert_eq!(Period::Year.since(&now), ms("2028-01-01T00:00:00"));
        assert_eq!(Period::Week.since(&now), ms("2028-02-22T12:34:56.789987"));
        assert_eq!(Period::Month.since(&now), ms("2028-01-30T04:34:56.789Z"));
        assert_eq!(ms("invalid"), 0);
    }

    #[test]
    fn job_sort_and_media_filters_preserve_matches_across_pages() {
        let make =
            |id: &str, filename: &str, display: &str, created, elapsed: i64| {
                Item::output("http://localhost:8188",&json!({
                "status":"completed", "id":id,"create_time":created,
                "execution_start_time":1000,"execution_end_time":1000+elapsed,
                "preview_output":{"filename":filename,"display_name":display,"type":"output"}
            })).unwrap()
            };
        let mut shelf = Shelf {
            query: "样片".into(),
            ..Default::default()
        };
        shelf.merge(vec![make("one", "cat.wav", "样片10", 200_i64, 1000)]);
        shelf.filter();
        assert_eq!(shelf.view, [0]);
        // 第二页包含旧任务，也包含一个创建时间较新的显示名。
        shelf.merge(vec![
            make("two", "原图.png", "样片2", 300, 3000),
            make("three", "样片5.mp4", "", 100, 2000),
        ]);
        for (order, expected) in [
            (Order::Newest, [1, 0, 2]),
            (Order::Oldest, [2, 0, 1]),
            (Order::Longest, [1, 2, 0]),
            (Order::Fastest, [0, 2, 1]),
            (Order::Az, [1, 2, 0]),
            (Order::Za, [0, 2, 1]),
        ] {
            shelf.order = order;
            shelf.filter();
            assert_eq!(shelf.view, expected);
        }
        shelf.kind = IMAGE | VIDEO;
        shelf.filter();
        assert_eq!(shelf.view, [2, 1]);
        shelf.query = "原图".into();
        shelf.filter();
        assert_eq!(shelf.view, [1]);
        shelf.period = Period::Today;
        shelf.filter();
        assert!(shelf.view.is_empty());
    }

    #[test]
    fn indexed_override_time_and_tied_fuzzy_scores() {
        let a = Meta::indexed(&json!({"created_at":"2026-01-01T00:00:00Z",
            "user_metadata":{"create_time":42,"executionTimeInSeconds":12.5,"name":"别名"}}));
        assert_eq!(a.time(), 42);
        assert_eq!(a.duration, 12.5);
        assert_eq!(a.alias, "别名");
        let mut shelf = Shelf {
            query: "fixture-000".into(),
            ..Default::default()
        };
        for (i, n) in ["fixture-100.png", "fixture-000.png", "fixture-001.png"]
            .into_iter()
            .enumerate()
        {
            let mut input = Item::input("http://localhost:8188", n, i).unwrap();
            input.meta.created = 50;
            shelf.items.push(input);
        }
        shelf.filter();
        assert_eq!(shelf.view, [1, 0, 2]);
        shelf.items[2].meta.created = 51;
        shelf.filter();
        assert_eq!(shelf.view, [2, 1, 0]);
    }
}
