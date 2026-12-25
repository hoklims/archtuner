//! Presentation of already assessed paths. These alternatives have no plan ID.
use crate::{
    J, R,
    evaluate::{Evaluation, EvaluationContext, down},
    model::Action,
};
use arch_search::{Check, Report};
use serde_json::json;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

/// Options shown in a report.
pub(super) const MAX_OPTIONS: usize = 3;

/// Gain and modules left in a cycle for each admissible plan examined.
pub(super) type Examined = BTreeMap<Vec<usize>, (i128, u64)>;

/// What a step changes, whatever its name.
fn change(a: &Action) -> impl Ord + '_ {
    (
        &a.kind,
        &a.subject,
        &a.targets,
        &a.remove_edges,
        &a.add_edges,
    )
}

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
            let key = change(&ops[*i]);
            let steps = path.iter().copied().collect::<BTreeSet<_>>();
            !first.contains(&key) && seen.insert(steps) && first.insert(key)
        })
        .collect()
}

/// What the choice of the options needs to know of a plan.
pub(super) enum Effort {
    /// It only makes discovered cuts, with this many observed uses: on the
    /// links whose code has to move, then on all of them.
    Uses((u64, u64)),
    /// Nothing tells its uses, as for a merge.
    Unknown,
    /// Someone wrote one of its steps.
    ByHand,
}

