//! KJNodes 的命名引线没有显式边。复制来源时只给副本组改名，
//! 不能让原来的 GetNode 多出一个来源，也不能接管原来悬空的引用。
use super::*;

fn entry<'a>(node: &'a V, catalog: &V) -> Option<(&'a str, bool)> {
    let class = text(&node["type"]);
    if !matches!(class, "SetNode" | "GetNode") || !crate::prompt::virtual_node(class, catalog) {
        return None;
    }
    let name = text(&node["widgets_values"][0]);
    (!name.is_empty()).then_some((name, class == "SetNode"))
}

fn rename(node: &mut V, new: &str) -> Result<()> {
    // 旧文件有时只保留位置数组。沿用参数面板的字段顺序，不按值搜索插件字段。
    let old = text(&node["widgets_values"][0]).to_owned();
    if node["widgets_values_named"].is_object()
        && let Some(key) = crate::prompt::names(node, &V::Null).first()
        && let Some(value) = node["widgets_values_named"].get_mut(key)
    {
        ensure!(*value == old, "命名引线的具名值与位置值冲突，请先核对名称");
        *value = json!(new);
    }
    let prefix = if node["type"] == "SetNode" {
        "Set_"
    } else {
        "Get_"
    };
    if node["title"] == format!("{prefix}{old}") {
        node["title"] = json!(format!("{prefix}{new}"));
    }
    if node["properties"]["previousName"] == old {
        node["properties"]["previousName"] = json!(new);
    }
    node["widgets_values"][0] = json!(new);
    Ok(())
}

pub(super) fn groups<'a>(fragment: &'a V, catalog: &V) -> Result<HashMap<&'a str, bool>> {
    let mut incoming = HashMap::new();
    for node in list(&fragment["nodes"]) {
        if let Some((name, setter)) = entry(node, catalog) {
            let has_setter = incoming.entry(name).or_insert(false);
            ensure!(
                !setter || !*has_setter,
                "选区内存在重名 SetNode，请先核对名称"
            );
            *has_setter |= setter;
        }
    }
    Ok(incoming)
}

