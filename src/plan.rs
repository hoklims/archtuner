//! Recherche sur des transitions déclaratives du graphe, avec espace et preuve explicites.
mod crossing;
mod cuts;
mod fewest;
mod links;
mod review;
mod shared;
use crate::{J, R, evaluate::*, hash, model::*};
use arch_search::{self as solver, Assessment, Check, Problem};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// Project the explicit hypothesis that a single imported type and its
/// inherent implementation move together. Other clients can continue
/// importing through the original facade without editing their files.
fn port_clients(raw: &J, a: &mut Action, port: &str) -> Option<J> {
    let [client, provider] = a.targets.as_slice() else {
        return None;
    };
    let facts = &raw["relocation"];
    let mut imports = facts[client]["imports"]
        .as_array()?
        .iter()
        .filter(|b| b["to"] == *provider);
    let binding = imports.next()?;
    if imports.next().is_some() || binding["owned_type"] != true || !binding["local"].is_string() {
        return None;
    }
    let name = binding["symbol"].as_str()?;
    let data = &facts[provider];
    let item = &data["items"][name];
    // This hypothesis covers self-contained data. A local field type
    // would require a separate transfer of its outgoing dependencies.
    if item["opaque"] != false || data["wildcard"] == true || !item["paths"].as_object()?.is_empty()
    {
        return None;
    }
    for used in item["uses"].as_array()?.iter().filter_map(J::as_str) {
        if data["items"][used].is_object()
            || data["imports"]
                .as_array()?
                .iter()
                .any(|b| b["local"] == used)
            || data["unknown"].as_array()?.iter().any(|id| id == used)
        {
            return None;
        }
    }
    let clients = facts[provider]["method_clients"][name].as_object()?;
    let edges = raw["graph"]["edges"].as_array()?;
    let pair = |from: &str| {
        edges
            .iter()
            .find(|e| e["from"] == from && e["to"] == *provider)
    };
    let primary = pair(client)?;
    if primary["weight"].as_u64()?
        != clients
            .get(client)
            .and_then(J::as_u64)
            .unwrap_or(0)
            .checked_add(1)?
    {
        return None;
    }
    let mut counts = Map::new();
    let mut remove = Vec::new();
    for (from, n) in clients {
        if from == client || from == provider {
            continue;
        }
        let weight = pair(from)?["weight"].as_u64()?;
        let count = n.as_u64()?;
        if count == 0 || count > weight {
            return None;
        }
        counts.insert(from.clone(), count);
        if count == weight {
            remove.push((from.clone(), provider.clone()));
        }
    }
    if counts.is_empty() {
        return None;
    }
    a.method_edges = counts
        .keys()
        .map(|from| (from.clone(), port.to_owned()))
        .collect();
    a.add_edges.extend_from_slice(&a.method_edges);
    a.remove_edges.extend(remove);
    a.evidence
        .push("move_type_and_inherent_implementation".into());
    Some(
        json!({"mode":"port","symbol":name,"method_clients":counts.keys().collect::<Vec<_>>(),"method_counts":counts}),
    )
}

/// Largest catalogue explored when proposals are discovered automatically.
const MAX_DISCOVERED: usize = 512;

/// Longest module that a discovered merge may create, in lines.
pub const MAX_MERGED_LINES: u64 = 800;

/// Steps allowed for the search once the catalogue is known to be partial.
/// Below that size the policy alone sets the limit.
const MAX_SEARCH_WORK: usize = 3_000_000_000;

/// Evaluations allowed on a graph that older versions refused. Each one walks
/// the graph from every module.
fn bounded(limit: usize, modules: usize, links: usize) -> usize {
    let cost = modules.saturating_mul(modules + links).max(1);
    limit.min((MAX_SEARCH_WORK / cost).max(4))
}

/// What discovery left out, so that a report never passes for exhaustive.
#[derive(Default)]
struct Omitted {
    actions: usize,
    links: usize,
    /// The project has more cyclic links than the catalogue has places.
    oversized: bool,
    /// The links kept may not be the most useful ones.
    unranked: bool,
    /// Generated files that a proposal would have edited.
    generated: Set<String>,
    /// Pairs whose merge would create a very long module.
    merges: Set<(String, String)>,
}
impl Omitted {
    fn partial(&self) -> bool {
        self.actions + self.links > 0
    }
}

fn generated_files(raw: &J) -> Set<&str> {
    let list = raw["coverage"]["generated_files"].as_array();
    list.into_iter().flatten().filter_map(J::as_str).collect()
}
/// The file that stands for each module.
fn owned(base: &Graph) -> Map<&str, &str> {
    let mut owned = Map::new();
    for (file, id) in &base.owners {
        owned.entry(id.as_str()).or_insert(file.as_str());
    }
    owned
}
/// Whether an action leaves generated files alone. Records those it would edit.
fn spares(action: &Action, generated: &Set<&str>, found: &mut Set<String>) -> bool {
    let n = found.len();
    let edited = || {
        action
            .files
            .iter()
            .filter(|f| generated.contains(f.as_str()))
    };
    found.extend(edited().cloned());
    n == found.len() && edited().next().is_none()
}

/// Whether the policy, the focus and the ticket accept an action.
struct Filter<'a> {
    c: &'a Config,
    base: &'a Graph,
    scope: Set<String>,
    only_ticket: bool,
}
impl Filter<'_> {
    fn in_scope(&self, id: &String) -> bool {
        self.c.cat.focus.is_empty() || self.scope.contains(id)
    }
    fn accepts(&self, a: &Action) -> bool {
        let f = &self.c.f;
        self.c.p.operators.contains(&a.kind)
            && a.intent.as_ref().is_none_or(|x| x == &f.intent_id)
            && (self.c.cat.focus.is_empty() || {
                let changed = a
                    .remove_edges
                    .iter()
                    .chain(&a.add_edges)
                    .map(|(x, _)| x)
                    .chain(&a.retire)
                    .chain(a.files.iter().filter_map(|f| self.base.owners.get(f)))
                    .filter(|m| self.base.nodes.contains(*m))
                    .collect::<Vec<_>>();
                (!changed.is_empty() || a.kind == "create_module")
                    && changed.iter().all(|id| self.scope.contains(*id))
            })
            && (!self.only_ticket
                || f.ticket_family
                    .as_ref()
                    .is_none_or(|s| &a.subject == s || a.touches().contains(s)))
    }
}

