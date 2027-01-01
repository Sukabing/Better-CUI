//! 仅调用用户选择的 ComfyUI 插件接口。工作流中的 URL 不进入查询，
//! 缩略图只从同一后端的 image_proxy 读取。搜索词与结果不写入日志或缓存文件。
use crate::{backend, graph::*};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::{collections::HashSet, sync::Arc};
use ureq::Agent;
use url::Url;

pub const RATINGS: [&str; 4] = ["general", "sensitive", "questionable", "explicit"];
pub const CATEGORIES: [&str; 5] = ["artist", "copyright", "character", "general", "meta"];
pub const LIMIT: usize = 40;
#[derive(Clone, PartialEq)]
pub struct Query {
    pub source: &'static str,
    pub text: String,
    pub ratings: [bool; 4],
    pub filter: super::filter::Filter,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            source: "danbooru",
            text: String::new(),
            ratings: [true, false, false, false],
            filter: Default::default(),
        }
    }
}

impl Query {
    /// 直接抽取不展示缩略图，提示应以实际发送的参数为准。只有逗号和空白的
    /// 输入也会变成空查询，起始页或日期并不能限制内容分级。
    pub(super) fn unrestricted_tags_and_rating(&self) -> bool {
        self.text.chars().all(|c| c == ',' || c.is_whitespace()) && self.rating().is_empty()
    }

