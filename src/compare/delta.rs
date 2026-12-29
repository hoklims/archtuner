use super::{
    input::{Pair, Scan},
    nesting::Links,
};
use arch_capture::{cargo_folders, portable, read_with_cargo};
use arch_engine::{
    J, R, boundaries,
    model::{Boundary, site, type_only},
};
use serde_json::json;
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

type Edge = (String, String);
type Group = Vec<String>;
type Key = (String, String, String, String);
/// Imports by file and identity.
type Imports = Map<(String, String), Vec<J>>;

fn imports(items: &J) -> R<Imports> {
    let mut list = Imports::new();
    for i in items.as_array().into_iter().flatten() {
        let id = i["id"].as_str().ok_or("missing import identity")?;
        let file = i["file"].as_str().ok_or("missing import file")?;
        let key = (file.to_owned(), id.to_owned());
        list.entry(key).or_default().push(i.clone());
    }
    Ok(list)
}

/// Those that the other side does not have.
fn beyond<'a>(imports: &'a Imports, other: &'a Imports) -> impl Iterator<Item = &'a J> {
    let known = |k| other.get(k).map_or(0, Vec::len);
    let new = imports.iter();
    new.flat_map(move |(k, list)| list.iter().skip(known(k)))
}

/// How a file takes a name that a module above only passes on.
struct Passed {
    through: String,
    /// Whether the name is certain. If not, the cycle may not be there.
    sure: bool,
}

/// The cycles of one side, without those that stay inside a Rust module.
struct Cycles {
    groups: Vec<Group>,
    component: Map<String, usize>,
    /// The links that can close them.
    closing: Set<Edge>,
    links: Links,
}

impl Cycles {
    /// `all` are those of the graph, inside modules or not. Nothing when they are too
    /// dense to be told apart.
    fn new(closing: Set<Edge>, holders: &Map<String, String>, all: &[Group]) -> Option<Self> {
        let mut cycles = Self {
            links: Links::new(closing.iter(), holders),
            groups: all.to_vec(),
            component: Map::new(),
            closing,
        };
        if !holders.is_empty() {
            for link in cycles.links.leave_out_inner()? {
                cycles.closing.remove(&link);
            }
            cycles.groups = cycles.links.groups();
        }
        for (i, group) in cycles.groups.iter().enumerate() {
            let files = group.iter().cloned();
            cycles.component.extend(files.map(|file| (file, i)));
        }
        Some(cycles)
    }

    /// The group of a link that can close a cycle.
    fn group(&self, link: &Edge) -> Option<usize> {
        let group = self.component.get(&link.0).copied()?;
        let inside = self.component.get(&link.1) == Some(&group);
        (inside && self.closing.contains(link)).then_some(group)
    }
}

struct View {
    cycles: Cycles,
    /// The same with the names that a module above may pass on, when there are some.
    possible: Option<Cycles>,
    edges: Map<Edge, u64>,
    /// Links that can close a cycle, unlike type-only ones.
    runtime: Set<Edge>,
    /// Uses of a name that a module above only passes on, from the file that defines it.
    /// The graph shows two links instead, through that module.
    passed: Map<Edge, Passed>,
    /// Modules that are only in cycles inside a Rust module.
    nested: usize,
    /// Links made only of method calls, and calls without a known target by file.
    called: Set<Edge>,
    unknown_calls: Set<String>,
    issues: Map<Key, Vec<J>>,
    /// Files with a wildcard import that leads nowhere known. It can hide any link.
    wildcards: Set<String>,
    /// Imports that can lead anywhere, by file and identity, without following
    /// renames. Absent when the scan does not list them all.
    open: Option<Imports>,
    /// The same for imports of types only, which cannot close a cycle.
    types: Imports,
    /// The links that break each rule, where the files are on this side.
    forbidden: Set<(usize, Edge)>,
    rules: boundaries::Reading,
}

