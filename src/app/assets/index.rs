//! 对齐本地 ComfyUI Frontend 1.58.5 的 useAssetsQuery 和 unflattenOutputAssets。
//! 目录切换丢弃旧页。即便服务在翻页时新增文件，也按文件 UUID 去重而非按文件名去重。
use super::*;

pub(super) struct Member {
    pub(super) asset: Asset,
    // 组的日期取最新一项，显示名、执行耗时和覆盖日期取代表文件。
    meta: search::Meta,
    temporary: bool,
}

/// 旧版无 /features 时仍可使用历史；拒绝访问或传输失败不能被静默降级绕过。
pub(super) fn enabled(base: &str, profile: &library::Profile) -> Result<bool> {
    match profile
        .scope(backend::http().get(format!("{base}/api/features")))
        .call()
    {
        Err(ureq::Error::StatusCode(404)) => Ok(false),
        response => {
            let flags: V = response?
                .body_mut()
                .with_config()
                .limit(1 << 20)
                .read_json()?;
            Ok(flags["assets"] == true)
        }
    }
}

fn parse(base: &str, owner: &str, inputs: bool, value: &V) -> Option<Item> {
    let id = uuid::Uuid::parse_str(value["id"].as_str()?).ok()?;
    let tags = value["tags"].as_array()?;
    let tag = |s: &str| tags.iter().any(|t| t == s);
    let temporary = tag("temp");
    let eligible = if inputs {
        tag("input")
    } else {
        tag("output") || temporary
    };
    if tag("missing") || !eligible {
        return None;
    }
    let name = value["name"].as_str()?;
    let number = value["user_metadata"]
        .get("nodeId")
        .filter(|id| id.is_string() || id.is_number())
        .map(key)
        .unwrap_or_default();
    let node = if inputs {
        "导入"
    } else if number.is_empty() {
        "生成"
    } else {
        &number
    };
    let asset = Asset::indexed(base, owner, id, node, name)?;
    let job = text(&value["job_id"]);
    let group = if !inputs && backend::valid_id(job) {
        format!("job-{job}")
    } else {
        format!("asset-{id}")
    };
    let mut item = Item::new(group, asset.clone(), 1);
    item.meta = search::Meta::indexed(value);
    // name 只是索引记录的标签，同一服务中不同子目录可以有同名文件。
    // 仅信任后端为加载器提供的 input 相对路径。缺失时仍可按 UUID 浏览原件。
    if inputs
        && !temporary
        && !tag("output")
        && let Some(path) = value["loader_path"]
            .as_str()
            .filter(|p| placement::safe_input(p))
    {
        item.loader = Some(path.to_owned());
    }
    item.indexed.push(Member {
        asset,
        meta: item.meta.clone(),
        temporary,
    });
    Some(item)
}

pub(super) fn fetch(
    base: &str,
    profile: &library::Profile,
    inputs: bool,
    after: Option<&str>,
) -> Result<Page> {
    let mut url = url::Url::parse(&format!("{base}/api/assets"))?;
    url.query_pairs_mut()
        .append_pair("include_public", "false")
        .append_pair("limit", "100")
        .append_pair("sort", "created_at")
        .append_pair("tags_none", "missing")
        .append_pair("tags_any", if inputs { "input" } else { "output,temp" });
    if let Some(cursor) = after {
        url.query_pairs_mut().append_pair("after", cursor);
    }
    let body: V = profile
        .scope(backend::http().get(url.as_str()))
        .call()?
        .body_mut()
        .with_config()
        .limit(32 << 20)
        .read_json()?;
    let rows = body["assets"].as_array().context("无法识别素材索引")?;
    let next = body["next_cursor"]
        .as_str()
        .filter(|v| body["has_more"] == true && !v.is_empty() && v.len() <= 4096)
        .map(|v| Cursor::Index(v.to_owned()));
    Ok(Page {
        items: rows
            .iter()
            .filter_map(|v| parse(base, &profile.id, inputs, v))
            .collect(),
        next,
    })
}

