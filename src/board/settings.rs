//! 扩展图库把搜索条件保存在选择列表之外。读取只生成本地草稿，
//! 不启动补全或搜索。未知选项不能当作空集合，因为空分级代表全部。
use super::{
    EXTENDED,
    filter::Filter,
    posts::{CATEGORIES, Query, RATINGS},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value as V;

pub(super) struct Settings {
    pub query: Query,
    pub categories: [bool; 5],
}

/// 兼容逗号分隔和 JSON 字符串数组，拒绝重复项、拼写错误和空片段。
fn flags<const N: usize>(raw: &str, names: [&str; N]) -> Result<[bool; N]> {
    ensure!(raw.len() <= 1024, "图库选项过长");
    let fields: Vec<String> = if raw.trim_start().starts_with('[') {
        serde_json::from_str(raw).context("图库选项数组无效")?
    } else if raw.is_empty() {
        vec![]
    } else {
        raw.split(',').map(str::to_owned).collect()
    };
    let mut enabled = [false; N];
    for field in fields {
        let i = names
            .iter()
            .position(|&name| name == field.trim())
            .context("图库含未知选项")?;
        ensure!(!enabled[i], "图库含重复选项");
        enabled[i] = true;
    }
    Ok(enabled)
}

fn encode<const N: usize>(old: &V, names: [&str; N], enabled: [bool; N]) -> V {
    let items: Vec<_> = names
        .into_iter()
        .zip(enabled)
        .filter_map(|(name, on)| on.then_some(name))
        .collect();
    V::String(
        if old
            .as_str()
            .unwrap_or_default()
            .trim_start()
            .starts_with('[')
        {
            serde_json::json!(items).to_string()
        } else {
            items.join(",")
        },
    )
}

pub(super) fn check_text(text: &str) -> Result<()> {
    ensure!(
        text.len() <= 8192 && !text.chars().any(char::is_control),
        "图库搜索词过长或含控制字符"
    );
    Ok(())
}

impl Settings {
    pub fn read(n: &V) -> Result<Self> {
        let v = &n["widgets_values"];
        ensure!(
            n["type"] == super::CLASS
                && super::names(n).is_some()
                && v[10] == ""
                && v[3].is_string()
                && v[1].is_u64()
                && v[2].is_u64(),
            "无法识别搜索控件布局"
        );
        if let Some(named) = n.get("widgets_values_named") {
            ensure!(
                named.as_object().is_some_and(|o| o.len() == EXTENDED.len())
                    && EXTENDED.iter().enumerate().all(|(i, &k)| named[k] == v[i]),
                "具名控件与列表不一致"
            );
        }
        let field = |i: usize| v[i].as_str().context("搜索控件格式错误");
        let source = match field(9)? {
            "danbooru" => "danbooru",
            "gelbooru" => "gelbooru",
            _ => anyhow::bail!("未知图库站点"),
        };
        let text = field(6)?;
        check_text(text)?;
        Ok(Self {
            query: Query {
                source,
                text: text.into(),
                ratings: flags(field(7)?, RATINGS)?,
                filter: Filter::read(&v[5]),
            },
            categories: flags(field(8)?, CATEGORIES)?,
        })
    }

    /// 保留未改字段的空白、顺序与序列化方式。筛选日期由选图器统一校验和写入。
    pub fn write(n: &mut V, q: &Query, categories: [bool; 5]) -> Result<bool> {
        let old = Self::read(n)?;
        check_text(&q.text)?;
        let v = &mut n["widgets_values"];
        if q.ratings != old.query.ratings {
            v[7] = encode(&v[7], RATINGS, q.ratings);
        }
        if categories != old.categories {
            v[8] = encode(&v[8], CATEGORIES, categories);
        }
        v[6] = V::String(q.text.clone());
        v[9] = V::String(q.source.into());
        Ok(old.query != *q || old.categories != categories)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn sample() -> V {
        let mut n = json!({"type":super::super::CLASS,"inputs":[{"name":"random_mode"}],
            "widgets_values":[true,1,42,"fixed","{}","{}","sky","sensitive, general","[\"artist\"]","gelbooru",""]});
        n["widgets_values_named"] = json!({});
        crate::prompt::sync_named(&mut n, &V::Null);
        n
    }
    #[test]
    fn settings_preserve_format_and_reject_unknowns() -> Result<()> {
        let mut n = sample();
        let original = n.clone();
        let mut s = Settings::read(&n)?;
        assert_eq!(s.query.ratings, [true, true, false, false]);
        assert_eq!(s.query.source, "gelbooru");
        assert!(!Settings::write(&mut n, &s.query, s.categories)?);
        assert_eq!(original, n);
        s.categories[4] = true;
        s.query.ratings = [true; 4];
        Settings::write(&mut n, &s.query, s.categories)?;
        assert_eq!(
            n["widgets_values"][7],
            "general,sensitive,questionable,explicit"
        );
        assert_eq!(n["widgets_values"][8], r#"["artist","meta"]"#);
        assert!(Settings::read(&n).is_err());
        n.as_object_mut().unwrap().remove("widgets_values_named");
        assert!(Settings::read(&n)?.categories[4]);
        for (i, v) in [
            (9, "https://invalid"),
            (8, "artist,artist"),
            (7, "general,"),
            (7, "unknown"),
            (7, "[1]"),
            (6, "bad\n"),
        ] {
            let mut damaged = n.clone();
            damaged["widgets_values"][i] = json!(v);
            assert!(Settings::read(&damaged).is_err());
        }
        Ok(())
    }
}