/// Which links come first when the search cannot try them all.
struct Order<'a> {
    /// Observed uses, unless the user stated costs that decide alone.
    uses: Option<&'a Map<links::Link, u64>>,
    /// States that the search may examine.
    limit: usize,
}

/// Potential boundaries are hypotheses. They never receive a write lease.
/// `others` counts the actions that come before them.
fn discover(
    raw: &J,
    filter: &Filter,
    order: &Order,
    others: usize,
    ports: &mut Map<String, J>,
    omitted: &mut Omitted,
) -> Vec<Action> {
    let (base, c) = (filter.base, filter.c);
    let generated = generated_files(raw);
    let owned = owned(base);
    let runtime = base.runtime();
    let index = Index::new(raw, base);
    let room = MAX_DISCOVERED.saturating_sub(c.cat.actions.len());
    let mut fill = |list: Vec<&links::Link>| {
        let mut out = Vec::new();
        let mut found = Map::new();
        let mut seen = Omitted::default();
        // Settle most links here. Building a proposal reads the whole graph.
        let list: Vec<_> = list
            .into_iter()
            .filter(|(a, b)| filter.in_scope(a) && filter.in_scope(b))
            .filter(|(a, b)| {
                let mut free = true;
                for file in [a, b].into_iter().filter_map(|id| owned.get(id.as_str())) {
                    if generated.contains(file) {
                        seen.generated.insert(file.to_string());
                        free = false;
                    }
                }
                free
            })
            .collect();
        for (i, link) in list.iter().enumerate() {
            let mut details = Map::new();
            let mut skipped = 0;
            let mut batch = proposals(raw, base, c, &index, link, &mut details, &mut skipped);
            batch.retain(|a| filter.accepts(a));
            batch.retain(|a| spares(a, &generated, &mut seen.generated));
            let found_here = batch.len();
            batch.retain(|a| a.kind != "merge_modules" || merges_short(a, &index.lines));
            let long = batch.len() < found_here;
            if out.len() + batch.len() > room {
                seen.links = list.len() - i;
                break;
            }
            if long {
                let (a, b) = link;
                let pair = if a < b { (a, b) } else { (b, a) };
                seen.merges.insert((pair.0.clone(), pair.1.clone()));
            }
            seen.actions += skipped;
            details.retain(|id, _| batch.iter().any(|a| a.id == *id));
            found.append(&mut details);
            out.append(&mut batch);
        }
        let complete = seen.links == 0;
        *omitted = seen;
        *ports = found;
        (out, complete)
    };
    let list = links::closing(&runtime);
    let oversized = list.len() > MAX_DISCOVERED;
    let (mut out, complete) = fill(list);
    // Keeping the current structure takes one state.
    let hurried = order.uses.is_some() && others + out.len() >= order.limit;
    let mut ranked = true;
    // Too many links for one catalogue, or for the search: start with those that
    // free the most modules.
    if !complete || hurried {
        let none = Map::new();
        let uses = order.uses.unwrap_or(&none);
        let list;
        (list, ranked) = links::ranked(&runtime, uses, links::MAX_WORK);
        (out, _) = fill(list);
    }
    omitted.unranked = !ranked;
    omitted.oversized = oversized || !complete;
    out
}

