//! Candidate extractions for importers tied back to a common module.
use crate::{
    J, hash,
    model::{Action, Graph},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Projections {
    pub details: BTreeMap<String, J>,
    pub excluded: Vec<J>,
}

fn list(v: &J) -> &[J] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

// Keep implementations in the provider and follow the closure of the data
// declarations imported by the reciprocal clients. Count every reference,
// including multiple imports or uses on the same line.
fn project(raw: &J, a: &mut Action) -> Option<J> {
    let facts = &raw["relocation"];
    let provider = &a.subject;
    let data = &facts[provider];
    let items = data["items"].as_object()?;
    let clients: Vec<_> = a
        .remove_edges
        .iter()
        .map(|(client, _)| client.clone())
        .collect();
    // A data extraction moves the import but leaves inherent impls behind.
    // Keep the original pair for each client that also calls those methods.
    let method_clients: BTreeSet<_> = list(&raw["graph"]["edges"])
        .iter()
        .filter(|e| e["to"] == *provider && implementation_uses(e) > 0)
        .filter_map(|e| e["from"].as_str())
        .filter(|id| clients.iter().any(|client| client == id))
        .collect();
    a.method_edges = method_clients
        .iter()
        .map(|id| (id.to_string(), provider.clone()))
        .collect();
    a.remove_edges
        .retain(|(client, _)| !method_clients.contains(client.as_str()));
    let mut pending = Vec::new();
    for client in &clients {
        let mut found = false;
        for binding in list(&facts[client]["imports"])
            .iter()
            .filter(|b| b["to"] == *provider)
        {
            binding["local"].as_str()?;
            pending.push(binding["symbol"].as_str()?);
            found = true;
        }
        if !found {
            return None;
        }
    }
    let mut moved = BTreeSet::new();
    let mut transferred = BTreeMap::<&str, u64>::new();
    let mut carried = BTreeSet::new();
    let mut uses = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !moved.insert(name) {
            continue;
        }
        let item = items.get(name)?;
        if item["opaque"] == true {
            return None;
        }
        for id in list(&item["uses"]).iter().filter_map(J::as_str) {
            uses.insert(id);
            if items.contains_key(id) {
                pending.push(id)
            }
        }
        for (target, count) in item["paths"].as_object()? {
            carried.insert(target.as_str());
            *transferred.entry(target).or_default() += count.as_u64()?;
        }
    }
    if data["wildcard"] == true
        || list(&data["unknown"])
            .iter()
            .filter_map(J::as_str)
            .any(|s| uses.contains(s))
    {
        return None;
    }
    let in_use = |id: &str| {
        items.iter().any(|(name, item)| {
            !moved.contains(name.as_str()) && list(&item["uses"]).iter().any(|v| v == id)
        })
    };
    let imported: Vec<_> = list(&data["imports"])
        .iter()
        .filter(|b| b["local"].as_str().is_some_and(|id| uses.contains(id)))
        .collect();
    // Narrow, explicit alternative to a literal move: parameterize one data
    // type already in scope in multiple consumers. Keep the concrete alias.
    let mut parameter = None;
    if let [b] = imported.as_slice() {
        let common = clients
            .iter()
            .filter(|client| {
                list(&facts[*client]["imports"])
                    .iter()
                    .any(|i| i["to"] == b["to"] && i["symbol"] == b["symbol"])
            })
            .count();
        if moved.len() == 1
            && items[*moved.first()?]["plain_struct"] == true
            && list(&items[*moved.first()?]["types"]).contains(&b["local"])
            && facts[b["to"].as_str()?]["items"][b["symbol"].as_str()?].is_object()
            && carried.is_empty()
            && b["retain"] == true
            && common >= 2
        {
            parameter = Some(b["local"].as_str()?);
        }
    }
    for b in imported {
        let local = b["local"].as_str()?;
        if Some(local) == parameter {
            continue;
        }
        let target = b["to"].as_str()?;
        carried.insert(target);
        if b["retain"] == false && !in_use(local) {
            *transferred.entry(target).or_default() += 1;
        }
    }
    let new = &a.targets[0];
    if a.add_edges.len() + a.remove_edges.len() + carried.len() * 2 > 99 {
        return None;
    }
    for target in &carried {
        a.add_edges.push((new.clone(), target.to_string()));
    }
    let mut retired = Vec::new();
    for e in list(&raw["graph"]["edges"])
        .iter()
        .filter(|e| e["from"] == *provider)
    {
        let to = e["to"].as_str()?;
        if transferred
            .get(to)
            .is_some_and(|n| Some(*n) == e["weight"].as_u64())
        {
            a.remove_edges.push((provider.clone(), to.into()));
            retired.push(to);
        }
    }
    a.evidence.push("check_transferred_dependencies".into());
    if parameter.is_some() {
        a.evidence.push("parameterize_shared_data".into());
    }
    Some(
        json!({"mode":if parameter.is_some() {"parameterized"} else {"declarations"},
        "moved":moved,"carried":carried,"removed_from_provider":retired,"parameter":parameter,
        "method_clients":method_clients}),
    )
}

