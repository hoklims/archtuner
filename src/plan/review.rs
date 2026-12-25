//! Presentation of already assessed paths. These alternatives have no plan ID.
use crate::{
    J, R,
    evaluate::{Evaluation, EvaluationContext, down},
    model::Action,
};
use arch_search::{Check, Report};
use serde_json::json;
use std::{cmp::Reverse, collections::BTreeSet};

/// Options shown in a report.
pub(super) const MAX_OPTIONS: usize = 3;

/// Every distinct option by gain, the selected path first. Prefer different
/// first interventions to permutations of the same operations. A single
/// exploratory option may illustrate the cost of a structural improvement even
/// when keeping wins.
pub(super) fn shortlist(
    report: &Report,
    ops: &[Action],
    mut singles: Vec<(i128, usize)>,
) -> Vec<Vec<usize>> {
    singles.sort_by_key(|&(gain, i)| (Reverse(gain), i));
    let paths = report
        .best
        .iter()
        .map(|b| b.path.clone())
        .chain(report.alternatives.iter().map(|b| b.path.clone()))
        .chain(
            singles
                .iter()
                .filter(|(_, i)| ops[*i].kind == "split_module")
                .map(|(_, i)| vec![*i]),
        )
        .chain(singles.iter().map(|(_, i)| vec![*i]));
    let mut seen = BTreeSet::new();
    let mut first = BTreeSet::new();
    paths
        .filter(|path| {
            let Some(i) = path.first() else { return false };
            let a = &ops[*i];
            let key = (
                &a.kind,
                &a.subject,
                &a.targets,
                &a.remove_edges,
                &a.add_edges,
            );
            let steps = path.iter().copied().collect::<BTreeSet<_>>();
            !first.contains(&key) && seen.insert(steps) && first.insert(key)
        })
        .collect()
}

/// The options to show. Gain decides how many modules each place leaves in a
/// cycle. Among cuts that leave as many, the one with the fewest uses takes it,
/// then one without a name that could loop again, then the best gain. A path
/// without a known effort keeps its place. The selected path is always shown,
/// in last place if need be.
pub(super) fn by_effort(
    paths: &[Vec<usize>],
    selected: Option<&Vec<usize>>,
    effort: impl Fn(&[usize]) -> Option<(u64, u64)>,
    risky: impl Fn(&[usize]) -> R<bool>,
) -> R<Vec<Vec<usize>>> {
    let efforts: Vec<_> = paths.iter().map(|path| effort(path)).collect();
    let mut shown = Vec::new();
    for (i, place) in efforts.iter().enumerate().take(MAX_OPTIONS) {
        let mut pick = i;
        if let Some((left, _)) = place {
            let same = |j: &usize| efforts[*j].is_some_and(|(n, _)| n == *left);
            let free = (0..paths.len()).filter(|j| same(j) && !shown.contains(j));
            let least = free.clone().map(|j| efforts[j]).min();
            let ties: Vec<_> = free.filter(|&j| Some(efforts[j]) == least).collect();
            pick = ties[0];
            // Following names is slow: only do it to settle a tie.
            if ties.len() > 1 {
                for j in ties {
                    if !risky(&paths[j])? {
                        pick = j;
                        break;
                    }
                }
            }
        }
        shown.push(pick);
    }
    if let Some(chosen) = paths.iter().position(|path| Some(path) == selected)
        && !shown.contains(&chosen)
        && let Some(last) = shown.iter_mut().rfind(|j| efforts[**j].is_some())
    {
        *last = chosen;
    }
    Ok(shown.into_iter().map(|i| paths[i].clone()).collect())
}

pub(super) fn clears(e: &Evaluation, min: i64) -> R<bool> {
    let threshold = e.den.checked_mul(min.into()).ok_or("NUMERIC_OVERFLOW")?;
    Ok(e.gain > 0 && e.gain >= threshold)
}

