use super::input::{Pair, Scan};
use arch_engine::{
    J, R,
    model::{site, type_only},
};
use serde_json::json;
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

type Edge = (String, String);
type Group = Vec<String>;
type Key = (String, String, String, String);

struct View {
    groups: Vec<Group>,
    component: Map<String, usize>,
    edges: Map<Edge, u64>,
    /// Links that can close a cycle, unlike type-only ones.
    runtime: Set<Edge>,
    issues: Map<Key, Vec<J>>,
}

impl View {
    // Compare paths, not extractor IDs. Normalize old paths to the new side once.
    fn new(scan: &Scan, renames: &Map<&str, &str>) -> R<Self> {
        let rename = |p: &str| renames.get(p).copied().unwrap_or(p).to_owned();
        let raw = &scan.graph;
        let groups = arch_visual::cyclic_components(raw)?;
        let mut paths = Map::new();
        for m in raw["modules"].as_array().unwrap() {
            paths.insert(
                m["id"].as_str().unwrap(),
                rename(m["path"].as_str().unwrap()),
            );
        }
        if paths.values().collect::<Set<_>>().len() != paths.len() {
            return Err("ambiguous module paths after rename".into());
        }
        let mut groups: Vec<Group> = groups
            .iter()
            .map(|g| {
                let mut list: Group = g.iter().map(|i| paths[i.as_str()].clone()).collect();
                list.sort();
                list
            })
            .collect();
        groups.sort();
        let mut component = Map::new();
        for (i, g) in groups.iter().enumerate() {
            for p in g {
                component.insert(p.clone(), i);
            }
        }
        let mut edges = Map::new();
        let mut runtime = Set::new();
        for e in raw["edges"].as_array().unwrap() {
            let from = paths[e["from"].as_str().unwrap()].clone();
            let to = paths[e["to"].as_str().unwrap()].clone();
            if !type_only(e) {
                runtime.insert((from.clone(), to.clone()));
            }
            edges
                .entry((from, to))
                .or_insert(site(e)["line"].as_u64().unwrap());
        }
        let mut issues = Map::<Key, Vec<J>>::new();
        for i in raw["unresolved"]["items"].as_array().into_iter().flatten() {
            if i["kind"] != "import" && i["kind"] != "path" && raw["unresolved"]["advisory"] != true
            {
                continue;
            }
            let file = rename(i["file"].as_str().ok_or("missing diagnostic file")?);
            // Ignore line shifts and keep multiplicity. Portable capture omits import text.
            let key = (
                file,
                i["kind"].to_string(),
                i["reason"].to_string(),
                i.get("target_id").unwrap_or(&i["path"]).to_string(),
            );
            issues.entry(key).or_default().push(i.clone());
        }
        Ok(Self {
            groups,
            component,
            edges,
            runtime,
            issues,
        })
    }

    fn new_issues(&self, other: &Self) -> Vec<&J> {
        self.issues
            .iter()
            .flat_map(|(k, list)| list.iter().skip(other.issues.get(k).map_or(0, Vec::len)))
            .collect()
    }

    /// Links absent from the other side, or present there only for types.
    fn beyond<'a>(&'a self, other: &Self) -> Vec<&'a Edge> {
        self.edges
            .keys()
            .filter(|e| {
                !other.edges.contains_key(*e)
                    || self.runtime.contains(*e) && !other.runtime.contains(*e)
            })
            .collect()
    }
}

fn edge_json((from, to): &Edge, line: u64) -> J {
    json!({"from":from,"to":to,"file":from,"line":line})
}

// Prefer a changed edge, then fall back to a stable starting point for
// existing debt. Each cyclic component is traversed once per revision.
fn witnesses(head: &View, preferred: &[&Edge], name: impl Fn(&String) -> String) -> Vec<J> {
    let mut next = Map::<&str, Vec<&Edge>>::new();
    for edge in &head.runtime {
        next.entry(&edge.0).or_default().push(edge);
    }
    let mut seen = Set::new();
    let mut result = Vec::new();
    for (edge, changed) in preferred
        .iter()
        .filter(|e| head.runtime.contains(**e))
        .map(|&e| (e, true))
        .chain(head.runtime.iter().map(|e| (e, false)))
    {
        let Some(group) = head.component.get(&edge.0) else {
            continue;
        };
        if head.component.get(&edge.1) != Some(group) || !seen.insert(*group) {
            continue;
        }
        let step_json = |e: &Edge| edge_json(&(name(&e.0), name(&e.1)), head.edges[e]);
        let mut chain = vec![step_json(edge)];
        let mut parent = Map::new();
        let mut queue = VecDeque::from([edge.1.as_str()]);
        while let Some(node) = queue.pop_front() {
            if node == edge.0 {
                break;
            }
            for &step in next.get(node).into_iter().flatten() {
                if step.1 != edge.1
                    && head.component.get(&step.1) == Some(group)
                    && let std::collections::btree_map::Entry::Vacant(slot) =
                        parent.entry(step.1.as_str())
                {
                    slot.insert(step);
                    queue.push_back(step.1.as_str());
                }
            }
        }
        let mut cursor = edge.0.as_str();
        while cursor != edge.1 {
            let step = parent[cursor];
            chain.push(step_json(step));
            cursor = &step.0;
        }
        chain[1..].reverse();
        let mut modules: Group = head.groups[*group].iter().map(&name).collect();
        modules.sort();
        result.push(json!({"modules":modules,"path":chain,"changed_edge":changed}));
    }
    result
}

