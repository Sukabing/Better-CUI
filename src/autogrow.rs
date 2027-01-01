//! ComfyUI V3 的可增长输入在目录中是一项，在画布和 API 中是点分命名的多项。
//! 最少需要的输入、末尾空槽和最大数量都来自模板，不能发送不存在的父参数。
use crate::{graph::*, prompt};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::{HashMap, HashSet};

pub const TYPE: &str = "COMFY_AUTOGROW_V3";

struct Group {
    names: Vec<String>,
    kind: String,
    min: usize,
    required: bool,
}

impl Group {
    /// 两种模板只在命名上不同。与服务端一样，只有内层输入是 required 的
    /// 时候，前 min 项才是执行必需的。最少展示数量仍遵循模板。
    fn parse(key: &str, s: &V) -> Option<Self> {
        if s[0] != TYPE {
            return None;
        }
        let t = &s[1]["template"];
        let min = usize::try_from(t["min"].as_u64()?).ok()?;
        let names: Vec<String> = if let Some(prefix) = t["prefix"].as_str() {
            let max = t["max"].as_u64()?;
            if !(1..=100).contains(&max) {
                return None;
            }
            (0..max).map(|i| format!("{key}.{prefix}{i}")).collect()
        } else {
            list(&t["names"])
                .iter()
                .take(100)
                .map(|v| v.as_str().map(|name| format!("{key}.{name}")))
                .collect::<Option<_>>()?
        };
        if names.is_empty()
            || min > names.len()
            || names.iter().collect::<HashSet<_>>().len() != names.len()
        {
            return None;
        }
        let mut fields = prompt::fields(t);
        let (k, inner) = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        let kind = inner[0].as_str()?.to_owned();
        let required = t["input"]["required"].get(k).is_some();
        Some(Self {
            names,
            kind,
            min,
            required,
        })
    }
    fn initial(&self) -> usize {
        (self.min + 1).min(self.names.len())
    }
    fn port(&self, i: usize) -> V {
        json!({"name":self.names[i],"type":self.kind,"link":null})
    }
}

pub fn initial(key: &str, s: &V) -> Option<Vec<V>> {
    let g = Group::parse(key, s)?;
    Some((0..g.initial()).map(|i| g.port(i)).collect())
}

/// 恢复 API 图时尚未接线，必须先为模板中引用的最高序号预留槽位，
/// 再保留一个可拖入的空槽。按模板顺序插入，不能按 JSON 字段顺序拼接。
pub fn restore(node: &mut V, meta: &V, input: &V) {
    for (key, s) in prompt::fields(meta) {
        let Some(g) = Group::parse(key, s) else {
            continue;
        };
        let Some(last) = g.names.iter().rposition(|name| input.get(name).is_some()) else {
            continue;
        };
        let total = (last + 2).min(g.names.len());
        let Some(ports) = node["inputs"].as_array_mut() else {
            continue;
        };
        let Some(at) = ports
            .iter()
            .rposition(|p| p["name"] == g.names[g.initial() - 1])
        else {
            continue;
        };
        ports.splice(at + 1..at + 1, (g.initial()..total).map(|i| g.port(i)));
    }
}

/// 不参与输出的节点可以暂缺必填槽，但所有已提供的槽名都必须符合模板。
pub fn check(meta: &V, input: &V, id: &str, required: bool) -> Result<()> {
    for (k, s) in prompt::fields(meta).filter(|(_, s)| s[0] == TYPE) {
        let group =
            Group::parse(k, s).with_context(|| format!("#{id} 可增长输入 {k} 的模板无效"))?;
        if required && group.required {
            for name in &group.names[..group.min] {
                ensure!(input.get(name).is_some(), "#{id} 缺少输入 {name}");
            }
        }
        let prefix = format!("{k}.");
        for name in input.as_object().into_iter().flat_map(|o| o.keys()) {
            if name.starts_with(&prefix) {
                ensure!(
                    group.names.contains(name),
                    "#{id} 未声明的可增长输入 {name}"
                );
            }
        }
    }
    Ok(())
}