    /// 上游把全选或空选都编码成空字符串；部分选择按复选框顺序发送。
    fn rating(&self) -> String {
        if !self.ratings.contains(&false) {
            return String::new();
        }
        RATINGS
            .into_iter()
            .zip(self.ratings)
            .filter_map(|(name, on)| on.then_some(name))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// 自动运行没有人工复核缩略图的步骤。即使服务忽略查询里的分级，
    /// 单选/部分选时也不接收未知分级。空选与全选沿用插件的不限规则。
    fn allows_rating(&self, value: &V) -> bool {
        if !self.ratings.contains(&true) || !self.ratings.contains(&false) {
            return true;
        }
        match text(value).trim().to_ascii_lowercase().as_str() {
            "g" | "general" | "safe" => self.ratings[0],
            "s" | "sensitive" => self.ratings[1],
            "q" | "questionable" => self.ratings[2],
            "e" | "explicit" => self.ratings[3],
            _ => false,
        }
    }

    pub(super) fn params(&self, base: &str, page: u32, detail: Option<&str>) -> Result<Url> {
        // 详情按唯一 ID 查询，不能再附加列表日期或起始页。
        let mut url = Url::parse(&format!("{base}/danbooru_gallery/posts"))?;
        let mut params = url.query_pairs_mut();
        params
            .append_pair("source", self.source)
            .append_pair("gelbooru_display_all_site_content", "0")
            .append_pair("search[rating]", &self.rating());
        if let Some(id) = detail {
            params
                .append_pair("search[tags]", &format!("id:{id}"))
                .append_pair("force_public_detail", "1")
                .append_pair("limit", "1")
                .append_pair("page", "1");
        } else {
            let mut tags = api_tags(&self.text);
            if let Some(date) = self.filter.search()?.1 {
                if !tags.is_empty() {
                    tags.push(' ');
                }
                tags.push_str(&date);
            }
            params
                .append_pair("search[tags]", &tags)
                .append_pair("page", &page.to_string())
                .append_pair("limit", &LIMIT.to_string());
        }
        drop(params);
        Ok(url)
    }
}

/// 搜索框按逗号划分标签。原版将标签内部的空白转成下划线，含冒号的搜索表达式除外。
fn api_tags(text: &str) -> String {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let tag = s.replace(r"\(", "(").replace(r"\)", ")");
            if tag.contains(':') {
                tag
            } else {
                tag.split_whitespace().collect::<Vec<_>>().join("_")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn normalized(tag: &str) -> String {
    tag.replace(r"\(", "(")
        .replace(r"\)", ")")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("_")
        .trim_matches('_')
        .to_lowercase()
}

#[derive(Clone)]
pub struct Post {
    pub id: String,
    pub preview: String,
    pub(super) original: String,
    tags: [Vec<String>; 5],
    // 选图器编辑标签时仍须遵守加载该页时的过滤规则。共享快照，不为每一张图
    // 再请求一次接口，也不在工作流中保存过滤词。
    filtered: Arc<HashSet<String>>,
}
#[derive(Clone)]
pub struct Format {
    pub categories: [bool; 5],
    pub spaces: bool,
    pub escape: bool,
}
impl Default for Format {
    fn default() -> Self {
        Self {
            categories: [false, true, true, true, false],
            spaces: true,
            escape: true,
        }
    }
}

impl Format {
    /// 插件搜索补全和选图提示词使用同一套括号转义、下划线设置。
    pub(super) fn tag(&self, tag: &str) -> String {
        let mut out = if self.spaces {
            tag.replace('_', " ")
        } else {
            tag.to_owned()
        };
        if self.escape {
            out = out.replace('(', r"\(").replace(')', r"\)");
        }
        out
    }
}

impl Post {
    /// 翻页可复用同一帖的草稿，但服务端若更换原图或过滤规则则重新核对。
    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.id == other.id
            && self.original == other.original
            && (Arc::ptr_eq(&self.filtered, &other.filtered) || self.filtered == other.filtered)
    }

    /// 每类使用站点原始拼写，显示格式仅在生成提示词时应用。否则关闭「下划线转
    /// 空格」再打开编辑器，已经格式化过的标签就无法无损还原。
    pub(super) fn rows(&self) -> [String; 5] {
        self.tags.each_ref().map(|group| group.join(" "))
    }

    /// 按上游分类顺序进行跨类去重。手动清空全部标签也是有效编辑，不能从
    /// 原帖的 tag_string 回填。传输给后端的图片地址始终来自当前帖。
    pub(super) fn retag(&self, rows: &[String; 5]) -> Self {
        let mut edited = self.clone();
        let mut seen = HashSet::new();
        edited.tags = rows.each_ref().map(|row| {
            row.split_whitespace()
                .filter(|&t| seen.insert(t) && !self.filtered.contains(&normalized(t)))
                .map(str::to_owned)
                .collect()
        });
        edited
    }

    #[cfg(test)]
    pub(super) fn tag_fixture() -> Self {
        Rules {
            blocked: HashSet::new(),
            filtered: Arc::new(HashSet::from(["omit_me".into()])),
        }
        .parse(&json!({"id":12,"file_url":"https://cdn.donmai.us/sky.png",
            "preview_file_url":"https://cdn.donmai.us/thumb.png","tag_string_general":"blue_sky"}))
        .unwrap()
    }

    /// 手动页每帧都要计算绿色序号。只检查分类和可见字符，避免为每张图反复组装长文本。
    fn has_prompt(&self, fmt: &Format) -> bool {
        self.tags.iter().enumerate().any(|(i, tags)| {
            (fmt.categories[i] || !fmt.categories.contains(&true))
                && tags.iter().any(|tag| {
                    tag.chars()
                        .any(|c| !c.is_whitespace() && (!fmt.spaces || c != '_'))
                })
        })
    }

    /// 先按输出需求筛选，再登记已用的地址和帖子编号。否则同图的第一条记录
    /// 在当前分类下没有文字时，会遮住后面有文字的记录。图片分支仍允许空提示词。
    pub(super) fn eligible(&self, fmt: &Format, prompts_only: bool) -> bool {
        !prompts_only || self.has_prompt(fmt)
    }

    /// 固定版后端见到 image_url 就会读取原图。纯文本任务只允许两个必要字段，
    /// 不能复用编辑时保存的完整图片对象或旧列表中的其他字段。
    pub(super) fn prompt_only(&self, fmt: &Format) -> V {
        json!({"post_id": self.id, "prompt": self.selection(fmt)["prompt"]})
    }

    /// 去重发生在分类筛选之前，空分类集合与全选相同。只保存原图地址，
    /// 不能让缩略图在真正推理时悄悄替代原图。
    pub fn selection(&self, fmt: &Format) -> V {
        let mut out = vec![];
        for (i, group) in self.tags.iter().enumerate() {
            if !fmt.categories[i] && fmt.categories.contains(&true) {
                continue;
            }
            out.extend(group.iter().map(|tag| fmt.tag(tag)));
        }
        json!({"post_id":self.id,"prompt":out.join(", "),"image_url":self.original})
    }
}

/// 允许这两个站点的媒体域及子域。外部 URL 只作为代理参数，不直接发给 HTTP 客户端。
pub(super) fn media(value: &V) -> Option<&str> {
    let raw = value.as_str()?;
    let url = Url::parse(raw).ok()?;
    let host = url.domain()?;
    (matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none()
        && ["donmai.us", "gelbooru.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}"))))
    .then_some(raw)
}
/// Gelbooru 简略记录可能把缩略图也填到原图字段，不能据此跳过详情。
fn usable<'a>(p: &'a V, field: &str) -> Option<&'a str> {
    media(&p[field]).filter(|&s| {
        p["_gelbooru_preview_only"] != true
            && !(p["source_site"] == "gelbooru" && p["preview_file_url"] == s)
    })
}

