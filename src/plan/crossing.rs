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
/// Uses followed for one step. Beyond, the answer is unknown.
const MAX_FOLLOWED: usize = 1_000_000;

fn list(v: &J) -> &[J] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// What moves with one name, and the modules that all of it needs.
#[derive(Default)]
struct Trace<'a> {
    needs: Set<&'a str>,
    along: Set<&'a str>,
    sure: bool,
}

/// Facts on one module, ready to follow many names.
struct Facts<'a> {
    items: &'a J,
    /// Modules behind each imported name that exists at runtime.
    imports: Map<&'a str, Vec<&'a str>>,
    unknown: Set<&'a str>,
    /// Every name the module knows, types included.
    names: Set<&'a str>,
}
impl<'a> Facts<'a> {
    fn new(data: &'a J) -> Self {
        let mut imports = Map::<_, Vec<_>>::new();
        let mut names = Set::new();
        for import in list(&data["imports"]) {
            if let (Some(name), Some(to)) = (import["local"].as_str(), import["to"].as_str()) {
                names.insert(name);
                if import["type"] != true {
                    imports.entry(name).or_default().push(to);
                }
            }
        }
        names.extend(
            data["items"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .map(String::as_str),
        );
        Self {
            items: &data["items"],
            imports,
            unknown: list(&data["unknown"])
                .iter()
                .filter_map(J::as_str)
                .collect(),
            names,
        }
    }

    fn trace(&self, name: &'a str, room: &mut usize) -> Trace<'a> {
        let mut out = Trace {
            sure: self.names.contains(name),
            ..Trace::default()
        };
        let mut seen = Set::from([name]);
        let mut open = vec![name];
        while let Some(id) = open.pop() {
            let imports = self.imports.get(id).map_or(&[][..], Vec::as_slice);
            let item = self.items.get(id);
            let paths = item.and_then(|i| i["paths"].as_object());
            let uses = item.map_or(&[][..], |i| list(&i["uses"]));
            let cost = 1 + imports.len() + paths.map_or(0, |p| p.len()) + uses.len();
            if *room < cost {
                *room = 0;
                out.sure = false;
                break;
            }
            *room -= cost;
            if item.is_some() && id != name {
                out.along.insert(id);
            }
            out.sure &= !self.unknown.contains(id) && item.is_none_or(|i| i["opaque"] != true);
            out.needs.extend(imports);
            out.needs
                .extend(paths.into_iter().flat_map(|p| p.keys()).map(String::as_str));
            open.extend(
                uses.iter()
                    .filter_map(J::as_str)
                    .filter(|id| seen.insert(id)),
            );
        }
        out
    }
}

/// Modules from which the program can reach one of these.
fn reaching<'a>(links: &'a Set<(String, String)>, to: Vec<&'a str>) -> Set<&'a str> {
    let mut previous = Map::<&str, Vec<&str>>::new();
    for (a, b) in links {
        previous.entry(b).or_default().push(a);
    }
    let mut seen = Set::new();
    let mut open = to;
    while let Some(id) = open.pop() {
        if seen.insert(id) {
            open.extend(previous.get(id).into_iter().flatten());
        }
    }
    seen
}

fn named(import: &J) -> bool {
    import["symbol"].as_str().is_some_and(|s| s != "*")
}

/// Uses of this link that reach an element from outside the project.
pub(super) fn outside(raw: &J, from: &str, to: &str) -> Option<u64> {
    let found = &raw["relocation"][from]["outside"][to];
    found["imports"]
        .as_u64()?
        .checked_add(found["paths"].as_u64()?)
}

/// The elements to import at their source, for a link that carries nothing else.
pub(super) fn direct(raw: &J, action: &Action) -> J {
    let mut elements = Vec::new();
    let mut count = 0;
    for (from, to) in &action.remove_edges {
        let names = raw["relocation"][from]["outside"][to]["names"].as_object();
        for (name, source) in names.into_iter().flatten() {
            count += 1;
            if elements.len() < MAX_NAMES {
                elements.push(json!({"name":name,"source":source}));
            }
        }
    }
    json!({"mode":"direct","elements":elements,"count":count})
}

/// Imports of this link that give no name, and uses that are not imports.
fn unnamed(raw: &J, from: &str, to: &str) -> u64 {
    if !raw["relocation"].is_object() {
        return raw["declarations"]["modules"][from]["unnamed"][to]
            .as_u64()
            .unwrap_or(0);
    }
    let count = |v: &J| v.as_u64().unwrap_or(0);
    let others: u64 = list(&raw["graph"]["edges"])
        .iter()
        .filter(|e| e["from"] == from && e["to"] == to)
        .map(|e| count(&e["weight"]).saturating_sub(count(&e["kinds"]["import"])))
        .sum();
    let others = others.saturating_sub(count(&raw["relocation"][from]["outside"][to]["paths"]));
    let whole = list(&raw["relocation"][from]["imports"])
        .iter()
        .filter(|b| b["to"] == to && !named(b));
    others + whole.count() as u64
}

/// The module that holds this one after the merges of the steps before.
fn holder<'a>(mut id: &'a str, earlier: &[&'a Action]) -> &'a str {
    for step in earlier {
        if step.retire.iter().any(|r| r == id) {
            id = step.targets.first().map_or(id, String::as_str);
        }
    }
    id
}

/// Describe each link that a step cuts, on the graph that this step leaves.
pub(super) fn crossing(raw: &J, earlier: &[&Action], action: &Action, after: &Graph) -> J {
    // The Rust facts leave out functions, traits and constants. They can
    // reveal a loop but never rule one out.
    let rust = raw["relocation"].is_object();
    let facts = if rust {
        &raw["relocation"]
    } else {
        &raw["declarations"]["modules"]
    };
    let runtime = after.runtime();
    let unsettled = list(&raw["declarations"]["unsettled"]).iter();
    let unsettled = unsettled.filter_map(J::as_str);
    let doubtful = reaching(&runtime, unsettled.map(|id| holder(id, earlier)).collect());
    let created: Vec<_> = action.create.keys().collect();
    let mut back = Map::new();
    let mut sources = Map::new();
    let (mut shown, mut followed) = (MAX_NAMES, MAX_FOLLOWED);
    let mut links = Vec::new();
    for (from, to) in &action.remove_edges {
        // Where the names go: the new module, or the one that uses them.
        let place = match created[..] {
            [one] => Some(one),
            [] if action.add_edges.is_empty() => Some(from),
            _ => None,
        };
        // The facts describe each file before a merge brought names to it.
        let merged = earlier
            .iter()
            .filter(|a| !a.retire.is_empty())
            .any(|a| a.targets.contains(from) || a.targets.contains(to));
        let known = if merged { &J::Null } else { &facts[from] };
        let mut names = Map::new();
        for import in list(&known["imports"]) {
            if import["to"] == *to
                && named(import)
                && let Some(name) = import["symbol"].as_str()
            {
                *names.entry(name).or_insert(true) &= import["type"] == true;
            }
        }
        // A path can use an outside element without importing it.
        let outside = &known["outside"][to]["names"];
        for name in outside.as_object().into_iter().flat_map(|m| m.keys()) {
            names.entry(name).or_insert(false);
        }
        let count = names.len();
        let source = sources.entry(to).or_insert_with(|| Facts::new(&facts[to]));
        let mut elements = Vec::new();
        for (name, types) in names {
            let mut found = Trace::default();
            let status = if types {
                "type_only"
            } else if outside[name].is_string() {
                "external"
            } else if let Some(place) = place {
                let back = back
                    .entry(place)
                    .or_insert_with(|| reaching(&runtime, vec![place]));
                found = source.trace(name, &mut followed);
                found.needs = found.needs.iter().map(|id| holder(id, earlier)).collect();
                found.sure &= found.needs.iter().all(|id| after.nodes.contains(*id));
                found.sure &= found.needs.iter().all(|id| !doubtful.contains(id));
                found.needs.retain(|id| *id != place && back.contains(id));
                match (found.needs.is_empty(), found.sure && !rust) {
                    (false, _) => "may_loop",
                    (true, true) => "no_loop_found",
                    (true, false) => "unknown",
                }
            } else {
                "unknown"
            };
            // Keep only what is shown: there can be many names.
            let short = |set: &Set<&str>| -> Vec<String> {
                set.iter().take(MAX_LISTED).map(|s| s.to_string()).collect()
            };
            let (through, along) = (short(&found.needs), short(&found.along));
            elements.push((status, name, through, along, found.along.len()));
        }
        // Names come sorted. Show first those that need attention.
        let order = [
            "may_loop",
            "unknown",
            "external",
            "no_loop_found",
            "type_only",
        ];
        elements.sort_by_key(|(status, ..)| order.iter().position(|s| s == status));
        elements.truncate(shown);
        shown -= elements.len();
        let elements: Vec<_> = elements
            .into_iter()
            .map(|(status, name, through, along, count)| {
                let mut element = json!({"name":name,"status":status});
                if status == "may_loop" {
                    element["through"] = through.iter().map(|id| after.first_file(id)).collect();
                }
                if status == "external" {
                    element["source"] = outside[name].clone();
                }
                if status == "no_loop_found" && count > 0 {
                    element["with"] = json!(along);
                    element["with_count"] = json!(count);
                }
                element
            })
            .collect();
        let unnamed = if merged { 0 } else { unnamed(raw, from, to) };
        links.push(json!({"from":from,"to":to,"file":after.first_file(to),
            "known":count + unnamed as usize > 0,"elements":elements,"count":count,"unnamed":unnamed}));
    }
    J::Array(links)
}

/// Whether a name behind these links would close a loop again.
pub(super) fn risky(links: &J) -> bool {
    let mut elements = list(links).iter().flat_map(|link| list(&link["elements"]));
    elements.any(|e| e["status"] == "may_loop")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exhausted_budget_is_never_sure() {
        let data = json!({"items":{"a":{"uses":["b"]},"b":{"uses":[]}}});
        let sure = |mut room| Facts::new(&data).trace("a", &mut room).sure;
        assert!(sure(3));
        assert!(!sure(2));
    }
}
