//! ComfyUI 的 /userdata 只有一个 URL 路径参数，文件夹分隔符也要编码。
//! 只读写当前选中用户 workflows 下的 JSON。服务返回的名称绝不作为本地磁盘路径。
use super::*;
pub(in crate::app) mod blueprints;
use anyhow::bail;
use std::collections::HashSet;
use ureq::{Agent, RequestBuilder};

/// 原版传输的是服务分配的 ID，显示名可能为中文，也可能重名。
/// 空 ID 仅供单用户模式，绝不把空字符串作为请求头发给多用户服务。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Profile {
    pub id: String,
    pub name: String,
}
impl Profile {
    pub(in crate::app) fn scope<B>(&self, request: RequestBuilder<B>) -> RequestBuilder<B> {
        if self.id.is_empty() {
            request
        } else {
            request.header("Comfy-User", self.id.as_str())
        }
    }
}
pub(super) struct Listing {
    pub users: Option<Vec<Profile>>,
    pub profile: Profile,
    pub entries: Vec<Entry>,
    pub stars: Result<HashSet<String>>,
}
const INDEX: &str = ".index.json";

const LIMIT: u64 = 128 << 20;

#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub name: String,
    pub modified: u64,
    pub size: u64,
}

/// 后端会对带 % 的名称再做一次 unquote。拒绝可能二次解码的转义符，
/// 防止读到另一个文件。Windows 还会忽略路径末尾的点和空格。
pub(super) fn valid(name: &str) -> bool {
    !name.eq_ignore_ascii_case(INDEX)
        && name.rsplit('/').next().is_some_and(|s| s.len() > 5)
        && name.len() <= 4096
        && name.to_ascii_lowercase().ends_with(".json")
        && !name
            .chars()
            .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
        && !name
            .as_bytes()
            .windows(3)
            .any(|s| s[0] == b'%' && s[1].is_ascii_hexdigit() && s[2].is_ascii_hexdigit())
        && name.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !part.is_empty()
                && !part.ends_with([' ', '.'])
                && !matches!(part, "." | "..")
                && !matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit())
        })
}
fn endpoint(base: &str, name: &str) -> Result<String> {
    ensure!(
        crate::valid_server(base) && (valid(name) || name == INDEX),
        "请使用工作流目录内的相对 JSON 文件名"
    );
    let mut url = url::Url::parse(base)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("后端地址无效"))?
        .pop_if_empty()
        .push("userdata")
        .push(&format!("workflows/{name}"));
    Ok(url.into())
}
fn client() -> Agent {
    // 工作流可能含有服务地址或提示词。保存请求不得被重定向到其他服务。
    crate::backend::transport::agent(Duration::from_secs(30))
}
fn entries(agent: &Agent, base: &str, profile: &Profile) -> Result<Vec<Entry>> {
    ensure!(crate::valid_server(base), "请先连接后端");
    let url = format!("{base}/userdata?dir=workflows&recurse=true&full_info=true");
    let mut reply = match profile.scope(agent.get(&url)).call() {
        // 新安装的后端在第一次保存前没有 workflows 文件夹。
        Err(ureq::Error::StatusCode(404)) => return Ok(Vec::new()),
        result => result?,
    };
    ensure!(reply.status().is_success(), "无法读取工作流列表");
    let rows: V = reply.body_mut().with_config().limit(16 << 20).read_json()?;
    let rows = rows.as_array().context("无效的工作流列表")?;
    let mut out = vec![];
    for row in rows {
        // 老版本或代理可能忽略 full_info，仍可按名称列出。
        let Some(name) = row["path"]
            .as_str()
            .or_else(|| row.as_str())
            .filter(|p| valid(p))
        else {
            continue;
        };
        out.push(Entry {
            name: name.to_owned(),
            modified: row["modified"].as_u64().unwrap_or(0),
            size: row["size"].as_u64().unwrap_or(0),
        });
    }
    Ok(out)
}