fn original(p: &V) -> Option<&str> {
    usable(p, "file_url").or_else(|| usable(p, "large_file_url"))
}

fn supported_image(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "tif" | "tiff" | "bmp"
    )
}
fn categories(p: &V) -> [Vec<&str>; 5] {
    let mut seen = HashSet::new();
    let mut groups = CATEGORIES.map(|c| {
        text(&p[format!("tag_string_{c}")])
            .split_whitespace()
            .filter(|&s| seen.insert(s))
            .collect::<Vec<_>>()
    });
    if seen.is_empty() {
        groups[3] = text(&p["tag_string"])
            .split_whitespace()
            .filter(|&s| seen.insert(s))
            .collect();
    }
    groups
}
struct Rules {
    blocked: HashSet<String>,
    filtered: Arc<HashSet<String>>,
}
impl Rules {
    /// 黑名单匹配整条记录，提示词过滤只影响单个标签。任何一次读取失败均停止本页，
    /// 避免用户已屏蔽的记录在后端故障期间被展示。
    fn fetch(client: &Agent, base: &str, cancelled: &impl Fn() -> bool) -> Result<Self> {
        ensure!(!cancelled(), "已取消查询");
        let b = get(client, &format!("{base}/danbooru_gallery/blacklist"))?;
        ensure!(!cancelled(), "已取消查询");
        let f = get(client, &format!("{base}/danbooru_gallery/filter_tags"))?;
        let strings = |v: &V| -> Result<Vec<String>> {
            v.as_array()
                .context("插件未返回列表")?
                .iter()
                .map(|x| x.as_str().map(str::to_owned).context("无效图库规则"))
                .collect()
        };
        Ok(Self {
            blocked: strings(&b["blacklist"])?
                .iter()
                .map(|s| s.trim().to_lowercase())
                .collect(),
            filtered: Arc::new(if f["filter_enabled"] == false {
                HashSet::new()
            } else {
                strings(&f["filter_tags"])?
                    .iter()
                    .map(|s| normalized(s))
                    .collect()
            }),
        })
    }
    /// 插件先对列表中的完整标签串和所有分类执行黑名单，再请求详情。
    /// 即使详情覆盖了原字段也不能解除列表上的屏蔽，详情中新出现的标签也要检查。
    fn blacklisted(&self, p: &V) -> bool {
        !self.blocked.is_empty()
            && [
                "tag_string",
                "tag_string_artist",
                "tag_string_copyright",
                "tag_string_character",
                "tag_string_general",
                "tag_string_meta",
            ]
            .iter()
            .flat_map(|&k| text(&p[k]).split_whitespace())
            .any(|t| self.blocked.contains(&t.to_lowercase()))
    }

    fn parse(&self, p: &V) -> Option<Post> {
        let id = key(&p["id"]);
        if !id.parse::<u64>().is_ok_and(|i| i > 0) {
            return None;
        }
        let original = original(p)?;
        let ext = p["file_ext"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| original.split(['?', '#']).next()?.rsplit('.').next())?;
        if !supported_image(ext) || self.blacklisted(p) {
            return None;
        }
        let groups = categories(p);
        let tags = groups.map(|g| {
            g.into_iter()
                .filter(|t| !self.filtered.contains(&normalized(t)))
                .map(str::to_string)
                .collect()
        });
        let mut preview = media(&p["preview_file_url"])?.to_owned();
        if p["source_site"] != "gelbooru"
            && let Some(md5) = p["md5"].as_str()
        {
            preview.push_str(if preview.contains('?') { "&v=" } else { "?v=" });
            preview.push_str(md5);
        }
        Some(Post {
            id,
            original: original.to_owned(),
            preview,
            tags,
            filtered: Arc::clone(&self.filtered),
        })
    }
}

