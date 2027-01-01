//! MiniMax H3 Director v5。原版把编辑工作区和执行分段分别写入时间线。
//! 打开只读取，提交编辑时才同步两个副本，保留其他任务、素材和未知扩展数据。
mod pictures;
mod reel;
mod stills;
mod video;
use crate::graph::{list, text};
use anyhow::{Context, Result, ensure};
use egui::{Align2, Color32 as C, FontId, Painter, Rect, Ui, vec2};
use serde_json::{Value as V, json};
use std::sync::LazyLock;
pub const CLASS: &str = "ComfyMiniMaxH3Director";
pub static META: LazyLock<V> =
    LazyLock::new(|| serde_json::from_str(include_str!("director.json")).unwrap());
const TRACK: usize = 11;
const TOTAL: usize = 10;
const LIMIT: usize = 100_000;

/// 与导演后端的 plan.py 保持一致。旧工作流可能使用下划线字段和历史别名，
/// 打开和预检只读，不主动把原始字段改成新的拼写。
pub(crate) fn exports_segments(root: &V) -> bool {
    let output = &root["output"];
    let mode = ["exportMode", "export_mode"]
        .iter()
        .map(|k| text(&output[*k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    matches!(
        mode.to_ascii_lowercase().as_str(),
        "segments" | "segment" | "per_segment" | "by_segment"
    )
}

pub fn known(n: &V) -> bool {
    if n["type"] != CLASS {
        return false;
    }
    let v = list(&n["widgets_values"]);
    v.len() == 22
        && [0, 1, 2, 5, 11, 12, 14, 15, 19]
            .iter()
            .all(|&i: &usize| v[i].is_string())
        && [3, 4, 6, 7, 8, 9, 10, 13, 16, 17]
            .iter()
            .all(|&i: &usize| v[i].is_number())
        && v[18].is_boolean()
        && v[20].is_boolean()
}
pub fn names() -> Vec<String> {
    list(&META["keys"])
        .iter()
        .map(|k| text(k).to_owned())
        .collect()
}

pub fn initialize(n: &mut V, m: &V) {
    // 三个 BDGROUP 占据序列化位置，DOM 末尾还要保留一个界面占位。
    if n["type"] != CLASS
        || crate::prompt::spec(m, "bd_grp_sample")[0] != "BDGROUP"
        || crate::prompt::spec(m, "bd_grp_perf")[0] != "BDGROUP"
    {
        return;
    }
    n["inputs"]
        .as_array_mut()
        .unwrap()
        .retain(|p| !text(&p["name"]).starts_with("bd_grp_"));
    n["widgets_values"] = META["default"].clone();
    n["size"] = json!([860, 995]);
    // 新建节点的普通输入排在控件前。既有节点绝不重排，以免断开外部接线。
    n["inputs"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|p| p["widget"].is_object());
    let mut t = default_timeline();
    let id = fresh_id();
    t["segments"][0]["id"] = id.clone();
    t["batchWorkspaces"]["t2v"]["segments"][0]["id"] = id;
    n["widgets_values"][TRACK] = json!(t.to_string());
    crate::prompt::sync_named(n, m);
}

/// 派生参数在画布和属性面板中都只读。视频长边仍可改，宽高由源素材决定。
pub fn derived(n: &V, k: &str) -> bool {
    known(n)
        && (k == "total_frames"
            || matches!(k, "frame_rate" | "width" | "height")
                && video::task(
                    text(&n["widgets_values"][0])
                        .split_whitespace()
                        .next()
                        .unwrap_or(""),
                ))
}

pub fn internal(k: &str) -> bool {
    k.starts_with("bd_grp_") || k == "minimax_director_ui"
}

/// 标准参数窗口和画布也能编辑帧率、尺寸与任务名。这些值在时间线里有副本。
/// 用户直接改原始 JSON 时优先保留其草稿，只同步从常规控件发起的改动。
pub fn sync(before: &V, after: &mut V) -> Result<()> {
    if !known(before) {
        return Ok(());
    }
    let a = &before["widgets_values"];
    let v = &mut after["widgets_values"];
    if a[TRACK] != v[TRACK]
        || [0, 1, 6, 7, 8, 9, TOTAL]
            .iter()
            .all(|&i: &usize| a[i] == v[i])
    {
        return Ok(());
    }
    let mut e = match Editor::read(0, before) {
        Ok(e) => e,
        // 无法验证旧时间线时不得只改任务名，造成控件与执行区错配。
        Err(e)
            if a[0] != v[0]
                || text(&a[0]).starts_with(stills::MODE)
                || video::task(text(&a[0]).split_whitespace().next().unwrap_or("")) =>
        {
            return Err(e);
        }
        Err(_) => return Ok(()),
    };
    ensure!(Editor::editable(before), "导演台参数受上游输入控制");
    ensure!(
        a[TOTAL] == v[TOTAL],
        "批量视频总帧数由片段时长决定，请在分段导演台修改"
    );
    let from_video = video::task(&e.task);
    let from_stills = e.task == stills::MODE;
    if from_video && v[0] == a[0] {
        return video::update(before, after, e.root, &e.task);
    }
    if v[0] != a[0] {
        let task_name = v[0].clone();
        let key = text(&task_name).split_whitespace().next().unwrap_or("");
        ensure!(
            matches!(key, "t2v" | "r2v" | "mixed" | "i2v" | stills::MODE) || video::task(key),
            "该任务需要另一种时间线，请用原版切换"
        );
        let mut t = e.root;
        // 归档当前执行分段的附加参数。相同 ID 的工作区预览、音频和自定义数据不能丢。
        if from_stills {
            stills::leave(after, &t)?;
        } else if !from_video {
            for (i, c) in e.clips.iter().enumerate() {
                for (k, value) in c.item.as_object().unwrap() {
                    if !value.is_null() {
                        t["batchWorkspaces"][&e.task]["segments"][i][k] = value.clone();
                    }
                }
            }
        }
        if video::task(key) {
            return video::enter(after, t, key, !from_video);
        }
        if from_video {
            video::leave(after, &mut t)?;
            e.fps = t["frameRate"]
                .as_f64()
                .filter(|fps| (1.0..=240.).contains(fps))
                .context("批量工作区帧率无效")?;
        }
        if key == stills::MODE {
            return stills::enter(after, t);
        }
        t["timelineMode"] = json!("prompt_batch");
        ensure!(
            t["batchWorkspaces"].is_null() || t["batchWorkspaces"].is_object(),
            "批量工作区格式无效"
        );
        let v = &mut after["widgets_values"];
        if t["batchWorkspaces"][key].is_null() {
            let default = default_timeline();
            t["batchWorkspaces"][key] = default["batchWorkspaces"]["t2v"].clone();
            t["batchWorkspaces"][key]["segments"][0]["id"] = fresh_id();
        }
        let ws = t["batchWorkspaces"][key].clone();
        ensure!(
            ws["segments"].is_array() && ws["globalCommon"].is_object(),
            "目标工作区数据不完整"
        );
        t["editMode"] = ws
            .get("editMode")
            .cloned()
            .unwrap_or_else(|| json!("segment"));
        for k in ["segments", "runSelectEnabled", "runSelection"] {
            t[k] = ws[k].clone()
        }
        for (k, value) in ws["globalCommon"].as_object().unwrap() {
            t["global"][k] = value.clone();
        }
        t["global"]["taskType"] = v[0].clone();
        v[1] = t["global"]["prompt"].clone();
        ensure!(v[1].is_string(), "工作区提示词缺失");
        for i in 0..list(&t["segments"]).len() {
            let c = &mut t["segments"][i];
            let map = c.as_object_mut().context("分段不是对象")?;
            // 这几个临时预览字段仍存在工作区，不传给执行区。
            for k in [
                "previewFps",
                "_videoFrameCount",
                "referenceVideo",
                "frameRate",
            ] {
                map.remove(k);
            }
            for k in ["startImage", "endImage"] {
                map.entry(k).or_insert(V::Null);
            }
            map.entry("continuityFromPrev").or_insert(json!(false));
            map.entry("refImageSize").or_insert(json!("match"));
            let seconds = c["durationSec"].as_f64().context("分段缺少时长")?;
            let (frames, sec) = duration(seconds, e.fps);
            c["durationSec"] = json!(sec);
            c["frameCount"] = json!(frames);
            let copy = &mut t["batchWorkspaces"][key]["segments"][i];
            copy["durationSec"] = json!(sec);
            copy["frameCount"] = json!(frames);
        }
        // 重新运行结构检查，拒绝重复 ID 或无法保真的目标模式。
        v[TRACK] = json!(t.to_string());
        e = Editor::read(0, after)?;
    }
    let v = &after["widgets_values"];
    let t = &mut e.root;
    if a[1] != v[1] {
        t["global"]["prompt"] = v[1].clone();
        if e.task != stills::MODE {
            let common = &mut t["batchWorkspaces"][&e.task]["globalCommon"];
            ensure!(common.is_object(), "当前模式缺少公共提示词数据");
            common["prompt"] = v[1].clone();
        }
    }
    if a[6] != v[6] {
        let fps = v[6].as_f64().context("帧率无效")?;
        ensure!((1.0..=240.).contains(&fps), "帧率必须在 1 至 240 之间");
        t["frameRate"] = v[6].clone();
        for c in &mut e.clips {
            if e.task == stills::MODE {
                (c.frames, c.seconds) = stills::span(c.seconds, fps);
            } else {
                (c.frames, c.seconds) = duration(c.seconds, fps);
                c.workspace["previewFps"] = v[6].clone();
            }
        }
    }
    for (i, k) in [(7, "width"), (8, "height"), (9, "refMaxSize")] {
        if v[i] != a[i] {
            ensure!(t["output"].is_object(), "时间线缺少输出配置");
            t[k] = v[i].clone();
            t["output"][if i == 9 { "longEdge" } else { k }] = v[i].clone();
        }
    }
    e.dirty = true;
    *after = e.apply(after)?.context("无法同步导演台参数")?;
    Ok(())
}

fn default_timeline() -> V {
    serde_json::from_str(text(&META["default"][TRACK])).expect("固定版本的默认时间线")
}
fn fresh_id() -> V {
    json!(format!("bc{:016x}", rand::random::<u64>()))
}
fn grid(sec: f64, fps: f64) -> usize {
    let n = (sec.max(0.1) * fps).round().max(5.) as usize;
    n + (22 - n % 17) % 17
}
/// 输入精度 0.1 秒。优先返回能产生同一帧数的整数秒，其次在实际秒数附近找十分位。
/// 例如 24 fps 下 120 帧向上对齐为 124，编辑框仍显示 5 而非 5.17。
fn duration(sec: f64, fps: f64) -> (usize, f64) {
    let min = (50. / fps).round().max(1.);
    let mut ticks = (sec * 10.).round().clamp(min, (5120. / fps).round());
    while ticks > 1. && grid(ticks / 10., fps) > 512 {
        ticks -= 1.;
    }
    let frames = grid(ticks / 10., fps);
    let exact = frames as f64 / fps;
    for (scale, pad) in [(1., 1), (10., 2)] {
        for i in ((exact * scale).floor() as i32 - pad).max(1)..=(exact * scale).ceil() as i32 + pad
        {
            let s = i as f64 / scale;
            if grid(s, fps) == frames {
                return (frames, s);
            }
        }
    }
    (frames, (exact * 10.).round() / 10.)
}

#[derive(Clone)]
struct Clip {
    item: V,
    workspace: V,
    frames: usize,
    seconds: f64,
    enabled: bool,
}
impl Clip {
    fn normalize(&mut self, start: usize) {
        for target in [&mut self.item, &mut self.workspace] {
            target["start"] = json!(start);
            target["length"] = json!(self.frames);
            target["frameCount"] = json!(self.frames);
            target["durationSec"] = if self.seconds.fract() == 0. {
                json!(self.seconds as u64)
            } else {
                json!(self.seconds)
            };
        }
        self.workspace["_videoFrameCount"] = json!(self.frames);
        for k in ["prompt", "negativePrompt", "continuityFromPrev"] {
            if let Some(v) = self.item.get(k) {
                self.workspace[k] = v.clone()
            }
        }
    }
    fn refs(&self) -> String {
        let count = |k: &str| list(&self.item[k]).len();
        let images = count("refs")
            + ["genImage", "startImage", "endImage"]
                .iter()
                .filter(|&&k| !text(&self.item[k]["imageFile"]).is_empty())
                .count();
        format!(
            "图片 {images}    音频 {}    视频 {}",
            count("refAudios"),
            count("refVideos")
        )
    }
}

pub struct Editor {
    pub idx: usize,
    original: V,
    root: V,
    task: String,
    fps: f64,
    clips: Vec<Clip>,
    selected: usize,
    selective: bool,
    drag: Option<usize>,
    pictures: pictures::Pictures,
    reel: reel::Reel,
    cut_frame: Option<(usize, usize)>,
    duration_draft: Option<(usize, f64)>,
    dirty: bool,
    pub error: String,
}
impl Editor {
    pub fn read(idx: usize, n: &V) -> Result<Self> {
        ensure!(known(n), "无法识别导演台控件顺序");
        let v = &n["widgets_values"];
        let fps = v[6].as_f64().context("帧率无效")?;
        ensure!((1.0..=240.0).contains(&fps), "帧率超出范围");
        let data = text(&v[TRACK]);
        ensure!(
            data.len() <= 8 * 1024 * 1024,
            "时间线过大，请使用原始参数编辑"
        );
        let root: V = serde_json::from_str(data).context("时间线 JSON 无效")?;
        let task = text(&v[0]).split_whitespace().next().unwrap_or("");
        ensure!(
            text(&root["global"]["taskType"]).split_whitespace().next() == Some(task)
                && root["frameRate"].as_f64() == Some(fps),
            "模式或帧率与已保存的时间线不同，请核对原始参数"
        );
        if task == stills::MODE {
            return stills::read(idx, v, root, fps);
        }
        if video::task(task) {
            return video::read(idx, v, root, task, fps);
        }
        ensure!(
            root["version"] == 5
                && root["timelineMode"] == "prompt_batch"
                && matches!(task, "t2v" | "i2v" | "r2v" | "mixed"),
            "仅支持 v5 批量或 v4 源视频分段"
        );
        let ws = &root["batchWorkspaces"][task];
        let raw = list(&root["segments"]);
        let stored = list(&ws["segments"]);
        ensure!(
            !raw.is_empty() && raw.len() <= 4096 && stored.len() == raw.len(),
            "时间线与当前工作区的分段数量不匹配"
        );
        let mut clips = Vec::with_capacity(raw.len());
        let mut ids = std::collections::HashSet::new();
        let selective = root["runSelectEnabled"] == true && raw.len() > 1;
        for (i, (item, workspace)) in raw.iter().zip(stored).enumerate() {
            // 不能只按索引覆盖素材。两份数据已经分叉时拒绝结构编辑，原文仍可取回。
            ensure!(
                item["id"].is_string()
                    && ids.insert(&item["id"])
                    && item["id"] == workspace["id"]
                    && item["prompt"].is_string()
                    && item["negativePrompt"].is_string()
                    && ["prompt", "negativePrompt", "frameCount", "durationSec"]
                        .iter()
                        .all(|&k| item[k] == workspace[k]),
                "第 {} 段与工作区不一致",
                i + 1
            );
            let frames = item["frameCount"]
                .as_u64()
                .filter(|x| (5..=512).contains(x))
                .context("帧数无效")? as usize;
            let seconds = item["durationSec"]
                .as_f64()
                .filter(|s| *s > 0. && *s <= 512.)
                .context("时长无效")?;
            ensure!(
                grid(seconds, fps) == frames,
                "第 {} 段时长与帧数不一致",
                i + 1
            );
            clips.push(Clip {
                item: item.clone(),
                workspace: workspace.clone(),
                frames,
                seconds,
                enabled: !selective || list(&root["runSelection"]).contains(&json!(i)),
            });
        }
        let selected = (ws["selectedIndex"].as_u64().unwrap_or(0) as usize).min(clips.len() - 1);
        Ok(Self {
            idx,
            original: v[TRACK].clone(),
            root,
            task: task.to_owned(),
            fps,
            clips,
            selected,
            selective,
            drag: None,
            pictures: Default::default(),
            reel: Default::default(),
            cut_frame: None,
            duration_draft: None,
            dirty: false,
            error: String::new(),
        })
    }
    pub fn editable(n: &V) -> bool {
        !list(&n["inputs"]).iter().any(|p| {
            !p["link"].is_null()
                && matches!(
                    text(&p["name"]),
                    "timeline_data"
                        | "frame_rate"
                        | "total_frames"
                        | "task_type"
                        | "i2v_groups"
                        | "r2v_groups"
                )
        })
    }
    fn total(&self) -> usize {
        self.clips.iter().map(|s| s.frames).sum()
    }
    fn transfer(&mut self, to: usize) {
        if self.selected == to {
            return;
        }
        if video::task(&self.task) {
            self.error = self
                .move_video(to)
                .err()
                .map_or(String::new(), |e| e.to_string());
            return;
        }
        let clip = self.clips.remove(self.selected);
        self.clips.insert(to, clip);
        self.selected = to;
        self.dirty = true;
    }
    fn add(&mut self) {
        if self.task == stills::MODE {
            self.selected = self.clips.len();
            self.clips.push(stills::new_clip(self.fps));
            self.dirty = true;
            return;
        }
        let default = default_timeline();
        let mut c = Clip {
            item: default["segments"][0].clone(),
            workspace: default["batchWorkspaces"]["t2v"]["segments"][0].clone(),
            frames: 124,
            seconds: 5.,
            enabled: true,
        };
        let id = fresh_id();
        c.item["id"] = id.clone();
        c.workspace["id"] = id;
        c.workspace["previewFps"] = json!(self.fps);
        if self.task == "mixed" {
            let task = self.clips.last().unwrap().item["taskType"].clone();
            c.item["taskType"] = task.clone();
            c.workspace["taskType"] = task;
        }
        self.selected = self.clips.len();
        self.clips.push(c);
        self.resize(5.);
    }
    fn duplicate(&mut self) {
        let mut copy = self.clips[self.selected].clone();
        let id = fresh_id();
        copy.item["id"] = id.clone();
        copy.workspace["id"] = id;
        self.selected += 1;
        self.clips.insert(self.selected, copy);
        self.dirty = true;
    }
    fn remove(&mut self) {
        if self.clips.len() == 1 {
            return;
        }
        self.clips.remove(self.selected);
        self.selected = self.selected.min(self.clips.len() - 1);
        if self.clips.len() == 1 {
            self.selective = false;
            self.clips[0].enabled = true;
        }
        self.dirty = true;
    }
    fn resize(&mut self, seconds: f64) {
        let c = &mut self.clips[self.selected];
        (c.frames, c.seconds) = if self.task == stills::MODE {
            stills::span(seconds, self.fps)
        } else {
            duration(seconds, self.fps)
        };
        self.dirty = true;
    }
    /// 应用前重新检查接线和原文，后台批次可能已更新种子，不能拿旧节点覆盖新值。
    pub fn apply(&mut self, n: &V) -> Result<Option<V>> {
        ensure!(!self.reel.busy(), "请等待视频处理完成或确认候选分镜");
        if !self.dirty {
            return Ok(None);
        }
        ensure!(
            Self::editable(n) && n["widgets_values"][TRACK] == self.original,
            "时间线已被其他输入更新，请重新打开"
        );
        ensure!(self.total() <= LIMIT, "总长不能超过 100000 帧");
        if self.task == stills::MODE {
            ensure!(!self.pictures.busy(), "请等待图片传输完成");
            return stills::apply(self, n);
        }
        let mut offset = 0;
        let mut selection = Vec::new();
        for (i, clip) in self.clips.iter_mut().enumerate() {
            if video::task(&self.task) {
                // 原版重新挂载时补入 frameCount 和空的图像、负面提示词字段。
                // frameCount 必须指向精确的帧长度，不能走生成模式的时长取整。
                for target in [&mut clip.item, &mut clip.workspace] {
                    target["start"] = json!(offset);
                    target["length"] = json!(clip.frames);
                    target["frameCount"] = json!(clip.frames);
                    let fields = target.as_object_mut().context("源视频分段无效")?;
                    fields
                        .entry("genImage")
                        .or_insert_with(|| json!({"imageFile":"","fileName":""}));
                    fields.entry("negativePrompt").or_insert_with(|| json!(""));
                }
                clip.workspace["prompt"] = clip.item["prompt"].clone();
            } else {
                clip.normalize(offset);
            }
            offset += clip.frames;
            if self.selective && clip.enabled {
                selection.push(i)
            }
        }
        ensure!(
            !self.selective || !selection.is_empty(),
            "请至少选择一个片段，或关闭选择运行"
        );
        let mut t = self.root.clone();
        t["totalFrames"] = json!(offset);
        t["segments"] = V::Array(self.clips.iter().map(|c| c.item.clone()).collect());
        t["runSelectEnabled"] = json!(self.selective);
        t["runSelection"] = json!(selection);
        let group = if video::task(&self.task) {
            ensure!(self.root["totalFrames"] == offset, "源视频长度发生变化");
            video::normalize_reference(&mut t);
            t["editMode"] = json!("segment");
            t["videoWorkspaces"][&self.task]["editMode"] = json!("segment");
            "videoWorkspaces"
        } else {
            "batchWorkspaces"
        };
        let ws = &mut t[group][&self.task];
        ws["selectedIndex"] = json!(self.selected);
        ws["runSelectEnabled"] = json!(self.selective);
        ws["runSelection"] = json!(selection);
        ws["segments"] = V::Array(self.clips.iter().map(|c| c.workspace.clone()).collect());
        let mut out = n.clone();
        if video::task(&self.task) {
            // 与模式切换共用写回和重读校验，避免替换源视频后控件仍沿用旧画幅。
            video::write(&mut out, t)?;
            return Ok(Some(out));
        }
        let serialized = t.to_string();
        ensure!(serialized.len() <= 8 * 1024 * 1024, "时间线超过 8 MiB");
        out["widgets_values"][TRACK] = V::String(serialized);
        out["widgets_values"][TOTAL] = json!(offset);
        crate::prompt::sync_named(&mut out, &META);
        Ok(Some(out))
    }
}

// 画布仅缓存显示所需的短文本和帧数，避免在每次平移时重新解析时间线及素材。
const COLORS: [C; 5] = [
    C::from_rgb(95, 199, 188),
    C::from_rgb(128, 168, 248),
    C::from_rgb(228, 166, 108),
    C::from_rgb(192, 147, 235),
    C::from_rgb(156, 207, 129),
];
const MUTED: C = C::from_rgb(166, 176, 192);
const SURFACE: C = C::from_rgb(37, 42, 52);

pub struct View {
    rows: Vec<(usize, String, bool)>,
    header: String,
    total: usize,
}
impl View {
    pub fn read(n: &V) -> Option<Self> {
        let editor = Editor::read(0, n).ok()?;
        let mut header = editor.headline();
        if !Editor::editable(n) {
            header.push_str("   ·   外部输入")
        }
        Some(Self {
            header,
            total: editor.total(),
            rows: editor
                .clips
                .iter()
                .map(|c| (c.frames, short(c), c.enabled))
                .collect(),
        })
    }
    pub fn draw(&self, p: &Painter, r: Rect, z: f32, cursor: Option<egui::Pos2>) -> Option<usize> {
        let p = p.with_clip_rect(r.intersect(p.clip_rect()));
        p.rect_filled(r, 7. * z, C::from_rgb(26, 30, 38));
        let base = r.min + vec2(16., 16.) * z;
        let w = r.width() - 32. * z;
        if w <= 0. {
            return None;
        }
        let write = |x: f32, y: f32, s: &str, size: f32, color: C| {
            p.text(
                base + vec2(x, y) * z,
                Align2::LEFT_TOP,
                s,
                crate::canvas::zoom_font(size * z, p.pixels_per_point()),
                color,
            );
        };
        write(0., 0., "分段时间线", 20., C::WHITE);
        write(0., 32., &self.header, 15., MUTED);
        let mut start = 0;
        let mut hit = None;
        for (i, (frames, label, enabled)) in self.rows.iter().enumerate() {
            let x = base.x + w * start as f32 / self.total as f32;
            start += frames;
            let right = base.x + w * start as f32 / self.total as f32;
            let bar = Rect::from_min_max(
                egui::pos2(x, base.y + 64. * z),
                egui::pos2(right, base.y + 106. * z),
            );
            let hot = cursor.is_some_and(|at| bar.contains(at));
            let color = if *enabled { COLORS[i % 5] } else { MUTED };
            if hot {
                hit = Some(i)
            }
            if bar.width() > 3. * z {
                p.rect_filled(
                    bar.shrink(z),
                    4. * z,
                    if hot {
                        color
                    } else {
                        color.gamma_multiply(0.8)
                    },
                );
                if bar.width() > 75. * z {
                    p.text(
                        bar.center(),
                        Align2::CENTER_CENTER,
                        format!("{:02}   {} 帧", i + 1, frames),
                        crate::canvas::zoom_font(15. * z, p.pixels_per_point()),
                        C::BLACK,
                    );
                }
            }
            let y = 121. + 52. * i as f32;
            let row = Rect::from_min_size(base + vec2(0., y) * z, vec2(w, 46. * z));
            if row.bottom() > r.bottom() - 48. * z {
                continue;
            }
            let over = cursor.is_some_and(|at| row.contains(at));
            if over {
                hit = Some(i)
            }
            p.rect_filled(
                row,
                5. * z,
                if over {
                    C::from_rgb(57, 69, 85)
                } else {
                    SURFACE
                },
            );
            write(
                12.,
                y + 12.,
                &format!("{:02}     {:>3} 帧", i + 1, frames),
                16.,
                color,
            );
            write(
                140.,
                y + 12.,
                label,
                16.,
                if *enabled { C::WHITE } else { MUTED },
            );
        }
        if r.height() > 170. * z {
            p.text(
                r.left_bottom() + vec2(16., -24.) * z,
                Align2::LEFT_CENTER,
                "单击片段编辑时长、提示词和运行范围",
                crate::canvas::zoom_font(14. * z, p.pixels_per_point()),
                MUTED,
            );
        }
        hit
    }
}
fn short(c: &Clip) -> String {
    let body = text(&c.item["prompt"]).trim();
    if body.is_empty() {
        return "未填写提示词".to_string();
    }
    body.chars()
        .take(52)
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect()
}
pub enum Decision {
    Cancel,
    Apply,
}
impl Editor {
    fn headline(&self) -> String {
        format!(
            "{}    ·    {} 段    ·    {} 帧    ·    {:.2} 秒    ·    {} fps",
            self.task.to_uppercase(),
            self.clips.len(),
            self.total(),
            self.total() as f64 / self.fps,
            self.fps
        )
    }
    pub fn select(&mut self, index: Option<usize>) {
        if let Some(index) = index
            && index < self.clips.len()
        {
            self.selected = index;
            self.cue();
        }
    }
    /// 拖动结束只做一次移动。按原始帧宽确定目标，拖动中不改变命中矩形。
    fn strip(&mut self, ui: &mut Ui) {
        let (rect, res) = ui.allocate_exact_size(
            vec2(ui.available_width(), 94.),
            egui::Sense::click_and_drag(),
        );
        let pos = res.interact_pointer_pos().or_else(|| res.hover_pos());
        let p = ui.painter_at(rect);
        let total = self.total();
        let mut start = 0;
        let mut target = None;
        for (i, c) in self.clips.iter().enumerate() {
            let x = rect.left() + rect.width() * start as f32 / total as f32;
            start += c.frames;
            let right = rect.left() + rect.width() * start as f32 / total as f32;
            let bar = Rect::from_min_max(
                egui::pos2(x, rect.top() + 24.),
                egui::pos2(right, rect.bottom() - 4.),
            );
            let hot = pos.is_some_and(|pt| bar.contains(pt));
            if hot {
                target = Some(i)
            }
            if bar.width() < 3. {
                continue;
            }
            let ink = if c.enabled { COLORS[i % 5] } else { MUTED };
            let body = bar.shrink(1.);
            p.rect_filled(
                body,
                6.,
                if i == self.selected || hot {
                    ink.gamma_multiply(0.52)
                } else {
                    SURFACE
                },
            );
            p.rect_filled(
                Rect::from_min_size(body.min, vec2(body.width(), 4.)),
                2.,
                ink,
            );
            if bar.width() > 56. {
                p.text(
                    egui::pos2(x + 2., rect.top()),
                    Align2::LEFT_TOP,
                    format!("{:.2}s", (start - c.frames) as f64 / self.fps),
                    FontId::proportional(12.),
                    MUTED,
                );
                let sub = p.with_clip_rect(body.intersect(p.clip_rect()));
                sub.text(
                    body.min + vec2(9., 10.),
                    Align2::LEFT_TOP,
                    format!("{:02}   {} 帧", i + 1, c.frames),
                    FontId::proportional(15.),
                    C::WHITE,
                );
                sub.text(
                    body.min + vec2(9., 35.),
                    Align2::LEFT_TOP,
                    short(c),
                    FontId::proportional(14.),
                    C::WHITE,
                );
            }
        }
        if let Some(frame) = self.playhead() {
            let x = rect.left() + rect.width() * (frame as f32 + 0.5) / total as f32;
            p.vline(
                x,
                rect.top() + 12.0..=rect.top() + 30.,
                egui::Stroke::new(2., C::WHITE),
            );
        }
        if res.clicked() {
            self.select(target)
        }
        if (!video::task(&self.task) || !text(&self.root["video"]["videoFile"]).is_empty())
            && res.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let frame = (origin.x - rect.left()) / rect.width() * total as f32;
            let mut prefix = 0;
            self.drag = self.clips.iter().position(|c| {
                prefix += c.frames;
                frame < prefix as f32
            });
        }
        if res.drag_stopped()
            && let (Some(from), Some(to)) = (self.drag.take(), target)
        {
            self.selected = from;
            self.transfer(to);
        }
        if res.hovered() {
            res.on_hover_text(if video::task(&self.task) {
                "单击定位，已关联源视频时可拖动片段调整顺序"
            } else {
                "单击定位，拖动片段到目标位置调整顺序"
            });
        }
    }
    pub fn show(&mut self, ui: &mut Ui) -> Option<Decision> {
        egui::CentralPanel::default()
            .show(ui, |ui| self.contents(ui))
            .inner
    }
    fn rows(&mut self, ui: &mut Ui, range: std::ops::Range<usize>) {
        for i in range {
            ui.horizontal(|ui| {
                let c = &mut self.clips[i];
                if self.selective && ui.checkbox(&mut c.enabled, "").changed() {
                    self.dirty = true;
                }
                let label = format!("{:02}    {} 帧      {}", i + 1, c.frames, short(c));
                if ui
                    .add_sized(
                        [ui.available_width(), 44.],
                        egui::Button::selectable(i == self.selected, label).truncate(),
                    )
                    .clicked()
                {
                    self.select(Some(i));
                }
            });
        }
    }
    fn details(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.available_width().max(10.));
        if video::task(&self.task) {
            self.reel_ui(ui);
        }
        // 对齐会把 5.1 秒吸附回 5 秒，拖动过程中仍需累计未吸附的原始输入。
        let mut secs = self
            .duration_draft
            .filter(|v| v.0 == self.selected)
            .map(|v| v.1)
            .unwrap_or(self.clips[self.selected].seconds);
        let start: usize = self.clips[..self.selected].iter().map(|c| c.frames).sum();
        let frames = self.clips[self.selected].frames;
        ui.heading(format!("片段 {:02}", self.selected + 1));
        ui.add_space(7.);
        ui.horizontal_wrapped(|ui| {
            if video::task(&self.task) {
                ui.label(format!(
                    "第 {} – {} 帧   ·   {:.2} 秒",
                    start + 1,
                    start + frames,
                    frames as f64 / self.fps
                ));
                return;
            }
            ui.label("时长");
            let response = ui.add(
                egui::DragValue::new(&mut secs)
                    .speed(0.1)
                    .fixed_decimals(1)
                    .suffix(" 秒")
                    .range(0.1..=512.),
            );
            self.duration_draft =
                (response.dragged() || response.has_focus()).then_some((self.selected, secs));
            if response.changed() {
                self.resize(secs)
            }
            for s in [3., 5., 10., 15.] {
                if ui.button(format!("{s} 秒")).clicked() {
                    self.resize(s)
                }
            }
            ui.label(format!(
                "第 {} – {} 帧   ·   实际 {:.2} 秒",
                start + 1,
                start + frames,
                frames as f64 / self.fps
            ));
        });
        let c = &mut self.clips[self.selected];
        if self.task == stills::MODE {
            self.dirty |= self.pictures.show(ui, &mut c.item, self.selected == 0);
        } else {
            ui.weak(c.refs());
        }
        for (k, title, rows) in [("prompt", "提示词", 8), ("negativePrompt", "负面提示词", 4)]
        {
            if video::task(&self.task) && k == "negativePrompt" {
                continue;
            }
            ui.add_space(12.);
            ui.label(title);
            let mut body = text(&c.item[k]).to_string();
            let response = ui.add(
                egui::TextEdit::multiline(&mut body)
                    .desired_width(f32::INFINITY)
                    .desired_rows(rows)
                    .id_salt((self.idx, text(&c.item["id"]), k)),
            );
            if response.changed() {
                c.item[k] = V::String(body);
                self.dirty = true;
            }
        }
        ui.add_space(10.);
        if video::task(&self.task) {
            ui.weak("源视频按原始帧区间编辑。切分和合并仅调整提示词范围，素材与帧映射保持不变。");
            return;
        }
        ui.weak(
            "时长对齐至 17 的整数倍加 5 帧。拖动上方片段调整顺序，应用后可用 Ctrl+Z 整体撤销。",
        );
    }
    fn contents(&mut self, ui: &mut Ui) -> Option<Decision> {
        let mut decision = None;

        ui.add_space(12.);
        ui.horizontal_wrapped(|ui| {
            ui.heading("分段导演台");
            ui.separator();
            ui.label(self.headline());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.pictures.busy() && !self.reel.busy(),
                        egui::Button::new("应用到节点").fill(C::from_rgb(42, 94, 204)),
                    )
                    .clicked()
                {
                    decision = Some(Decision::Apply)
                }
                if ui.button("取消").clicked() {
                    decision = Some(Decision::Cancel)
                }
            });
        });
        ui.add_space(9.);
        // 视频传输和切点预览可能重建所有片段。锁定期间保留取消和确认按钮。
        self.shot_status(ui);
        if self.reel.busy() {
            ui.disable();
        }
        self.strip(ui);
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            // 所有当前可编辑的视频任务都支持这两种导出。切换只修改草稿，
            // 不启动拼接、运行模型或碰触其他模式的素材及工作区。
            let segments = exports_segments(&self.root);
            ui.label("导出方式");
            ui.add_enabled_ui(
                self.root["output"].is_object() || self.root["output"].is_null(),
                |ui| {
                    for (label, value) in [("全部导出", false), ("分段导出", true)] {
                        if ui.selectable_label(segments == value, label).clicked()
                            && segments != value
                        {
                            let mode = json!(if value { "segments" } else { "all" });
                            let output = &mut self.root["output"];
                            if output.get("export_mode").is_some() {
                                output["export_mode"] = mode.clone();
                            }
                            output["exportMode"] = mode;
                            self.dirty = true;
                        }
                    }
                },
            );
            ui.separator();
            let count = self.clips.len();
            if ui
                .add_enabled(
                    count > 1,
                    egui::Checkbox::new(&mut self.selective, "选择运行"),
                )
                .changed()
            {
                self.dirty = true;
                for c in &mut self.clips {
                    c.enabled = true
                }
            }
            if self.selective {
                ui.label(format!(
                    "已选 {} / {count}",
                    self.clips.iter().filter(|c| c.enabled).count()
                ));
                for (label, state) in [("全选", true), ("清空", false)] {
                    if ui.button(label).clicked() {
                        for c in &mut self.clips {
                            c.enabled = state
                        }
                        self.dirty = true;
                    }
                }
            }
            ui.separator();
            if video::task(&self.task) {
                self.video_controls(ui);
                return;
            }
            if ui
                .add_enabled(self.selected > 0, egui::Button::new("前移"))
                .clicked()
            {
                self.transfer(self.selected - 1)
            }
            if ui
                .add_enabled(self.selected + 1 < count, egui::Button::new("后移"))
                .clicked()
            {
                self.transfer(self.selected + 1)
            }
            if ui
                .add_enabled(count < 4096, egui::Button::new("＋ 新增片段"))
                .clicked()
            {
                self.add()
            }
            if ui
                .add_enabled(count < 4096, egui::Button::new("复制片段"))
                .clicked()
            {
                self.duplicate()
            }
            if ui
                .add_enabled(count > 1, egui::Button::new("删除片段"))
                .clicked()
            {
                self.remove()
            }
        });
        if !self.error.is_empty() {
            ui.colored_label(C::LIGHT_RED, &self.error);
        }
        ui.add_space(10.);
        ui.separator();
        let height = ui.available_height().max(80.);
        let width = ui.available_width();
        ui.horizontal_top(|ui| {
            let side = (width * 0.30).clamp(124., 390.);
            ui.allocate_ui_with_layout(
                vec2(side, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("director_rows")
                        .show_rows(ui, 48., self.clips.len(), |ui, range| self.rows(ui, range));
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("director_details")
                    .show(ui, |ui| self.details(ui));
            });
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(Decision::Cancel);
        }
        decision
    }
}

