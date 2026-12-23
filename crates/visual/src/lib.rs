//! Projection hors ligne vers Archify 2.6.0 et un rapport SVG interactif.
//! Les faits de l'analyseur demeurent distincts des choix de présentation.
mod graph;
mod layout;
use graph::{Graph, Pair};
use layout::Layout;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MODULES: usize = 24;
const EDGES: usize = 54;
const DATA: &str = "<!--ARCH-DATA-->";
const DRAWING: &str = "<!--ARCH-SVG-->";

/// Vérifie structure v1, identifiants, extrémités, degrés et instabilité déclarée.
pub fn validate(graph: &Value) -> Result<(), String> {
    Graph::parse(graph).map(|_| ())
}

/// All cyclic strongly connected components, before the display limits.
pub fn cyclic_components(raw: &Value) -> Result<Vec<Vec<String>>, String> {
    let g = Graph::parse(raw)?;
    let mut groups = BTreeMap::<usize, Vec<String>>::new();
    for id in &g.cycles {
        groups
            .entry(g.component[g.ids[id]])
            .or_default()
            .push(id.clone());
    }
    let mut result: Vec<_> = groups.into_values().collect();
    result.sort();
    Ok(result)
}

/// Fournit l'architecture observée et le rapport, éventuellement comparatif.
pub fn render(graph: &Value, target: Option<&Value>) -> Result<(Value, String), String> {
    let (a, _, page) = build(graph, target, None)?;
    Ok((a, page))
}

/// Les deux architectures partagent les mêmes coordonnées par identifiant.
pub fn render_pair(graph: &Value, target: &Value) -> Result<(Value, Value, String), String> {
    build(graph, Some(target), None)
}

/// Render a comparison with review context, using the same escaped data block.
pub fn render_review(base: &Value, head: &Value, review: &Value) -> Result<String, String> {
    let (_, _, page) = build(base, Some(head), Some(review))?;
    Ok(page)
}

fn build(
    raw: &Value,
    target: Option<&Value>,
    review: Option<&Value>,
) -> Result<(Value, Value, String), String> {
    let base = Graph::parse(raw)?;
    let other = target
        .map(Graph::parse)
        .transpose()
        .map_err(|e| format!("Cible · {e}"))?;
    let graphs: Vec<_> = std::iter::once(&base).chain(other.iter()).collect();
    if graphs.iter().any(|g| g.ids.is_empty()) {
        return Err("Le format architecture exige au moins un module par vue".into());
    }
    let comparable = other.as_ref().is_none_or(|g| {
        base.doc.grouping == g.doc.grouping
            && base.doc.excluded.roles == g.doc.excluded.roles
            && base.doc.repository.get("name") == g.doc.repository.get("name")
    });
    let layout = Layout::new(&graphs);
    let mut views = vec![];
    let mut svg = String::new();
    for (i, &g) in graphs.iter().enumerate() {
        let view = project(g, graphs.get(1 - i).copied(), &layout, i)?;
        svg.push_str(&layout.draw(&view, i));
        views.push(view);
    }
    let a = views[0]["diagram"].clone();
    let b = views
        .get(1)
        .map(|v| v["diagram"].clone())
        .unwrap_or_default();
    // Les données ne traversent jamais un parseur HTML en tant que balisage.
    let data = json!({"views":views,"comparable":comparable,"review":review})
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    let (head, end) = include_str!("report.html")
        .split_once(DRAWING)
        .expect("gabarit SVG");
    let (middle, tail) = end.split_once(DATA).expect("gabarit JSON");
    Ok((
        a,
        b,
        [
            head,
            &svg,
            middle,
            &data,
            tail,
            "\n<!--\n",
            include_str!("../licences/Archify-MIT.txt"),
            "\n-->\n",
        ]
        .concat(),
    ))
}

fn signature(g: &Graph, p: &Pair) -> Vec<(u64, BTreeMap<String, u64>)> {
    let mut items: Vec<_> = g.pairs[p]
        .iter()
        .map(|&i| {
            let e = &g.doc.edges[i];
            (e.weight, e.kinds.clone())
        })
        .collect();
    items.sort();
    items
}

