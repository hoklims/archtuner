//! Entrées de l'hôte et projection des dépendances sur les modules.
use crate::{J, R, hash, read};
use architecture_reference::graph_core;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::path::Path;
pub const OPERATORS: [&str; 7] = [
    "share_rule",
    "import_directly",
    "move_symbol",
    "introduce_port",
    "split_module",
    "merge_modules",
    "create_module",
];
pub const B: i128 = 10_000;
pub fn ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && !matches!(s, "." | "..")
}
pub fn relative(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && !s.contains([':', '\\', '\0'])
        && s.split('/').all(|c| !matches!(c, "" | "." | ".."))
}
pub fn exclude_pattern(s: &str) -> bool {
    let trimmed = s.strip_suffix('/').unwrap_or(s);
    !trimmed.is_empty()
        && s.len() <= 180
        && !s.contains([':', '\\', '\0'])
        && !s.chars().any(char::is_control)
        && trimmed.split('/').all(|c| !matches!(c, "" | "." | ".."))
}
pub fn exclude_patterns(list: &[String]) -> bool {
    list.len() <= 256 && list.iter().all(|s| exclude_pattern(s))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    pub id: String,
    pub weight_bp: u16,
    pub good: i64,
    pub bad: i64,
    pub epsilon_bp: u16,
    pub unit: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub kind: String,
    pub phase: String,
    pub scope: String,
    pub parameters: Map<String, String>,
    pub reason: String,
}
/// Files under `from` must not import files under `to`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boundary {
    pub from: String,
    pub to: String,
    pub reason: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: String,
    pub project: String,
    pub horizon_days: u32,
    pub units: String,
    pub cut_bp: u16,
    pub lambda_bp: u16,
    pub tail_bp: u16,
    pub budget_min: i64,
    pub minimum_gain_min: i64,
    pub open_bp: u16,
    pub rearm_bp: u16,
    pub observations: u8,
    pub cooldown_hours: u32,
    pub min_coverage_bp: u16,
    pub depth: usize,
    pub radius: usize,
    pub max_nodes: usize,
    pub max_files: usize,
    pub operators: Vec<String>,
    pub metrics: Vec<Metric>,
    pub rules: Vec<Rule>,
    pub execution: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbid_links: Vec<Boundary>,
}
impl Policy {
    /// Paths of the settings of a folder start at that folder, also when the whole
    /// repository is read.
    pub fn start_at(&mut self, folder: &str) {
        if folder.is_empty() {
            return;
        }
        let parts = self.forbid_links.iter_mut();
        let parts = parts.flat_map(|b| [&mut b.from, &mut b.to]);
        for path in self.exclude_paths.iter_mut().chain(parts) {
            *path = format!("{folder}{}", path.trim());
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub id: String,
    pub mass_bp: u16,
    pub frequency: Map<String, i64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Forecast {
    pub forecast_id: String,
    pub horizon_days: u32,
    pub scenarios: Vec<Scenario>,
    pub module_bit_order: Vec<String>,
    pub additional_copy_min: i64,
    pub setup_min: i64,
    pub connect_min: i64,
    pub previous_drift_bp: Option<u16>,
    pub previous_source_id: Option<String>,
    pub source_id: Option<String>,
    pub intent_id: String,
    pub domain_id: String,
    pub observed_only: bool,
    pub per_consumer_min: i64,
    pub per_edge_min: i64,
    pub per_cycle_min: i64,
    pub units_min: Map<String, i64>,
    pub ticket_family: Option<String>,
}
impl Forecast {
    fn built_in() -> Self {
        serde_json::from_str(include_str!("../examples/default-forecast.json")).unwrap()
    }
    /// Whether the values are the built-in ones, whatever the `forecast_id`.
    pub fn default_values(&self) -> bool {
        let forecast_id = Self::built_in().forecast_id;
        Self {
            forecast_id,
            ..self.clone()
        }
        .is_default()
    }
    /// Whether nobody stated these assumptions for the project. A new
    /// `forecast_id` is enough to adopt them.
    pub fn is_default(&self) -> bool {
        let known = Self {
            previous_drift_bp: None,
            previous_source_id: None,
            source_id: None,
            ..self.clone()
        };
        serde_json::to_value(known).ok() == serde_json::to_value(Self::built_in()).ok()
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub kind: String,
    pub subject: String,
    pub targets: Vec<String>,
    pub files: Vec<String>,
    pub cost_min: i64,
    pub risk_min: i64,
    pub scenario_cost_min: Map<String, i64>,
    pub savings: Map<String, i64>,
    pub remove_edges: Vec<(String, String)>,
    pub add_edges: Vec<(String, String)>,
    /// Generated projections can add or retain a dependency for calls
    /// without requiring an import from the original caller.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub method_edges: Vec<(String, String)>,
    pub create: Map<String, String>,
    pub retire: Vec<String>,
    pub requires: Vec<String>,
    pub conflicts: Vec<String>,
    pub group: String,
    pub reviewed: bool,
    pub evidence: Vec<String>,
    pub intent: Option<String>,
}
impl Action {
    pub fn wire(&self) -> J {
        let mut post: Vec<String> = self
            .remove_edges
            .iter()
            .map(|(a, b)| format!("absent {a} -> {b}"))
            .chain(
                self.add_edges
                    .iter()
                    .map(|(a, b)| format!("present {a} -> {b}")),
            )
            .collect();
        post.push("public_contracts_unchanged".into());
        json!({"kind":self.kind,"subject":self.subject,"targets":self.targets,"files":self.files,"pre":self.evidence,"post":post})
    }
    pub fn touches(&self) -> Set<String> {
        self.targets
            .iter()
            .chain(self.retire.iter())
            .chain(self.create.keys())
            .chain(
                self.remove_edges
                    .iter()
                    .chain(self.add_edges.iter())
                    .flat_map(|(a, b)| [a, b]),
            )
            .cloned()
            .collect()
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Catalog {
    pub actions: Vec<Action>,
    pub focus: Vec<String>,
    pub discover: bool,
    pub discovery_cost_min: i64,
    pub contracts: Vec<String>,
    pub group_members: Map<String, Vec<String>>,
    pub frozen: Map<String, String>,
    pub facts: Map<String, Measurement>,
    pub planned_families: Vec<String>,
    pub zone: Option<String>,
    pub exceptions: Vec<Exception>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exception {
    pub rule_id: String,
    pub source_id: String,
    pub witness_id: String,
    pub approved_by: String,
    pub reason: String,
    pub expires_at_s: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub value: i64,
    pub unit: String,
    pub observed_at_s: u64,
    pub source_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub p: Policy,
    pub f: Forecast,
    pub cat: Catalog,
}
impl Config {
    pub fn load(policy: Option<&Path>, forecast: Option<&Path>, catalog: Option<&Path>) -> R<Self> {
        let p = match policy {
            Some(path) => read(path)?,
            None => serde_json::from_str(include_str!("../examples/default-policy.json")).unwrap(),
        };
        let f = match forecast {
            Some(path) => read(path)?,
            None => Forecast::built_in(),
        };
        let cat = match catalog {
            Some(path) => read(path)?,
            None => Catalog {
                discover: true,
                discovery_cost_min: 120,
                ..Default::default()
            },
        };
        let c = Self { p, f, cat };
        c.validate()?;
        Ok(c)
    }
    /// The exclusions this capture followed. Only the portable profile does.
    pub fn applied_excludes(&self, raw: &J) -> &[String] {
        if raw["coverage"]["profile"] == "portable-static-v1" {
            &self.p.exclude_paths
        } else {
            &[]
        }
    }
    pub fn validate(&self) -> R<()> {
        let p = &self.p;
        let f = &self.f;
        let cat = &self.cat;
        let mut ids = Set::new();
        if cat.zone.as_ref().is_some_and(|s| !ident(s))
            || cat.actions.len() > 4096
            || cat.focus.iter().any(|id| !ident(id))
        {
            return Err("INVALID_ZONE".into());
        }
        if p.version != "1.0"
            || p.units != "minute"
            || !ident(&p.project)
            || !(1..=3650).contains(&p.horizon_days)
            || p.cut_bp > 10000
            || p.lambda_bp > 10000
            || !(1..=10000).contains(&p.tail_bp)
            || (p.cut_bp > 0 && p.lambda_bp > 0)
            || p.rearm_bp >= p.open_bp
            || p.open_bp > 10000
            || p.min_coverage_bp > 10000
            || p.budget_min < 0
            || p.minimum_gain_min < 0
            || p.budget_min > 9_007_199_254_740_991
            || p.minimum_gain_min > 9_007_199_254_740_991
            || !(1..=20).contains(&p.observations)
            || p.cooldown_hours > 8760
            || p.depth > 64
            || p.radius > 64
            || !(1..=100000000).contains(&p.max_nodes)
            || !(1..=10000).contains(&p.max_files)
            || !matches!(p.execution.as_str(), "isolated_patch" | "advisory")
            || p.operators.is_empty()
            || p.operators
                .iter()
                .any(|a| !OPERATORS.contains(&a.as_str()) || !ids.insert(a.clone()))
            || p.metrics.len() > 100
            || p.rules.len() > 100
        {
            return Err("INVALID_POLICY: profile or limits".into());
        }
        if !exclude_patterns(&p.exclude_paths) {
            return Err("INVALID_POLICY: exclude_paths".into());
        }
        if p.forbid_links.len() > 100 {
            return Err("INVALID_POLICY: forbid_links has more than 100 rules".into());
        }
        for (i, b) in p.forbid_links.iter().enumerate() {
            let problem = if !exclude_pattern(&b.from) {
                "from must be a path such as src/ui or a pattern such as **/*.view.ts"
            } else if !exclude_pattern(&b.to) {
                "to must be a path such as src/ui or a pattern such as **/*.view.ts"
            } else if b.from == b.to {
                "from and to are the same"
            } else if b.reason.trim().is_empty() {
                "the reason is empty"
            } else if b.reason.chars().count() > 180 || b.reason.chars().any(char::is_control) {
                "the reason must be one line of 180 characters at most"
            } else if p.forbid_links[..i].contains(b) {
                "it is there twice"
            } else {
                continue;
            };
            return Err(format!(
                "INVALID_POLICY: forbid_links, rule {}: {problem}",
                i + 1
            ));
        }
        ids.clear();
        let mut weights = 0u32;
        for m in &p.metrics {
            if !ident(&m.id)
                || !ids.insert(m.id.clone())
                || m.good == m.bad
                || m.epsilon_bp > 10000
                || !ident(&m.unit)
                || m.good.unsigned_abs() > 9_007_199_254_740_991
                || m.bad.unsigned_abs() > 9_007_199_254_740_991
            {
                return Err(format!("INVALID_POLICY: metric {}", m.id));
            }
            let unit = match m.id.as_str() {
                "cycles_bp" | "propagation_bp" | "instability_bp" => "bp",
                "duplicate_work" | "future_work" => "minute",
                "edges" | "modules" | "cycle_modules" | "max_fan_out" | "max_fan_in" => "count",
                _ => &m.unit,
            };
            if unit != m.unit {
                return Err(format!("INVALID_POLICY: {} expects {unit}", m.id));
            }
            weights += m.weight_bp as u32;
        }
        if weights != 10000 {
            return Err("INVALID_POLICY: weights must sum to 10000".into());
        }
        for r in &p.rules {
            let required: &[&str] = match r.kind.as_str() {
                "forbid_edge" | "forbid_path" => &["from", "to", "edge_kind"],
                "acyclic" => &["projection"],
                "freeze" => &["source_id"],
                "public_contract" => &["contract"],
                "unique_rule" => &["rule_id", "consumer_group"],
                "metric_limit" => &["metric", "operator", "value", "unit", "max_age_s"],
                _ => return Err(format!("INVALID_POLICY: rule {}", r.kind)),
            };
            if !ident(&r.id)
                || !ident(&r.scope)
                || !ids.insert(r.id.clone())
                || r.reason.is_empty()
                || r.reason.chars().count() > 180
                || !matches!(r.phase.as_str(), "invariant" | "terminal")
                || r.parameters.len() != required.len()
                || required.iter().any(|k| {
                    r.parameters
                        .get(*k)
                        .is_none_or(|s| s.is_empty() || s.len() > 180)
                })
            {
                return Err(format!("INVALID_POLICY: {}", r.id));
            }
            let v = &r.parameters;
            if r.kind == "metric_limit"
                && (!matches!(v["operator"].as_str(), "le" | "ge")
                    || v["value"].parse::<i64>().is_err()
                    || v["max_age_s"].parse::<u64>().is_err()
                    || !p
                        .metrics
                        .iter()
                        .any(|m| m.id == v["metric"] && m.unit == v["unit"]))
            {
                return Err("INVALID_POLICY: metric_limit".into());
            }
            if r.kind == "acyclic"
                && !matches!(
                    v["projection"].as_str(),
                    "production" | "modules" | "imports"
                )
            {
                return Err("INVALID_POLICY: projection".into());
            }
            if r.kind.starts_with("forbid_")
                && !matches!(v["edge_kind"].as_str(), "any" | "import" | "dependency")
            {
                return Err("INVALID_POLICY: edge_kind".into());
            }
        }
        if f.horizon_days != p.horizon_days
            || f.scenarios.is_empty()
            || f.scenarios.len() > 1000
            || !ident(&f.forecast_id)
            || !ident(&f.intent_id)
            || !ident(&f.domain_id)
            || f.module_bit_order.len() > 10
            || [
                f.setup_min,
                f.connect_min,
                f.additional_copy_min,
                f.per_edge_min,
                f.per_consumer_min,
                f.per_cycle_min,
                cat.discovery_cost_min,
            ]
            .into_iter()
            .chain(f.units_min.values().copied())
            .any(|x| !(0..=1_000_000_000).contains(&x))
        {
            return Err("INVALID_FORECAST: horizon or costs".into());
        }
        let mut scenarios = Set::new();
        let mut mass = 0u64;
        for s in &f.scenarios {
            mass += s.mass_bp as u64;
            if s.mass_bp == 0
                || !ident(&s.id)
                || !scenarios.insert(s.id.clone())
                || s.frequency.len() > 1000
                || s.frequency
                    .iter()
                    .any(|(k, &v)| !ident(k) || !(0..=1_000_000).contains(&v))
            {
                return Err("INVALID_FORECAST: scenario".into());
            }
        }
        if mass != 10000 {
            return Err("INVALID_FORECAST: probabilities must sum to 10000".into());
        }
        let mut action_ids = Set::new();
        for a in &cat.actions {
            if (a.kind == "merge_modules" && (a.targets.len() != 1 || a.retire.is_empty()))
                || !a.method_edges.is_empty()
                || !ident(&a.id)
                || a.id.starts_with("generated.")
                || (!a.group.is_empty() && !ident(&a.group))
                || !action_ids.insert(a.id.clone())
                || !ident(&a.subject)
                || !OPERATORS.contains(&a.kind.as_str())
                || a.targets.iter().any(|t| !ident(t))
                || a.targets.len() > 32
                || a.files.len() > 128
                || a.files.iter().any(|x| !relative(x))
                || a.create
                    .iter()
                    .any(|(id, file)| !ident(id) || !relative(file) || !a.files.contains(file))
                || a.evidence.len() > 100
                || a.evidence.iter().any(|e| e.is_empty() || e.len() > 180)
                || a.remove_edges.len() + a.add_edges.len() > 99
                || a.remove_edges
                    .iter()
                    .chain(a.add_edges.iter())
                    .any(|(u, v)| !ident(u) || !ident(v) || u.len() + v.len() > 164)
                || a.scenario_cost_min.keys().any(|id| !scenarios.contains(id))
                || a.scenario_cost_min
                    .values()
                    .copied()
                    .chain([a.cost_min, a.risk_min])
                    .any(|v| !(0..=1_000_000_000).contains(&v))
                || a.savings.values().any(|x| x.unsigned_abs() > 1_000_000_000)
                || (a.reviewed
                    && (a.evidence.is_empty()
                        || a.files.is_empty()
                        || (a.remove_edges.is_empty()
                            && a.add_edges.is_empty()
                            && a.create.is_empty()
                            && a.retire.is_empty())))
            {
                return Err(format!("INVALID_CATALOG: {}", a.id));
            }
        }
        for a in &cat.actions {
            if a.requires
                .iter()
                .chain(a.conflicts.iter())
                .any(|b| !action_ids.contains(b) || b == &a.id)
            {
                return Err("INVALID_CATALOG: references".into());
            }
        }
        let mut seen = Set::new();
        while let Some(a) = cat
            .actions
            .iter()
            .find(|a| !seen.contains(&a.id) && a.requires.iter().all(|d| seen.contains(d)))
        {
            seen.insert(a.id.clone());
        }
        let mut exceptions = Set::new();
        for x in &cat.exceptions {
            if !exceptions.insert((&x.rule_id, &x.source_id, &x.witness_id))
                || !p.rules.iter().any(|r| {
                    r.id == x.rule_id
                        && matches!(
                            r.kind.as_str(),
                            "forbid_edge" | "forbid_path" | "acyclic" | "metric_limit"
                        )
                })
                || !ident(&x.approved_by)
                || x.reason.trim().is_empty()
                || x.reason.len() > 500
                || !x.source_id.starts_with("src_")
                || !x.witness_id.starts_with("w_")
                || x.expires_at_s == 0
                || x.expires_at_s > 9_007_199_254_740_991
            {
                return Err("INVALID_EXCEPTION".into());
            }
        }
        if seen.len() != cat.actions.len() {
            return Err("INVALID_CATALOG: cyclic prerequisites".into());
        }
        Ok(())
    }
    pub fn zone(&self) -> &str {
        self.cat.zone.as_deref().unwrap_or(&self.p.project)
    }
    pub fn policy_id(&self) -> String {
        hash("pol", &self.p)
    }
    pub fn source_id(raw: &J) -> String {
        hash("src", &raw["files"])
    }
    pub fn snapshot_id(&self, raw: &J) -> String {
        self.snapshot_at(raw, crate::now())
    }
    pub fn freshness(&self, at: u64) -> J {
        let exceptions = self
            .cat
            .exceptions
            .iter()
            .map(|x| at < x.expires_at_s)
            .collect::<Vec<_>>();
        let mut facts = Vec::new();
        for (k, v) in &self.cat.facts {
            facts.push(at >= v.observed_at_s);
            for r in &self.p.rules {
                if r.kind == "metric_limit" && r.parameters["metric"] == *k {
                    facts.push(
                        at.saturating_sub(v.observed_at_s)
                            <= r.parameters["max_age_s"].parse::<u64>().unwrap_or(0),
                    );
                }
            }
        }
        json!([exceptions, facts])
    }
    pub fn snapshot_at(&self, raw: &J, at: u64) -> String {
        hash(
            "s",
            &json!([
                self,
                raw,
                self.freshness(at),
                env!("CARGO_PKG_VERSION"),
                crate::build_id()
            ]),
        )
    }
}

/// Every import behind this link is erased before the program runs.
pub fn type_only(edge: &J) -> bool {
    edge["kinds"]["typeOnly"]
        .as_u64()
        .is_some_and(|n| n > 0 && edge["weight"] == n)
}
/// The import to show for a link, preferably one that exists at runtime.
pub fn site(edge: &J) -> &J {
    edge["evidence"]
        .as_array()
        .and_then(|v| v.iter().find(|e| e["typeOnly"] != true))
        .unwrap_or(&edge["evidence"][0])
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub nodes: Set<String>,
    pub edges: Set<(String, String)>,
    /// Links that count for reach and degrees but cannot close a cycle.
    pub type_only: Set<(String, String)>,
    pub owners: Map<String, String>,
    pub imports: Set<(String, String)>,
    pub complete: bool,
    pub total: bool,
    pub api: bool,
}
impl Graph {
    pub fn from_snapshot(raw: &J) -> R<Self> {
        let g = &raw["graph"];
        let c = &raw["coverage"];
        let mut x = Self {
            complete: c["imports_complete"] == true,
            total: c["complete"] == true,
            api: c["public_api_complete"] == true,
            ..Default::default()
        };
        for m in g["modules"].as_array().ok_or("INVALID_GRAPH")? {
            let id = m["id"].as_str().ok_or("INVALID_MODULE")?.to_owned();
            if !x.nodes.insert(id) {
                return Err("duplicate module".into());
            }
        }
        for e in g["edges"].as_array().ok_or("INVALID_EDGES")? {
            let a = e["from"].as_str().ok_or("bad source")?.to_owned();
            let b = e["to"].as_str().ok_or("bad target")?.to_owned();
            if !x.nodes.contains(&a) || !x.nodes.contains(&b) {
                return Err("unknown edge".into());
            }
            if e["kinds"]["import"].as_u64().unwrap_or(0) > 0 {
                x.imports.insert((a.clone(), b.clone()));
            }
            // Several entries can describe one pair. A single runtime one is enough.
            let pair = (a, b);
            if !type_only(e) {
                x.type_only.remove(&pair);
            } else if !x.edges.contains(&pair) {
                x.type_only.insert(pair.clone());
            }
            x.edges.insert(pair);
        }
        if let Some(o) = g["fileModules"].as_object() {
            for (k, v) in o {
                x.owners
                    .insert(k.clone(), v.as_str().ok_or("bad owner")?.to_owned());
            }
        }
        Ok(x)
    }
    /// Links that exist when the program runs. Only these can close a cycle.
    pub fn runtime(&self) -> Set<(String, String)> {
        self.edges.difference(&self.type_only).cloned().collect()
    }
    pub fn stats(&self) -> Vec<graph_core::Stats> {
        let nodes = self.nodes.iter().map(String::as_str).collect::<Vec<_>>();
        let analyze = |edges: &Set<(String, String)>| {
            let edges = edges
                .iter()
                .map(|(a, b)| (a.as_str(), b.as_str()))
                .collect::<Vec<_>>();
            graph_core::analyze(&nodes, &edges).expect("internal graph closed over nodes")
        };
        let mut stats = analyze(&self.edges);
        if !self.type_only.is_empty() {
            for (all, runtime) in stats.iter_mut().zip(analyze(&self.runtime())) {
                all.cycle = runtime.cycle;
            }
        }
        stats
    }
    pub fn neighborhood(&self, roots: &[String], radius: usize) -> Set<String> {
        if roots.is_empty() {
            return self.nodes.clone();
        }
        let mut scope: Set<_> = roots.iter().cloned().collect();
        for _ in 0..radius {
            let mut next = scope.clone();
            for (a, b) in &self.edges {
                if scope.contains(a) || scope.contains(b) {
                    next.insert(a.clone());
                    next.insert(b.clone());
                }
            }
            if next == scope {
                break;
            }
            scope = next;
        }
        scope
    }
    pub fn apply(&self, a: &Action) -> Option<Self> {
        if a.method_edges.iter().any(|e| {
            if a.reviewed || a.remove_edges.contains(e) {
                return true;
            }
            match a.kind.as_str() {
                "introduce_port" => {
                    !a.add_edges.contains(e)
                        || !a.create.contains_key(&e.1)
                        || a.targets.contains(&e.0)
                }
                "split_module" => {
                    !a.id.starts_with("generated.split.")
                        || e.1 != a.subject
                        || !self.imports.contains(e)
                        || !a
                            .add_edges
                            .iter()
                            .any(|(caller, target)| *caller == e.0 && a.create.contains_key(target))
                }
                _ => true,
            }
        }) {
            return None;
        }
        let mut n = self.clone();
        for (k, v) in &a.create {
            if !n.nodes.insert(k.clone()) || n.owners.insert(v.clone(), k.clone()).is_some() {
                return None;
            }
        }
        for e in &a.remove_edges {
            if !n.edges.remove(e) {
                return None;
            }
            n.imports.remove(e);
            n.type_only.remove(e);
        }
        for e in &a.add_edges {
            if !n.nodes.contains(&e.0) || !n.nodes.contains(&e.1) || !n.edges.insert(e.clone()) {
                return None;
            }
            n.imports.insert(e.clone());
        }
        for edge in &a.method_edges {
            n.imports.remove(edge);
        }
        if a.kind == "merge_modules"
            && let [target] = &a.targets[..]
        {
            // A redirected link keeps its nature, unless a runtime link joins it.
            let moved = |id: &String| if a.retire.contains(id) { target } else { id }.clone();
            let (types, runtime): (Vec<_>, Vec<_>) = a
                .remove_edges
                .iter()
                .partition(|e| self.type_only.contains(*e));
            for e in types {
                let pair = (moved(&e.0), moved(&e.1));
                if n.edges.contains(&pair) && !self.edges.contains(&pair) {
                    n.type_only.insert(pair);
                }
            }
            for e in runtime {
                n.type_only.remove(&(moved(&e.0), moved(&e.1)));
            }
        }
        for k in &a.retire {
            if n.edges.iter().any(|(i, j)| i == k || j == k) || !n.nodes.remove(k) {
                return None;
            }
            n.owners.retain(|_, v| v != k)
        }
        Some(n)
    }
    pub fn first_file(&self, k: &str) -> String {
        self.owners
            .iter()
            .find(|(_, id)| id.as_str() == k)
            .map(|(f, _)| f.clone())
            .unwrap_or_else(|| format!("src/{k}.rs"))
    }
    pub fn export(&self, base: &J) -> J {
        let mut g = base.clone();
        let stats = self.stats();
        g["fileModules"] = json!(self.owners);
        g["modules"]=J::Array(stats.iter().map(|r|{
 let file=self.first_file(&r.id);
 let mut m=base["modules"].as_array().and_then(|v|v.iter().find(|m|m["id"]==r.id)).cloned().unwrap_or_else(||json!({"id":r.id,"label":r.id,"files":1,"loc":0,"entry":[file],"path":file}));
 m["fanIn"]=json!(r.fan_in);m["fanOut"]=json!(r.fan_out);m["instability"]=json!(r.instability().map(|(v,t)|v as f64/t as f64));m
 }).collect());
        let old: Map<_, _> = base["edges"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                (
                    (
                        e["from"].as_str().unwrap_or(""),
                        e["to"].as_str().unwrap_or(""),
                    ),
                    e,
                )
            })
            .collect();
        g["edges"]=J::Array(self.edges.iter().map(|pair|{
            let (a,b)=pair;
            let imported=self.imports.contains(pair);
            let types=self.type_only.contains(pair);
            if let Some(edge) = old.get(&(a.as_str(),b.as_str()))
                && (edge["kinds"]["import"].as_u64().unwrap_or(0)>0)==imported
                && type_only(edge)==types {
                return (*edge).clone();
            }
            let kind=if imported {"import"} else {"projected"};
            let mut edge=json!({"from":a,"to":b,"weight":1,"kinds":{(kind):1},
                "evidence":[{"file":self.first_file(a),"line":1,"to":self.first_file(b),"contexts":["simulation"]}]});
            if types {
                edge["kinds"]["typeOnly"]=json!(1);
                edge["evidence"][0]["typeOnly"]=json!(true);
            }
            edge
        }).collect());
        g["repository"]["projection"] = json!("simulation");
        g
    }
}
/// Where to create a module. Rust keeps `src`, other languages the folder and
/// the extension of a neighbour. A contract contains no JSX.
pub fn new_file(id: &str, neighbour: &str, taken: impl Fn(&str) -> bool) -> String {
    let (mut folder, name) = neighbour.rsplit_once('/').unwrap_or(("", neighbour));
    let ext = match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("rs") | None => return format!("src/{id}.rs"),
        Some("tsx") => "ts",
        Some("jsx") => "js",
        Some(ext) => ext,
    };
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("_{n}")
        };
        let slash = if folder.is_empty() { "" } else { "/" };
        let file = format!("{folder}{slash}{id}{suffix}.{ext}");
        if taken(&file) {
            n += 1;
        } else if relative(&file) || folder.is_empty() {
            return file;
        } else {
            // Too long: move up, the contract can live closer to the root.
            folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    }
}
pub fn path(edges: &Set<(String, String)>, from: &str, to: &str) -> bool {
    let mut queue = vec![from.to_owned()];
    let mut seen = Set::new();
    while let Some(v) = queue.pop() {
        if !seen.insert(v.clone()) {
            continue;
        }
        for (a, b) in edges
            .range((v.clone(), String::new())..)
            .take_while(|(a, _)| a == &v)
        {
            let _ = a;
            if b == to {
                return true;
            }
            queue.push(b.clone());
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_are_free_and_keep_a_valid_path() {
        let free = |_: &str| false;
        assert_eq!(new_file("p", "lib/a.tsx", free), "lib/p.ts");
        assert_eq!(new_file("p", "a.py", free), "p.py");
        assert_eq!(new_file("p", "crates/x/src/a.rs", free), "src/p.rs");
        let taken = |f: &str| f == "lib/p.ts" || f == "lib/p_2.ts";
        assert_eq!(new_file("p", "lib/a.ts", taken), "lib/p_3.ts");
        let deep = format!("{}/{}/a.ts", "x".repeat(80), "y".repeat(90));
        let file = new_file("port_0123456789ab", &deep, free);
        assert_eq!(file, format!("{}/port_0123456789ab.ts", "x".repeat(80)));
        assert!(relative(&file));
    }
}