/// 仅在本次新增、移除连接的组内伸缩。旧文件缺少的空位可以补上，已存在的
/// 间隙保留；移除中间连线时后续端口依次前移，保留每个端口的额外属性。
fn adjust(n: &mut V, prior: &V, groups: &[Group], parked: &HashSet<usize>) -> Option<Vec<usize>> {
    let inputs = list(&n["inputs"]);
    let mut updated = Vec::new();
    let mut mapping = vec![0; inputs.len()];
    let mut i = 0;
    while i < inputs.len() {
        let Some(group) = groups.iter().find(|g| inputs[i]["name"] == g.names[0]) else {
            mapping[i] = updated.len();
            updated.push(inputs[i].clone());
            i += 1;
            continue;
        };
        let start = i;
        while i < inputs.len()
            && i - start < group.names.len()
            && inputs[i]["name"] == group.names[i - start]
        {
            i += 1;
        }
        // 如果一组字段前后夹有其它参数或命名不连续，不推测其插槽映射。
        if inputs[i..]
            .iter()
            .any(|p| group.names.iter().any(|s| p["name"] == *s))
        {
            return None;
        }
        let occupied = |j: usize| !inputs[j]["link"].is_null() || parked.contains(&j);
        // MiniMax 按相同的下标配对视频和伴音。两组独立压缩会令保留的
        // 视频套用另一条音轨。允许空洞，并给另一侧保留能直接接线的同号插槽。
        let partner = if n["type"] == crate::loop_video::REF {
            let first = &group.names[0];
            if first == "ref_videos.ref_video_0" {
                Some(crate::loop_video::TRACK)
            } else if first == "ref_video_audios.ref_video_audio_0" {
                Some(crate::loop_video::VIDEO)
            } else {
                None
            }
        } else {
            None
        };
        let paired_len = partner
            .and_then(|prefix| {
                inputs
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| occupied(*j))
                    .filter_map(|(_, p)| {
                        text(&p["name"])
                            .strip_prefix(prefix)?
                            .parse::<usize>()
                            .ok()?
                            .checked_add(1)
                    })
                    .filter(|&length| length <= group.names.len())
                    .max()
            })
            .unwrap_or(0);
        let base = updated.len();
        let mut keep = Vec::new();
        for j in start..i {
            let old = &prior["inputs"][j];
            let removed =
                old["name"] == inputs[j]["name"] && !old["link"].is_null() && !occupied(j);
            if !removed || partner.is_some() {
                keep.push(j);
            }
        }
        let len = keep
            .iter()
            .rposition(|&j| occupied(j))
            .map_or(0, |k| k + 2)
            .max(group.initial())
            .max(paired_len)
            .min(group.names.len());
        for k in 0..len {
            if let Some(&j) = keep.get(k) {
                mapping[j] = base + k;
                let mut item = inputs[j].clone();
                item["name"] = json!(group.names[k]);
                updated.push(item);
            } else {
                updated.push(group.port(k));
            }
        }
    }
    if inputs == updated {
        return None;
    }
    n["inputs"] = V::Array(updated);
    Some(mapping)
}

/// 批量改线期间旧端口号仍然有效。等最后一条边接好，再一起改普通边、
/// 悬空线和后续非动态插槽的终点号。链接 ID 不变，分线点路径保持原样。
pub fn after_links(g: &mut V, prior: &V, catalog: &V) {
    let mut changes = HashMap::new();
    let mut parked = HashMap::<String, HashSet<usize>>::new();
    for f in list(&g["floatingLinks"]) {
        if let Ok(i) = port(f, 4) {
            parked.entry(key(slot(f, 3))).or_default().insert(i);
        }
    }
    let empty = HashSet::new();
    for n in g["nodes"].as_array_mut().into_iter().flatten() {
        let meta = crate::controls::editor_meta(n, catalog);
        let groups: Vec<_> = prompt::fields(meta)
            .filter_map(|(k, s)| Group::parse(k, s))
            .collect();
        let switch = n["type"] == crate::impact::SWITCH;
        let stack = n["type"] == crate::extensions::COMBINER;
        if groups.is_empty() && !switch && !stack {
            continue;
        }
        let id = key(&n["id"]);
        let old = list(&prior["nodes"])
            .iter()
            .find(|p| p["id"] == n["id"])
            .unwrap_or(&V::Null);
        if !old.is_null() && old["inputs"] == n["inputs"] {
            continue;
        }
        let reserved = parked.get(&id).unwrap_or(&empty);
        let map = if stack {
            crate::models::stack::adjust(n, old, reserved)
        } else if switch {
            crate::impact::adjust(n, old, reserved)
        } else {
            adjust(n, old, &groups, reserved)
        };
        // 缩短时只跟随原先的自动高度，不覆盖用户手动拉高的尺寸。
        // 重新计算短名及空端口的 MatchType 必须晚于压缩，否则旧名称会跟着边前移。
        if branch::active(n) && branch::schema(meta) {
            let height = 18 + 20 * list(&n["inputs"]).len();
            if let Some(size) = n["size"].as_array_mut()
                && size.len() == 2
                && size[1].as_f64() == Some((18 + 20 * list(&old["inputs"]).len()) as f64)
            {
                size[1] = json!(height);
            }
            branch::refresh(n);
        }
        if let Some(map) = map {
            changes.insert(id, map);
        }
    }
    if changes.is_empty() {
        return;
    }
    for field in ["links", "floatingLinks"] {
        for l in g
            .get_mut(field)
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(map) = changes.get(&key(slot(l, 3)))
                && let Ok(i) = port(l, 4)
                && let Some(&j) = map.get(i)
                && i != j
            {
                set_slot(l, 4, json!(j));
            }
        }
    }
}