/// 只处理将要并入当前画布的节点。随实例复制的定义各有独立的命名空间。
pub(super) fn prepare(g: &V, fragment: &mut V, catalog: &V, mode: PasteMode) -> Result<()> {
    let incoming = groups(fragment, catalog)?;
    if incoming.is_empty() {
        return Ok(());
    }

    // 名称全部预留（含禁用节点），仅在查找独立 GetNode 的来源时按编译器规则跳过禁用项。
    let mut occupied = HashMap::new();
    for node in list(&g["nodes"]) {
        if let Some((name, setter)) = entry(node, catalog) {
            *occupied.entry(name).or_insert(0) += usize::from(setter && node["mode"] != 2);
        }
    }
    let mut changes = HashMap::new();
    for (&name, &setter) in &incoming {
        let Some(&sources) = occupied.get(name) else {
            continue;
        };
        if setter {
            // 先保留片段里的全部名称，避免“图”和“图_2”同时粘贴时串线。
            let next = (2usize..)
                .map(|i| format!("{name}_{i}"))
                .find(|s| !occupied.contains_key(s.as_str()) && !incoming.contains_key(s.as_str()))
                .context("命名引线编号耗尽")?;
            changes.insert(name.to_owned(), next);
        } else if sources > 0 {
            ensure!(
                sources == 1,
                "当前图中存在重名 SetNode，无法确定 GetNode 的来源"
            );
            ensure!(
                mode != PasteMode::Plain,
                "请一起复制同名的 SetNode，或按 Ctrl+Shift+V 使用当前图的同名来源"
            );
        }
    }
    if !changes.is_empty() {
        for node in fragment["nodes"].as_array_mut().context("无效选区")? {
            if let Some((name, _)) = entry(node, catalog)
                && let Some(new) = changes.get(name)
            {
                rename(node, new)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> V {
        json!({"nodes":[
            {"id":1, "type":"EmptyImage", "widgets_values":[64,64,1,0],
             "outputs":[{"type":"IMAGE", "links":[1]}]},
            {"id":2, "type":"SetNode", "inputs":[{"name":"IMAGE","type":"IMAGE","link":1}],
             "title":"Set_底图","properties":{"previousName":"底图","other":"底图"},
             "widgets_values":["底图"],"widgets_values_named":{"name":"底图"}},
            {"id":3, "type":"GetNode", "outputs":[{"type":"IMAGE", "links":[2]}],
             "title":"保留标题","widgets_values":["底图"],"widgets_values_named":{"Constant":"底图"}},
            {"id":4, "type":"PreviewImage", "inputs":[{"name":"images","type":"IMAGE","link":2}]}
        ],"links":[[1,1,0,2,0,"IMAGE"],[2,3,0,4,0,"IMAGE"]]})
    }

    #[test]
    fn clipboard_named_links_keep_both_output_sources() -> Result<()> {
        let doc = source();
        let catalog = json!({"EmptyImage":{},"PreviewImage":{"output_node":true}});
        let f = selection(&doc, None, &[0, 1, 2, 3])?;
        for data in [
            f.to_string(),
            exchange::extract(&exchange::html(&f)?).unwrap(),
        ] {
            let (out, ids, _) =
                paste_with_catalog(&doc, None, &data, None, &catalog, PasteMode::Plain)?;
            assert_eq!(ids, [4, 5, 6, 7]);
            verify_links(&out)?;
            assert_eq!(&list(&out["nodes"])[..4], list(&doc["nodes"]));
            let setter = &out["nodes"][5];
            assert_eq!(setter["widgets_values"][0], "底图_2");
            assert_eq!(setter["title"], "Set_底图_2");
            assert_eq!(
                setter["properties"],
                json!({"previousName":"底图_2","other":"底图"})
            );
            assert_eq!(setter["widgets_values_named"]["name"], "底图_2");
            assert_eq!(
                out["nodes"][6]["widgets_values_named"]["Constant"],
                "底图_2"
            );
            assert_eq!(out["nodes"][6]["title"], "保留标题");
            let api = crate::prompt::compile(&out, &catalog)?;
            assert_eq!(api["4"]["inputs"]["images"], json!(["1", 0]));
            assert_eq!(api["8"]["inputs"]["images"], json!(["5", 0]));
        }
        Ok(())
    }

    #[test]
    fn clipboard_named_links_reserve_orphans_and_incoming_names() -> Result<()> {
        let doc = json!({"nodes":[
            {"id":1,"type":"GetNode","widgets_values":["底图"]},
            {"id":2,"type":"SetNode","mode":2,"widgets_values":["底图_2"]}
        ],"links":[]});
        let fragment = json!({"format":"Better-CUI/1","nodes":[
            {"id":1,"type":"GetNode","widgets_values":["底图"]},
            {"id":2,"type":"SetNode","widgets_values":["底图_3"]},
            {"id":3,"type":"SetNode","widgets_values":["底图"]},
            {"id":4,"type":"GetNode","widgets_values":["底图"]}
        ],"links":[]});
        let (out, _) = paste_document(&doc, None, &fragment.to_string(), None)?;
        for i in [2, 4, 5] {
            assert_eq!(out["nodes"][i]["widgets_values"][0], "底图_4");
        }
        assert_eq!(out["nodes"][3]["widgets_values"][0], "底图_3");
        assert_eq!(out["nodes"][0], doc["nodes"][0]);
        let (again, _) = paste_document(&out, None, &fragment.to_string(), None)?;
        assert_eq!(again["nodes"][8]["widgets_values"][0], "底图_5");
        Ok(())
    }

    #[test]
    fn clipboard_named_links_avoid_implicit_external_rebinding() -> Result<()> {
        let mut doc = source();
        let fragment = selection(&doc, None, &[2, 3])?.to_string();
        assert!(
            paste_document(&doc, None, &fragment, None)
                .unwrap_err()
                .to_string()
                .contains("Ctrl+Shift+V")
        );
        let (out, _, _) =
            paste_with_catalog(&doc, None, &fragment, None, &V::Null, PasteMode::WithInputs)?;
        let api = crate::prompt::compile(
            &out,
            &json!({"EmptyImage":{},"PreviewImage":{"output_node":true}}),
        )?;
        assert_eq!(api["6"]["inputs"]["images"], json!(["1", 0]));
        insert(
            &mut doc,
            json!({"type":"SetNode","widgets_values":["底图"]}),
        )?;
        assert!(
            paste_with_catalog(&doc, None, &fragment, None, &V::Null, PasteMode::WithInputs)
                .is_err()
        );
        assert!(clone_node(&doc, None, 2, &V::Null, egui::Vec2::ZERO).is_err());
        let ambiguous = selection(&doc, None, &[1, 2, 4])?;
        assert!(paste_document(&doc, None, &ambiguous.to_string(), None).is_err());
        doc["nodes"][4]["mode"] = json!(2);
        let (out, i) = clone_node(&doc, None, 2, &V::Null, egui::Vec2::ZERO)?;
        assert_eq!(out["nodes"][i]["widgets_values"][0], "底图");
        let (out, i) = clone_node(&doc, None, 1, &V::Null, egui::Vec2::ZERO)?;
        assert_eq!(out["nodes"][i]["widgets_values"][0], "底图_2");
        assert!(out["nodes"][i]["inputs"][0]["link"].is_null());
        Ok(())
    }

    #[test]
    fn clipboard_named_links_registered_set_cannot_supply_virtual_get() -> Result<()> {
        let doc = source();
        let catalog = json!({"SetNode":{},"EmptyImage":{},"PreviewImage":{"output_node":true}});
        let data = selection(&doc, None, &[2, 3])?.to_string();
        let (out, _, _) = paste_with_catalog(&doc, None, &data, None, &catalog, PasteMode::Plain)?;
        assert_eq!(out["nodes"][4]["widgets_values"][0], "底图");
        let err = crate::prompt::compile(&out, &catalog).unwrap_err();
        assert!(format!("{err:#}").contains("后端已注册 SetNode"));
        Ok(())
    }

    #[test]
    fn clipboard_named_links_respect_scope_and_registered_classes() -> Result<()> {
        let mut doc = source();
        let data = selection(&doc, None, &[1, 2])?.to_string();
        let catalog = json!({"SetNode":{},"GetNode":{}});
        let (out, _, _) = paste_with_catalog(&doc, None, &data, None, &catalog, PasteMode::Plain)?;
        assert_eq!(out["nodes"][4]["widgets_values"][0], "底图");
        assert_eq!(out["nodes"][5]["widgets_values"][0], "底图");
        doc["definitions"] = json!({"subgraphs":[{"id":"sub","nodes":[],"links":[]}]});
        let (out, _) = paste_document(&doc, Some(0), &data, None)?;
        assert_eq!(
            graph(&out, Some(0))["nodes"][0]["widgets_values"][0],
            "底图"
        );
        let (again, _) = paste_document(&out, Some(0), &data, None)?;
        assert_eq!(
            graph(&again, Some(0))["nodes"][3]["widgets_values"][0],
            "底图_2"
        );
        assert_eq!(again["nodes"], doc["nodes"]);
        doc["nodes"][1]["widgets_values_named"]["name"] = json!("冲突");
        assert!(clone_node(&doc, None, 1, &V::Null, egui::Vec2::ZERO).is_err());
        Ok(())
    }
}