pub(super) fn compare(pair: &Pair) -> R<J> {
    let (a, b) = (&pair.base, &pair.head);
    let renames = pair
        .files
        .iter()
        .filter_map(|(_, old, new)| old.as_deref().map(|p| (p, new.as_str())))
        .collect();
    let before = View::new(a, &renames)?;
    let after = View::new(b, &Map::new())?;
    // Keep evidence in its own revision's coordinate system.
    let original: Map<_, _> = renames.iter().map(|(old, new)| (*new, *old)).collect();
    let old_name = |path: &String| {
        original
            .get(path.as_str())
            .copied()
            .unwrap_or(path)
            .to_owned()
    };
    let files: Vec<_> = pair
        .files
        .iter()
        .map(|(s, old, path)| {
            let source = a.graph["fileModules"]
                .get(old.as_ref().unwrap_or(path))
                .is_some()
                || b.graph["fileModules"].get(path).is_some();
            json!({"status":s,"previous":old,"path":path,"module":source})
        })
        .collect();
    let (paths, issues): (Vec<_>, Vec<_>) = after
        .new_issues(&before)
        .into_iter()
        .partition(|i| i["kind"] == "path");
    let (resolved_paths, restored): (Vec<_>, Vec<_>) = before
        .new_issues(&after)
        .into_iter()
        .partition(|i| i["kind"] == "path");
    let mut new_edges = after.beyond(&before);
    let lost_edges = before.beyond(&after);
    let additions: Vec<_> = new_edges
        .iter()
        .filter(|e| !before.edges.contains_key(**e))
        .map(|&e| edge_json(e, after.edges[e]))
        .collect();
    let losses: Vec<_> = lost_edges
        .iter()
        .filter(|e| !after.edges.contains_key(**e))
        .map(|&e| edge_json(&(old_name(&e.0), old_name(&e.1)), before.edges[e]))
        .collect();
    let (left, right) = (&a.summary, &b.summary);
    let mut warnings = Vec::new();
    if left["profile"] != right["profile"] {
        warnings.push("different capture profiles")
    }
    if left["engine"] != right["engine"] {
        warnings.push("different analyzer builds")
    }
    if left["exclude_paths"] != right["exclude_paths"] {
        warnings.push("different excluded paths")
    }
    let same_profile = warnings.is_empty();
    if left["policy_id"] != right["policy_id"] {
        warnings.push("different policies")
    }
    for (field, message) in [
        ("forecast", "different forecasts"),
        ("catalog", "different catalogs"),
    ] {
        if left["settings"][field]["id"] != right["settings"][field]["id"] {
            warnings.push(message)
        }
    }
    let same_settings = warnings.is_empty();
    let complete = left["imports_complete"] == true && right["imports_complete"] == true;
    if !complete {
        warnings.push("incomplete import coverage")
    }
    if !issues.is_empty() {
        warnings.push("new unresolved imports")
    }
    if !paths.is_empty() {
        warnings.push("new unresolved qualified paths")
    }
    let truncated = [a, b]
        .iter()
        .any(|s| s.graph["unresolved"]["truncated"] == true);
    if truncated {
        warnings.push("truncated import diagnostics");
    }
    if [left, right].iter().any(|s| {
        s["score"]["coverage_bp"] != 10000 || s["score"]["drift_high_bp"].as_i64().is_none()
    }) {
        warnings.push("incomplete metric coverage");
    }
    let comparable = warnings.is_empty();
    let delta = comparable.then(|| {
        right["score"]["drift_high_bp"].as_i64().unwrap()
            - left["score"]["drift_high_bp"].as_i64().unwrap()
    });
    let mut added = Vec::new();
    let mut grown = Vec::new();
    let mut unchanged = Vec::new();
    let mut shrunk = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    let mut uncertain = Vec::new();
    let mut newly_observed = Vec::new();
    // Portable diagnostics identify each import. One that is still unresolved
    // cannot be the link that became visible.
    let identified = a.graph["unresolved"]["advisory"] == true;
    let formerly_opaque: Set<_> = before
        .issues
        .iter()
        .filter(|(k, list)| !identified || after.issues.get(k).map_or(0, Vec::len) < list.len())
        .map(|(k, _)| &k.0)
        .collect();
    // A module outside a base cycle may still have existed. Only file
    // additions, after rename matching, establish a new endpoint.
    let added_files: Set<_> = pair
        .files
        .iter()
        .filter(|(status, _, _)| status == "A")
        .map(|(_, _, path)| path)
        .collect();
    let mut obscured_edges = Vec::new();
    let mut revealed = Set::new();
    let mut new_internal = Set::new();
    for &edge @ (from, to) in &new_edges {
        let group = after
            .component
            .get(from)
            .filter(|i| after.component.get(to) == Some(*i) && after.runtime.contains(edge));
        if let Some(i) = group {
            new_internal.insert(*i);
        }
        if formerly_opaque.contains(from) || a.graph["unresolved"]["truncated"] == true {
            if !added_files.contains(from)
                && !added_files.contains(to)
                && !before.edges.contains_key(edge)
            {
                obscured_edges.push(edge_json(edge, after.edges[edge]));
            }
            if let Some(i) = group {
                revealed.insert(*i);
            }
        }
    }
    // In mixed groups, show a path through an addition before a link that
    // may simply have become visible. Prefer a cycle among new files.
    new_edges.sort_by_key(|(from, to)| {
        if after
            .component
            .get(from)
            .is_some_and(|i| revealed.contains(i))
            && added_files.contains(from)
        {
            u8::from(!added_files.contains(to))
        } else {
            2
        }
    });
    let references_known =
        right["imports_complete"] == true && issues.is_empty() && paths.is_empty();
    let can_confirm = same_profile && references_known && !truncated;
    for (i, group) in after.groups.iter().enumerate() {
        let old: Set<_> = group
            .iter()
            .filter_map(|p| before.component.get(p))
            .copied()
            .collect();
        if !same_profile {
            uncertain.push(group.clone());
            continue;
        }
        if revealed.contains(&i) && !group.iter().any(|p| added_files.contains(p)) {
            newly_observed.push(group);
        } else if old.is_empty() {
            added.push(group);
        } else if old.len() > 1 || group.iter().any(|p| !before.component.contains_key(p)) {
            grown.push(group);
        } else if new_internal.contains(&i) {
            changed.push(group);
        } else if before.groups[*old.first().unwrap()] == *group {
            unchanged.push(group);
        } else if can_confirm {
            shrunk.push(group);
        } else {
            uncertain.push(group.clone());
        }
    }
    for group in &before.groups {
        if group.iter().any(|p| after.component.contains_key(p)) {
            continue;
        }
        let mut paths: Group = group.iter().map(old_name).collect();
        paths.sort();
        if can_confirm {
            removed.push(paths)
        } else {
            uncertain.push(paths)
        }
    }
    let rules = |s: &J| {
        s["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["pass"] == false && r["exception"].is_null())
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect::<Set<_>>()
    };
    let new_rules: Vec<_> = if same_settings {
        rules(right).difference(&rules(left)).cloned().collect()
    } else {
        Vec::new()
    };
    let regression = same_profile
        && (!added.is_empty() || !grown.is_empty() || !changed.is_empty() || !new_rules.is_empty());
    let unchanged_inputs =
        same_settings && left["source_id"] == right["source_id"] && left["score"] == right["score"];
    let status = if regression {
        "regression"
    } else if (!comparable && !unchanged_inputs)
        || truncated
        || !newly_observed.is_empty()
        || right["score"]["hard"] == "unknown"
        || right["score"].is_null()
    {
        "indeterminate"
    } else {
        "clear"
    };
    let base_evidence = witnesses(&before, &lost_edges, old_name);
    let head_evidence = witnesses(&after, &new_edges, String::clone);
    let evidence: Vec<_> = head_evidence
        .iter()
        .filter(|w| same_profile && w["changed_edge"] == true)
        .map(|w| &w["path"])
        .collect();
    Ok(json!({
        "version":1,"status":status,"advisory":true,"pull_request":pair.pull,"unchanged_inputs":unchanged_inputs,
        "base":a.metadata(),"head":b.metadata(),"files":files,
        "score":{"comparable":comparable,"delta_bp":delta,"reasons":warnings},
        "cycles":{"added":added,"grown":grown,"removed":removed,"shrunk":shrunk,"changed":changed,
            "unchanged":unchanged,"uncertain":uncertain,"newly_observed":newly_observed,"witnesses":evidence,
            "evidence":{"base":base_evidence,"head":head_evidence}},
        "edges":{"added":additions,"newly_observed":obscured_edges,"removed":if can_confirm {&losses[..]} else {&[]},
            "uncertain":if can_confirm {&[]} else {&losses[..]}},
        "imports":{"added":issues,"no_longer_reported":restored},
        "qualified_paths":{"added":paths,"no_longer_reported":resolved_paths},
        "new_rule_failures":new_rules
    }))
}
