//! 只为本次编译建立索引。共享子图只索引一份定义，跨边界的输入值和
//! 启用状态仍按实例路径解析。文档编辑或撤销后不会引用旧图的节点。
use super::*;
use std::cell::OnceCell;
use std::collections::HashMap;

pub(super) struct Document<'a> {
    root: Scope<'a>,
    definitions: HashMap<&'a V, Scope<'a>>,
}

impl<'a> Document<'a> {
    pub(super) fn new(doc: &'a V) -> Self {
        let mut definitions = HashMap::new();
        for sub in subgraphs(doc) {
            definitions
                .entry(&sub["id"])
                .or_insert_with(|| Scope::new(sub));
        }
        Self {
            root: Scope::new(doc),
            definitions,
        }
    }

    pub(super) fn definition(&self, node: &V) -> Option<&'a V> {
        self.definitions.get(&node["type"]).map(|s| s.graph)
    }

    pub(super) fn scope(&self, path: &[&V]) -> &Scope<'a> {
        path.last()
            .and_then(|n| self.definitions.get(&n["type"]))
            .unwrap_or(&self.root)
    }
}

type Lookup<'a> = OnceCell<HashMap<&'a V, &'a V>>;

pub(super) struct Scope<'a> {
    pub(super) graph: &'a V,
    nodes: Lookup<'a>,
    links: Lookup<'a>,
    // API 路径中的 42 和 "42" 指向同一个名字。None 记录歧义，不能覆盖其中一个。
    paths: OnceCell<HashMap<String, Option<usize>>>,
}

impl<'a> Scope<'a> {
    fn new(graph: &'a V) -> Self {
        Self {
            graph,
            nodes: OnceCell::new(),
            links: OnceCell::new(),
            paths: OnceCell::new(),
        }
    }

    /// 原始边表的 ID 必须带类型比较。沿用顺序查找命中第一项的行为。
    /// 小图直接找，避免为很短的链或只读定位分配散列表。
    fn find(
        data: &'a [V],
        cache: &Lookup<'a>,
        id: &V,
        field: impl Fn(&'a V) -> &'a V,
    ) -> Option<&'a V> {
        if data.len() <= 32 {
            return data.iter().find(|row| field(row) == id);
        }
        cache
            .get_or_init(|| {
                let mut map = HashMap::with_capacity(data.len());
                for row in data {
                    map.entry(field(row)).or_insert(row);
                }
                map
            })
            .get(id)
            .copied()
    }