fn get(client: &Agent, url: &str) -> Result<V> {
    Ok(client
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(8 << 20)
        .read_json()?)
}
fn posts(client: &Agent, base: &str, q: &Query, page: u32, detail: Option<&str>) -> Result<V> {
    let url = q.params(base, page, detail)?;
    let data = get(client, url.as_str())?;
    ensure!(data.is_array(), "图库返回的结果格式不正确");
    Ok(data)
}

/// 只保留当前页。Gelbooru 的简略记录可能没有原图和分类，按 ID 取详情，
/// 仅合并相同 ID。取消后不再发起后续详情或缩略图请求。
pub fn search(
    client: &Agent,
    base: &str,
    q: &Query,
    page: u32,
    cancelled: impl Fn() -> bool,
) -> Result<(Vec<Post>, bool)> {
    if cancelled() {
        return Ok((vec![], false));
    }
    let rules = Rules::fetch(client, base, &cancelled)?;
    search_page(client, base, q, page, &rules, &cancelled)
}

/// 手动翻页按当时的规则重新读取。自动抽取多页属于一次查询，必须共享同一份
/// 黑名单和提示词规则，避免同一批历史候选中混入不同的过滤结果。
fn search_page(
    client: &Agent,
    base: &str,
    q: &Query,
    page: u32,
    rules: &Rules,
    cancelled: &impl Fn() -> bool,
) -> Result<(Vec<Post>, bool)> {
    if cancelled() {
        return Ok((vec![], false));
    }
    let data = posts(client, base, q, page, None)?;
    let items = select_page(list(&data), rules, q, cancelled, |id| {
        posts(client, base, q, 1, Some(id))
    })?;
    // 有记录但全部被黑名单过滤时，仍允许翻页。只有后端确实返回空数组才到末页。
    Ok((items, !list(&data).is_empty()))
}

/// 手动翻页和按条件抽取共用同一条筛选路径。详情通过回调按需读取，
/// 无需发起网络请求即可验证被过滤的记录从未触发后续查询。
fn select_page(
    data: &[V],
    rules: &Rules,
    q: &Query,
    cancelled: impl Fn() -> bool,
    mut fetch_detail: impl FnMut(&str) -> Result<V>,
) -> Result<Vec<Post>> {
    let mut out = Vec::new();
    let mut ids = HashSet::new();
    for p in data.iter().take(LIMIT) {
        if cancelled() {
            break;
        }
        let id = key(&p["id"]);
        if !id.parse::<u64>().is_ok_and(|v| v > 0) || !ids.insert(id.clone()) {
            continue;
        }
        let mut p = p.clone();
        if q.source == "gelbooru"
            && p["_gelbooru_hydrated"] != true
            // 详情齐备的条件是 file_url 可用且已有分类。large_file_url
            // 仅供最终选择回退，提前使用会让较小的样图覆盖真正的原图。
            && (usable(&p, "file_url").is_none()
                || [0, 1, 2, 4]
                    .iter()
                    .all(|&i| text(&p[format!("tag_string_{}", CATEGORIES[i])]).is_empty()))
        {
            // 仅预览的简略记录可能还没有最终文件类型，等详情回来再判定。
            if rules.blacklisted(&p)
                || (p["_gelbooru_preview_only"] != true
                    && p["file_ext"]
                        .as_str()
                        .is_some_and(|ext| !ext.is_empty() && !supported_image(ext)))
            {
                continue;
            }
            let detail = fetch_detail(&id)?;
            if let Some(item) = list(&detail)
                .iter()
                .find(|v| key(&v["id"]) == id)
                .and_then(V::as_object)
            {
                p.as_object_mut().context("无效条目")?.extend(item.clone());
            } else if !detail.as_array().is_some_and(Vec::is_empty) {
                // 原版在详情为空数组时沿用列表记录，仍须通过下方分级与原图检查。
                // 返回了其他 ID 或无效数据不能视作空结果，避免误选。
                continue;
            }
        }
        if q.allows_rating(&p["rating"])
            && let Some(post) = rules.parse(&p)
        {
            out.push(post)
        }
    }
    Ok(out)
}