fn project(
    g: &Graph,
    other: Option<&Graph>,
    layout: &Layout,
    side: usize,
) -> Result<Value, String> {
    let exclusive = if side == 0 { "removed" } else { "added" };
    let mut nodes = vec![];
    let mut components = vec![];
    let mut links = vec![];
    let mut connections = vec![];
    let mut priority = vec![];
    let empty = "";
    for id in &layout.selected {
        if !g.ids.contains_key(id) {
            continue;
        }
        let m = g.module(id);
        let (impact, highlight) = g.impact(id, &layout.selected);
        let state = match other {
            Some(graph) if !graph.ids.contains_key(id) => exclusive,
            Some(graph) if graph.module(id).path != m.path => "moved",
            _ => empty,
        };
        let cycle = g.cycles.contains(id);
        nodes.push(json!({"id":id,"label":m.label,"path":m.path,"files":m.files,"loc":m.loc,"entry":m.entry,
            "fanIn":m.fan_in,"fanOut":m.fan_out,"impact":impact,"highlight":highlight,"cycle":cycle,"state":state,
            "otherPath":other.filter(|o|o.ids.contains_key(id)).map(|o|&o.module(id).path)}));
        components.push(layout.component(m, cycle, impact));
    }
    let mut totals = [0usize, 0];
    for p in g.pairs.keys() {
        let state = match other {
            Some(o) if !o.pairs.contains_key(p) => {
                totals[0] += 1;
                exclusive
            }
            Some(o) if signature(g, p) != signature(o, p) => {
                totals[1] += 1;
                "changed"
            }
            _ => empty,
        };
        if !layout.selected.contains(&p.0) || !layout.selected.contains(&p.1) {
            continue;
        }
        let cycle = g.in_cycle(p);
        priority.push((state.is_empty(), !cycle, p, state));
    }
    priority.sort();
    for (i, (_, acyclic, p, state)) in priority.into_iter().take(EDGES).enumerate() {
        let ids = &g.pairs[p];
        let mut weight = 0u64;
        let mut evidence = vec![];
        let mut kinds = BTreeSet::new();
        for &idx in ids {
            let e = &g.doc.edges[idx];
            weight = weight
                .checked_add(e.weight)
                .ok_or("Poids cumulé hors plage")?;
            kinds.extend(e.kinds.keys().filter(|x| x.as_str() != "eager"));
            evidence.extend(e.evidence.iter().take(5 - evidence.len()));
        }
        links.push(json!({"from":p.0,"to":p.1,"weight":weight,"kinds":kinds,"evidence":evidence,"cycle":!acyclic,"state":state}));
        let opposite = g.pairs.contains_key(&(p.1.clone(), p.0.clone()));
        connections.push(layout.connection(p, i, !acyclic, opposite, state));
    }
    let repo = &g.doc.repository;
    let name = repo
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Dépôt local");
    let revision = ["revision", "commit", "sha", "head"]
        .iter()
        .find_map(|k| repo.get(*k).and_then(Value::as_str))
        .unwrap_or("révision non renseignée");
    let title = if side == 0 {
        "Architecture observée"
    } else {
        "Architecture cible"
    };
    let caption = format!(
        "{} · {} sur {} modules · {} sur {} liens",
        revision,
        nodes.len(),
        g.ids.len(),
        links.len(),
        g.pairs.len()
    );
    let diagram = json!({"schema_version":1,"diagram_type":"architecture","meta":{"title":format!("{title} · {name}"),"subtitle":caption,"viewBox":layout.size},
        "components":components,"boundaries":[],"connections":connections,"cards":[]});
    let extra = other.map_or(0, |o| {
        g.ids.keys().filter(|k| !o.ids.contains_key(*k)).count()
    });
    let moved = other.map_or(0, |o| {
        g.ids
            .keys()
            .filter(|id| o.ids.contains_key(*id) && g.module(id).path != o.module(id).path)
            .count()
    });
    Ok(
        json!({"diagram":diagram,"nodes":nodes,"links":links,"name":name,"revision":revision,
        "modules":g.ids.len(),"pairs":g.pairs.len(),"cycles":g.cycles.len(),"depth":g.doc.grouping.depth,
        "unresolved":g.doc.unresolved.len(),"excluded":g.doc.excluded.files,"roles":g.doc.excluded.roles,
        "deltaNodes":extra,"moved":moved,"deltaEdges":totals[0],"changed":totals[1]}),
    )
}