    pub(super) fn node(&self, id: &V) -> Option<&'a V> {
        Self::find(list(&self.graph["nodes"]), &self.nodes, id, |n| &n["id"])
    }

    pub(super) fn link(&self, id: &V) -> Option<&'a V> {
        Self::find(list(&self.graph["links"]), &self.links, id, |l| slot(l, 0))
    }

    fn path_index(&self) -> &HashMap<String, Option<usize>> {
        self.paths.get_or_init(|| {
            let nodes = list(&self.graph["nodes"]);
            let mut paths = HashMap::with_capacity(nodes.len());
            for (index, n) in nodes.iter().enumerate() {
                paths
                    .entry(key(&n["id"]))
                    .and_modify(|found| *found = None)
                    .or_insert(Some(index));
            }
            paths
        })
    }

    pub(super) fn resolve(&self, part: &str, id: &str) -> Result<&'a V> {
        let pos = self
            .path_index()
            .get(part)
            .with_context(|| format!("找不到节点 #{id}"))?
            .with_context(|| format!("实例 ID 冲突 #{id}"))?;
        Ok(&self.graph["nodes"][pos])
    }

    pub(super) fn position(&self, id: &str, port: usize) -> Option<usize> {
        let nodes = list(&self.graph["nodes"]);
        let has_port = |n: &V| list(&n["outputs"]).get(port).is_some();
        match self.path_index().get(id)? {
            Some(i) => has_port(&nodes[*i]).then_some(*i),
            None => nodes
                .iter()
                .position(|n| key(&n["id"]) == id && has_port(n)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> V {
        let mut nodes = Vec::new();
        let mut links = Vec::new();
        for id in 1..=65 {
            nodes.push(json!({"id":id, "type":"Source", "outputs":[{"type":"IMAGE"}]}));
            if id % 2 == 0 {
                links.push(json!({"id":id, "origin_id":id, "origin_slot":0, "target_id":100+id, "target_slot":0}));
            } else {
                links.push(json!([id, id, 0, 100 + id, 0, "IMAGE"]));
            }
            nodes.push(
                json!({"id":100+id, "type":"Target", "inputs":[{"name":"images","link":id}]}),
            );
        }
        json!({"nodes":nodes,"links":links})
    }

    #[test]
    fn graph_index_branches_match_full_and_reload() -> Result<()> {
        let mut doc = sample();
        let catalog = json!({"Source":{},"Target":{"output_node":true,"input":{"required":{"images":["IMAGE"]}}}});
        let full = compile(&doc, &catalog)?;
        for id in [1, 2, 32, 33, 64, 65] {
            let name = (100 + id).to_string();
            let branch = compile_outputs(&doc, &catalog, std::slice::from_ref(&name))?;
            assert_eq!(branch.as_object().unwrap().len(), 2);
            assert_eq!(branch[&name], full[&name]);
            assert_eq!(
                branch[&name]["inputs"]["images"],
                json!([id.to_string(), 0])
            );
        }
        // 与撤销和切换标签一致，第二次编译必须读取当前文档的连线。
        set_slot(&mut doc["links"][63], 1, json!(5));
        let edited = compile_outputs(&doc, &catalog, &["164".into()])?;
        assert_eq!(edited["164"]["inputs"]["images"], json!(["5", 0]));
        Ok(())
    }

    #[test]
    fn graph_index_id_types_duplicates_and_missing() {
        let mut g = sample();
        g["nodes"].as_array_mut().unwrap().extend([
            json!({"id":"1","type":"Other","outputs":[{},{}]}),
            json!({"id":1,"type":"Repeated"}),
        ]);
        g["links"]
            .as_array_mut()
            .unwrap()
            .extend([json!(["1", 2, 0, 5, 0]), json!([1, 3, 0, 8, 0])]);
        let scope = Scope::new(&g);
        assert_eq!(scope.node(&json!(1)).unwrap()["type"], "Source");
        assert_eq!(scope.node(&json!("1")).unwrap()["type"], "Other");
        assert_eq!(scope.link(&json!(1)).unwrap()[1], 1);
        assert_eq!(scope.link(&json!("1")).unwrap()[1], 2);
        assert!(scope.node(&json!(999)).is_none() && scope.link(&json!(999)).is_none());
        assert!(
            scope
                .resolve("1", "a:1")
                .unwrap_err()
                .to_string()
                .contains("冲突")
        );
        assert_eq!(scope.position("1", 0), Some(0));
        assert_eq!(scope.position("1", 1), Some(130));
    }

    #[test]
    fn graph_index_scope_is_per_definition_and_lazy() {
        let mut root = sample();
        let mut a = sample();
        a["id"] = json!("a");
        a["nodes"][0]["type"] = json!("Child");
        root["definitions"] = json!({"subgraphs":[a,{"id":"b","nodes":[],"links":[]}]});
        let doc = Document::new(&root);
        let host = json!({"id":87,"type":"a"});
        let second = json!({"id":88,"type":"a"});
        let child = doc.scope(&[&host]);
        assert_eq!(child.node(&json!(1)).unwrap()["type"], "Child");
        assert!(std::ptr::eq(child, doc.scope(&[&second])));
        assert!(child.links.get().is_none());
        assert!(doc.scope(&[]).nodes.get().is_none());
        assert_eq!(doc.scope(&[]).node(&json!(1)).unwrap()["type"], "Source");
        let empty = doc.scope(&[&json!({"type":"b"})]);
        assert!(empty.node(&json!(1)).is_none() && empty.nodes.get().is_none());
    }
}