/// 每次查询独立去重。只跨页保留入选记录的编号、原图地址和输出字段，
/// 及时释放上一页的原始分类标签，避免多页抽取时把所有标签都留在内存中。
#[derive(Default)]
struct Candidates {
    ids: HashSet<String>,
    urls: HashSet<String>,
    entries: Vec<V>,
}

impl Candidates {
    fn extend(&mut self, items: Vec<Post>, format: &Format, prompts_only: bool) {
        for post in items {
            if !post.eligible(format, prompts_only)
                || self.ids.contains(&post.id)
                || self.urls.contains(&post.original)
            {
                continue;
            }
            self.entries.push(if prompts_only {
                post.prompt_only(format)
            } else {
                post.selection(format)
            });
            self.ids.insert(post.id);
            self.urls.insert(post.original);
        }
    }
}

/// 每批从当前筛选起点取最多三页。只读帖子数据，不请求缩略图。输出仍交给
/// 统一的列表抽取器按每轮种子无放回选择，不能提前消耗种子或恢复历史提示词。
pub(super) fn candidates(
    client: &Agent,
    base: &str,
    query: &Query,
    format: &Format,
    prompts_only: bool,
    cancelled: impl Fn() -> bool,
) -> Result<V> {
    let first = query.filter.search()?.0;
    let rules = Rules::fetch(client, base, &cancelled)?;
    let mut selected = Candidates::default();
    for page in first..=first.saturating_add(2) {
        ensure!(!cancelled(), "已取消抽取");
        let (items, more) = search_page(client, base, query, page, &rules, &cancelled)?;
        selected.extend(items, format, prompts_only);
        if !more {
            break;
        }
    }
    ensure!(!cancelled(), "已取消抽取");
    Ok(json!({"selections": selected.entries}))
}

