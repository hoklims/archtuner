//! Mesures du graphe, logique à trois valeurs et calcul économique.
use crate::{J, R, model::*};
use architecture_reference::decision::{self, Fraction};
use serde_json::json;
use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Clone, Debug)]
pub struct Evaluation {
    pub score: J,
    pub details: J,
    pub failures: Vec<String>,
    pub unknown: Vec<String>,
    pub low: i128,
    pub high: i128,
    pub cost: i64,
    pub risk: i64,
    pub gain: i128,
    pub den: i128,
    pub worst_base: i64,
    pub losses: Map<String, (i128, i128)>,
    pub money: Vec<J>,
}
fn minutes(x: i128) -> R<i64> {
    if !(0..=9_007_199_254_740_991).contains(&x) {
        return Err("NUMERIC_OVERFLOW or negative absolute cost".into());
    }
    Ok(x as i64)
}
pub fn down(n: i128, d: i128) -> R<i64> {
    let q = n.checked_mul(1000).ok_or("NUMERIC_OVERFLOW")?.div_euclid(d);
    if q.unsigned_abs() > 9_007_199_254_740_991 {
        return Err("NUMERIC_OVERFLOW".into());
    }
    Ok(q as i64)
}
pub fn up(n: i128, d: i128) -> R<i64> {
    Ok(-down(n.checked_neg().ok_or("NUMERIC_OVERFLOW")?, d)?)
}
type Impacts = Map<String, (i64, i64, bool)>;
pub fn geometry(g: &Graph) -> (Map<String, i64>, Impacts) {
    let mut m = Map::new();
    let mut impacts = Map::new();
    let stats = g.stats();
    let n = stats.len() as i128;
    m.insert("edges".into(), g.edges.len() as i64);
    m.insert("modules".into(), n as i64);
    let mut consumers = 0i128;
    let mut cycles = 0i128;
    for r in &stats {
        consumers += r.consumers as i128;
        cycles += i128::from(r.cycle);
        impacts.insert(
            r.id.clone(),
            (r.consumers as i64, r.fan_out as i64, r.cycle),
        );
    }
    m.insert("cycle_modules".into(), cycles as i64);
    if n > 0 {
        m.insert("cycles_bp".into(), ((cycles * B + n - 1) / n) as i64);
        let d = (n * (n - 1)).max(1);
        m.insert(
            "propagation_bp".into(),
            ((consumers * B + d - 1) / d) as i64,
        );
        m.insert(
            "max_fan_in".into(),
            stats.iter().map(|r| r.fan_in as i64).max().unwrap_or(0),
        );
        m.insert(
            "max_fan_out".into(),
            stats.iter().map(|r| r.fan_out as i64).max().unwrap_or(0),
        );
        if let Some(max) = stats
            .iter()
            .filter_map(|s| s.instability())
            .map(|(a, b)| (a * 10000).div_ceil(b))
            .max()
        {
            m.insert("instability_bp".into(), max as i64);
        }
    }
    (m, impacts)
}
fn cost(
    f: &Forecast,
    s: &Scenario,
    g: &Graph,
    impacts: &Map<String, (i64, i64, bool)>,
    actions: &[&Action],
) -> R<(i64, i64)> {
    let (mut total, mut dup) = (0i128, 0i128);
    for (k, &freq) in &s.frequency {
        let mut unit = i128::from(*f.units_min.get(k).unwrap_or(&0));
        if !f.module_bit_order.is_empty() {
            let n = f
                .module_bit_order
                .iter()
                .filter(|from| g.edges.contains(&((*from).clone(), k.clone())))
                .count();
            let copies = f.module_bit_order.len().saturating_sub(n) + usize::from(n > 0);
            let extra = copies.saturating_sub(1) as i128 * f.additional_copy_min as i128;
            unit += extra;
            dup += extra * i128::from(freq);
        }
        for (id, &(cons, fan, cycle)) in impacts {
            let mut successor = k.as_str();
            for op in actions {
                if op.kind == "merge_modules" && op.retire.iter().any(|m| m == successor) {
                    successor = op.targets.first().ok_or("INVALID_MERGE")?;
                }
            }
            if successor == id || k == "all_modules" {
                unit += i128::from(cons) * i128::from(f.per_consumer_min)
                    + i128::from(fan) * i128::from(f.per_edge_min)
                    + i128::from(cycle) * i128::from(f.per_cycle_min);
            }
        }
        for a in actions {
            unit -= i128::from(*a.savings.get(k).unwrap_or(&0));
        }
        if unit < 0 {
            return Err(format!("INVALID_CATALOG: savings exceed costs for {k}"));
        }
        total = total
            .checked_add(unit.checked_mul(freq as i128).ok_or("NUMERIC_OVERFLOW")?)
            .ok_or("NUMERIC_OVERFLOW")?;
    }
    Ok((minutes(total)?, minutes(dup)?))
}
pub struct EvaluationContext<'a> {
    pub cfg: &'a Config,
    pub raw: &'a J,
    pub base: &'a Graph,
    pub at: u64,
}
impl EvaluationContext<'_> {
    pub fn evaluate(&self, g: &Graph, actions: &[&Action]) -> R<Evaluation> {
        let p = &self.cfg.p;
        let f = &self.cfg.f;
        let cat = &self.cfg.cat;
        let (mut values, impacts) = geometry(g);
        let base_impacts = if actions.is_empty() {
            None
        } else {
            Some(geometry(self.base).1)
        };
        let mut rows = vec![];
        let mut money = vec![];
        let mut max_m = 0;
        let mut worst_base = 0;
        let risk = minutes(actions.iter().map(|a| i128::from(a.risk_min)).sum())?;
        let (mut total, mut dup) = (0i128, 0i128);
        for s in &f.scenarios {
            let (future, d) = cost(f, s, g, &impacts, actions)?;
            let base = if let Some(b) = &base_impacts {
                cost(f, s, self.base, b, &[])?.0
            } else {
                future
            };
            let migration = minutes(
                actions
                    .iter()
                    .map(|a| i128::from(*a.scenario_cost_min.get(&s.id).unwrap_or(&a.cost_min)))
                    .sum(),
            )?;
            worst_base = worst_base.max(base);
            max_m = max_m.max(migration);
            rows.push(decision::Scenario {
                mass_bp: s.mass_bp,
                base,
                future,
                migration,
                risk,
            });
            total += i128::from(s.mass_bp) * i128::from(future);
            dup += i128::from(s.mass_bp) * i128::from(d);
            money.push(json!({"scenario":s.id,"mass_bp":s.mass_bp,"base_min":base,"future_min":future,"migration_min":migration,"risk_min":risk}));
        }
        let Fraction { num: gain, den } = decision::value(&rows, p.cut_bp, p.lambda_bp, p.tail_bp)?;
        values.insert("future_work".into(), minutes((total + B - 1) / B)?);
        if !f.module_bit_order.is_empty() {
            values.insert("duplicate_work".into(), minutes((dup + B - 1) / B)?);
        }
        let source_id = Config::source_id(self.raw);
        for (id, fact) in &cat.facts {
            if actions.is_empty()
                && fact.source_id == source_id
                && fact.observed_at_s <= self.at
                && p.metrics.iter().any(|m| &m.id == id && m.unit == fact.unit)
            {
                values.entry(id.clone()).or_insert(fact.value);
            }
        }
        let mut losses = Map::new();
        let mut details = vec![];
        let mut score_in = vec![];
        for m in &p.metrics {
            let is_geometry = matches!(
                m.id.as_str(),
                "cycles_bp"
                    | "cycle_modules"
                    | "propagation_bp"
                    | "max_fan_in"
                    | "max_fan_out"
                    | "instability_bp"
                    | "edges"
                    | "modules"
                    | "future_work"
                    | "duplicate_work"
            );
            let actual = if is_geometry && !f.observed_only && !g.total {
                None
            } else {
                values.get(&m.id).copied()
            };
            let b = decision::score(&[decision::Metric {
                weight: 10000,
                good: m.good,
                bad: m.bad,
                actual,
            }])?;
            let (lo, hi) = (b.low / B, b.high / B);
            losses.insert(m.id.clone(), (lo, hi));
            score_in.push(decision::Metric {
                weight: m.weight_bp,
                good: m.good,
                bad: m.bad,
                actual,
            });
            details.push(json!({"id":m.id,"unit":m.unit,"raw":actual,"loss_bp":[lo,hi],"weight_bp":m.weight_bp,
 "contribution_numerator":[lo*i128::from(m.weight_bp),hi*i128::from(m.weight_bp)]}));
        }
        let score = decision::score(&score_in)?;
        let mut failures = vec![];
        let mut unknown = vec![];
        let mut rules = vec![];
        let files: Set<_> = actions
            .iter()
            .flat_map(|x| x.files.iter().cloned())
            .collect();
        for r in &p.rules {
            let v = &r.parameters;
            let mut witness = J::Null;
            let truth = match r.kind.as_str() {
                "forbid_edge" | "forbid_path" => {
                    let (a, b) = (&v["from"], &v["to"]);
                    let imports = v["edge_kind"] == "import";
                    let set = if imports { &g.imports } else { &g.edges };
                    let seen = if r.kind == "forbid_edge" {
                        set.contains(&(a.clone(), b.clone()))
                    } else {
                        path(set, a, b)
                    };
                    if seen {
                        witness = json!([a, b]);
                        Some(false)
                    } else if g.nodes.contains(a)
                        && g.nodes.contains(b)
                        && if imports { g.complete } else { g.total }
                    {
                        Some(true)
                    } else {
                        None
                    }
                }
                "acyclic" => {
                    let imports = v["projection"] == "imports";
                    let cyc: Vec<_> = if imports {
                        let mut part = g.clone();
                        part.edges = g.imports.clone();
                        part.stats()
                            .into_iter()
                            .filter(|s| s.cycle)
                            .map(|s| s.id)
                            .collect()
                    } else {
                        impacts
                            .iter()
                            .filter(|(_, r)| r.2)
                            .map(|(k, _)| k.clone())
                            .collect()
                    };
                    if !cyc.is_empty() {
                        witness = json!(cyc);
                        Some(false)
                    } else if if imports { g.complete } else { g.total } {
                        Some(true)
                    } else {
                        None
                    }
                }
                "freeze" => {
                    let owner = self
                        .base
                        .owners
                        .iter()
                        .filter(|(_, x)| **x == r.scope)
                        .collect::<Vec<_>>();
                    let structural = self.base.nodes.contains(&r.scope)
                        && (!g.nodes.contains(&r.scope)
                            || self
                                .base
                                .edges
                                .iter()
                                .filter(|e| e.0 == r.scope)
                                .ne(g.edges.iter().filter(|e| e.0 == r.scope)));
                    if structural {
                        Some(false)
                    } else if owner.is_empty()
                        || (v["source_id"] != "current" && v["source_id"] != source_id)
                    {
                        None
                    } else {
                        Some(owner.iter().all(|(file, _)| {
                            !files.contains(*file)
                                && cat
                                    .frozen
                                    .get(*file)
                                    .is_none_or(|h| self.raw["files"][*file] == *h)
                        }))
                    }
                }
                "public_contract" => {
                    if cat.contracts.contains(&v["contract"]) && g.api {
                        Some(true)
                    } else {
                        None
                    }
                }
                "unique_rule" => {
                    let id = &v["rule_id"];
                    cat.group_members
                        .get(&v["consumer_group"])
                        .and_then(|members| {
                            if members.is_empty() || !members.iter().all(|x| g.nodes.contains(x)) {
                                return None;
                            }
                            let pass = members
                                .iter()
                                .all(|x| g.edges.contains(&(x.clone(), id.clone())));
                            if pass || g.complete { Some(pass) } else { None }
                        })
                }
                "metric_limit" => {
                    let id = &v["metric"];
                    let limit: i64 = v["value"].parse().map_err(|_| "INVALID_POLICY")?;
                    let age: u64 = v["max_age_s"].parse().map_err(|_| "INVALID_POLICY")?;
                    if losses.get(id).is_none_or(|(lo, hi)| lo != hi)
                        || cat
                            .facts
                            .get(id)
                            .is_some_and(|t| self.at.saturating_sub(t.observed_at_s) > age)
                    {
                        None
                    } else {
                        values.get(id).map(|&x| {
                            witness = json!({"value":x,"limit":limit});
                            if v["operator"] == "le" {
                                x <= limit
                            } else {
                                x >= limit
                            }
                        })
                    }
                }
                _ => return Err("INVALID_RULE".into()),
            };
            // Les dispenses sont attachées au témoin ET à la projection entière.
            // Une preuve absente ne permet jamais d'en bénéficier.
            let wid = if truth == Some(false) {
                Some(crate::hash(
                    "w",
                    &json!([r, witness, g.edges, g.imports, g.nodes]),
                ))
            } else {
                None
            };
            let exception = cat.exceptions.iter().find(|x| {
                x.rule_id == r.id
                    && x.source_id == source_id
                    && Some(&x.witness_id) == wid.as_ref()
                    && self.at < x.expires_at_s
            });
            if truth == Some(false) && exception.is_none() {
                failures.push(r.id.clone())
            } else if truth.is_none() {
                unknown.push(r.id.clone())
            }
            rules.push(json!({"id":r.id,"pass":truth,"witness":witness,"reason":r.reason,"witness_id":wid,"exception":exception}));
        }
        let issues = failures.iter().chain(unknown.iter()).collect::<Vec<_>>();
        let wire = json!({"drift_low_bp":score.low/B,"drift_high_bp":(score.high+B-1)/B,"coverage_bp":score.coverage_bp,
 "hard":if !failures.is_empty(){"fail"}else if !unknown.is_empty(){"unknown"}else{"pass"},"issues":issues});
        Ok(Evaluation {
            score: wire,
            details: json!({"metrics":details,"rules":rules,"geometry":values,"basis":if f.observed_only{"observed_edges"}else{"complete_graph"},"source_id":source_id,"coverage":self.raw["coverage"]}),
            failures,
            unknown,
            low: score.low,
            high: score.high,
            cost: max_m,
            risk,
            gain,
            den,
            worst_base,
            losses,
            money,
        })
    }
}
