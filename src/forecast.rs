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
    if actions.is_empty()
        || actions
            .iter()
            .any(|a| a.id.is_empty() || legacy && !a.method_edges.is_empty())
    {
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
    for field in [
        "method_calls",
        "resolved_method_calls",
        "standard_method_calls",
        "local_method_calls",
        "unresolved_method_calls",
        "macro_calls",
        "analyzed_macro_calls",
        "forwarded_macro_calls",
        "opaque_macro_calls",
        "block_imports",
        "unresolved_block_imports",
        "qualified_paths",
        "unresolved_paths",
    ] {
        if raw["coverage"][field].is_number() {
            observed[field] = raw["coverage"][field].clone();
        }
    }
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

// A diagnostic line is a location for the reader, never a site identity.
// Retain multiplicity: deleting one of two equal calls must be visible.
type Sites = BTreeMap<(String, String, String), Vec<u64>>;

fn sites(raw: &J, other: &J, blockers: &mut BTreeSet<String>, created: &BTreeSet<&str>) -> Sites {
    let c = &raw["coverage"];
    let unresolved = &raw["graph"]["unresolved"];
    let evidence = &raw["uncertainty"];
    let items = rows(&unresolved["items"]);
    let keys = rows(&evidence["keys"]);
    let mut result = Sites::new();
    if c["profile"] != "syn-rust-local-default-v1"
        || c["syntax_complete"] != true
        || unresolved["truncated"] == true
        || !evidence["keys"].is_array()
        || keys.len() != items.len()
        || (items.is_empty() && c["complete"] != true)
    {
        blockers.insert("incomplete_evidence".into());
        return result;
    }
    if c["unresolved_imports"] != 0 {
        blockers.insert("unknown_import".into());
    }
    if c["imports_complete"] != true
        && (c["import_limitations"] != json!(["opaque_item"])
            || !items.iter().any(|i| i["reason"] == "opaque_item"))
    {
        blockers.insert("incomplete_imports".into());
    }
    for (item, keys) in items.iter().zip(keys) {
        let (Some(file), Some(line), Some(reason)) = (
            item["file"].as_str(),
            item["line"].as_u64(),
            item["reason"].as_str(),
        ) else {
            blockers.insert("incomplete_evidence".into());
            continue;
        };
        match (item["kind"].as_str(), reason) {
            (Some("path"), "unbound_path" | "unknown_module" | "associated_path")
            | (None, "method_dispatch" | "opaque_macro") => (),
            (None, "opaque_item")
                if raw["files"][file].is_string() && raw["files"][file] == other["files"][file] => {
            }
            _ => {
                blockers.insert(reason.into());
                continue;
            }
        }
        let context = &evidence["contexts"][file];
        if context.is_null() || rows(keys).is_empty() {
            blockers.insert("missing_or_changed_context".into());
            continue;
        }
        if context != &other["uncertainty"]["contexts"][file] {
            blockers.insert("missing_or_changed_context".into());
            // Count new sites in an explicitly projected port, but never
            // use their changed context to authorize an observed match.
            if reason != "method_dispatch" || !created.contains(file) {
                continue;
            }
        }
        for key in rows(keys) {
            if let Some(id) = key
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                result
                    .entry((file.into(), reason.into(), id.into()))
                    .or_default()
                    .push(line);
            } else {
                blockers.insert("incomplete_evidence".into());
            }
        }
    }
    result
}