impl View {
    // Compare paths, not extractor IDs. Normalize old paths to the new side once.
    // Without `apart`, the cycles inside a Rust module count like the others. With it,
    // nothing when they are too dense, or names too numerous, to be told apart.
    fn new(
        scan: &Scan,
        renames: &Map<&str, &str>,
        rules: &[Boundary],
        apart: bool,
    ) -> R<Option<Self>> {
        if apart && too_many_names(scan) {
            return Ok(None);
        }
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
        let mut edges = Map::new();
        let mut runtime = Set::new();
        let mut called = Set::new();
        for e in raw["edges"].as_array().unwrap() {
            let from = paths[e["from"].as_str().unwrap()].clone();
            let to = paths[e["to"].as_str().unwrap()].clone();
            if !type_only(e) {
                runtime.insert((from.clone(), to.clone()));
            }
            let kinds = e["kinds"].as_object().into_iter().flatten();
            if kinds.clone().next().is_some()
                && kinds
                    .into_iter()
                    .all(|(kind, _)| matches!(kind.as_str(), "method" | "factory"))
            {
                called.insert((from.clone(), to.clone()));
            }
            edges
                .entry((from, to))
                .or_insert(site(e)["line"].as_u64().unwrap());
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
        let facts = |key: &str| {
            let facts = scan.coverage[key].as_object().filter(|_| apart);
            facts.into_iter().flatten()
        };
        let holders = facts("module_holders");
        let holders =
            holders.filter_map(|(file, above)| Some((rename(file), rename(above.as_str()?))));
        let holders: Map<_, _> = holders.collect();
        let mut passed = Map::new();
        for (from, names) in facts("passed_names") {
            for (to, way) in names.as_object().into_iter().flatten() {
                let link = (rename(from), rename(to));
                if !runtime.contains(&link) {
                    let through = rename(way["through"].as_str().unwrap_or(from));
                    let sure = way["sure"] == true;
                    passed.insert(link, Passed { through, sure });
                }
            }
        }
        let with = |certain: bool| {
            let names = passed.iter().filter(|(_, way)| way.sure || !certain);
            let names = names.map(|(link, _)| link);
            let closing = runtime.iter().chain(names).cloned().collect();
            Cycles::new(closing, &holders, &groups)
        };
        let Some(cycles) = with(true) else {
            return Ok(None);
        };
        let words = passed.values().any(|way| !way.sure);
        let possible = words.then(|| with(false));
        if matches!(possible, Some(None)) {
            return Ok(None);
        }
        let possible = possible.flatten();
        let kept = |file: &&String| cycles.component.contains_key(*file);
        let nested = groups.iter().flatten().filter(|file| !kept(file)).count();
        let mut issues = Map::<Key, Vec<J>>::new();
        let mut wildcards = Set::new();
        for i in raw["unresolved"]["items"].as_array().into_iter().flatten() {
            if i["kind"] != "import" && i["kind"] != "path" && raw["unresolved"]["advisory"] != true
            {
                continue;
            }
            let file = rename(i["file"].as_str().ok_or("missing diagnostic file")?);
            if i["wildcard"] == true {
                wildcards.insert(file.clone());
            }
            // Ignore line shifts and keep multiplicity. Portable capture omits import text.
            let key = (
                file,
                i["kind"].to_string(),
                i["reason"].to_string(),
                i.get("target_id").unwrap_or(&i["path"]).to_string(),
            );
            issues.entry(key).or_default().push(i.clone());
        }
        let list = &scan.coverage["open_imports"];
        let listed = list["items"].is_array() && list["truncated"] == false;
        let open = listed.then(|| imports(&list["items"])).transpose()?;
        let calls = scan.coverage["rust"]["unknown_calls"].as_object();
        let calls = calls.into_iter().flatten().map(|(file, _)| rename(file));
        let rules = boundaries::read(rules, raw);
        let broken = rules.links.keys();
        let forbidden = broken.map(|(rule, from, to)| (*rule, (rename(from), rename(to))));
        Ok(Some(Self {
            unknown_calls: calls.collect(),
            passed,
            cycles,
            possible,
            nested,
            called,
            wildcards,
            types: imports(&list["types"]["items"])?,
            forbidden: forbidden.collect(),
            rules,
            open,
            edges,
            runtime,
            issues,
        }))
    }

    /// The links of the graph behind this one, which can be a name passed on.
    fn steps(&self, link: &Edge) -> Vec<Edge> {
        let Some(way) = self.passed.get(link) else {
            return vec![link.clone()];
        };
        let mut before = Map::<&str, &Edge>::new();
        let mut queue = VecDeque::from([way.through.as_str()]);
        while let Some(file) = queue.pop_front().filter(|file| *file != link.1) {
            for step in self.runtime.range((file.to_owned(), String::new())..) {
                if step.0 != file {
                    break;
                }
                if step.1 != way.through && !before.contains_key(step.1.as_str()) {
                    before.insert(&step.1, step);
                    queue.push_back(&step.1);
                }
            }
        }
        let back = std::iter::successors(before.get(link.1.as_str()), |step| {
            before.get(step.0.as_str())
        });
        let mut steps: Vec<_> = back.map(|step| (*step).clone()).collect();
        steps.push((link.0.clone(), way.through.clone()));
        steps.reverse();
        steps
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

/// Why this change could close a cycle that the graph does not show. A hidden
/// link can only start at an import that leads anywhere, so a new cycle needs
/// such an import to change or a new link to reach one.
fn doubts(pair: &Pair, before: &View, after: &View) -> Vec<J> {
    let (Some(old), Some(open)) = (&before.open, &after.open) else {
        return vec![json!({"reason":"open_imports_not_listed","file":null,"line":null})];
    };
    let place = |i: &J| json!({"file":i["file"],"line":i["line"]});
    let order = |i: &&J| (i["file"].as_str().map(str::to_owned), i["line"].as_u64());
    let mut out = Vec::new();
    let mut changed: Vec<_> = beyond(open, old).collect();
    changed.sort_by_key(order);
    for i in changed {
        out.push(json!({"reason":"open_import_changed","file":i["file"],"line":i["line"],"detail":i["reason"]}));
    }
    let mut items: Vec<_> = open.values().flatten().collect();
    items.sort_by_key(order);
    let mut previous = Map::<&str, Vec<&str>>::new();
    for (from, to) in &after.runtime {
        previous.entry(to).or_default().push(from);
    }
    // Every import of the Rust projects leads to a known place, so that they hide no new
    // cycle, whatever the base could not resolve.
    let [old_rust, rust] = [&pair.base, &pair.head].map(|scan| &scan.coverage["rust"]);
    let whole = rust["imports_complete"] == true;
    // The nearest open import that each file leads to, or a path of Rust without a
    // known target, which could lead anywhere as well.
    let mut reached = Map::<&str, &J>::new();
    let paths = after.issues.values().flatten();
    let paths = paths.filter(|i| whole && i["kind"] == "path");
    let mut queue: VecDeque<_> = items
        .iter()
        .copied()
        .chain(paths)
        .map(|i| (i["file"].as_str().unwrap(), i))
        .collect();
    while let Some((file, item)) = queue.pop_front() {
        if reached.contains_key(file) {
            continue;
        }
        reached.insert(file, item);
        queue.extend(previous.get(file).into_iter().flatten().map(|f| (*f, item)));
    }
    // Under its new path, a moved file can become the target of an open import.
    let renames = pair.files.iter().filter(|(_, old, _)| old.is_some());
    let moved: Set<_> = renames.map(|(_, _, path)| path).collect();
    for edge in &after.runtime {
        if before.runtime.contains(edge) && !moved.contains(&edge.0) {
            continue;
        }
        if let Some(i) = reached.get(edge.1.as_str()) {
            out.push(
                json!({"reason":"new_link_reaches_open_import","file":i["file"],"line":i["line"],
                "detail":i["reason"],"link":edge_json(edge, after.edges[edge])}),
            );
        }
    }
    let coverage = &pair.head.coverage;
    let tests = [coverage, &pair.base.coverage].map(|c| c["test_files"].as_array());
    let tests: [Set<_>; 2] =
        tests.map(|list| list.into_iter().flatten().filter_map(J::as_str).collect());
    let [tests, old_tests] = tests;
    let read = |scan: &Scan, path: &str| scan.graph["fileModules"].get(path).is_some();
    // Only these tests can lead from the program back to it.
    let entered = coverage["open_imports"]["tests"].as_array();
    let mut names = Map::new();
    for i in &items {
        if let Some(asked) = i["asked"].as_str() {
            names.entry(asked).or_insert(*i);
        }
    }
    let folders = [&pair.base, &pair.head].map(|scan| cargo_folders(&scan.coverage));
    for (status, _, path) in &pair.files {
        // Without its `Cargo.toml`, a file that remains is read like other languages.
        let cargo = |path: &str| {
            read_with_cargo(&folders[1], path)
                || status == "D" && read_with_cargo(&folders[0], path)
        };
        // A new version of a package changes nothing there.
        let manifest = path.strip_suffix("Cargo.toml").is_some_and(|folder| {
            cargo(&format!("{folder}a.rs")) && old_rust["manifests"] != rust["manifests"]
        });
        if whole && (manifest || cargo(path)) {
            continue;
        }
        if manifest || cargo(path) {
            out.push(
                json!({"reason":"language_without_open_imports","file":path,"line":null,
                "detail":"unresolved_rust_imports"}),
            );
            continue;
        }
        let asked = portable::asked_id(path);
        let named = asked.and_then(|id| names.get(id.as_str()));
        let (reason, open) = match portable::script(path) {
            Some(false) => ("language_without_open_imports", J::Null),
            // Another file can now answer in the place of a deleted one.
            Some(true) if status == "D" => match named {
                Some(i) if !read(&pair.base, path) && !old_tests.contains(path.as_str()) => {
                    ("unread_file_changed", place(i))
                }
                _ => continue,
            },
            Some(true) if !read(&pair.head, path) => {
                let open = if tests.contains(path.as_str()) {
                    let entry = entered.into_iter().flatten().find(|t| t["file"] == *path);
                    entry.map(|t| place(&t["open"]))
                } else {
                    named.or(items.first()).map(|i| place(i))
                };
                let Some(open) = open else { continue };
                ("unread_file_changed", open)
            }
            // A loader could make code of a file of any other kind.
            None if status != "D" => match named {
                Some(i) => ("unread_file_changed", place(i)),
                None => continue,
            },
            _ => continue,
        };
        let mut doubt = json!({"reason":reason,"file":path,"line":null});
        if !open.is_null() {
            doubt["open"] = open;
        }
        out.push(doubt);
    }
    for rule in pair.head.summary["rules"].as_array().into_iter().flatten() {
        if rule["pass"].is_null() {
            out.push(json!({"reason":"hard_rule_not_decided","file":null,"line":null,"detail":rule["id"]}));
        }
    }
    out
}

/// Why a rule of `forbid_links` could be broken without a link that shows it.
fn rule_doubts<'a>(
    pair: &Pair,
    rules: &[Boundary],
    newly_visible: &[J],
    lost: impl Iterator<Item = &'a J>,
    [old_types, types]: [&Imports; 2],
) -> Vec<J> {
    let mut out = Vec::new();
    for link in newly_visible {
        let mut doubt = link.clone();
        doubt["reason"] = json!("forbidden_link_newly_visible");
        out.push(doubt);
    }
    let kept = |old: &Boundary| rules.iter().any(|r| r.same(old));
    let before = boundaries::recorded(&pair.base.summary);
    for rule in before.iter().filter(|old| !kept(old)) {
        out.push(
            json!({"reason":"rule_removed","file":null,"line":null,"rule":rule.name(),
            "detail":rule.reason}),
        );
    }
    for rule in lost {
        out.push(
            json!({"reason":"rule_without_effect","file":null,"line":null,
            "rule":rule["rule"],"empty":rule["empty"]}),
        );
    }
    let mut new: Vec<_> = beyond(types, old_types).collect();
    new.sort_by_key(|i| (i["file"].as_str(), i["line"].as_u64()));
    for i in new {
        if let Some(rule) = rules.iter().find(|r| r.reached_by(i)) {
            out.push(
                json!({"reason":"type_import_in_rule","file":i["file"],"line":i["line"],
                "rule":rule.name(),"detail":i["reason"]}),
            );
        }
    }
    let coverage = &pair.head.coverage;
    if coverage["open_imports"]["types"]["truncated"] == true && !rules.is_empty() {
        out.push(json!({"reason":"open_imports_not_listed","file":null,"line":null}));
    }
    let tests = coverage["test_files"].as_array();
    let tests: Set<_> = tests.into_iter().flatten().filter_map(J::as_str).collect();
    for (status, _, path) in &pair.files {
        let read = pair.head.graph["fileModules"].get(path).is_some();
        let test = tests.contains(path.as_str()) || portable::test_file(path);
        if status == "D" || read || test || !portable::holds_code(path) {
            continue;
        }
        if let Some(rule) = rules.iter().find(|r| r.watches(path)) {
            out.push(
                json!({"reason":"unread_file_in_rule","file":path,"line":null,"rule":rule.name()}),
            );
        }
    }
    out
}

fn edge_json((from, to): &Edge, line: u64) -> J {
    json!({"from":from,"to":to,"file":from,"line":line})
}

// Prefer a changed edge, then fall back to a stable starting point for
// existing debt. Each cyclic component is traversed once per revision.
fn witnesses(
    head: &View,
    cycles: &Cycles,
    preferred: &[&Edge],
    name: impl Fn(&String) -> String,
) -> Vec<J> {
    let mut seen = Set::new();
    let mut result = Vec::new();
    let preferred = preferred.iter().map(|&edge| (edge, true));
    for (edge, changed) in preferred.chain(cycles.closing.iter().map(|e| (e, false))) {
        let Some(group) = cycles.group(edge).filter(|group| !seen.contains(group)) else {
            continue;
        };
        let Some(files) = cycles.links.around(edge) else {
            continue;
        };
        seen.insert(group);
        let mut chain = vec![edge.clone()];
        chain.extend(
            files
                .windows(2)
                .map(|step| (step[0].to_owned(), step[1].to_owned())),
        );
        let chain = chain.iter().flat_map(|link| head.steps(link));
        let chain = chain.map(|e| edge_json(&(name(&e.0), name(&e.1)), head.edges[&e]));
        let chain: Vec<_> = chain.collect();
        let mut modules: Group = cycles.groups[group].iter().map(&name).collect();
        modules.sort();
        result.push(json!({"modules":modules,"path":chain,"changed_edge":changed}));
    }
    result
}

/// The cycles that this change makes, extends or changes, if words that suggest a name
/// passed on do use it. The certain links alone do not show them.
fn possible_groups(
    before: &View,
    after: &View,
    cycles: &Cycles,
    new_edges: &[&Edge],
) -> Vec<Group> {
    let old = before.possible.as_ref().unwrap_or(&before.cycles);
    let words = after.passed.iter().filter(|(_, way)| !way.sure);
    let words: Vec<_> = words.map(|(edge, _)| edge).collect();
    let group = |edge: &&Edge| cycles.group(edge);
    let depends: Set<_> = words.iter().filter_map(group).collect();
    let fresh = words
        .iter()
        .chain(new_edges)
        .filter(|edge| !before.edges.contains_key(**edge) && !before.passed.contains_key(**edge));
    let fresh: Set<_> = fresh.filter_map(group).collect();
    let groups = cycles.groups.iter().enumerate();
    let groups = groups.filter(|(i, group)| {
        let known: Set<_> = group.iter().map(|file| old.component.get(file)).collect();
        depends.contains(i) && (known.len() > 1 || known.contains(&None) || fresh.contains(i))
    });
    groups.map(|(_, group)| group.clone()).collect()
}

/// Whether a scan could not follow all the names that its Rust modules pass on.
fn too_many_names(scan: &Scan) -> bool {
    let holders = scan.coverage.get("module_holders");
    holders.is_some_and(J::is_null)
}

pub(super) fn compare(pair: &Pair) -> R<J> {
    let (a, b) = (&pair.base, &pair.head);
    let renames = pair
        .files
        .iter()
        .filter_map(|(_, old, new)| old.as_deref().map(|p| (p, new.as_str())))
        .collect();
    // Each side is judged by its own rules. Other settings before are a doubt.
    let own = boundaries::recorded(&a.summary);
    let bans = boundaries::recorded(&b.summary);
    let views = |apart: bool| -> R<Option<_>> {
        let before = View::new(a, &renames, &own, apart)?;
        let after = View::new(b, &Map::new(), &bans, apart)?;
        Ok(before.zip(after))
    };
    // Both sides are read alike, or an old cycle would look like a new one.
    let views = match views(true)? {
        None => views(false)?,
        views => views,
    };
    let (before, after) = views.ok_or("cycles too dense to compare")?;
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
    // The same file read with its `Cargo.toml` on one side only has other links.
    let folders = [a, b].map(|scan| cargo_folders(&scan.coverage));
    let reread = b.files.keys().any(|path| {
        let old = old_name(path);
        a.files.contains_key(&old)
            && read_with_cargo(&folders[0], &old) != read_with_cargo(&folders[1], path)
    });
    if reread {
        warnings.push("different readings of Rust")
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
    // This profile never lists every import. What the change can hide decides.
    let local = same_settings
        && [left, right]
            .iter()
            .all(|s| s["profile"] == "portable-static-v1");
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
    if [a, b].into_iter().any(too_many_names) {
        warnings.push("too many Rust names to follow");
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
    let place = |i: &J| [&i["file"], &i["line"], &i["reason"]].map(J::to_string);
    let listed = before.open.as_ref().filter(|_| local);
    let listed: Option<Set<_>> = listed.map(|open| {
        let open = open.values().flatten().filter(|i| i["borrowed"] != true);
        open.map(place).collect()
    });
    // Nor can a style or a package, which the list of open imports leaves out,
    // or marks when only another package of the repository declares it.
    let outside = |i: &J| {
        let script = portable::script(i["file"].as_str().unwrap_or(""));
        script == Some(true)
            && listed
                .as_ref()
                .is_some_and(|open| !open.contains(&place(i)))
    };
    let formerly_opaque: Set<_> = before
        .issues
        .iter()
        .filter(|(k, list)| !identified || after.issues.get(k).map_or(0, Vec::len) < list.len())
        .filter(|(_, list)| !list.iter().all(outside))
        .map(|(k, _)| &k.0)
        .chain(&before.wildcards)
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
    let mut obscured = Set::new();
    let mut revealed = Set::new();
    let mut new_internal = Set::new();
    let digest = |scan: &Scan, path: &String| scan.files.get(path).cloned();
    // A name that is now passed on is a new use of its file, without a new link. One
    // that was already possible may have been there.
    let was = |edge: &Edge| before.passed.get(edge).map(|way| way.sure);
    let passed = after.passed.iter().filter(|(_, way)| way.sure);
    let passed = passed.map(|(edge, _)| edge);
    new_edges.extend(passed.filter(|e| !before.edges.contains_key(*e) && was(e) != Some(true)));
    for &edge @ (from, to) in &new_edges {
        let group = after.cycles.group(edge).filter(|_| was(edge) != Some(true));
        if let Some(i) = group {
            new_internal.insert(i);
        }
        // The list of what the Rust profile cannot resolve has its own limit.
        let unlisted = a.graph["unresolved"]["truncated"] == true
            && (a.coverage["rust"]["unresolved_truncated"] == true
                || !read_with_cargo(&folders[0], &old_name(from)));
        // A call of a file that did not change was there. It may be one of those without
        // a known target.
        let called = after.called.contains(edge)
            && before.unknown_calls.contains(from)
            && digest(a, &old_name(from)) == digest(b, from);
        if formerly_opaque.contains(from) || unlisted || called || was(edge) == Some(false) {
            if after.edges.contains_key(edge)
                && !added_files.contains(from)
                && !added_files.contains(to)
                && !before.edges.contains_key(edge)
            {
                obscured_edges.push(edge_json(edge, after.edges[edge]));
                obscured.insert(edge);
            }
            if let Some(i) = group {
                revealed.insert(i);
            }
        }
    }
    // In mixed groups, show a path through an addition before a link that
    // may simply have become visible. Prefer a cycle among new files.
    new_edges.sort_by_key(|(from, to)| {
        if after
            .cycles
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
    for (i, group) in after.cycles.groups.iter().enumerate() {
        let old: Set<_> = group
            .iter()
            .filter_map(|p| before.cycles.component.get(p))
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
        } else if old.len() > 1
            || group
                .iter()
                .any(|p| !before.cycles.component.contains_key(p))
        {
            grown.push(group);
        } else if new_internal.contains(&i) {
            changed.push(group);
        } else if before.cycles.groups[*old.first().unwrap()] == *group {
            unchanged.push(group);
        } else if can_confirm {
            shrunk.push(group);
        } else {
            uncertain.push(group.clone());
        }
    }
    for group in &before.cycles.groups {
        if group.iter().any(|p| after.cycles.component.contains_key(p)) {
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
    let told = [&added, &grown, &changed, &newly_observed];
    let told: Set<_> = told
        .into_iter()
        .flatten()
        .flat_map(|group| group.iter())
        .collect();
    let mut possible = Vec::new();
    if let Some(cycles) = after.possible.as_ref().filter(|_| same_profile) {
        possible = possible_groups(&before, &after, cycles, &new_edges);
        possible.retain(|group| !group.iter().any(|file| told.contains(file)));
    }
    newly_observed.extend(&possible);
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
    // A link that was already forbidden is not the work of this change.
    let owed: Set<_> = before.forbidden.iter().map(|(_, edge)| edge).collect();
    let mut forbidden = Vec::new();
    let mut newly_visible = Vec::new();
    let mut existing = 0;
    // Files whose links the base did not show, or not all of them.
    let hidden: Set<_> = pair
        .files
        .iter()
        .filter(|(status, old, path)| {
            let old = old.as_ref().unwrap_or(path);
            status != "A" && a.graph["fileModules"].get(old).is_none()
        })
        .map(|(_, _, path)| path.as_str())
        .collect();
    let settled = beyond(&before.types, &after.types).filter_map(|i| i["file"].as_str());
    let settled: Set<_> = settled
        .map(|file| renames.get(file).copied().unwrap_or(file))
        .collect();
    let unlisted = a.coverage["open_imports"]["types"]["truncated"] == true;
    for (rule, edge) in &after.forbidden {
        let was_there = before.edges.contains_key(edge);
        // The base forbade this link at its old place, or its rules never spoke of it:
        // a rule that is new finds the links that were there.
        let known = own.iter().any(|r| r.forbids(&edge.0, &edge.1));
        if owed.contains(edge) || !known && was_there {
            existing += 1;
            continue;
        }
        let from = edge.0.as_str();
        let known = settled.contains(from) || unlisted && !added_files.contains(&edge.0);
        let types = known && !after.runtime.contains(edge);
        let unseen = !was_there && (types || hidden.contains(from));
        let mut link = edge_json(edge, after.edges[edge]);
        link["rule"] = json!(bans[*rule].name());
        link["reason"] = json!(bans[*rule].reason);
        if same_profile && !unseen && !obscured.contains(edge) {
            forbidden.push(link);
        } else {
            newly_visible.push(link);
        }
    }
    let regression = same_profile
        && (!added.is_empty()
            || !grown.is_empty()
            || !changed.is_empty()
            || !new_rules.is_empty()
            || !forbidden.is_empty());
    let unchanged_inputs =
        same_settings && left["source_id"] == right["source_id"] && left["score"] == right["score"];
    let mut doubts = if local {
        doubts(pair, &before, &after)
    } else {
        Vec::new()
    };
    let same_policy = left["policy_id"] == right["policy_id"];
    let useless = boundaries::without_effect(&bans, &after.rules);
    let unsure = {
        // An old mistake in a rule is reported without a doubt about this change.
        let useful = &after.rules.useful;
        let lost = (0..bans.len()).filter(|&i| !useful[i]).zip(&useless);
        let was_useful = |i: usize| {
            let old = own.iter().position(|r| r.same(&bans[i]));
            old.is_some_and(|i| before.rules.useful[i])
        };
        let lost = lost.filter(|(i, _)| was_useful(*i) || !same_policy);
        let types = [&before.types, &after.types];
        rule_doubts(
            pair,
            &bans,
            &newly_visible,
            lost.map(|(_, rule)| rule),
            types,
        )
    };
    let open = if local {
        if unchanged_inputs {
            let unknown = right["score"]["hard"] == "unknown";
            doubts.retain(|d| {
                d["reason"] == "unread_file_changed"
                    || unknown && d["reason"] == "hard_rule_not_decided"
            });
        }
        let imports = [
            "incomplete import coverage",
            "new unresolved imports",
            "truncated import diagnostics",
        ];
        !doubts.is_empty() || !unchanged_inputs && warnings.iter().any(|w| !imports.contains(w))
    } else {
        !comparable && !unchanged_inputs || truncated
    };
    let status = if regression {
        "regression"
    } else if open
        || !unsure.is_empty()
        || !newly_observed.is_empty()
        || right["score"]["hard"] == "unknown"
        || right["score"].is_null()
    {
        "indeterminate"
    } else {
        "clear"
    };
    // A file that is not read already has its doubt.
    let known: Set<_> = doubts.iter().map(|d| d["file"].to_string()).collect();
    let twice =
        |d: &J| d["reason"] == "unread_file_in_rule" && known.contains(&d["file"].to_string());
    let (last, mut first): (Vec<_>, Vec<_>) = unsure
        .into_iter()
        .filter(|d| !twice(d))
        .partition(|d| d["reason"] == "unread_file_in_rule");
    first.append(&mut doubts);
    first.extend(last);
    let doubts = first;
    let base_evidence = witnesses(&before, &before.cycles, &lost_edges, old_name);
    let mut head_evidence = witnesses(&after, &after.cycles, &new_edges, String::clone);
    if let Some(cycles) = &after.possible {
        let words = after.passed.iter().filter(|(_, way)| !way.sure);
        let words: Vec<_> = words.map(|(edge, _)| edge).collect();
        let mut more = witnesses(&after, cycles, &words, String::clone);
        more.retain(|w| possible.iter().any(|group| w["modules"] == json!(group)));
        more.iter_mut()
            .for_each(|w| w["changed_edge"] = json!(false));
        head_evidence.append(&mut more);
    }
    let evidence: Vec<_> = head_evidence
        .iter()
        .filter(|w| same_profile && w["changed_edge"] == true)
        .map(|w| &w["path"])
        .collect();
    let mut result = json!({
        "version":1,"status":status,"advisory":true,"pull_request":pair.pull,"unchanged_inputs":unchanged_inputs,
        "base":a.metadata(),"head":b.metadata(),"files":files,
        "score":{"comparable":comparable,"delta_bp":delta,"reasons":warnings},
        "cycles":{"added":added,"grown":grown,"removed":removed,"shrunk":shrunk,"changed":changed,
            "unchanged":unchanged,"uncertain":uncertain,"newly_observed":newly_observed,"witnesses":evidence,
            "inside_rust_modules":{"base":before.nested,"head":after.nested},
            "evidence":{"base":base_evidence,"head":head_evidence}},
        "edges":{"added":additions,"newly_observed":obscured_edges,"removed":if can_confirm {&losses[..]} else {&[]},
            "uncertain":if can_confirm {&[]} else {&losses[..]}},
        "imports":{"added":issues,"no_longer_reported":restored},
        "qualified_paths":{"added":paths,"no_longer_reported":resolved_paths},
        "new_rule_failures":new_rules,"doubts":doubts
    });
    if !bans.is_empty() {
        result["forbidden_links"] = json!({"added":forbidden,"newly_visible":newly_visible,
            "existing":existing,
            "without_effect":useless});
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cli::Args, compare::input::inputs};
    use std::{fs, process::Command};

    /// A project in this folder of a repository, with one commit for each text of `src/a.rs`.
    struct Repo(tempfile::TempDir);

    impl Repo {
        fn new(folder: &str, files: &[(&str, &str)], versions: &[&str]) -> Self {
            let repo = Self(tempfile::tempdir().unwrap());
            repo.git(&["init", "--template=", "-q"]);
            let put = |file: &str, text: &str| {
                let file = repo.0.path().join(format!("{folder}{file}"));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
            };
            put("Cargo.toml", "package.name = 'x'\n");
            for (file, text) in files {
                put(file, text);
            }
            for text in versions {
                put("src/a.rs", text);
                repo.git(&["add", "-A"]);
                repo.git(&["commit", "-qm", "change"]);
            }
            repo
        }

        fn git(&self, args: &[&str]) {
            let mut git = Command::new("git");
            git.current_dir(self.0.path())
                .args(["-c", "user.name=tests"]);
            git.args(["-c", "user.email=tests@example.invalid"]);
            git.args(["-c", "commit.gpgSign=false", "-c", "core.autocrlf=false"]);
            assert!(git.args(args).status().unwrap().success(), "{args:?}");
        }

        fn pair(&self, base: &str, head: &str) -> Pair {
            let root = self.0.path().to_str().unwrap();
            let flags = [("--root", root), ("--base", base), ("--head", head)];
            let flags = flags.map(|(k, v)| (k.to_owned(), v.to_owned()));
            inputs("diff", &Args(flags.into()), None).unwrap()
        }
    }

    #[test]
    fn too_many_names_leave_every_cycle_and_a_doubt() {
        for folder in ["", "engine/"] {
            let lib = ("src/lib.rs", "mod a;\npub use a::run;\npub struct Own;\n");
            let versions = [
                "pub fn run() {}\n",
                "pub fn run() { let _ = 1; }\n",
                "pub fn run(_: super::Own) {}\n",
            ];
            let repo = Repo::new(folder, &[lib], &versions);
            let cycle = json!([[format!("{folder}src/a.rs"), format!("{folder}src/lib.rs")]]);
            let doubt = json!("too many Rust names to follow");
            for (base, head, cut, added) in [
                ("HEAD~2", "HEAD~1", "indeterminate", &json!([])),
                ("HEAD~1", "HEAD", "regression", &cycle),
            ] {
                let v = compare(&repo.pair(base, head)).unwrap();
                assert_eq!(v["status"], "clear", "{folder} {head}");
                assert_eq!(v["cycles"]["added"], json!([]));
                let reasons = v["score"]["reasons"].as_array().unwrap();
                assert!(!reasons.contains(&doubt));
                // One side is enough, or an old cycle would look like a new one.
                for side in 0..2 {
                    let mut pair = repo.pair(base, head);
                    let scan = [&mut pair.base, &mut pair.head].into_iter().nth(side);
                    let coverage = &mut scan.unwrap().coverage;
                    coverage["module_holders"] = J::Null;
                    coverage["passed_names"] = J::Null;
                    let v = compare(&pair).unwrap();
                    assert_eq!(v["status"], cut, "{folder} {head} {side}");
                    assert_eq!(v["cycles"]["added"], *added);
                    let reasons = v["score"]["reasons"].as_array().unwrap();
                    assert!(reasons.contains(&doubt));
                }
            }
        }
    }

    #[test]
    fn a_list_of_rust_imports_that_is_cut_could_hide_the_link() {
        let files = [
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            (
                "src/b.rs",
                "pub struct B;\npub fn go() { crate::a::run() }\n",
            ),
        ];
        let versions = ["pub fn run() {}\n", "pub fn run(_: crate::b::B) {}\n"];
        let repo = Repo::new("engine/", &files, &versions);
        let cycle = json!([["engine/src/a.rs", "engine/src/b.rs"]]);
        let mut pair = repo.pair("HEAD~1", "HEAD");
        // The list of the other languages says nothing about Rust.
        for (cut, status, kind) in [
            (false, "regression", "added"),
            (true, "indeterminate", "newly_observed"),
        ] {
            pair.base.graph["unresolved"]["truncated"] = json!(true);
            pair.base.coverage["rust"]["unresolved_truncated"] = json!(cut);
            let v = compare(&pair).unwrap();
            assert_eq!(v["status"], status);
            assert_eq!(v["cycles"][kind], cycle);
        }
    }
}