pub(super) fn economics(e: &Evaluation, min: i64) -> R<J> {
    let meets = clears(e, min)?;
    // A uniform extra minute reduces every scenario's gain by one minute,
    // including the lower-tail aggregate. Compare before rounding.
    let extra = if !meets {
        0
    } else if min == 0 {
        e.gain.div_euclid(e.den) + i128::from(e.gain % e.den != 0)
    } else {
        e.gain.div_euclid(e.den) - i128::from(min) + 1
    };
    Ok(json!({"migration_max_min":e.cost,"risk_min":e.risk,
        "net_milli_min":down(e.gain,e.den).ok(),"meets_threshold":meets,
        "gain_numerator":e.gain.to_string(),"gain_denominator":e.den.to_string(),
        "extra_cost_to_miss_min":extra,"cycle_modules":e.details["geometry"]["cycle_modules"],
        "scenarios":e.money}))
}

pub(super) fn first_blockers(
    ctx: &EvaluationContext<'_>,
    start: &Evaluation,
    actions: &[&Action],
    e: &Evaluation,
    (prefix, terminal, mut reasons): (Check, Check, Vec<String>),
) -> R<Vec<String>> {
    let policy = &ctx.cfg.p;
    let mut require = |ok: bool, reason: &str| {
        if !ok {
            reasons.push(reason.into())
        }
    };
    require(actions.iter().all(|a| a.reviewed), "unreviewed_action");
    require(
        actions[0].files.iter().all(|f| {
            f.ends_with(".rs")
                && !f.starts_with("tests/")
                && !f.ends_with("/build.rs")
                && f != "build.rs"
        }),
        "unsupported_file_scope",
    );
    require(prefix == Check::Pass, "first_step_prefix");
    require(terminal == Check::Pass, "first_step_terminal");
    require(
        clears(e, policy.minimum_gain_min)?,
        "first_step_below_threshold",
    );
    require(
        e.score["coverage_bp"].as_u64().unwrap_or(0) >= u64::from(policy.min_coverage_bp),
        "metric_coverage",
    );
    require(
        ctx.raw["coverage"]["syntax_complete"] == true,
        "incomplete_syntax",
    );
    require(ctx.base.complete, "incomplete_imports");
    require(ctx.base.api, "incomplete_public_api");
    require(
        !start.details["rules"]
            .as_array()
            .is_some_and(|rules| rules.iter().any(|r| !r["exception"].is_null())),
        "active_exception",
    );
    require(
        ctx.base.total || ctx.cfg.f.observed_only,
        "incomplete_graph",
    );
    reasons.sort();
    reasons.dedup();
    Ok(reasons)
}

pub(super) fn explanation(raw: &J, actions: &[&Action]) -> J {
    let edges = raw["graph"]["edges"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let steps=actions.iter().map(|a| {
        let rationale=match a.kind.as_str(){
            "split_module"=>"Isoler la responsabilité commune si les imports réciproques portent sur la même définition. Vérifier la visibilité et les réexportations.",
            "import_directly"=>"Prendre ces éléments à leur source, sans passer par ce module, dans les imports comme dans les chemins complets. Aucun fichier à créer, aucun code à déplacer. Vérifier que le projet compile.",
            "move_symbol"=>"Déplacer la définition vers son consommateur si les autres usages et le contrat public le permettent.",
            "merge_modules"=>"Regrouper les modules réciproques si leur responsabilité est commune. Vérifier les consommateurs à rediriger.",
            "introduce_port"=>"Séparer le contrat de son implémentation pour inverser le lien qui ferme le cycle.",
            "share_rule"=>"Centraliser la règle après avoir établi son équivalence chez les consommateurs.",
            _=>"Vérifier le périmètre et les préconditions de cette modification du catalogue.",
        };
        let locations=a.remove_edges.iter().filter_map(|(from,to)| {
            let edge=edges.iter().find(|e|e["from"]==*from && e["to"]==*to)?;
            let item=&edge["evidence"][0];
            Some(json!({"from":from,"to":to,"file":item["file"].as_str()?,"line":item["line"].as_u64()?}))
        }).collect::<Vec<_>>();
        json!({"rationale":rationale,"locations":locations})
    }).collect();
    J::Array(steps)
}
