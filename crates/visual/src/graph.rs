//! Adaptateur du schéma Archify Code Analysis v1 (theshyfan et tt-a1i).
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Object = Map<String, Value>;
// Le schéma distingue l'absence d'une propriété de la valeur JSON null.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Document {
    #[serde(rename = "schema_version")]
    schema_version: u32,
    pub repository: Object,
    pub grouping: Grouping,
    pub excluded: Excluded,
    pub modules: Vec<Module>,
    #[serde(default, deserialize_with = "present")]
    file_modules: Option<BTreeMap<String, String>>,
    pub edges: Vec<Edge>,
    pub unresolved: Object,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Grouping {
    pub depth: u64,
    pub package_boundaries: bool,
    pub groups: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    java: Option<String>,
    #[serde(default, deserialize_with = "present")]
    typescript: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Excluded {
    pub roles: Vec<String>,
    pub files: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Module {
    pub id: String,
    pub label: String,
    pub path: String,
    pub files: u64,
    pub loc: u64,
    pub fan_in: usize,
    pub fan_out: usize,
    pub instability: Value,
    pub entry: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub weight: u64,
    pub kinds: BTreeMap<String, u64>,
    pub evidence: Vec<Object>,
}
impl Edge {
    /// Every import behind this link is erased before the program runs.
    fn type_only(&self) -> bool {
        self.kinds.get("typeOnly") == Some(&self.weight)
    }
}

fn validate_site(site: &Object) -> bool {
    let strings = |key: &str| site.get(key).is_some_and(Value::is_string);
    strings("file")
        && strings("to")
        && site
            .get("line")
            .and_then(Value::as_u64)
            .is_some_and(|n| n != 0)
        && site.iter().all(|(k, v)| match k.as_str() {
            "file" | "line" | "to" => true,
            "deferred" | "lazy" | "typeOnly" | "conditional" | "implicit" => {
                v.as_bool() == Some(true)
            }
            "contexts" => v.as_array().is_some_and(|a| {
                !a.is_empty()
                    && a.iter()
                        .filter_map(Value::as_str)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == a.len()
            }),
            _ => false,
        })
}

pub type Pair = (String, String);
pub struct Graph {
    pub doc: Document,
    pub ids: BTreeMap<String, usize>,
    pub pairs: BTreeMap<Pair, Vec<usize>>,
    incoming: Vec<Vec<usize>>,
    pub component: Vec<usize>,
    runtime: BTreeSet<(usize, usize)>,
    pub cycles: BTreeSet<String>,
}

impl Graph {
    pub fn parse(raw: &Value) -> Result<Self, String> {
        // Serde accepte également un tuple pour certaines structures, le schéma exige des objets.
        if !raw.is_object()
            || !raw["grouping"].is_object()
            || !raw["excluded"].is_object()
            || ["modules", "edges"].iter().any(|k| {
                !raw[*k]
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_object))
            })
        {
            return Err("Structure du graphe v1 invalide".into());
        }
        let doc = Document::deserialize(raw)
            .map_err(|e| format!("Graphe de modules v1 invalide · {e}"))?;
        if doc.schema_version != 1
            || doc.grouping.depth == 0
            || !matches!(
                doc.grouping.java.as_deref(),
                None | Some("build-modules" | "packages")
            )
            || !matches!(
                doc.grouping.typescript.as_deref(),
                None | Some("nested-source-roots-v1" | "nested-source-roots-v2")
            )
        {
            return Err("Version ou regroupement incompatible avec le graphe v1".into());
        }
        let n = doc.modules.len();
        let mut ids = BTreeMap::new();
        for (i, m) in doc.modules.iter().enumerate() {
            let valid_id = !m.id.is_empty()
                && m.id.bytes().enumerate().all(|(j, b)| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || (j > 0 && matches!(b, b'_' | b'-'))
                });
            if !valid_id || m.label.is_empty() || m.files == 0 || !(1..=3).contains(&m.entry.len())
            {
                return Err(format!("modules[{i}] invalide"));
            }
            if ids.insert(m.id.clone(), i).is_some() {
                return Err(format!("Module dupliqué · {}", m.id));
            }
        }
        if doc
            .file_modules
            .iter()
            .flat_map(|x| x.values())
            .any(|owner| !ids.contains_key(owner))
        {
            return Err("Propriétaire absent du graphe dans fileModules".into());
        }
        let mut incoming = vec![vec![]; n];
        let mut outgoing = vec![vec![]; n];
        let mut pairs = BTreeMap::<Pair, Vec<usize>>::new();
        // Type-only links count for degrees and impact but cannot close a cycle.
        let mut runtime = BTreeSet::new();
        let mut cycles = BTreeSet::new();
        for (i, e) in doc.edges.iter().enumerate() {
            let (Some(&u), Some(&v)) = (ids.get(&e.from), ids.get(&e.to)) else {
                return Err(format!("edges[{i}] · extrémité inconnue"));
            };
            if e.weight == 0
                || !e.kinds.keys().any(|k| k != "eager")
                || e.kinds.iter().any(|(k, &v)| k != "eager" && v == 0)
                || !(1..=5).contains(&e.evidence.len())
                || !e.evidence.iter().all(validate_site)
            {
                return Err(format!("edges[{i}] · poids, nature ou provenance invalide"));
            }
            if !e.type_only() {
                runtime.insert((u, v));
                if u == v {
                    cycles.insert(e.from.clone());
                }
            }
            let entries = pairs.entry((e.from.clone(), e.to.clone())).or_default();
            if entries.is_empty() && u != v {
                incoming[v].push(u);
                outgoing[u].push(v);
            }
            entries.push(i);
        }
        for (i, m) in doc.modules.iter().enumerate() {
            let (a, b) = (incoming[i].len(), outgoing[i].len());
            if (m.fan_in, m.fan_out) != (a, b) {
                return Err(format!("{} · fanIn/fanOut attendus {a}/{b}", m.id));
            }
            let ok = if a + b == 0 {
                m.instability.is_null()
            } else {
                m.instability.as_f64().is_some_and(|r| {
                    (0.0..=1.0).contains(&r)
                        && (r - b as f64 / (a + b) as f64).abs() <= 0.0050000001
                })
            };
            if !ok {
                return Err(format!("{} · instabilité incohérente", m.id));
            }
        }
        let mut forward = vec![vec![]; n];
        let mut backward = vec![vec![]; n];
        for &(u, v) in runtime.iter().filter(|(u, v)| u != v) {
            forward[u].push(v);
            backward[v].push(u);
        }
        let component = components(&forward, &backward);
        for &(u, v) in &runtime {
            if component[u] == component[v] {
                cycles.insert(doc.modules[u].id.clone());
            }
        }
        Ok(Self {
            doc,
            ids,
            pairs,
            incoming,
            component,
            runtime,
            cycles,
        })
    }

    /// Groups of modules in the same cycle, without the links that `skip` picks.
    pub fn cyclic_groups(&self, skip: impl Fn(&str, &str) -> bool) -> Vec<Vec<String>> {
        let id = |i: usize| self.doc.modules[i].id.as_str();
        let n = self.ids.len();
        let (mut forward, mut backward) = (vec![vec![]; n], vec![vec![]; n]);
        let mut cyclic = BTreeSet::new();
        let links = self.runtime.iter().filter(|(u, v)| !skip(id(*u), id(*v)));
        for &(u, v) in links.clone() {
            forward[u].push(v);
            backward[v].push(u);
        }
        let component = components(&forward, &backward);
        for &(u, v) in links {
            if component[u] == component[v] {
                cyclic.extend([u, v]);
            }
        }
        let mut groups = BTreeMap::<usize, Vec<String>>::new();
        for i in cyclic {
            groups
                .entry(component[i])
                .or_default()
                .push(id(i).to_owned());
        }
        let mut result: Vec<_> = groups.into_values().collect();
        result.iter_mut().for_each(|group| group.sort());
        result.sort();
        result
    }

    /// Whether this link takes part in a cycle.
    pub fn in_cycle(&self, (from, to): &Pair) -> bool {
        let (u, v) = (self.ids[from], self.ids[to]);
        self.component[u] == self.component[v] && self.runtime.contains(&(u, v))
    }

    pub fn module(&self, id: &str) -> &Module {
        &self.doc.modules[self.ids[id]]
    }

    /// Analyse sur le graphe entier, retour borné aux identifiants visibles.
    pub fn impact<'a>(&self, id: &str, visible: &'a BTreeSet<String>) -> (usize, Vec<&'a str>) {
        let start = self.ids[id];
        let mut stack = vec![start];
        let mut visited = vec![false; self.ids.len()];
        visited[start] = true;
        let mut count = 0;
        while let Some(i) = stack.pop() {
            for &j in &self.incoming[i] {
                if !visited[j] {
                    visited[j] = true;
                    count += 1;
                    stack.push(j);
                }
            }
        }
        (
            count,
            visible
                .iter()
                .filter(|v| v.as_str() != id && self.ids.get(*v).is_some_and(|&j| visited[j]))
                .map(String::as_str)
                .collect(),
        )
    }
}

/// Kosaraju itératif pour éviter la récursion sur les grandes chaînes.
fn components(out: &[Vec<usize>], inc: &[Vec<usize>]) -> Vec<usize> {
    let mut seen = vec![false; out.len()];
    let mut order = vec![];
    for root in 0..out.len() {
        if seen[root] {
            continue;
        }
        let mut stack = vec![(root, false)];
        while let Some((v, finished)) = stack.pop() {
            if finished {
                order.push(v);
            } else if !seen[v] {
                seen[v] = true;
                stack.push((v, true));
                stack.extend(out[v].iter().map(|&u| (u, false)));
            }
        }
    }
    let mut groups = vec![usize::MAX; out.len()];
    for root in order.into_iter().rev() {
        if groups[root] != usize::MAX {
            continue;
        }
        let mut stack = vec![root];
        while let Some(v) = stack.pop() {
            if groups[v] == usize::MAX {
                groups[v] = root;
                stack.extend(&inc[v]);
            }
        }
    }
    groups
}