fn read(agent: &Agent, url: &str, profile: &Profile) -> Result<V> {
    let mut reply = profile.scope(agent.get(url)).call()?;
    ensure!(reply.status().is_success(), "无法读取工作流");
    let data = reply.body_mut().with_config().limit(LIMIT).read_to_vec()?;
    Ok(serde_json::from_slice(
        data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data),
    )?)
}
pub(super) fn load(base: &str, name: &str, profile: &Profile) -> Result<V> {
    ensure!(valid(name), "工作流文件名无效");
    let agent = client();
    verify(&agent, base, profile)?;
    read(&agent, &endpoint(base, name)?, profile)
}

/// 新建必须由后端拒绝重名。原位更新先与上次读到的完整 JSON 对比，
/// 不能用时间戳代替内容（秒内可能有多次写入）。当前 ComfyUI 没有条件写入，
/// 预检到 POST 之间仍存在并发窗口，UI 和说明中保留这一限制。
pub(super) fn store(
    base: &str,
    name: &str,
    doc: &V,
    previous: Option<&V>,
    profile: &Profile,
) -> Result<()> {
    ensure!(valid(name), "工作流文件名无效");
    write(base, name, doc, previous, profile)
}

fn write(base: &str, name: &str, doc: &V, previous: Option<&V>, profile: &Profile) -> Result<()> {
    let url = endpoint(base, name)?;
    let data = serde_json::to_vec(doc)?;
    ensure!(data.len() as u64 <= LIMIT, "工作流超过 128 MiB");
    let agent = client();
    verify(&agent, base, profile)?;
    if let Some(old) = previous {
        let current = read(&agent, &url, profile).context("无法复核后端原件，已取消保存")?;
        ensure!(
            &current == old,
            "后端文件已被修改，请另存新文件后重新打开原件"
        );
    }
    let url = format!("{url}?overwrite={}&full_info=true", previous.is_some());
    let mut reply = match profile
        .scope(agent.post(&url))
        .content_type("application/json")
        .send(data.as_slice())
    {
        Err(ureq::Error::StatusCode(409)) => bail!("后端已存在同名文件，请更换名称"),
        result => result?,
    };
    ensure!(reply.status().is_success(), "保存未获后端确认");
    let ack: V = reply.body_mut().with_config().limit(65536).read_json()?;
    let path = ack["path"]
        .as_str()
        .or_else(|| ack.as_str())
        .context("保存回执无效，请刷新核对")?;
    ensure!(
        path.replace('\\', "/") == format!("workflows/{name}"),
        "保存回执路径不符，请刷新核对"
    );
    Ok(())
}

/// /users 在单用户模式下省略 users 字段。空对象意味着多用户服务还没有
/// 任何资料，必须提供创建入口，不能回落到默认目录。
fn profiles(agent: &Agent, base: &str) -> Result<Option<Vec<Profile>>> {
    ensure!(crate::valid_server(base), "后端地址无效");
    let mut reply = agent.get(format!("{base}/users")).call()?;
    ensure!(reply.status().is_success(), "读取用户列表失败");
    let data: V = reply.body_mut().with_config().limit(2 << 20).read_json()?;
    decode_profiles(&data)
}
pub(super) fn decode_profiles(data: &V) -> Result<Option<Vec<Profile>>> {
    ensure!(data["storage"] == "server", "后端未启用用户目录");
    let Some(users) = data.get("users") else {
        return Ok(None);
    };
    let mut out = vec![];
    for (id, value) in users.as_object().context("用户列表格式无效")? {
        // 只接受服务生成的可传输 ID，系统目录及控制字符不能成为用户请求头。
        if id.is_empty()
            || id.starts_with("__")
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            continue;
        }
        if let Some(name) = value.as_str().filter(|s| !s.trim().is_empty()) {
            out.push(Profile {
                id: id.clone(),
                name: name.to_owned(),
            });
        }
    }
    out.sort_by_cached_key(|p| p.name.to_lowercase());
    Ok(Some(out))
}