/// 缩略图和手动查看原图都只走同一 ComfyUI 的代理。地址由当前页解析时校验，
/// 禁止从工作流的现有选图列表恢复查看请求。
fn proxy(client: &Agent, base: &str, media: &str, limit: u64) -> Result<Vec<u8>> {
    let mut url = Url::parse(&format!("{base}/danbooru_gallery/image_proxy"))?;
    url.query_pairs_mut().append_pair("url", media);
    Ok(client
        .get(url.as_str())
        .call()?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

pub fn thumbnail(client: &Agent, base: &str, p: &Post) -> Result<egui::ColorImage> {
    let bytes = proxy(client, base, &p.preview, 8 << 20)?;
    Ok(backend::decode_scaled(&bytes, 180)?.0)
}

pub(super) fn view_original(base: &str, url: &str) -> Result<(egui::ColorImage, [usize; 2])> {
    let bytes = proxy(&backend::http(), base, url, 32 << 20)?;
    backend::decode_scaled(&bytes, 2048)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn board_draw_respects_rating_after_lookup() {
        let mut query = Query::default();
        assert!(query.allows_rating(&json!("g")));
        assert!(query.allows_rating(&json!("safe")));
        assert!(!query.allows_rating(&json!("sensitive")));
        assert!(!query.allows_rating(&V::Null));
        query.ratings = [false, true, true, false];
        assert!(query.allows_rating(&json!("S")));
        assert!(query.allows_rating(&json!("questionable")));
        assert!(!query.allows_rating(&json!("explicit")));
        query.ratings = [false; 4];
        assert!(query.allows_rating(&V::Null));
    }

    #[test]
    fn gallery_prompt_only_omits_image_but_editor_preserves_it() {
        let post = Post {
            id: "12".into(),
            preview: "preview".into(),
            original: "original".into(),
            filtered: Arc::default(),
            tags: [vec!["a".into()], vec![], vec![], vec!["___".into()], vec![]],
        };
        let mut fmt = Format::default();
        assert!(!post.has_prompt(&fmt));
        fmt.categories = [true, false, false, false, false];
        assert!(post.has_prompt(&fmt));
        assert_eq!(post.prompt_only(&fmt), json!({"post_id":"12","prompt":"a"}));
        assert_eq!(post.selection(&fmt)["image_url"], "original");
    }

    #[test]
    fn gallery_first_eligible_duplicate_across_pages() {
        let fmt = Format::default();
        let mut first = Post::tag_fixture();
        first.tags[3].clear();
        first.tags[0].push("excluded_artist".into());
        let mut second = Post::tag_fixture();
        second.id = "13".into();
        // 重复的 URL 和跨页重复的编号均只能占用一个候选位置。
        let mut repeated = second.clone();
        repeated.original = "https://cdn.donmai.us/other.png".into();
        let mut text = Candidates::default();
        text.extend(vec![first.clone()], &fmt, true);
        text.extend(vec![second.clone(), repeated], &fmt, true);
        assert_eq!(text.entries, [json!({"post_id":"13","prompt":"blue sky"})]);

        let mut images = Candidates::default();
        images.extend(vec![first.clone()], &fmt, false);
        images.extend(vec![second], &fmt, false);
        assert_eq!(images.entries, [first.selection(&fmt)]);
    }

    #[test]
    fn gallery_filters_media_and_tag_categories() {
        let rules = Rules {
            blocked: HashSet::from(["skip".to_owned()]),
            filtered: Arc::new(HashSet::from(["omit_me".to_owned()])),
        };
        let mut p = json!({"id":11,"file_url":"https://cdn.donmai.us/sky.png","preview_file_url":"https://cdn.donmai.us/preview.jpg","tag_string_artist":"a","tag_string_general":"a low_clouds sunset_(sky) OMIT_ME"});
        let post = rules.parse(&p).unwrap();
        assert_eq!(
            post.selection(&Format::default())["prompt"],
            r"low clouds, sunset \(sky\)"
        );
        let raw = Format {
            categories: [false; 5],
            spaces: false,
            escape: false,
        };
        assert_eq!(
            post.selection(&raw)["prompt"],
            "a, low_clouds, sunset_(sky)"
        );
        p["_gelbooru_preview_only"] = json!(true);
        assert!(rules.parse(&p).is_none());
        p["_gelbooru_preview_only"] = json!(false);
        p["tag_string"] = json!("SKIP");
        assert!(rules.parse(&p).is_none());
        p["tag_string"] = json!("");
        p["preview_file_url"] = json!("https://donmai.us.example.invalid/preview.jpg");
        assert!(rules.parse(&p).is_none());
        assert_eq!(
            api_tags(r"blue sky, tree \(leaf\), order:rank"),
            "blue_sky tree_(leaf) order:rank"
        );
    }

    #[test]
    fn gallery_gelbooru_filters_before_detail_and_prefers_full_size() -> Result<()> {
        let rules = Rules {
            blocked: HashSet::from(["skip".into()]),
            filtered: Arc::default(),
        };
        let query = Query {
            source: "gelbooru",
            ..Default::default()
        };
        // 所有候选都是合成数据。详情会清空列表标签，若只在合并后检查，
        // 第 1、2 条将错误地出现在结果里。第 4 条只在详情中带有屏蔽标签。
        let mut rows: Vec<_> = (1..=7).map(|id| json!({
            "id":id, "source_site":"gelbooru", "rating":"g", "file_ext":"png",
            "tag_string_artist":"fixture", "preview_file_url":"https://img3.gelbooru.com/preview.png"
        })).collect();
        rows[0]["tag_string"] = json!("SKIP");
        rows[1]["tag_string_artist"] = json!("Skip");
        rows[2]["large_file_url"] = json!("https://img3.gelbooru.com/sample.png");
        rows[4]["file_url"] = json!("https://img3.gelbooru.com/known.png");
        rows[5]["file_ext"] = json!("mp4");
        rows[6]["large_file_url"] = json!("https://img3.gelbooru.com/fallback.png");
        let mut requested = Vec::new();
        let result = select_page(
            &rows,
            &rules,
            &query,
            || false,
            |id| {
                requested.push(id.to_string());
                if id == "7" {
                    return Ok(json!([]));
                }
                Ok(json!([{
                    "id": id, "file_url":"https://img3.gelbooru.com/full.png",
                    "tag_string":"", "tag_string_artist":"new",
                    "tag_string_meta": if id == "4" { "skip" } else { "" }
                }]))
            },
        )?;
        assert_eq!(requested, ["3", "4", "7"]);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].id, "3");
        assert_eq!(result[0].original, "https://img3.gelbooru.com/full.png");
        assert_eq!(result[1].id, "5");
        assert_eq!(result[2].id, "7");
        assert_eq!(result[2].original, "https://img3.gelbooru.com/fallback.png");
        // 同一条可回退的记录遇到错 ID、占位图或无效分级时，均不能进入候选。
        let check = |row: &V, detail: V| {
            select_page(
                std::slice::from_ref(row),
                &rules,
                &query,
                || false,
                |_| Ok(detail.clone()),
            )
        };
        let row = &mut rows[6];
        assert!(check(row, json!([{"id":8}]))?.is_empty());
        assert!(check(row, V::Null)?.is_empty());
        row["rating"] = json!("unknown");
        assert!(check(row, json!([]))?.is_empty());
        row["rating"] = json!("g");
        row["_gelbooru_preview_only"] = json!(true);
        assert!(check(row, json!([]))?.is_empty());
        row["_gelbooru_preview_only"] = json!(false);
        row["large_file_url"] = row["preview_file_url"].clone();
        assert!(check(row, json!([]))?.is_empty());
        Ok(())
    }

    #[test]
    fn gallery_gelbooru_details_and_empty_page() -> Result<()> {
        let base = "http://127.0.0.1:18189";
        if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(base) {
            return Ok(());
        }
        ensure!(
            backend::catalog(base)?[super::super::CLASS]["python_module"]
                == "custom_nodes.better_board_fixture",
            "需要图库合成测试服务"
        );
        let mut q = Query {
            source: "gelbooru",
            text: r"blue sky, tree \(leaf\)".into(),
            ..Default::default()
        };
        let c = backend::http();
        let (page, more) = search(&c, base, &q, 1, || false)?;
        assert!(more);
        assert_eq!(page.len(), 2);
        assert_eq!(
            page[1].selection(&Format::default())["prompt"],
            r"test series, tree \(leaf\)"
        );
        assert_eq!(thumbnail(&c, base, &page[1])?.resolution(), [64, 48]);
        assert!(!search(&c, base, &q, 2, || false)?.1);
        assert!(search(&c, base, &q, 1, || true)?.0.is_empty());
        q.text = "fixture_error".into();
        assert!(search(&c, base, &q, 1, || false).is_err());
        println!("gallery_gelbooru details=2 page2=empty cancelled=discarded error=reported");
        Ok(())
    }
}

