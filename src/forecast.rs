//! Reconcile a simulated topology against a fresh source capture. Never grants a lease.
use crate::{
    J, R, hash,
    model::{Action, Config, Graph},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn rows(v: &J) -> &[J] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

// Bind all alternative actions, including exclusions, to the inputs that
// produced them. A digest detects mixed exports, not a forged signature.
pub(crate) fn binding(report: &J, raw: &J) -> J {
    let profile = &raw["coverage"]["profile"];
    let engine = crate::build_id();
    let source = Config::source_id(raw);
    let payload: BTreeMap<_, _> = report
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != "forecast")
        .collect();
    let key = hash("forecast", &(engine, profile, &source, payload));
    json!({"version":1,"id":key,"engine":engine,"source_id":source,"profile":profile})
}

pub fn selection(
    report: &J,
    base: &J,
    rank: Option<usize>,
    action: Option<&str>,
    legacy: bool,
) -> R<(Vec<Action>, bool)> {
    if report["proof"]["observed"]["source_id"] != Config::source_id(base) {
        return Err("STALE_BASE: the source files differ from the forecast".into());
    }
    if report["forecast"].is_null() {
        if !legacy {
            return Err("Use --legacy-v05 only for an unbound 0.5 report".into());
        }
    } else if legacy || report["forecast"] != binding(report, base) {
        return Err("INCONSISTENT_FORECAST: regenerate the report with this build".into());
    }
    let rec = &report["recommendations"];
    let options = rows(&rec["options"]);
    let (selected, excluded) = match (rank, action) {
        (Some(_), Some(_)) => return Err("Choose --option or --action".into()),
        (Some(n), None) => (
            n.checked_sub(1)
                .and_then(|i| options.get(i))
                .ok_or("Unknown option number")?,
            false,
        ),
        (None, Some(id)) => {
            let mut matching = options
                .iter()
                .map(|o| (o, false))
                .chain(rows(&rec["excluded"]).iter().map(|o| (o, true)))
                .filter(|(o, _)| o["actions"][0]["id"] == id);
            let item = matching.next().ok_or("Unknown first action")?;
            if matching.next().is_some() {
                return Err("Ambiguous action ID".into());
            }
            item
        }
        (None, None) => (
            options
                .iter()
                .find(|o| o["selected"] == true)
                .ok_or("No selected intervention. Choose --option N or --action ID")?,
            false,
        ),
    };
    let actions: Vec<Action> =
        serde_json::from_value(selected["actions"].clone()).map_err(|_| "INVALID_PLAN")?;
    if actions.is_empty() || actions.iter().any(|a| a.id.is_empty()) {
        return Err("INVALID_PLAN".into());
    }
    Ok((actions, excluded))
}

fn topology(g: &Graph) -> (J, BTreeSet<String>) {
    let cyclic = g
        .stats()
        .into_iter()
        .filter(|s| s.cycle)
        .map(|s| s.id)
        .collect::<BTreeSet<_>>();
    (
        json!({"modules":g.nodes.len(),"edges":g.edges.len(),"cycle_modules":cyclic.len(),"cyclic":cyclic}),
        cyclic,
    )
}

/// Keep topology independent of confidence. The simulation makes no promise
/// about weights, import multiplicity or a source line for a hypothetical edge.
pub fn difference(expected: &Graph, actual: &Graph, raw: &J) -> J {
    let mut evidence = BTreeMap::new();
    for edge in rows(&raw["graph"]["edges"]) {
        if let (Some(a), Some(b)) = (edge["from"].as_str(), edge["to"].as_str()) {
            evidence.insert((a, b), &edge["evidence"][0]);
        }
    }
    let unexpected: Vec<_> = actual
        .edges
        .difference(&expected.edges)
        .map(|(from, to)| {
            let loc = evidence
                .get(&(from.as_str(), to.as_str()))
                .copied()
                .unwrap_or(&J::Null);
            json!({"from":from,"to":to,"file":loc["file"],"line":loc["line"]})
        })
        .collect();
    let missing: Vec<_> = expected
        .edges
        .difference(&actual.edges)
        .map(|(a, b)| json!({"from":a,"to":b}))
        .collect();
    let owners: Vec<_> = actual
        .owners
        .keys()
        .chain(expected.owners.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|f| expected.owners.get(*f) != actual.owners.get(*f))
        .map(
            |f| json!({"file":f,"expected":expected.owners.get(f),"observed":actual.owners.get(f)}),
        )
        .collect();
    let (predicted, a) = topology(expected);
    let (mut observed, b) = topology(actual);
    observed["unresolved_imports"] = raw["coverage"]["unresolved_imports"].clone();
    observed["imports_complete"] = json!(actual.complete);
    observed["capture_limits"] = raw["coverage"]["limitations"].clone();
    json!({"matches_topology":expected.nodes==actual.nodes && missing.is_empty() && unexpected.is_empty() && owners.is_empty(),
        "expected":predicted,"observed":observed,
        "unexpected_cyclic":b.difference(&a).collect::<Vec<_>>(),
        "missing_cyclic":a.difference(&b).collect::<Vec<_>>(),
        "missing_modules":expected.nodes.difference(&actual.nodes).collect::<Vec<_>>(),
        "unexpected_modules":actual.nodes.difference(&expected.nodes).collect::<Vec<_>>(),
        "owner_changes":owners,"missing_edges":missing,"unexpected_edges":unexpected})
}

pub fn reconcile(
    base: &J,
    raw: &J,
    actions: &[Action],
    legacy: bool,
    excluded: bool,
    changes: &BTreeSet<String>,
) -> R<J> {
    let original = Graph::from_snapshot(base)?;
    let actual = Graph::from_snapshot(raw)?;
    let mut expected = original.clone();
    let mut scope = BTreeSet::new();
    for a in actions {
        expected = expected.apply(a).ok_or("INVALID_PROJECTION")?;
        scope.extend(a.files.iter().cloned());
    }
    let mut result = difference(&expected, &actual, raw);
    let outside: Vec<_> = changes.difference(&scope).collect();
    let mut limits = Vec::new();
    if legacy {
        limits.push("unbound_v05")
    }
    if base["coverage"]["profile"] != raw["coverage"]["profile"] {
        limits.push("profile_changed")
    }
    if !original.complete || !actual.complete {
        limits.push("incomplete_imports")
    }
    if !original.total
        || !actual.total
        || [base, raw].iter().any(|s| {
            s["coverage"]["syntax_complete"] != true
                || s["graph"]["unresolved"]["truncated"] == true
        })
    {
        limits.push("incomplete_capture")
    }
    if [base, raw].iter().any(|s| {
        rows(&s["graph"]["unresolved"]["items"])
            .iter()
            .any(|i| i["kind"] == "path")
    }) {
        limits.push("unresolved_paths")
    }
    let status = if !outside.is_empty() || result["matches_topology"] == false {
        "mismatch"
    } else if !limits.is_empty() {
        "indeterminate"
    } else {
        "match"
    };
    result["status"] = json!(status);
    result["advisory"] = json!(true);
    result["excluded"] = json!(excluded);
    result["actions"] = json!(actions.iter().map(|a| &a.id).collect::<Vec<_>>());
    result["base"] = topology(&original).0;
    result["source_id"] = json!(Config::source_id(base));
    result["candidate_id"] = json!(Config::source_id(raw));
    result["limitations"] = json!(limits);
    result["changes"] = json!(changes);
    result["outside_scope"] = json!(outside);
    Ok(result)
}