/// Hypotheses for one link that closes a cycle.
fn proposals(
    raw: &J,
    base: &Graph,
    c: &Config,
    index: &Index,
    (a, b): &links::Link,
    ports: &mut Map<String, J>,
    omitted: &mut usize,
) -> Vec<Action> {
    let mut out = Vec::new();
    let suffix = hash("edge", &(a, b))[5..17].to_owned();
    // Nothing of the project goes through this link: no code has to move.
    let direct = index.direct.contains(&(a.as_str(), b.as_str()))
        && c.p.operators.iter().any(|op| op == "import_directly");
    if direct {
        out.push(Action {
            id: format!("generated.direct.{suffix}"),
            kind: "import_directly".into(),
            subject: b.clone(),
            targets: vec![a.clone(), b.clone()],
            files: vec![base.first_file(a)],
            remove_edges: vec![(a.clone(), b.clone())],
            cost_min: c.cat.discovery_cost_min / 2,
            evidence: vec!["only_outside_elements".into()],
            ..Action::default()
        });
    }
    // Arête réciproque portant une seule référence importée. Déplacer la
    // déclaration est une option à examiner, pas une preuve d'équivalence.
    let fa = base.first_file(a);
    let fb = base.first_file(b);
    if !direct
        && base.edges.contains(&(b.clone(), a.clone()))
        && index.single.contains(&(a.as_str(), b.as_str()))
    {
        let names = raw["public_api"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str()?.strip_prefix(&format!("{fb}::")))
            .filter_map(|sig| {
                let (name, kind) = sig.split_once(':')?;
                (ident(name)
                    && matches!(
                        kind.split(':').next(),
                        Some("struct" | "enum" | "fn" | "type")
                    ))
                .then_some(name)
            })
            .collect::<Vec<_>>();
        if names.len() == 1
            && !c.cat.actions.iter().any(|op| {
                op.kind == "move_symbol"
                    && op.subject == names[0]
                    && op.remove_edges.contains(&(a.clone(), b.clone()))
            })
        {
            out.push(Action {
                id: format!("generated.move.{suffix}"),
                kind: "move_symbol".into(),
                subject: names[0].into(),
                targets: vec![a.clone(), b.clone()],
                files: vec![fa.clone(), fb.clone()],
                remove_edges: vec![(a.clone(), b.clone())],
                cost_min: c.cat.discovery_cost_min,
                evidence: vec![
                    "single_import_in_reciprocal_pair".into(),
                    "check_symbol_and_reexport".into(),
                ],
                ..Action::default()
            });
        }
    }
    // Fusion explicite de la source dans la destination, avec réécriture des
    // consommateurs. Les cas de dépendances externes au rayon sont filtrés ensuite.
    if a != b
        && base.edges.contains(&(b.clone(), a.clone()))
        && c.p.operators.iter().any(|op| op == "merge_modules")
        && index.degree[a.as_str()] <= 99
    {
        let mut lost = vec![];
        let mut replacement = Set::new();
        let mut touched = Set::from([fa.clone(), fb.clone()]);
        for (x, y) in &base.edges {
            if x != a && y != a {
                continue;
            }
            lost.push((x.clone(), y.clone()));
            touched.insert(base.first_file(x));
            let pair = (
                if x == a { b } else { x }.clone(),
                if y == a { b } else { y }.clone(),
            );
            if pair.0 != pair.1 && !base.edges.contains(&pair) {
                replacement.insert(pair);
            }
        }
        if touched.len() <= 128 && lost.len() + replacement.len() <= 99 {
            out.push(Action {
                id: format!("generated.merge.{suffix}"),
                kind: "merge_modules".into(),
                subject: a.clone(),
                targets: vec![b.clone()],
                files: touched.into_iter().collect(),
                remove_edges: lost,
                add_edges: replacement.into_iter().collect(),
                retire: vec![a.clone()],
                cost_min: c.cat.discovery_cost_min * 2,
                evidence: vec!["review_module_boundaries".into()],
                ..Action::default()
            });
        }
    }
    if direct || !c.p.operators.iter().any(|op| op == "introduce_port") {
        return out;
    }
    let port = format!("port_{suffix}");
    let file = new_file(&port, &fb, |f| index.taken(f));
    let mut action = Action {
        id: format!("invert_{port}"),
        kind: "introduce_port".into(),
        subject: b.clone(),
        targets: vec![a.clone(), b.clone()],
        cost_min: c.cat.discovery_cost_min,
        files: vec![fa, fb, file.clone()],
        create: Map::from([(port.clone(), file)]),
        remove_edges: vec![(a.clone(), b.clone())],
        add_edges: vec![(a.clone(), port.clone()), (b.clone(), port.clone())],
        evidence: vec!["cycle_confirmed".into(), "contract_requires_review".into()],
        ..Action::default()
    };
    if let Some(details) = port_clients(raw, &mut action, &port) {
        if action.add_edges.len() + action.remove_edges.len() > 99 {
            *omitted += 1;
            return out;
        }
        ports.insert(action.id.clone(), details);
    }
    out.push(action);
    out
}

/// Lines of each module. An unknown length counts as zero.
fn lengths(raw: &J) -> Map<&str, u64> {
    let modules = raw["graph"]["modules"].as_array();
    modules
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m["id"].as_str()?, m["loc"].as_u64()?)))
        .collect()
}
/// Lines of the module that a merge creates.
fn merged(action: &Action, lines: &Map<&str, u64>) -> u64 {
    let parts = action.targets.iter().take(1).chain(&action.retire);
    parts.fold(0, |sum, id| {
        sum.saturating_add(lines.get(id.as_str()).copied().unwrap_or(0))
    })
}
fn merges_short(action: &Action, lines: &Map<&str, u64>) -> bool {
    merged(action, lines) <= MAX_MERGED_LINES
}

/// Facts read once for all links.
struct Index<'a> {
    /// Pairs joined by exactly one import.
    single: Set<(&'a str, &'a str)>,
    /// Pairs whose every use reaches an element from outside the project.
    direct: Set<(&'a str, &'a str)>,
    degree: Map<&'a str, usize>,
    lines: Map<&'a str, u64>,
    /// Existing paths as an import sees them: no extension, no case.
    names: Set<String>,
}
impl<'a> Index<'a> {
    fn new(raw: &'a J, base: &'a Graph) -> Self {
        let edges = raw["graph"]["edges"].as_array();
        let pair = |e: &'a J| Some((e["from"].as_str()?, e["to"].as_str()?));
        let single = edges
            .into_iter()
            .flatten()
            .filter(|e| e["weight"] == 1 && e["kinds"]["import"] == 1)
            .filter_map(pair)
            .collect();
        let direct = edges
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let (from, to) = pair(e)?;
                let n = crossing::outside(raw, from, to)?;
                (e["weight"].as_u64() == Some(n)).then_some((from, to))
            })
            .collect();
        let mut degree = Map::new();
        for id in base.edges.iter().flat_map(|(a, b)| [a, b]) {
            *degree.entry(id.as_str()).or_default() += 1;
        }
        let listed = raw["files"].as_object();
        let names = base
            .owners
            .keys()
            .chain(listed.into_iter().flat_map(|files| files.keys()))
            .map(|file| Self::name(file))
            .collect();
        Self {
            single,
            direct,
            degree,
            lines: lengths(raw),
            names,
        }
    }
    fn name(file: &str) -> String {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        format!("{folder}/{stem}").to_lowercase()
    }
    fn taken(&self, file: &str) -> bool {
        let name = Self::name(file);
        let folder = format!("{}/", name.trim_start_matches('/'));
        self.names.contains(&name)
            || self.names.contains(&format!("{folder}index"))
            // A Python folder is a package, even without `__init__.py`.
            || file.ends_with(".py")
                && self
                    .names
                    .range(folder.clone()..)
                    .next()
                    .is_some_and(|name| name.starts_with(&folder))
    }
}