/// 同一 URL 的服务可能被重启为单用户模式，此时它会忽略 Comfy-User。
/// 打开、覆盖、新建和修改收藏前复核服务模式，避免把内容写进另一套目录。
fn verify(agent: &Agent, base: &str, profile: &Profile) -> Result<()> {
    let ok = match profiles(agent, base)? {
        None => profile.id.is_empty(),
        Some(users) => users.iter().any(|p| p.id == profile.id),
    };
    ensure!(ok, "后端用户或模式已变化，请刷新工作流库并重新选择用户");
    Ok(())
}

/// 收藏列表允许重复项，文件夹的样式使用完整路径作键。保存两项原值用于
/// 冲突检测，不能用界面中去重且排过序的索引重建服务端列表。
const NODE_STARS: &str = "Comfy.NodeLibrary.Bookmarks.V2";
const NODE_STYLES: &str = "Comfy.NodeLibrary.BookmarksCustomization";

#[derive(Default, Clone, Debug, PartialEq)]
pub(in crate::app) struct NodeStars {
    pub rows: Vec<String>,
    pub styles: serde_json::Map<String, V>,
}

fn read_stars(agent: &Agent, base: &str, profile: &Profile) -> Result<NodeStars> {
    verify(agent, base, profile)?;
    let setting = |key: &str| -> Result<V> {
        let mut res = profile
            .scope(agent.get(format!("{base}/settings/{key}")))
            .call()?;
        ensure!(res.status().is_success(), "读取节点收藏失败");
        Ok(res.body_mut().with_config().limit(4 << 20).read_json()?)
    };
    Ok(NodeStars {
        rows: serde_json::from_value::<Option<Vec<String>>>(setting(NODE_STARS)?)
            .context("节点收藏格式无效")?
            .unwrap_or_default(),
        styles: serde_json::from_value::<Option<serde_json::Map<String, V>>>(setting(NODE_STYLES)?)
            .context("文件夹样式格式无效")?
            .unwrap_or_default(),
    })
}

/// /settings 没有条件写入。核对原始文件，避免损坏的 settings 被当成空对象保存。
/// 改名同时影响路径和样式时，在一个请求中合并两个键，避免分两次写入只成功一半。
pub(in crate::app) fn node_stars(
    base: &str,
    profile: &Profile,
    change: Option<(NodeStars, NodeStars)>,
) -> Result<NodeStars> {
    let agent = client();
    let current = read_stars(&agent, base, profile)?;
    let Some((expected, next)) = change else {
        return Ok(current);
    };
    ensure!(current == expected, "收藏或文件夹样式已变化，请刷新后重试");
    if next == current {
        return Ok(current);
    }
    match profile
        .scope(agent.get(format!("{base}/userdata/comfy.settings.json")))
        .call()
    {
        Err(ureq::Error::StatusCode(404)) if current == NodeStars::default() => {}
        result => {
            let mut res = result?;
            ensure!(res.status().is_success(), "无法核对用户设置");
            let data: V = res
                .body_mut()
                .with_config()
                .limit(16 << 20)
                .read_json()
                .context("用户设置损坏，未写入")?;
            ensure!(
                data.is_object()
                    && data
                        .get(NODE_STARS)
                        .map_or(current.rows.is_empty(), |v| *v == json!(current.rows))
                    && data
                        .get(NODE_STYLES)
                        .map_or(current.styles.is_empty(), |v| *v == json!(current.styles)),
                "用户设置已变化或格式无效，未写入"
            );
        }
    }
    let mut patch = json!({});
    if next.rows != current.rows {
        patch[NODE_STARS] = json!(next.rows);
    }
    if next.styles != current.styles {
        patch[NODE_STYLES] = json!(next.styles);
    }
    verify(&agent, base, profile)?;
    let res = profile
        .scope(agent.post(format!("{base}/settings")))
        .send_json(patch)?;
    ensure!(
        res.status().is_success() && read_stars(&agent, base, profile)? == next,
        "未能确认节点收藏，请刷新"
    );
    Ok(next)
}

