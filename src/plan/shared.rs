//! Candidate extractions for importers tied back to a common module.
use crate::{
    J, hash,
    model::{Action, Graph},
};
use std::collections::{BTreeMap, BTreeSet};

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
        // A separate qualified use would survive extraction of the import.
        if client != provider
            && edge["kinds"]["import"].as_u64().unwrap_or(0) > 0
            && edge["weight"] == edge["kinds"]["import"]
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