/// 导出的是合成请求的参数，不访问图库。浏览器在同一时区运行上游
/// URLSearchParams 逻辑，逐项核对字段和值（查询参数的顺序无关）。
#[cfg(test)]
#[test]
fn gallery_filter_query_matrix() -> Result<()> {
    use super::filter::Filter;
    let mut cases = Vec::new();
    for filter in [
        Filter::All,
        Filter::Page("23".into()),
        Filter::Dates("2024-03-01T00:30".into(), "2024-03-02T23:45".into()),
        Filter::Dates("2024-01-01T00:00".into(), String::new()),
        Filter::Dates(String::new(), "2024-09-30T23:59".into()),
    ] {
        let mut raw = json!("{}");
        filter.write(&mut raw)?;
        assert!(Filter::read(&raw) == filter);
        let saved: V = serde_json::from_str(raw.as_str().unwrap())?;
        for mask in 0..16 {
            let q = Query {
                text: r"blue sky, tree \(leaf\)".into(),
                filter: filter.clone(),
                ratings: std::array::from_fn(|i| mask & (1 << i) != 0),
                ..Default::default()
            };
            let (page, _) = filter.search()?;
            let base = "http://127.0.0.1:18189";
            let url = q.params(base, page, None)?;
            let params = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), V::String(v.into_owned())))
                .collect::<serde_json::Map<_, _>>();
            assert_eq!(params["page"], page.to_string());
            let detail = q.params(base, page, Some("101"))?;
            assert!(
                detail
                    .query_pairs()
                    .any(|(k, v)| k == "search[tags]" && v == "id:101")
            );
            cases.push(json!({"filter":saved,"mask":mask,"params":params}));
        }
    }
    if let Some(dir) = std::env::var_os("BETTER_CUI_BOARD_CASES") {
        let file = std::fs::File::create_new(std::path::PathBuf::from(dir).join("filters.json"))?;
        serde_json::to_writer(file, &cases)?;
    }
    println!("gallery_filter cases={} details=unfiltered", cases.len());
    Ok(())
}