/// Pair only excess occurrences with identical syntax in the moved impl.
/// A copied method, a changed expression or an unrelated file is not a move.
fn moved_sites(
    base: &J,
    raw: &J,
    actions: &[Action],
    before: &mut Sites,
    after: &mut Sites,
) -> (usize, Vec<J>) {
    let mut count = 0;
    let mut examples = Vec::new();
    for action in actions {
        let [client, owner] = action.targets.as_slice() else {
            continue;
        };
        let Some((port, file)) = action.create.first_key_value() else {
            continue;
        };
        if action.kind != "introduce_port"
            || action.method_edges.is_empty()
            || !base["files"][file].is_null()
            || raw["graph"]["fileModules"][file] != *port
        {
            continue;
        }
        let Some(original) = base["graph"]["fileModules"]
            .as_object()
            .and_then(|m| m.iter().find(|(_, id)| **id == *owner).map(|(f, _)| f))
        else {
            continue;
        };
        let imports = rows(&base["relocation"][client]["imports"]);
        let Some(name) = imports
            .iter()
            .find(|i| i["to"] == *owner && i["owned_type"] == true)
            .and_then(|i| i["symbol"].as_str())
        else {
            continue;
        };
        let new_sites = rows(&raw["relocation"][port]["impl_sites"][name]);
        for fingerprint in rows(&base["relocation"][owner]["impl_sites"][name]) {
            if !new_sites.contains(fingerprint) {
                continue;
            }
            let Some(id) = fingerprint.as_str() else {
                continue;
            };
            let old = (
                original.clone(),
                "method_dispatch".to_owned(),
                id.to_owned(),
            );
            let new = (file.clone(), "method_dispatch".to_owned(), id.to_owned());
            let kept = after.get(&old).map_or(0, Vec::len);
            let (Some(a), Some(b)) = (before.get_mut(&old), after.get_mut(&new)) else {
                continue;
            };
            while a.len() > kept && !b.is_empty() {
                let source_line = a.pop().unwrap();
                let line = b.pop().unwrap();
                count += 1;
                if examples.len() < 30 {
                    examples.push(json!({"from":original,"from_line":source_line,"file":file,"line":line,"symbol":name}));
                }
            }
        }
    }
    (count, examples)
}

fn confidence(base: &J, raw: &J, legacy: bool, actions: &[Action]) -> J {
    let mut blockers = BTreeSet::new();
    if legacy {
        blockers.insert("unbound_v05".into());
    }
    if base["coverage"]["packages"] != raw["coverage"]["packages"]
        || base["coverage"]["profile"] != raw["coverage"]["profile"]
    {
        blockers.insert("profile_changed".into());
    }
    if base["uncertainty"]["macro_definitions"] != raw["uncertainty"]["macro_definitions"] {
        blockers.insert("macro_definitions_changed".into());
    }
    if base["uncertainty"]["macro_imports"] != raw["uncertainty"]["macro_imports"] {
        blockers.insert("macro_imports_changed".into());
    }
    let ports = if legacy { &[][..] } else { actions };
    let created = ports
        .iter()
        .filter(|a| a.kind == "introduce_port" && !a.method_edges.is_empty())
        .flat_map(|a| a.create.values().map(String::as_str))
        .collect();
    let mut before = sites(base, raw, &mut blockers, &BTreeSet::new());
    let mut after = sites(raw, base, &mut blockers, &created);
    let (relocated, moves) = moved_sites(base, raw, ports, &mut before, &mut after);
    let mut examples = vec![];
    let mut difference = |a: &Sites, b: &Sites, change: &str| {
        let mut count = 0;
        for (key, lines) in a {
            let matched = b.get(key).map_or(0, Vec::len);
            for line in lines.iter().skip(matched) {
                count += 1;
                if examples.len() < 30 {
                    examples.push(json!({"change":change,"file":key.0,"line":line,"reason":key.1}));
                }
            }
        }
        count
    };
    let added = difference(&after, &before, "added");
    let removed = difference(&before, &after, "removed");
    let stable = before.values().map(Vec::len).sum::<usize>() - removed;
    if added > 0 || removed > 0 {
        blockers.insert("sites_changed".into());
    }
    json!({"stable":stable,"added":added,"removed":removed,"examples":examples,"blockers":blockers,
        "relocated":relocated,"relocation_examples":moves})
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
    let evidence = confidence(base, raw, legacy, actions);
    if limits.is_empty() && evidence["blockers"] != json!([]) {
        limits.push("inconsistent_evidence");
    }
    let status = if !outside.is_empty() || result["matches_topology"] == false {
        "mismatch"
    } else if limits.is_empty() {
        "match"
    } else if evidence["stable"].as_u64().unwrap_or_default() > 0
        && evidence["blockers"] == json!([])
    {
        "observed_match"
    } else {
        "indeterminate"
    };
    result["coverage_evidence"] = evidence;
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
