//! 对分镜草稿做原子结构修改。先把已输入的文字与当前顺序合入临时 JSON，
//! 再增删或移动原文片段。结构校验全部通过才替换编辑器状态，工作流仍未写入。
use super::*;

pub(super) enum Change {
    InsertPanel,
    CopyPanel,
    DeletePanel,
    AddLine,
    DeleteLine(usize),
    MoveLine(usize, usize),
    AddRole(String),
    RenameRole(String),
    DeleteRole,
}

fn tokens(raw: &str) -> Result<BTreeMap<String, &RawValue>> {
    Ok(serde_json::from_str(raw)?)
}

/// 只改动指定数组。保留每个存活成员的完整原始字节，包括插件自定义字段、
/// 转义和数字精度。分隔符沿用本数组首个缩进，空数组允许直接插入。
fn array_edit(
    raw: &str,
    name: &str,
    edit: impl FnOnce(&mut Vec<String>) -> Result<()>,
) -> Result<String> {
    let fields = tokens(raw)?;
    let Some(token) = fields.get(name) else {
        // 唯一可省略的数组是 lines。第一次新增对白才写入此键。
        ensure!(name == "lines", "草稿缺少 {name}");
        let mut items = Vec::new();
        edit(&mut items)?;
        let prefix = raw.strip_suffix('}').context("分镜内容无效")?;
        return Ok(format!(r#"{prefix},"lines":[{}]}}"#, items.join(",")));
    };
    let array = token.get();
    let slices: Vec<&RawValue> = serde_json::from_str(array)?;
    let mut items: Vec<_> = slices.iter().map(|v| v.get().to_owned()).collect();
    edit(&mut items)?;
    let inside = &array[1..array.len() - 1];
    let indent = &inside[..inside.len() - inside.trim_start().len()];
    let tail = if slices.is_empty() {
        ""
    } else {
        &inside[inside.trim_end().len()..]
    };
    // 极长前导空白不能按成员数倍增。
    let separator = if indent.len() > 128 {
        ", ".into()
    } else {
        format!(",{indent}")
    };
    let joined = items.join(&separator);
    splice(raw, vec![(token, format!("[{indent}{joined}{tail}]"))])
}

/// 只修改有明确定义的名称引用。台词正文、描述和扩展字段中的同名字符串
/// 不是外键，全文替换会破坏用户文案。
fn mentions(data: &V, name: &str) -> bool {
    list(&data["panels"]).iter().any(|panel| {
        list(&panel["actors"]).iter().any(|actor| actor == name)
            || list(&panel["lines"])
                .iter()
                .any(|line| line["speaker"] == name)
    })
}

fn rename(raw: &str, actor: usize, name: &str) -> Result<String> {
    let old: V = serde_json::from_str(raw)?;
    let from = text(&old["characters"][actor]["name"]);
    ensure!(
        from == name || !mentions(&old, name),
        "新名称已被分镜引用，不能合并角色"
    );
    let mut next = old.clone();
    next["characters"][actor]["name"] = json!(name);
    for panel in next["panels"].as_array_mut().context("缺少分镜")? {
        if panel["actors"] == "none" {
            continue; // 无人物格没有角色引用，不能把哨兵当作角色名修改。
        }
        for item in panel["actors"].as_array_mut().context("缺少出场表")? {
            if item == from {
                *item = json!(name);
            }
        }
        if let Some(lines) = panel.get_mut("lines").and_then(V::as_array_mut) {
            for line in lines {
                if line["speaker"] == from {
                    line["speaker"] = json!(name);
                }
            }
        }
    }
    patch(raw, &old, &next)
}

impl Editor {
    pub(super) fn role_in_use(&self) -> bool {
        mentions(
            &self.data,
            text(&self.data["characters"][self.actor]["name"]),
        )
    }

    pub(super) fn restructure(&mut self, change: Change) -> Result<()> {
        use Change::*;
        if let AddRole(name) | RenameRole(name) = &change {
            ensure!(
                !name.trim().is_empty() && name.chars().count() <= 128,
                "新角色名需要 1–128 个字符"
            );
        }
        let raw = render(&self.base, &self.data, &self.order)?;
        ensure!(
            raw.len() <= MAX || matches!(change, DeletePanel | DeleteLine(_) | DeleteRole),
            "草稿超过 256 KiB，请缩短内容"
        );
        let mut selected = self.selected;
        let mut actor = self.actor;
        let mut reveal = None;
        let role_change = matches!(change, AddRole(_) | RenameRole(_) | DeleteRole);
        let body = match change {
            InsertPanel | CopyPanel => array_edit(&raw, "panels", |panels| {
                ensure!(panels.len() < 256, "最多 256 格分镜");
                let item = if matches!(change, CopyPanel) {
                    panels[selected].clone()
                } else {
                    r#"{"scene_en":"","composition":"","actors":[]}"#.to_owned()
                };
                reveal = Some(Reveal::Panel);
                selected += 1;
                panels.insert(selected, item);
                Ok(())
            })?,
            DeletePanel => array_edit(&raw, "panels", |panels| {
                ensure!(panels.len() > 1, "至少保留一格分镜");
                reveal = Some(Reveal::Panel);
                panels.remove(selected);
                selected = selected.min(panels.len() - 1);
                Ok(())
            })?,
            AddLine | DeleteLine(_) | MoveLine(_, _) => {
                let fields = tokens(&raw)?;
                let panels: Vec<&RawValue> = serde_json::from_str(fields["panels"].get())?;
                let panel = panels[selected];
                let updated = array_edit(panel.get(), "lines", |lines| {
                    match change {
                        AddLine => {
                            ensure!(lines.len() < 128, "每格最多 128 行对白");
                            reveal = Some(Reveal::Line(lines.len()));
                            lines.push(r#"{"speaker":"","text":""}"#.to_owned());
                        }
                        DeleteLine(i) => {
                            ensure!(i < lines.len(), "未找到该行对白");
                            lines.remove(i);
                        }
                        MoveLine(i, j) => {
                            ensure!(i < lines.len() && j < lines.len(), "对白位置无效");
                            reveal = Some(Reveal::Line(j));
                            lines.swap(i, j);
                        }
                        _ => unreachable!(),
                    }
                    Ok(())
                })?;
                splice(&raw, vec![(panel, updated)])?
            }
            AddRole(name) => array_edit(&raw, "characters", |roles| {
                ensure!(roles.len() < 128, "最多 128 个角色");
                actor = roles.len();
                roles.push(serde_json::to_string(
                    &json!({"name":name.trim(),"appearance":""}),
                )?);
                Ok(())
            })?,
            RenameRole(name) => rename(&raw, actor, name.trim())?,
            DeleteRole => array_edit(&raw, "characters", |roles| {
                ensure!(roles.len() > 1, "至少保留一个角色");
                ensure!(!self.role_in_use(), "请先移除所有出场和说话人引用");
                roles.remove(actor);
                actor = actor.min(roles.len() - 1);
                Ok(())
            })?,
        };
        ensure!(body.len() <= MAX, "修改后超过 256 KiB，请缩短内容");
        let mut next: V = serde_json::from_str(&body)?;
        check(&next)?;
        // base 保留刚刚拼接的原文字节。模式的格数和其它草稿字段一样在下次
        // render 时局部替换，不能为改一个数字而重新序列化整篇分镜。
        let count = list(&next["panels"]).len();
        self.palette
            .resize_mode(&mut next["layout"], self.order.len(), count);
        self.order = (0..count).collect();
        self.base = body;
        self.data = next;
        self.actor = actor;
        self.selected = selected;
        // 结构改变后数组下标可能属于另一格，输入框不能沿用原位置的撤销历史。
        // 独立的版式数字仍保留原草稿，即使此时用户还没有输入完整数字。
        self.generation += 1;
        self.error.clear();
        self.reveal = reveal;
        if role_change {
            self.role_name.clear();
        }
        self.confirm = false;
        Ok(())
    }
}