// 测试从原版保存的合成图开始。真实文件只在内存副本上操作，不输出文本和路径。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{load, parse, subgraphs};
    const SAMPLE: &str = include_str!("../examples/director.json");

    fn edit(n: &V) -> Result<V> {
        let mut editor = Editor::read(0, n)?;
        ensure!(editor.apply(n)?.is_none(), "仅打开不可改写原文");
        editor.selected = 0;
        editor.resize(10.);
        editor.clips[0].item["prompt"] = json!("远处海平线，一艘白色帆船。");
        editor.clips[0].item["negativePrompt"] = json!("flicker");
        editor.selective = true;
        editor.clips[1].enabled = false;
        editor.transfer(2);
        let out = editor.apply(n)?.unwrap();
        let t: V = serde_json::from_str(text(&out["widgets_values"][TRACK]))?;
        assert_eq!(t["segments"][2]["frameCount"], 243);
        assert_eq!(t["segments"][2]["start"], 265);
        assert_eq!(t["totalFrames"], 508);
        assert_eq!(t["runSelection"], json!([1, 2]));
        assert_eq!(
            out["widgets_values_named"]["timeline_data"],
            out["widgets_values"][TRACK]
        );
        assert_eq!(out["widgets_values_named"]["total_frames"], 508);
        assert_eq!(Editor::read(0, &out)?.selected, 2);
        Ok(out)
    }
    #[test]
    fn director_create_matches_original_widget_slots() -> Result<()> {
        let node = crate::prompt::create(CLASS, &META, [0., 0.]);
        assert_eq!(crate::prompt::names(&node, &META), names());
        assert_eq!(list(&node["widgets_values"]).len(), 22);
        assert_eq!(node["inputs"][7]["name"], "sigmas");
        assert_eq!(node["inputs"][8]["name"], "task_type");
        assert_eq!(node["outputs"][5]["name"], "report");
        let mut e = Editor::read(0, &node)?;
        assert_eq!(e.total(), 124);
        e.add();
        let out = e.apply(&node)?.unwrap();
        assert_eq!(Editor::read(0, &out)?.total(), 248);
        Ok(())
    }

    #[test]
    fn director_sync_mode_fps_prompt() -> Result<()> {
        let doc = parse(SAMPLE)?;
        let n = &doc["nodes"][0];
        let mut next = n.clone();
        next["widgets_values"][6] = json!(30);
        next["widgets_values"][1] = json!("新的公共提示词");
        sync(n, &mut next)?;
        let mut editor = Editor::read(0, &next)?;
        assert_eq!(editor.clips[0].frames, 158);
        assert_eq!(editor.root["global"]["prompt"], "新的公共提示词");
        editor.add();
        let next = editor.apply(&next)?.unwrap();
        let mut other = next.clone();
        other["widgets_values"][0] = json!("r2v");
        sync(&next, &mut other)?;
        assert_eq!(Editor::read(0, &other)?.clips.len(), 1);
        let mut back = other.clone();
        back["widgets_values"][0] = n["widgets_values"][0].clone();
        sync(&other, &mut back)?;
        assert_eq!(Editor::read(0, &back)?.clips.len(), 4);
        assert_eq!(back["widgets_values"][1], "新的公共提示词");
        Ok(())
    }
    #[test]
    fn director_workspace_and_external_guard() -> Result<()> {
        let mut doc = parse(SAMPLE)?;
        let n = &mut doc["nodes"][0];
        let changed = edit(n)?;
        let mut editor = Editor::read(0, &changed)?;
        editor.duplicate();
        let dup = editor.apply(&changed)?.unwrap();
        let check = Editor::read(0, &dup)?;
        assert_eq!(check.total(), 751);
        assert_ne!(check.clips[2].item["id"], check.clips[3].item["id"]);
        editor.remove();
        assert_eq!(editor.apply(&changed)?.unwrap(), changed);
        let mut stale = changed.clone();
        stale["inputs"] = json!([{"name":"i2v_groups","link":8}]);
        assert!(editor.apply(&stale).is_err());
        stale["inputs"] = json!([]);
        stale["widgets_values"][TRACK] = json!("{}");
        assert!(editor.apply(&stale).is_err());
        assert!(Editor::read(0, &stale).is_err());
        let mut t: V = serde_json::from_str(text(&n["widgets_values"][TRACK]))?;
        t["batchWorkspaces"]["t2v"]["segments"][0]["id"] = json!("renamed");
        n["widgets_values"][TRACK] = json!(t.to_string());
        assert!(Editor::read(0, n).is_err());
        Ok(())
    }

    #[test]
    fn director_local_roundtrip() -> Result<()> {
        let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
            return Ok(());
        };
        let mut count = 0;
        for f in std::fs::read_dir(folder)? {
            let path = f?.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&path)?;
            for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
                for n in list(&g["nodes"]).iter().filter(|n| known(n)) {
                    let mut editor = Editor::read(0, n)?;
                    assert!(Editor::editable(n));
                    let before = editor.root.clone();
                    editor.resize(5.);
                    let out = editor.apply(n)?.unwrap();
                    let next = Editor::read(0, &out)?;
                    for k in ["output", "videoWorkspaces", "global", "shots", "keyframes"] {
                        assert!(before[k] == next.root[k])
                    }
                    for (k, v) in before["batchWorkspaces"].as_object().unwrap() {
                        if k != &editor.task {
                            assert!(v == &next.root["batchWorkspaces"][k])
                        }
                    }
                    assert!(n["inputs"] == out["inputs"] && n["outputs"] == out["outputs"]);
                    assert_eq!(next.clips[editor.selected].frames, grid(5., editor.fps));
                    let mut switched = n.clone();
                    for mode in [
                        "fl2v", "v2v", "rv2v", "fl2v", "v2v", "r2v", "i2v", "mixed", "t2v", "r2v",
                    ] {
                        let mut another = switched.clone();
                        another["widgets_values"][0] =
                            crate::prompt::options(crate::prompt::spec(&META, "task_type"))
                                .iter()
                                .find(|s| text(s).starts_with(mode))
                                .context("找不到任务名")?
                                .clone();
                        sync(&switched, &mut another)?;
                        assert_eq!(Editor::read(0, &another)?.task, mode);
                        switched = another;
                    }
                    assert!(Editor::read(0, &switched)?.root["segments"] == before["segments"]);
                    count += 1;
                }
            }
        }
        println!("director_local edited={count} other_workspaces=preserved submitted=0");
        Ok(())
    }

    #[test]
    fn director_duration_grid_and_reopen() -> Result<()> {
        let mut doc = parse(SAMPLE)?;
        doc["nodes"][0] = edit(&doc["nodes"][0])?;
        let path = tempfile::tempdir()?;
        let file = path.path().join("director.json");
        crate::graph::save(&doc, &file)?;
        let saved = load(&file)?;
        assert_eq!(Editor::read(0, &saved["nodes"][0])?.total(), 508);

        let mut cases = vec![];
        for rate in [12., 23.976, 24., 25., 30., 60.] {
            for tenths in 1..=450 {
                let sec = tenths as f64 / 10.;
                let (frames, seconds) = duration(sec, rate);
                assert_eq!(frames % 17, 5);
                assert!(frames <= 512);
                cases.push(json!([rate, sec, frames, seconds]));
            }
        }
        // 仅供浏览器逐项检查的合成数据，绝不导出用户工作流。
        if let Some(folder) = std::env::var_os("BETTER_CUI_DIRECTOR_FIXTURE") {
            let dir = std::path::PathBuf::from(folder);
            ensure!(
                dir.canonicalize()?
                    .starts_with(std::path::Path::new("target").canonicalize()?),
                "需要项目内测试目录"
            );
            for (name, body) in [("edited.json", saved), ("durations.json", json!(cases))] {
                let mut file = std::fs::File::create_new(dir.join(name))?;
                serde_json::to_writer(&mut file, &body)?;
            }
        }
        Ok(())
    }
}