/// The options to show. Gain decides how many modules each place leaves in a
/// cycle. Among all the examined cuts that leave as many, the one with the
/// least effort takes it, then one without a name that could loop again, then
/// one with a first step not shown yet, then the best gain. Those that leave as
/// many never start with the same step. A path without a known effort keeps its
/// place. The selected path is always shown, in last place if need be, but never
/// instead of a step written by hand.
pub(super) fn by_effort(
    paths: &[Vec<usize>],
    examined: &Examined,
    selected: Option<&Vec<usize>>,
    ops: &[Action],
    effort: impl Fn(&[usize]) -> Effort,
    risky: impl Fn(&[usize]) -> R<bool>,
) -> R<Vec<Vec<usize>>> {
    // A step that frees nothing more only hides a lighter plan.
    let idle = |path: &[usize], left: u64| {
        (0..path.len()).any(|i| {
            let rest = [&path[..i], &path[i + 1..]].concat();
            examined.get(&rest).is_some_and(|(_, n)| *n <= left)
        })
    };
    // The same steps in another order are the same plan.
    let steps = |path: &[usize]| path.iter().copied().collect::<BTreeSet<_>>();
    let mut seen: BTreeSet<_> = paths.iter().map(|path| steps(path)).collect();
    let others = examined.iter();
    let others = others.filter(|(path, (_, left))| {
        !path.is_empty() && !idle(path, *left) && seen.insert(steps(path))
    });
    let mut all: Vec<_> = paths.iter().collect();
    all.extend(others.map(|(path, _)| path));
    let efforts: Vec<_> = all.iter().map(|path| effort(path)).collect();
    // Modules left, then uses, for the plans that can be compared.
    let known = |j: usize| match efforts[j] {
        Effort::Uses(n) => Some((examined[all[j]].1, n)),
        _ => None,
    };
    let mut shown = Vec::new();
    for i in 0..paths.len().min(MAX_OPTIONS) {
        let mut pick = i;
        if let Some((left, _)) = known(i) {
            let same = |j: usize| known(j).is_some_and(|(n, _)| n == left);
            let first = |j: usize| change(&ops[all[j][0]]);
            let new = |j: usize| shown.iter().all(|&k| !same(k) || first(k) != first(j));
            // Never empty: each path starts with its own step.
            let mut ties: Vec<_> = (0..all.len()).filter(|&j| same(j) && new(j)).collect();
            let least = ties.iter().map(|&j| known(j)).min();
            ties.retain(|&j| Some(known(j)) == least);
            let again = |j: usize| shown.iter().any(|&k| first(k) == first(j));
            ties.sort_by_key(|&j| (again(j), Reverse(examined[all[j]].0)));
            pick = ties[0];
            // Following names is slow: only do it to settle a tie.
            if ties.len() > 1 {
                for j in ties {
                    if !risky(all[j])? {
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
    {
        // The first place shows a lighter cut than the selected one.
        let last = |yields: &dyn Fn(usize) -> bool| {
            let mut places = (1..shown.len()).rev();
            places.find(|&i| yields(shown[i]))
        };
        let place = last(&|j| known(j).is_some())
            .or_else(|| last(&|j| !matches!(efforts[j], Effort::ByHand)));
        if shown.len() < MAX_OPTIONS {
            shown.push(chosen);
        } else {
            shown[place.unwrap_or(0)] = chosen;
        }
    }
    Ok(shown.into_iter().map(|i| all[i].clone()).collect())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps, gain, modules left and uses. Without any, the plan is a merge.
    type Plan = (&'static [usize], i128, u64, u64);

    /// Options chosen when the search kept the `listed` first plans and selected
    /// the first one. Someone wrote the step `by_hand`.
    fn choose(plans: &[Plan], listed: usize, by_hand: usize) -> Vec<Vec<usize>> {
        let action = |i| Action {
            subject: format!("m{i}"),
            ..Action::default()
        };
        let ops: Vec<_> = (0..10).map(action).collect();
        let paths: Vec<_> = plans.iter().map(|plan| plan.0.to_vec()).collect();
        let examined = plans.iter().map(|p| (p.0.to_vec(), (p.1, p.2))).collect();
        let effort = |path: &[usize]| match plans.iter().find(|p| p.0 == path).unwrap().3 {
            _ if path.contains(&by_hand) => Effort::ByHand,
            0 => Effort::Unknown,
            n => Effort::Uses((n, n)),
        };
        let selected = Some(&paths[0]);
        let sure = |_: &[usize]| Ok(false);
        by_effort(&paths[..listed], &examined, selected, &ops, effort, sure).unwrap()
    }

    #[test]
    fn the_selected_plan_never_takes_the_place_of_a_step_written_by_hand() {
        let plans: [Plan; 4] = [
            (&[0], 40, 5, 9),
            (&[1], 30, 5, 2),
            (&[2], 20, 5, 0),
            (&[3], 10, 5, 1),
        ];
        assert_eq!(choose(&plans, 4, 2), [[3], [0], [2]]);
        // Between two merges, it takes the last place and not the lightest cut's.
        let mut merges = plans;
        merges[1].3 = 0;
        assert_eq!(choose(&merges, 4, 9), [[3], [1], [0]]);
        assert_eq!(choose(&merges, 4, 2), [[3], [0], [2]]);
    }

    #[test]
    fn a_lighter_plan_is_found_among_all_those_examined() {
        let plans: [Plan; 7] = [
            (&[0, 1], 90, 0, 9),
            (&[2], 50, 4, 3),
            (&[1], 40, 4, 5),
            (&[3], 30, 4, 6),
            (&[2, 3], 80, 0, 2),
            // The second step is enough: the first one frees nothing more.
            (&[4, 2], 45, 4, 4),
            (&[4], -5, 7, 1),
        ];
        assert_eq!(choose(&plans, 4, 9), [vec![2, 3], vec![2], vec![0, 1]]);
        // Then come other first steps, not the same cut with a useless one.
        assert_eq!(choose(&plans[1..], 3, 9), [[2], [1], [3]]);
        // Even lighter than the next option, a plan that starts like the first one
        // for as many modules is left out.
        let plans: [Plan; 3] = [
            (&[0, 1], 90, 0, 3),
            (&[2, 3], 80, 0, 5),
            (&[0, 3], 70, 0, 4),
        ];
        assert_eq!(choose(&plans, 2, 9), [[0, 1], [2, 3]]);
        // The selected plan is added when a place is left.
        let plans: [Plan; 2] = [(&[0, 1], 90, 0, 9), (&[0, 2], 80, 0, 1)];
        assert_eq!(choose(&plans, 1, 9), [[0, 2], [0, 1]]);
    }

    #[test]
    fn at_equal_uses_another_first_step_wins_then_the_best_gain() {
        let plans: [Plan; 4] = [
            (&[0, 1], 90, 0, 2),
            (&[1], 40, 4, 1),
            (&[2], 30, 4, 3),
            (&[0], 50, 4, 1),
        ];
        assert_eq!(choose(&plans, 3, 9), [vec![0, 1], vec![1], vec![0]]);
        let plans: [Plan; 4] = [
            (&[0], 90, 7, 1),
            (&[1], 10, 4, 2),
            (&[2, 3], 20, 4, 2),
            (&[3, 4], 15, 4, 2),
        ];
        assert_eq!(choose(&plans, 2, 9), [vec![0], vec![2, 3]]);
    }
}
