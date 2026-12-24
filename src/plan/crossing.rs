//! The names behind a link to cut, and those that would close a loop again.
use crate::{
    J,
    model::{Action, Graph},
};
use serde_json::json;
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// Names described for one step, helpers and causes listed for one name.
const MAX_NAMES: usize = 40;
const MAX_LISTED: usize = 12;

fn list(v: &J) -> &[J] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// What moves with one name, and the modules that all of it needs.
struct Trace<'a> {
    needs: Set<&'a str>,
    along: Set<&'a str>,
    sure: bool,
}

fn trace<'a>(data: &'a J, name: &'a str) -> Trace<'a> {
    let mut out = Trace {
        needs: Set::new(),
        along: Set::new(),
        sure: true,
    };
    let mut seen = Set::new();
    let mut open = vec![name];
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        let mut found = false;
        for import in list(&data["imports"]).iter().filter(|b| b["local"] == id) {
            found = true;
            if import["type"] != true {
                out.needs.extend(import["to"].as_str());
            }
        }
        if let Some(item) = data["items"].get(id) {
            found = true;
            if id != name {
                out.along.insert(id);
            }
            out.sure &= item["opaque"] != true;
            out.needs.extend(
                item["paths"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys())
                    .map(String::as_str),
            );
            open.extend(list(&item["uses"]).iter().filter_map(J::as_str));
        }
        // Other words are local variables, except the name looked for.
        let missing = id == name && !found;
        out.sure &= !missing && !list(&data["unknown"]).iter().any(|u| u == id);
    }
    out
}

/// Modules from which the program can reach this one.
fn reaching<'a>(links: &'a Set<(String, String)>, to: &'a str) -> Set<&'a str> {
    let mut previous = Map::<&str, Vec<&str>>::new();
    for (a, b) in links {
        previous.entry(b).or_default().push(a);
    }
    let mut seen = Set::new();
    let mut open = vec![to];
    while let Some(id) = open.pop() {
        if seen.insert(id) {
            open.extend(previous.get(id).into_iter().flatten());
        }
    }
    seen
}

/// Imports of this link that give no name, and uses that are not imports.
fn unnamed(raw: &J, from: &str, to: &str) -> u64 {
    if !raw["relocation"].is_object() {
        return raw["declarations"][from]["unnamed"][to]
            .as_u64()
            .unwrap_or(0);
    }
    let edges = list(&raw["graph"]["edges"]).iter();
    let others: u64 = edges
        .filter(|e| e["from"] == from && e["to"] == to)
        .map(|e| {
            let count = |v: &J| v.as_u64().unwrap_or(0);
            count(&e["weight"]).saturating_sub(count(&e["kinds"]["import"]))
        })
        .sum();
    let whole = list(&raw["relocation"][from]["imports"])
        .iter()
        .filter(|b| b["to"] == to && !named(b))
        .count();
    others + whole as u64
}
fn named(import: &J) -> bool {
    import["symbol"].as_str().is_some_and(|s| s != "*")
}

/// Describe each link that a step cuts, on the graph that this step leaves.
pub(super) fn crossing(raw: &J, action: &Action, after: &Graph) -> J {
    // The Rust facts leave out functions, traits and constants. They can
    // reveal a loop but never rule one out.
    let rust = raw["relocation"].is_object();
    let facts = &raw[if rust { "relocation" } else { "declarations" }];
    let runtime = after.runtime();
    let created: Vec<_> = action.create.keys().collect();
    let mut room = MAX_NAMES;
    let links = action.remove_edges.iter().map(|(from, to)| {
        // Where the names go: the new module, or the one that uses them.
        let place = match created[..] {
            [one] => Some(one),
            [] if action.add_edges.is_empty() => Some(from),
            _ => None,
        };
        let back = place.map(|id| reaching(&runtime, id));
        let mut names = Map::new();
        for import in list(&facts[from]["imports"]) {
            if import["to"] == *to && named(import) {
                let types = names.entry(import["symbol"].as_str()).or_insert(true);
                *types &= import["type"] == true;
            }
        }
        let mut elements: Vec<_> = names
            .into_iter()
            .filter_map(|(name, types)| Some((name?, types)))
            .map(|(name, types)| {
                if types {
                    return (3, json!({"name":name,"status":"type_only"}));
                }
                let found = trace(&facts[to], name);
                let causes: Vec<_> = found
                    .needs
                    .iter()
                    .filter(|id| Some(**id) != place.map(String::as_str))
                    .filter(|id| back.as_ref().is_some_and(|b| b.contains(*id)))
                    .take(MAX_LISTED)
                    .map(|id| after.first_file(id))
                    .collect();
                if !causes.is_empty() {
                    return (0, json!({"name":name,"status":"may_loop","through":causes}));
                }
                if rust || back.is_none() || !found.sure {
                    return (1, json!({"name":name,"status":"unknown"}));
                }
                let mut element = json!({"name":name,"status":"no_loop_found"});
                if !found.along.is_empty() {
                    let along: Vec<_> = found.along.iter().take(MAX_LISTED).collect();
                    element["with"] = json!(along);
                    element["with_count"] = json!(found.along.len());
                }
                (2, element)
            })
            .collect();
        // Names are sorted already. Show first those that need attention.
        elements.sort_by_key(|(rank, _)| *rank);
        let total = elements.len();
        elements.truncate(room);
        room -= elements.len();
        let unnamed = unnamed(raw, from, to);
        json!({"from":from,"to":to,"file":after.first_file(to),"known":total>0||unnamed>0,
            "elements":elements.into_iter().map(|(_, e)| e).collect::<Vec<_>>(),
            "count":total,"unnamed":unnamed})
    });
    J::Array(links.collect())
}
