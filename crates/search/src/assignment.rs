//! Problème de placement statique sur des frontières de modules explicites.
use super::{Assessment, Candidate, Check, Limits, Problem, Value, search};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Module {
    id: String,
    #[serde(default)]
    min_size: u64,
    max_size: u64,
    #[serde(default)]
    opening_cost: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Component {
    id: String,
    size: u64,
    current: Option<String>,
    move_cost: u64,
    #[serde(default)]
    frozen: bool,
    allowed_modules: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    from: String,
    to: String,
    cost: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    components: Vec<Component>,
    modules: Vec<Module>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    #[serde(default)]
    forbidden_edges: Vec<[String; 2]>,
    #[serde(default)]
    acyclic: bool,
    budget: u64,
    max_nodes: usize,
    #[serde(default)]
    pareto: bool,
}

struct Assignment {
    input: Request,
    current: Vec<Option<usize>>,
    choices: Vec<Vec<usize>>,
    opening: Vec<u64>,
    forbidden: BTreeSet<(usize, usize)>,
    dependencies: Vec<(usize, usize, u64)>,
}

fn index<'a>(ids: impl Iterator<Item = &'a str>) -> Result<BTreeMap<&'a str, usize>, String> {
    let mut map = BTreeMap::new();
    for (i, id) in ids.enumerate() {
        if id.trim().is_empty() || map.insert(id, i).is_some() {
            return Err(format!("INVALID_ID {id:?}"));
        }
    }
    Ok(map)
}

impl Assignment {
    fn new(mut input: Request) -> Result<Self, String> {
        input.modules.sort_by(|a, b| a.id.cmp(&b.id));
        input.components.sort_by(|a, b| a.id.cmp(&b.id));
        let modules = index(input.modules.iter().map(|m| m.id.as_str()))?;
        let components = index(input.components.iter().map(|c| c.id.as_str()))?;
        let module = |s: &str| {
            modules
                .get(s)
                .copied()
                .ok_or_else(|| format!("UNKNOWN_MODULE {s:?}"))
        };
        let component = |s: &str| {
            components
                .get(s)
                .copied()
                .ok_or_else(|| format!("UNKNOWN_COMPONENT {s:?}"))
        };
        let mut opening = Vec::new();
        for m in &input.modules {
            if m.min_size > m.max_size {
                return Err(format!("INVALID_CAPACITY {:?}", m.id));
            }
            opening.push(m.opening_cost);
        }
        let mut current = Vec::new();
        let mut choices = Vec::new();
        for c in &input.components {
            if c.size == 0 {
                return Err(format!("INVALID_SIZE {:?}", c.id));
            }
            let home = c.current.as_deref().map(module).transpose()?;
            if let Some(i) = home {
                opening[i] = 0;
            } else if c.frozen {
                return Err(format!("NO_HOME_FOR_FROZEN {:?}", c.id));
            }
            let mut allowed = if let Some(ids) = &c.allowed_modules {
                ids.iter()
                    .map(|id| module(id))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                (0..modules.len()).collect()
            };
            if c.frozen {
                allowed.retain(|&i| Some(i) == home);
            }
            current.push(home);
            choices.push(allowed);
        }
        let mut forbidden = BTreeSet::new();
        for [a, b] in &input.forbidden_edges {
            forbidden.insert((module(a)?, module(b)?));
        }
        let mut dependencies = Vec::new();
        for d in &input.dependencies {
            dependencies.push((component(&d.from)?, component(&d.to)?, d.cost));
        }
        Ok(Self {
            input,
            current,
            choices,
            opening,
            forbidden,
            dependencies,
        })
    }

    fn detail(&self, c: &Candidate) -> serde_json::Value {
        let assignment: BTreeMap<_, _> = self
            .input
            .components
            .iter()
            .zip(&c.path)
            .map(|(item, &k)| (&item.id, &self.input.modules[k].id))
            .collect();
        serde_json::json!({
            "assignment":assignment,
            "total_cost":(-c.value.gain).to_string(),
            "migration_cost":c.value.migration.to_string(),
            "crossing_cost":c.value.drift.to_string(),
            "crossing_edges":c.value.risk.to_string()
        })
    }
}