fn available(
    raw: &J,
    base: &Graph,
    c: &Config,
    mode: &str,
    only_ticket: bool,
    order: &Order,
    ports: &mut Map<String, J>,
) -> R<(Vec<Action>, Omitted)> {
    let mut out = c.cat.actions.clone();
    let mut omitted = Omitted::default();
    let f = &c.f;
    let generated = generated_files(raw);
    let filter = Filter {
        c,
        base,
        scope: base.neighborhood(&c.cat.focus, c.p.radius),
        only_ticket,
    };
    if c.cat.discover {
        let mut splits = Vec::new();
        let mut spared = Set::new();
        if c.p.operators.iter().any(|op| op == "split_module") {
            splits = shared::candidates(raw, base, c.cat.discovery_cost_min);
            splits.retain(|a| spares(a, &generated, &mut spared));
        }
        if [
            "import_directly",
            "move_symbol",
            "merge_modules",
            "introduce_port",
        ]
        .iter()
        .any(|kind| c.p.operators.iter().any(|op| op == kind))
        {
            let others = out.len() + splits.len();
            out.extend(discover(raw, &filter, order, others, ports, &mut omitted));
        }
        // Never displace the existing domain to make room for a new family.
        omitted.generated.extend(spared);
        let room = MAX_DISCOVERED.saturating_sub(out.len());
        omitted.actions += splits.len().saturating_sub(room);
        splits.truncate(room);
        out.splice(c.cat.actions.len()..c.cat.actions.len(), splits);
    }
    let members = &f.module_bit_order;
    if !members.is_empty() {
        let index = Index::new(raw, base);
        if members.len() < 2
            || members.iter().collect::<Set<_>>().len() != members.len()
            || members.iter().any(|m| !base.nodes.contains(m))
        {
            return Err("UNKNOWN_CONSUMERS".into());
        }
        let families: Set<_> = f
            .scenarios
            .iter()
            .flat_map(|x| x.frequency.keys().cloned())
            .collect();
        for subject in families.iter().rev() {
            if !c.cat.planned_families.is_empty() && !c.cat.planned_families.contains(subject) {
                continue;
            }
            if only_ticket && f.ticket_family.as_ref().is_some_and(|id| id != subject) {
                continue;
            }
            for mask in 1usize..(1 << members.len()) {
                if mask.count_ones() < 2 {
                    continue;
                }
                let subset = members
                    .iter()
                    .enumerate()
                    .filter(|(pos, _)| mask & (1usize << pos) != 0)
                    .map(|(_, m)| m.clone())
                    .collect::<Vec<_>>();
                let edges = subset
                    .iter()
                    .filter(|m| !base.edges.contains(&((*m).clone(), subject.clone())))
                    .map(|m| (m.clone(), subject.clone()))
                    .collect::<Vec<_>>();
                if edges.is_empty() || subset.iter().any(|m| m == subject) {
                    continue;
                }
                let mut files = subset
                    .iter()
                    .map(|m| base.first_file(m))
                    .collect::<Vec<_>>();
                let mut create = Map::new();
                let file = if base.nodes.contains(subject) {
                    base.first_file(subject)
                } else {
                    let file = new_file(subject, &files[0], |f| index.taken(f));
                    create.insert(subject.clone(), file.clone());
                    file
                };
                files.push(file);
                let action = Action {
                    id: format!("generated.share.{subject}.{mask}"),
                    kind: "share_rule".into(),
                    subject: subject.clone(),
                    targets: subset,
                    files,
                    create,
                    add_edges: edges,
                    cost_min: f.setup_min + f.connect_min * i64::from(mask.count_ones()),
                    group: format!("share.{subject}"),
                    evidence: vec!["check_semantic_equivalence".into()],
                    ..Action::default()
                };
                if spares(&action, &generated, &mut omitted.generated) {
                    out.push(action);
                }
                if out.len() > 4096 {
                    return Err("LIMIT_EXCEEDED: too many subsets".into());
                }
            }
        }
    }
    if mode != "bootstrap" && c.cat.focus.iter().any(|id| !base.nodes.contains(id)) {
        return Err("UNKNOWN_FOCUS".into());
    }
    out.retain(|a| filter.accepts(a));
    let mut seen = Set::new();
    out.retain(|a| {
        a.files.iter().all(|f| relative(f))
            && ident(&a.subject)
            && a.targets.iter().all(|s| ident(s))
            && a.add_edges
                .iter()
                .chain(&a.remove_edges)
                .all(|(a, b)| a.len() + b.len() <= 164)
    });
    if out.iter().any(|a| !seen.insert(&a.id)) {
        return Err("DUPLICATE_ACTION_ID".into());
    }
    Ok((out, omitted))
}