pub(super) fn create(base: &str, name: &str) -> Result<Profile> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "请输入有效的用户名"
    );
    let agent = client();
    let users = profiles(&agent, base)?.context("当前服务未启用多用户模式")?;
    ensure!(!users.iter().any(|p| p.name == name), "该用户名已存在");
    let mut result = agent
        .post(format!("{base}/users"))
        .send_json(json!({"username":name}))?;
    ensure!(result.status().is_success(), "后端没有确认创建用户");
    let id: String = result.body_mut().with_config().limit(65536).read_json()?;
    profiles(&agent, base)?
        .unwrap_or_default()
        .into_iter()
        .find(|p| p.id == id && p.name == name)
        .context("创建后未找到新用户，请刷新")
}

/// 一次刷新只在已明确选定的用户下取文件与收藏。首次进入多用户模式时
/// 连空目录请求也不发，避免服务在默认用户下产生文件夹。
pub(super) fn listing(base: &str, selected: &str) -> Result<Listing> {
    let agent = client();
    let users = profiles(&agent, base)?;
    let profile = match &users {
        None => {
            ensure!(
                selected.is_empty(),
                "当前后端只支持默认用户，请切回默认目录"
            );
            Profile::default()
        }
        Some(list) => match list.iter().find(|p| p.id == selected) {
            Some(p) => p.clone(),
            None => {
                return Ok(Listing {
                    users,
                    profile: Profile::default(),
                    entries: vec![],
                    stars: Ok(HashSet::new()),
                });
            }
        },
    };
    let entries = entries(&agent, base, &profile)?;
    let stars = read_index(&agent, base, &profile).map(|index| favorites(index.as_ref()));
    Ok(Listing {
        users,
        profile,
        entries,
        stars,
    })
}

/// 收藏索引是原版维护的隐藏元数据。仅当确实不存在时才允许新建。
/// 解析失败时保留普通工作流入口，禁止空列表覆盖损坏或未知格式的索引。
fn read_index(agent: &Agent, base: &str, profile: &Profile) -> Result<Option<V>> {
    let url = endpoint(base, INDEX)?;
    let index = match read(agent, &url, profile) {
        Err(e)
            if matches!(
                e.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::StatusCode(404))
            ) =>
        {
            return Ok(None);
        }
        v => v?,
    };
    ensure!(
        index.is_object()
            && index
                .get("favorites")
                .is_none_or(|v| v.as_array().is_some_and(|a| a.iter().all(V::is_string))),
        "收藏索引格式无效"
    );
    Ok(Some(index))
}

fn favorites(index: Option<&V>) -> HashSet<String> {
    index
        .into_iter()
        .flat_map(|v| list(&v["favorites"]))
        .filter_map(|s| s.as_str()?.strip_prefix("workflows/"))
        .map(str::to_owned)
        .collect()
}
pub(super) fn bookmark(
    base: &str,
    profile: &Profile,
    name: &str,
    enabled: bool,
) -> Result<HashSet<String>> {
    ensure!(valid(name), "文件路径无效");
    let agent = client();
    verify(&agent, base, profile)?;
    let old = read_index(&agent, base, profile)?;
    // 以当前服务数据为准，仅增删本条。保留尚未列出的路径、顺序和未知扩展字段。
    let mut next = old.clone().unwrap_or_else(|| json!({}));
    if next.get("favorites").is_none() {
        next["favorites"] = json!([]);
    }
    let paths = next["favorites"].as_array_mut().unwrap();
    let path = json!(format!("workflows/{name}"));
    if paths.contains(&path) != enabled {
        if enabled {
            paths.push(path);
        } else {
            paths.retain(|s| s != &path);
        }
        write(base, INDEX, &next, old.as_ref(), profile)?;
    }
    Ok(favorites(Some(&next)))
}