pub(super) fn refine(
    raw: &J,
    base: &Graph,
    ops: &mut Vec<Action>,
    base_cycles: usize,
) -> Projections {
    let mut output = Projections::default();
    ops.retain_mut(|a| {
        if !a.id.starts_with("generated.split.") {
            return true;
        }
        if !raw["relocation"].is_object() {
            output
                .details
                .insert(a.id.clone(), json!({"mode":"graph_only"}));
            return true;
        }
        let Some(projection) = project(raw, a) else {
            output
                .excluded
                .push(json!({"id":a.id,"subject":a.subject,"reason":"unresolved_declarations"}));
            return false;
        };
        if let Some(predicted) = base.apply(a) {
            if !list(&projection["carried"]).is_empty() {
                let stats = predicted.stats();
                if stats
                    .iter()
                    .any(|m| m.cycle && a.create.contains_key(&m.id))
                {
                    let n = stats.iter().filter(|m| m.cycle).count();
                    let reason = if n > base_cycles {
                        "would_expand_cycle"
                    } else {
                        "shared_module_still_cyclic"
                    };
                    output
                        .excluded
                        .push(json!({"id":a.id,"subject":a.subject,"reason":reason,
                        "actions":[a],"projection":projection,"cycle_modules":n}));
                    return false;
                }
            }
            if !list(&projection["method_clients"]).is_empty() {
                let count = predicted.stats().iter().filter(|m| m.cycle).count();
                if count >= base_cycles {
                    output.excluded.push(
                        json!({"id":a.id,"subject":a.subject,"reason":"method_dependencies_remain",
                        "actions":[a],"projection":projection,"cycle_modules":count}),
                    );
                    return false;
                }
            }
            output.details.insert(a.id.clone(), projection);
            true
        } else {
            output
                .excluded
                .push(json!({"id":a.id,"subject":a.subject,"reason":"invalid_projection"}));
            false
        }
    });
    output
}

fn implementation_uses(edge: &J) -> u64 {
    edge["kinds"]["method"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(edge["kinds"]["factory"].as_u64().unwrap_or(0))
}

pub(super) fn candidates(raw: &J, graph: &Graph, cost: i64) -> Vec<Action> {
    let mut groups = BTreeMap::<&str, BTreeSet<&str>>::new();
    let mut files_by_module = BTreeMap::new();
    for (file, module) in &graph.owners {
        files_by_module
            .entry(module.as_str())
            .and_modify(|f| *f = None)
            .or_insert_with(|| file.ends_with(".rs").then_some(file));
    }
    for edge in raw["graph"]["edges"].as_array().into_iter().flatten() {
        let (Some(client), Some(provider)) = (edge["from"].as_str(), edge["to"].as_str()) else {
            continue;
        };
        // A method call has its own known provider, so its original
        // dependency can be retained explicitly during projection.
        let imports = edge["kinds"]["import"].as_u64().unwrap_or(0);
        let methods = if raw["relocation"].is_object() {
            implementation_uses(edge)
        } else {
            0
        };
        if client != provider
            && imports > 0
            && imports
                .checked_add(methods)
                .is_some_and(|weight| edge["weight"] == weight)
            && graph.edges.contains(&(provider.into(), client.into()))
        {
            groups.entry(provider).or_default().insert(client);
        }
    }
    let mut result = Vec::new();
    for (provider, clients) in groups {
        if !(2..=48).contains(&clients.len()) {
            continue;
        }
        let Some(Some(provider_file)) = files_by_module.get(provider).copied() else {
            continue;
        };
        let Some(mut files) = clients
            .iter()
            .map(|client| files_by_module.get(client).copied().flatten().cloned())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let Some((folder, name)) = provider_file.rsplit_once('/') else {
            continue;
        };
        let suffix = hash("shared", &(provider, &clients));
        let module = format!("shared_{}", &suffix[7..19]);
        let parent = match name {
            "lib.rs" | "main.rs" | "mod.rs" => folder,
            _ => provider_file.trim_end_matches(".rs"),
        };
        let file = format!("{parent}/{module}.rs");
        let id = arch_capture::rust_module_id(&file);
        if graph.nodes.contains(&id)
            || graph.owners.contains_key(&file)
            || raw["files"].get(&file).is_some()
        {
            continue;
        }
        files.extend([provider_file.clone(), file.clone()]);
        let mut remove = Vec::new();
        let mut add = vec![(provider.to_owned(), id.clone())];
        for client in clients {
            remove.push((client.to_owned(), provider.to_owned()));
            add.push((client.to_owned(), id.clone()));
        }
        files.sort();
        files.dedup();
        result.push(Action {
            id: format!("generated.split.{module}"),
            kind: "split_module".into(),
            subject: provider.to_owned(),
            targets: vec![id.clone()],
            files,
            create: BTreeMap::from([(id, file)]),
            remove_edges: remove,
            add_edges: add,
            cost_min: cost,
            evidence: vec![
                "multiple_reciprocal_importers".into(),
                "check_shared_responsibility_and_visibility".into(),
            ],
            ..Action::default()
        });
    }
    result
}