impl Shelf {
    /// 服务按时间倒序分页。组内文件按创建时间正序排列，即使各页时区偏移不同，
    /// 优先最新正式图像或音视频，其次临时预览。跨页发现正式文件时要替换卡片封面。
    pub(super) fn merge(&mut self, items: Vec<Item>) {
        let mut changed = BTreeSet::new();
        for item in items {
            if item.indexed.is_empty() {
                if self.ids.insert(item.id.clone()) {
                    self.items.push(item);
                }
                continue;
            }
            if !self.ids.insert(item.asset.url.clone()) {
                continue;
            }
            if let Some(&i) = self.groups.get(&item.id) {
                self.items[i].indexed.extend(item.indexed);
                changed.insert(i);
            } else {
                self.groups.insert(item.id.clone(), self.items.len());
                self.items.push(item);
            }
        }
        for i in changed {
            let item = &mut self.items[i];
            item.indexed.sort_by(|a, b| {
                a.meta
                    .created
                    .cmp(&b.meta.created)
                    .then_with(|| a.asset.name.cmp(&b.asset.name))
            });
            let cover = item
                .indexed
                .iter()
                .filter(|f| !f.asset.textual())
                .max_by_key(|f| !f.temporary)
                .or_else(|| item.indexed.last())
                .unwrap();
            item.asset = cover.asset.clone();
            item.count = item.indexed.len() as u64;
            item.meta = cover.meta.clone();
            item.meta.created = item.indexed.last().unwrap().meta.created;
        }
    }
}

#[test]
fn group_spanning_pages_keeps_ids_and_prefers_saved_output() {
    let base = "http://localhost:8188";
    let mut shelf = Shelf::default();
    let item = |n, tag: &str| {
        let id = uuid::Uuid::from_u128(n as u128);
        parse(base,"alice",false,&json!({"id":id.to_string(),"name":"same.png","tags":[tag],"job_id":"test",
        "created_at":format!("2027-01-01T10:00:0{n}"),"preview_url":"https://invalid.example/x","metadata":{"file_path":"private"}})).unwrap()
    };
    shelf.merge(vec![item(3, "temp"), item(2, "temp")]);
    shelf.merge(vec![item(2, "temp"), item(1, "output")]);
    assert_eq!(shelf.items.len(), 1);
    let group = &shelf.items[0];
    assert_eq!(group.count, 3);
    for (i, m) in group.indexed.iter().enumerate() {
        let id = uuid::Uuid::from_u128((i + 1) as u128);
        assert_eq!(
            m.asset.url,
            format!("{base}/api/assets/{id}/content?disposition=inline")
        );
    }
    assert_eq!(group.asset.url, group.indexed[0].asset.url);
    let mut record = json!({"id":"../../x","name":"file.png","tags":["input"]});
    assert!(parse(base, "", true, &record).is_none());
    record["id"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(parse(base, "", false, &record).is_none());
    record["tags"] = json!(["input", "missing"]);
    assert!(parse(base, "", true, &record).is_none());
}

#[test]
fn indexed_input_preserves_relative_loader_and_never_guesses_from_label() {
    let base = "http://localhost:8188";
    let mut row = json!({"id":uuid::Uuid::new_v4().to_string(),"name":"blue.png",
        "display_name":"not-the-path.png","tags":["input"]});
    let check = |row: &V| parse(base, "alice", true, row).unwrap().loader;
    assert_eq!(check(&row), None);
    row["loader_path"] = json!("nested/blue.png");
    assert_eq!(check(&row).as_deref(), Some("nested/blue.png"));
    row["loader_path"] = json!("../blue.png");
    assert_eq!(check(&row), None);
    row["loader_path"] = json!("blue.png");
    row["tags"] = json!(["input", "output"]);
    assert_eq!(check(&row), None);
    assert_eq!(parse(base, "alice", false, &row).unwrap().loader, None);
}