fn acyclic(adjacency: &[Vec<usize>]) -> bool {
    let mut degrees = vec![0usize; adjacency.len()];
    for &v in adjacency.iter().flatten() {
        degrees[v] += 1;
    }
    let mut pending: Vec<usize> = (0..degrees.len()).filter(|&v| degrees[v] == 0).collect();
    let mut count = 0;
    while let Some(u) = pending.pop() {
        count += 1;
        for &v in &adjacency[u] {
            degrees[v] -= 1;
            if degrees[v] == 0 {
                pending.push(v);
            }
        }
    }
    count == adjacency.len()
}

fn sum(x: i128, y: impl Into<i128>) -> Result<i128, String> {
    x.checked_add(y.into())
        .ok_or_else(|| "NUMERIC_OVERFLOW".into())
}

impl Problem for Assignment {
    // Le chemin encode le placement complet du préfixe. Aucune matrice de
    // dépendances n'est conservée pour chaque état dans la file de priorité.
    type State = ();
    fn root(&self) -> Result<(), String> {
        Ok(())
    }
    fn actions(&self, _: &(), path: &[usize]) -> Result<Vec<usize>, String> {
        Ok(self.choices.get(path.len()).cloned().unwrap_or_default())
    }
    fn apply(&self, _: &(), _: &[usize], _: usize) -> Result<(), String> {
        Ok(())
    }

    fn assess(&self, _: &(), path: &[usize]) -> Result<Assessment, String> {
        let reject = Assessment {
            prefix: Check::Fail,
            terminal: Check::Fail,
            upper: None,
            value: None,
        };
        let m = self.input.modules.len();
        let mut load = vec![0u64; m];
        let mut migration = 0;
        for (i, &k) in path.iter().enumerate() {
            let item = &self.input.components[i];
            if item.size > self.input.modules[k].max_size - load[k] {
                return Ok(reject);
            }
            if load[k] == 0 {
                migration = sum(migration, self.opening[k])?;
            }
            if self.current[i] != Some(k) {
                migration = sum(migration, item.move_cost)?;
            }
            load[k] += item.size;
        }
        if migration > i128::from(self.input.budget) {
            return Ok(reject);
        }
        let mut adjacency = vec![Vec::new(); m];
        let (mut crossings, mut cut) = (0, 0);
        for &(from, to, cost) in &self.dependencies {
            let (Some(&u), Some(&v)) = (path.get(from), path.get(to)) else {
                continue;
            };
            if self.forbidden.contains(&(u, v)) {
                return Ok(reject);
            }
            if u != v {
                crossings += 1;
                cut = sum(cut, cost)?;
                if self.input.acyclic {
                    adjacency[u].push(v);
                }
            }
        }
        if self.input.acyclic && !acyclic(&adjacency) {
            return Ok(reject);
        }
        let terminal = path.len() == self.input.components.len()
            && load
                .iter()
                .zip(&self.input.modules)
                .all(|(&n, k)| n == 0 || n >= k.min_size);
        // Les décisions déjà prises ne peuvent être annulées en prolongeant ce
        // préfixe. Les coûts futurs sont positifs ou nuls.
        let gain = -sum(migration, cut)?;
        Ok(Assessment {
            prefix: Check::Pass,
            terminal: if terminal { Check::Pass } else { Check::Fail },
            upper: Some(gain),
            value: terminal.then_some(Value {
                gain,
                migration,
                drift: cut,
                risk: crossings,
            }),
        })
    }
}

/// Lit une demande JSON stricte et renvoie le certificat de coût minimal.
/// Les champs de coût sont des chaînes décimales exactes.
pub fn assign_json(input: &str) -> Result<String, String> {
    let request = serde_json::from_str(input).map_err(|e| format!("INVALID_JSON {e}"))?;
    let problem = Assignment::new(request)?;
    let limits = Limits {
        max_depth: problem.input.components.len(),
        max_nodes: problem.input.max_nodes,
        pareto: problem.input.pareto,
    };
    let report = search(&problem, limits, || false)?;
    let out = serde_json::json!({
        "status":report.status, "stop":report.stop,
        "nodes":report.nodes, "pruned":report.pruned, "unknown":report.unknown,
        "lower_cost":report.upper.map(|n|(-n).to_string()),
        "upper_cost":report.lower.map(|n|(-n).to_string()),
        "regret":report.regret.map(|n|n.to_string()),
        "best":report.best.as_ref().map(|c|problem.detail(c)),
        "alternatives":report.alternatives.iter().map(|c|problem.detail(c)).collect::<Vec<_>>(),
        "pareto_complete":report.pareto_complete
    });
    serde_json::to_string_pretty(&out).map_err(|e| e.to_string())
}