struct Domain<'a> {
    lines: Map<&'a str, u64>,
    ctx: EvaluationContext<'a>,
    start: Evaluation,
    ops: Vec<Action>,
    admissible: Cell<usize>,
    rejected: RefCell<Map<String, usize>>,
    /// Gain and modules left in a cycle for each feasible plan. One-step
    /// proposals stay available even if the no-op dominates them.
    feasible: RefCell<review::Examined>,
}
impl Domain<'_> {
    fn at(&self, path: &[usize]) -> R<(Graph, Evaluation)> {
        let mut g = self.ctx.base.clone();
        for &i in path {
            g = g.apply(&self.ops[i]).ok_or("INVALID_TRANSITION")?;
        }
        let e = self
            .ctx
            .evaluate(&g, &path.iter().map(|&i| &self.ops[i]).collect::<Vec<_>>())?;
        Ok((g, e))
    }
    fn gate(&self, e: &Evaluation, path: &[usize]) -> (Check, Check, Vec<String>) {
        let p = &self.ctx.cfg.p;
        let mut pre = Check::Pass;
        let mut term = Check::Pass;
        let mut causes = vec![];
        if !self.ctx.base.total && !self.ctx.cfg.f.observed_only {
            term = Check::Unknown;
            causes.push("incomplete_graph".to_string())
        }
        if path.iter().any(|&i| {
            let a = &self.ops[i];
            a.remove_edges
                .iter()
                .chain(&a.add_edges)
                .map(|(x, _)| x)
                .chain(&a.retire)
                .any(|x| {
                    self.ctx.base.nodes.contains(x)
                        && !a
                            .files
                            .iter()
                            .any(|f| self.ctx.base.owners.get(f) == Some(x))
                })
        }) {
            pre = Check::Fail;
            causes.push("undeclared_file".into())
        }
        let files = path
            .iter()
            .flat_map(|&i| self.ops[i].files.iter())
            .collect::<Set<_>>();
        if e.cost > p.budget_min {
            pre = Check::Fail;
            causes.push("budget_min".to_string())
        }
        if files.len() > p.max_files {
            pre = Check::Fail;
            causes.push("max_files".into())
        }
        for r in &p.rules {
            let target = if !path.is_empty() && r.phase == "invariant" {
                &mut pre
            } else {
                &mut term
            };
            if e.failures.contains(&r.id) {
                *target = Check::Fail;
                causes.push(r.id.clone())
            } else if e.unknown.contains(&r.id) {
                if *target != Check::Fail {
                    *target = Check::Unknown
                }
                causes.push(r.id.clone())
            }
        }
        if !path.is_empty() {
            for m in &p.metrics {
                let (lo, hi) = e.losses[&m.id];
                let (before, high_before) = self.start.losses[&m.id];
                if hi - before > m.epsilon_bp as i128 {
                    if lo - high_before > m.epsilon_bp as i128 {
                        term = Check::Fail
                    } else if term != Check::Fail {
                        term = Check::Unknown
                    }
                    causes.push(format!("epsilon.{}", m.id));
                }
            }
        }
        (pre, term, causes)
    }
}
impl Problem for Domain<'_> {
    type State = ();
    fn root(&self) -> R<()> {
        Ok(())
    }
    fn assess(&self, _: &(), path: &[usize]) -> R<Assessment> {
        let (_, e) = self.at(path)?;
        let (prefix, terminal, why) = self.gate(&e, path);
        for cause in why {
            *self.rejected.borrow_mut().entry(cause).or_default() += 1
        }
        let ok = prefix == Check::Pass && terminal == Check::Pass;
        if ok {
            self.admissible.set(self.admissible.get() + 1);
            let left = e.details["geometry"]["cycle_modules"].as_u64().unwrap_or(0);
            self.feasible
                .borrow_mut()
                .insert(path.to_vec(), (e.gain, left));
        }
        // Tous les coûts absolus sont positifs, les coûts déjà engagés sont irréversibles.
        let committed: i128 = path
            .iter()
            .map(|&i| {
                let a = &self.ops[i];
                i128::from(
                    *a.scenario_cost_min
                        .values()
                        .chain([&a.cost_min])
                        .min()
                        .unwrap(),
                )
            })
            .sum();
        let upper = (i128::from(e.worst_base) - committed)
            .checked_mul(e.den)
            .ok_or("NUMERIC_OVERFLOW")?;
        Ok(Assessment {
            prefix,
            terminal,
            upper: Some(upper),
            value: ok.then_some(solver::Value {
                gain: e.gain,
                migration: e.cost.into(),
                drift: e.high,
                risk: e.risk.into(),
            }),
        })
    }
    fn actions(&self, _: &(), path: &[usize]) -> R<Vec<usize>> {
        let mut graph = self.ctx.base.clone();
        for &i in path {
            graph = graph.apply(&self.ops[i]).ok_or("bad prefix")?;
        }
        let prior = path.iter().map(|&i| &self.ops[i]).collect::<Vec<_>>();
        let mut lines = self.lines.clone();
        // Modules that a discovered merge already made longer.
        let mut grown = Set::<&String>::new();
        let discovered = |a: &Action, grown: &Set<&String>| {
            a.id.starts_with("generated.merge.")
                || a.kind == "merge_modules"
                    && a.targets.iter().chain(&a.retire).any(|m| grown.contains(m))
        };
        // A merge can bring project code to a link that had none. A direct import
        // would then no longer be enough to cut it.
        let refills = |direct: &Action, merge: &Action| {
            direct.id.starts_with("generated.direct.")
                && merge.kind == "merge_modules"
                && merge
                    .targets
                    .iter()
                    .chain(&merge.retire)
                    .any(|m| direct.targets.contains(m))
        };
        for a in prior.iter().filter(|a| a.kind == "merge_modules") {
            let total = merged(a, &lines);
            lines.insert(&a.targets[0], total);
            if discovered(a, &grown) {
                grown.insert(&a.targets[0]);
            }
        }
        Ok(self
            .ops
            .iter()
            .enumerate()
            .filter(|(i, a)| {
                if path.contains(i)
                    || prior.iter().any(|b| {
                        (!a.group.is_empty() && b.group == a.group)
                            || a.conflicts.contains(&b.id)
                            || b.conflicts.contains(&a.id)
                            || refills(a, b)
                            || refills(b, a)
                    })
                    || !a
                        .requires
                        .iter()
                        .all(|id| prior.iter().any(|p| &p.id == id))
                {
                    return false;
                }
                // Les familles synthétiques indépendantes commutent dans le profil sans contraintes de transition.
                if a.id.starts_with("generated.share.")
                    && self
                        .ctx
                        .cfg
                        .p
                        .rules
                        .iter()
                        .all(|r| r.kind == "public_contract" || r.phase == "terminal")
                    && path
                        .iter()
                        .any(|&j| j > *i && self.ops[j].id.starts_with("generated.share."))
                {
                    return false;
                }
                // Merges of one plan add up in the module they share. Only those
                // written by hand may exceed the limit, without discovered ones.
                if discovered(a, &grown) && !merges_short(a, &lines) {
                    return false;
                }
                graph.apply(a).is_some()
            })
            .map(|(i, _)| i)
            .collect())
    }
    fn apply(&self, _: &(), _: &[usize], _: usize) -> R<()> {
        Ok(())
    }
}
/// Never advise a link that the project forbids, or a merge of the two parts.
fn respect_rules(
    c: &Config,
    raw: &J,
    ops: &mut Vec<Action>,
    projections: &mut shared::Projections,
) {
    let rules = &c.p.forbid_links;
    if rules.is_empty() {
        return;
    }
    let mut files = Map::new();
    for m in raw["graph"]["modules"].as_array().into_iter().flatten() {
        if let (Some(id), Some(path)) = (m["id"].as_str(), m["path"].as_str()) {
            files.insert(id.to_owned(), vec![path.to_owned()]);
        }
    }
    // A step written by hand can use a module that another one creates, perhaps in
    // several places to choose from.
    for (id, file) in ops.iter().flat_map(|a| &a.create) {
        files.entry(id.clone()).or_default().push(file.clone());
    }
    ops.retain(|a| {
        let places = |id: &String| match a.create.get(id) {
            Some(file) => std::slice::from_ref(file),
            None => files.get(id).map(Vec::as_slice).unwrap_or_default(),
        };
        let forbidden = |from: &String, to: &String| {
            let ends = places(from).iter();
            let mut ends = ends.flat_map(|from| places(to).iter().map(move |to| (from, to)));
            ends.any(|(from, to)| rules.iter().any(|r| r.forbids(from, to)))
        };
        // A merge would hide the link between the two parts, not remove it.
        let merged = a
            .retire
            .iter()
            .flat_map(|r| a.targets.iter().map(move |t| (r, t)));
        let broken = a.add_edges.iter().any(|(from, to)| forbidden(from, to))
            || a.kind == "merge_modules" && { merged }
                .any(|(r, t)| forbidden(r, t) || forbidden(t, r));
        if broken {
            projections.details.remove(&a.id);
            projections
                .excluded
                .push(json!({"id":a.id,"subject":a.subject,"reason":"forbidden_link"}));
        }
        !broken
    });
}
pub fn compute(c: &Config, raw: &J, at: u64, mode: &str, budget: usize, ready: bool) -> R<J> {
    let base = Graph::from_snapshot(raw)?;
    let ctx = EvaluationContext {
        cfg: c,
        raw,
        base: &base,
        at,
    };
    let start = ctx.evaluate(&base, &[])?;
    let urgent = !start.failures.is_empty();
    let ticket = mode == "ticket" && !ready && !urgent;
    let ticket_missing = ticket
        && c.f.ticket_family.as_ref().is_none_or(|s| {
            !c.f.scenarios
                .iter()
                .all(|row| row.frequency.get(s).is_some_and(|freq| *freq > 0))
        });
    let mut ports = Map::new();
    let uses = links::uses(raw);
    // The default costs know nothing of the project: let observed uses settle
    // the order. Costs stated by the user decide alone.
    let default_values = c.f.default_values();
    let mut limit = budget.min(c.p.max_nodes);
    let order = Order {
        uses: default_values.then_some(&uses),
        limit,
    };
    let (mut ops, omitted) = available(raw, &base, c, mode, ticket, &order, &mut ports)?;
    let mut projections = shared::refine(
        raw,
        &base,
        &mut ops,
        start.details["geometry"]["cycle_modules"]
            .as_u64()
            .unwrap_or(0) as usize,
    );
    respect_rules(c, raw, &mut ops, &mut projections);
    ops.retain(|a| {
        if a.method_edges.is_empty() {
            return true;
        }
        let Some(details) = ports.remove(&a.id) else {
            return true;
        };
        let Some(predicted) = base.apply(a) else {
            return false;
        };
        let (from, to) = (&a.targets[0], &a.targets[1]);
        let runtime = predicted.runtime();
        if path(&runtime, from, to) && path(&runtime, to, from) {
            let n = predicted.stats().iter().filter(|s| s.cycle).count();
            projections.excluded.push(
                json!({"id":a.id,"subject":a.subject,"reason":"port_cycle_remains",
                "actions":[a],"projection":details,"cycle_modules":n}),
            );
            return false;
        }
        projections.details.insert(a.id.clone(), details);
        true
    });
    for a in &ops {
        if a.id.starts_with("generated.direct.") {
            let elements = crossing::direct(raw, a);
            projections.details.insert(a.id.clone(), elements);
        }
    }
    let domain_id = hash(
        "domain",
        &json!([c.f.domain_id, mode, c.p.depth, c.p.radius, &ops]),
    );
    let d = Domain {
        lines: lengths(raw),
        ctx,
        start,
        ops,
        admissible: Cell::new(0),
        rejected: RefCell::new(Map::new()),
        feasible: RefCell::new(Map::new()),
    };
    if omitted.oversized {
        limit = bounded(limit, base.nodes.len(), base.edges.len());
    }
    if limit == 0 {
        return Err("INVALID_BUDGET".into());
    }
    let r = solver::search(
        &d,
        solver::Limits {
            max_depth: c.p.depth,
            max_nodes: limit,
            pareto: true,
        },
        || false,
    )?;
    let mut best = J::Null;
    let mut target = J::Null;
    let mut details = J::Null;
    let mut first = J::Null;
    let mut executable = false;
    let mut chosen = vec![];
    let mut value_ok = false;
    let mut selected = J::Null;
    let sid = c.snapshot_at(raw, at);
    if let Some(b) = &r.best {
        let (end, e) = d.at(&b.path)?;
        let actions = b.path.iter().map(|&i| d.ops[i].clone()).collect::<Vec<_>>();
        let pid = hash("p", &json!([sid, domain_id, mode, limit, actions, ready]));
        let scope = actions
            .iter()
            .flat_map(|a| a.files.iter())
            .collect::<Set<_>>();
        let checks = vec![
            "compile",
            "tests",
            "public_api",
            "whole_graph",
            "scope",
            "reevaluate",
        ];
        best = json!({"plan_id":pid,"operations":actions.iter().map(Action::wire).collect::<Vec<_>>(),
 "cost_min":e.cost,"value_milli_min":down(e.gain,e.den)?,"target":e.score,"checks":checks,"scope":scope});
        target = end.export(&raw["graph"]);
        details = json!({"id":pid,"metrics":e.details,"scenarios":e.money,"gain_numerator":e.gain.to_string(),"gain_denominator":e.den.to_string()});
        if !actions.is_empty() {
            value_ok = review::clears(&e, c.p.minimum_gain_min)?;
            let (fg, fe) = d.at(&b.path[..1])?;
            let act = &actions[0];
            executable = review::first_blockers(
                &d.ctx,
                &d.start,
                &actions.iter().collect::<Vec<_>>(),
                &fe,
                d.gate(&fe, &b.path[..1]),
            )?
            .is_empty();
            first = json!({"operation":act,"expected_graph":fg.export(&raw["graph"]),"value_milli_min":down(fe.gain,fe.den)?,"score":fe.score});
        }
        chosen = actions.iter().map(|a| a.id.clone()).collect();
        selected = json!(actions);
    }
    let (decision, reason) = if ticket_missing {
        (
            "evidence.missing",
            "Le ticket doit être identifié et compté dans chaque scénario.",
        )
    } else if r.status == solver::Status::Infeasible {
        (
            "policy.conflict",
            "Aucun plan admissible dans le domaine déclaré.",
        )
    } else if r.status == solver::Status::Unknown
        || !d.start.unknown.is_empty()
        || d.start.score["coverage_bp"].as_u64().unwrap_or(0) < u64::from(c.p.min_coverage_bp)
    {
        (
            "evidence.missing",
            "Les observations ne suffisent pas à établir la faisabilité.",
        )
    } else if urgent {
        (
            "compliance.review",
            "Une obligation violée impose une revue de la réparation.",
        )
    } else if mode == "bootstrap" {
        (
            "compliance.review",
            "La création d’une architecture demande une décision explicite.",
        )
    } else if mode != "ticket" && !ready {
        ("observe", "La dérive n’est pas encore persistante.")
    } else if r.status != solver::Status::Optimal || omitted.partial() {
        (
            "refactor.defer",
            "Recherche partielle, aucun mandat automatique.",
        )
    } else if !value_ok {
        (
            "refactor.defer",
            "Le gain est insuffisant après migration et risque.",
        )
    } else if !executable || c.p.execution != "isolated_patch" {
        (
            "compliance.review",
            "Proposition consultative, équivalence ou automatisation à approuver.",
        )
    } else {
        (
            "refactor.propose",
            "Le premier lot vérifiable respecte les contraintes et le seuil de gain.",
        )
    };
    let mut options = Vec::new();
    let min = c.p.minimum_gain_min;
    let crossings = |actions: &[&Action]| -> R<Vec<J>> {
        let mut graph = base.clone();
        let mut found = Vec::new();
        for (i, action) in actions.iter().enumerate() {
            graph = graph.apply(action).ok_or("INVALID_PROJECTION")?;
            // The other projections already name what they move.
            let named =
                projections.details.contains_key(&action.id) && raw["relocation"].is_object();
            found.push(if !named && links::cuts(action) {
                crossing::crossing(raw, &actions[..i], action, &graph)
            } else {
                J::Null
            });
        }
        Ok(found)
    };
    let feasible = d.feasible.take();
    let singles = feasible
        .iter()
        .filter_map(|(path, (gain, _))| match path[..] {
            [i] => Some((*gain, i)),
            _ => None,
        });
    let mut paths = review::shortlist(&r, &d.ops, singles.collect());
    let mut by_uses = false;
    if default_values {
        let by_hand: Set<_> = c.cat.actions.iter().map(|a| &a.id).collect();
        let shown = review::by_effort(
            &paths,
            &feasible,
            r.best.as_ref().map(|b| &b.path),
            &d.ops,
            |path| {
                let mut actions = path.iter().map(|&i| &d.ops[i]);
                if actions.clone().any(|a| by_hand.contains(&a.id)) {
                    return review::Effort::ByHand;
                }
                let sum = actions.try_fold((0u64, 0u64), |(moved, all), a| {
                    let n = links::cut_uses(a, &uses)?;
                    // Importing at the source moves no code.
                    let code = if a.kind == "import_directly" { 0 } else { n };
                    Some((moved.saturating_add(code), all.saturating_add(n)))
                });
                sum.map_or(review::Effort::Unknown, review::Effort::Uses)
            },
            |path| {
                let actions = path.iter().map(|&i| &d.ops[i]).collect::<Vec<_>>();
                Ok(crossings(&actions)?.iter().any(crossing::risky))
            },
        )?;
        by_uses = !paths.starts_with(&shown);
        paths = shown;
    }
    paths.truncate(review::MAX_OPTIONS);
    for path in paths {
        let actions = path.iter().map(|&i| &d.ops[i]).collect::<Vec<_>>();
        let is_selected = r.best.as_ref().is_some_and(|b| b.path == path);
        let (_, full) = d.at(&path)?;
        let (_, step) = d.at(&path[..1])?;
        let mut blockers =
            review::first_blockers(&d.ctx, &d.start, &actions, &step, d.gate(&step, &path[..1]))?;
        let mut block = |condition: bool, reason: &str| {
            if condition {
                blockers.push(reason.to_owned())
            }
        };
        block(!is_selected, "alternative_only");
        block(!review::clears(&full, min)?, "plan_below_threshold");
        block(c.p.execution != "isolated_patch", "execution_disabled");
        block(r.status != solver::Status::Optimal, "search_incomplete");
        block(omitted.partial(), "discovery_limit");
        block(mode == "bootstrap", "bootstrap_review");
        block(mode == "maintenance" && !ready, "awaiting_observations");
        block(ticket_missing, "ticket_missing");
        block(urgent, "policy_violation");
        block(!d.start.unknown.is_empty(), "unknown_rule");
        block(
            d.start.score["coverage_bp"].as_u64().unwrap_or(0) < u64::from(c.p.min_coverage_bp),
            "baseline_metric_coverage",
        );
        let mut steps = review::explanation(raw, &actions);
        for (i, (action, crossing)) in actions.iter().zip(crossings(&actions)?).enumerate() {
            steps[i]["projection"] = projections.details.get(&action.id).cloned().unwrap_or_else(
                || json!({"mode":if action.reviewed {"reviewed_catalog"} else {"graph_only"}}),
            );
            if let Some(n) = links::cut_uses(action, &uses) {
                steps[i]["uses"] = json!(n);
            }
            if !crossing.is_null() {
                steps[i]["crossing"] = crossing;
            }
        }
        options.push(json!({"selected":is_selected,"actions":actions,"steps":steps,
            "plan":review::economics(&full,min)?,"first_step":review::economics(&step,min)?,"blockers":blockers}));
    }
    let (pre, term, why) = d.gate(&d.start, &[]);
    let (generated, owned) = (generated_files(raw), owned(&base));
    let fixed = |id: &str| owned.get(id).is_some_and(|file| generated.contains(file));
    let recommendations = json!({"default_forecast":c.f.is_default(),"by_uses":by_uses,"horizon_days":c.p.horizon_days,"minimum_gain_min":min,
        "cut_bp":c.p.cut_bp,"lambda_bp":c.p.lambda_bp,"tail_bp":c.p.tail_bp,
        "basis":d.start.details["basis"],"stop":r.stop,"limit":limit,"omitted_extractions":omitted.actions,"omitted_links":omitted.links,"omitted_unranked":omitted.unranked,"generated_targets":omitted.generated.len(),"oversized_merges":omitted.merges.len(),
        "keep":{"selected":r.best.as_ref().is_some_and(|b|b.path.is_empty()),"net_milli_min":0,
            "cycle_modules":d.start.details["geometry"]["cycle_modules"],"admissible":pre==Check::Pass&&term==Check::Pass,"blockers":why},
        "options":options,"cut_plan":cuts::plan(raw, &uses, fixed, links::MAX_WORK),"excluded":projections.excluded});
    let denom = d.start.den;
    let conflicts = if r.status == solver::Status::Infeasible {
        d.rejected
            .borrow()
            .keys()
            .take(100)
            .cloned()
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let search = json!({"snapshot_id":sid,"domain_id":domain_id,"status":r.status,"decision":decision,"best":best,
 "gain_upper_milli_min":r.upper.map(|g|up(g,denom)).transpose()?,"evaluated":r.nodes,"admissible":d.admissible.get(),"reason":reason,"conflict":conflicts});
    let front=r.frontier.iter().take(250).map(|b|json!({"actions":b.path.iter().map(|&i|&d.ops[i].id).collect::<Vec<_>>(),"gain_numerator":b.value.gain.to_string(),"cost_min":b.value.migration,"risk_min":b.value.risk,"drift_n":b.value.drift})).collect::<Vec<_>>();
    let proof = json!({"evaluated_at_s":at,"stop":r.stop,"pruned":r.pruned,"unknown":r.unknown,"limit":limit,"ready":ready,"mode":mode,"domain_size":d.ops.len(),"catalogue":d.ops.iter().map(|a|json!({"id":a.id,"kind":a.kind,"reviewed":a.reviewed})).collect::<Vec<_>>(),"actions":chosen,
 "bound_numerators":[r.lower.map(|x|x.to_string()),r.upper.map(|x|x.to_string())],"regret_milli_min":r.regret.map(|x|up(x,denom)).transpose()?,
 "denominator":denom.to_string(),"rejections":d.rejected.into_inner(),"pareto":front,"front_count":r.frontier.len(),"front_complete":r.pareto_complete&&r.frontier.len()<=250,
 "observed":d.start.details,"target":details});
    let decision_id = hash(
        "d",
        &json!([
            &search,
            &proof["mode"],
            ready,
            &proof["rejections"],
            &proof["limit"],
            &proof["stop"],
            &proof["observed"]
        ]),
    );
    let mut report = json!({"search":search,"recommendations":recommendations,"decision_id":decision_id,"proof":proof,"first":first,"chosen":selected,"target_graph":target});
    // `reconcile` reads the plan alone and must keep the same perimeter.
    let excludes = c.applied_excludes(raw);
    if !excludes.is_empty() {
        report["exclude_paths"] = json!(excludes);
    }
    report["forecast"] = crate::forecast::binding(&report, raw);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_cannot_reach_a_forbidden_module_that_another_one_creates() {
        let mut c = Config::load(None, None, None).unwrap();
        let raw = json!({"graph":{"modules":[{"id":"b","path":"src/data/b.ts"}]}});
        let step = |id: &str, create: &[(&str, &str)], links: &[(&str, &str)]| Action {
            id: id.into(),
            create: create
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            add_edges: links
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            ..Action::default()
        };
        let steps = [
            step("first", &[("port", "src/ui/port.ts")], &[]),
            step("second", &[], &[("b", "port")]),
        ];
        for (from, kept) in [
            ("src/other", vec!["first", "second"]),
            ("src/data", vec!["first"]),
        ] {
            c.p.forbid_links = vec![crate::model::Boundary {
                from: from.into(),
                to: "src/ui".into(),
                reason: "apart".into(),
            }];
            let (mut ops, mut projections) = (steps.to_vec(), shared::Projections::default());
            respect_rules(&c, &raw, &mut ops, &mut projections);
            let ids: Vec<_> = ops.iter().map(|a| a.id.as_str()).collect();
            assert_eq!(ids, kept);
            assert_eq!(projections.excluded.len(), 2 - kept.len());
        }
        // Two steps offer the module in different places: any of them counts.
        let mut ops = vec![
            step("near", &[("port", "src/other/port.ts")], &[]),
            step("far", &[("port", "src/ui/port.ts")], &[]),
            step("use", &[], &[("b", "port")]),
        ];
        respect_rules(&c, &raw, &mut ops, &mut shared::Projections::default());
        let ids: Vec<_> = ops.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["near", "far"]);
    }

    #[test]
    fn only_very_large_graphs_get_fewer_evaluations() {
        assert_eq!(bounded(500, 654, 3000), 500);
        assert_eq!(bounded(500, 4000, 24_000), 26);
        assert_eq!(bounded(500, 50_000, 300_000), 4);
        assert_eq!(bounded(1, 50_000, 300_000), 1);
    }
}
