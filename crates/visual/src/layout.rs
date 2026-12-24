//! Adaptation du placement, des masques opaques et des flèches d’Archify 2.6.0.
//! Copyright (c) 2026 tt-a1i, 2025 Cocoon AI. Voir licences/Archify-MIT.txt.
use crate::{Graph, MODULES, Pair, graph::Module, signature};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const W: i32 = 184;
const H: i32 = 76;
const DX: i32 = W + 92;
const DY: i32 = H + 64;
type Point = [i32; 2];
pub struct Layout {
    pub selected: BTreeSet<String>,
    pub size: Point,
    pos: BTreeMap<String, Point>,
}

fn abbreviated(label: &str) -> String {
    let mut budget = 21i32;
    let mut result = String::new();
    for c in label.chars() {
        budget -= if c.is_ascii() { 1 } else { 2 };
        if budget < 0 {
            result.push('…');
            break;
        }
        result.push(if c.is_control() { ' ' } else { c });
    }
    result
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

impl Layout {
    pub fn new(graphs: &[&Graph]) -> Self {
        // Priorité aux modules modifiés, puis aux cycles et aux degrés élevés.
        let all: BTreeSet<_> = graphs.iter().flat_map(|g| g.ids.keys()).collect();
        let mut changed = BTreeSet::new();
        if let [a, b] = graphs {
            for id in &all {
                if !a.ids.contains_key(*id)
                    || !b.ids.contains_key(*id)
                    || a.module(id).path != b.module(id).path
                {
                    changed.insert(*id);
                }
            }
            for p in a.pairs.keys().chain(b.pairs.keys()) {
                if !a.pairs.contains_key(p)
                    || !b.pairs.contains_key(p)
                    || signature(a, p) != signature(b, p)
                {
                    changed.extend([&p.0, &p.1]);
                }
            }
        }
        let mut rank = vec![];
        for id in all {
            let degree = graphs
                .iter()
                .filter(|g| g.ids.contains_key(id))
                .map(|g| g.module(id).fan_in + g.module(id).fan_out)
                .max()
                .unwrap_or_default();
            rank.push((
                !changed.contains(id),
                !graphs.iter().any(|g| g.cycles.contains(id)),
                std::cmp::Reverse(degree),
                id,
            ));
        }
        rank.sort();
        let mut selected = BTreeSet::new();
        // Même dans le cas de deux ensembles disjoints, chaque vue doit exister.
        for g in graphs {
            if let Some((_, _, _, id)) = rank.iter().find(|x| g.ids.contains_key(x.3)) {
                selected.insert((*id).clone());
            }
        }
        for (_, _, _, id) in rank {
            if selected.len() >= MODULES {
                break;
            }
            selected.insert(id.clone());
        }

        // Colonnes topologiques de l'union. Repli déterministe pour un cycle.
        let mut remaining = selected.clone();
        let arcs: BTreeSet<_> = graphs
            .iter()
            .flat_map(|g| g.pairs.keys())
            .filter(|(u, v)| u != v && selected.contains(u) && selected.contains(v))
            .collect();
        let mut layers = Vec::<Vec<String>>::new();
        while !remaining.is_empty() {
            let mut ready: Vec<_> = remaining
                .iter()
                .filter(|id| !arcs.iter().any(|(u, v)| v == *id && remaining.contains(u)))
                .cloned()
                .collect();
            if ready.is_empty() {
                ready.push(remaining.first().unwrap().clone())
            }
            for id in &ready {
                remaining.remove(id);
            }
            layers.push(ready);
        }
        let count = selected.len();
        if layers.len() > 5
            || layers.iter().any(|v| v.len() > 6)
            || (layers.len() == 1 && count > 1)
        {
            let columns = (count as f64).sqrt().ceil() as usize;
            let flat: Vec<_> = layers.into_iter().flatten().collect();
            layers = flat
                .chunks(count.div_ceil(columns))
                .map(<[String]>::to_vec)
                .collect();
        }
        let rows = layers.iter().map(Vec::len).max().unwrap_or(1) as i32;
        let size = [
            (layers.len() as i32 * DX + 40).max(340),
            (rows * DY + 70).max(250),
        ];
        let mut pos = BTreeMap::new();
        for (c, col) in layers.iter().enumerate() {
            let x = (size[0] - W - (layers.len() as i32 - 1) * DX) / 2 + c as i32 * DX;
            let y = (size[1] - H - (col.len() as i32 - 1) * DY) / 2;
            for (r, id) in col.iter().enumerate() {
                pos.insert(id.clone(), [x, y + r as i32 * DY]);
            }
        }
        Self {
            selected,
            pos,
            size,
        }
    }

    pub fn component(&self, m: &Module, cycle: bool, impact: usize) -> Value {
        let text = if cycle { "Cycle · impact" } else { "Impact" };
        json!({"id":format!("m_{}",m.id),"type":"backend","label":abbreviated(&m.label),
            "sublabel":format!("{text} · {impact}"),"pos":self.pos[&m.id],"size":[W,H]})
    }

    /// `opposite` marks a pair also linked the other way, drawn on its own track.
    pub fn connection(
        &self,
        p: &Pair,
        index: usize,
        cycle: bool,
        opposite: bool,
        state: &str,
    ) -> Value {
        let [x, y] = self.pos[&p.0];
        let [a, b] = self.pos[&p.1];
        let (cy, cb) = (y + H / 2, b + H / 2);
        let offset = 22 + index as i32 % 5 * 4;
        let (start, end, via) = if x == a && y == b {
            (
                "right",
                "top",
                vec![[x + W + 22, cy], [x + W + 22, y - 22], [x + W / 2, y - 22]],
            )
        } else if x == a {
            let (side, bus) = if y < b {
                ("right", x + W + offset)
            } else {
                ("left", x - offset)
            };
            (side, side, vec![[bus, cy], [bus, cb]])
        } else if (a - x).abs() == DX && x > a && cy == cb && (cycle || opposite) {
            ("top", "top", vec![[x + W / 2, y - 28], [a + W / 2, b - 28]])
        } else if (a - x).abs() == DX {
            let (s, t, bus) = if x < a {
                ("right", "left", x + W + offset)
            } else {
                ("left", "right", x - offset)
            };
            (
                s,
                t,
                if cy == cb {
                    vec![]
                } else {
                    vec![[bus, cy], [bus, cb]]
                },
            )
        } else {
            // Une ligne horizontale dans l'interligne commun, y compris si une colonne
            // est centrée entre deux autres. Les passages verticaux restent en gouttière.
            let (s, t, u, v) = if x < a {
                ("right", "left", x + W + offset, a - offset)
            } else {
                ("left", "right", x - offset, a + W + offset)
            };
            let line = 34 + index as i32 % 6 * 4;
            (s, t, vec![[u, cy], [u, line], [v, line], [v, cb]])
        };
        let variant = match state {
            "removed" => "dashed",
            "added" | "changed" => "emphasis",
            _ if cycle => "security",
            _ => "default",
        };
        json!({"from":format!("m_{}",p.0),"to":format!("m_{}",p.1),"variant":variant,"fromSide":start,"toSide":end,"via":via})
    }

    fn anchor(&self, id: &str, side: &Value) -> Point {
        let [x, y] = self.pos[id];
        match side.as_str() {
            Some("top") => [x + W / 2, y],
            Some("left") => [x, y + H / 2],
            _ => [x + W, y + H / 2],
        }
    }

    pub fn draw(&self, view: &Value, i: usize) -> String {
        let [w, h] = self.size;
        let mut out = format!(
            r##"<svg id="map{i}" class="canvas" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="group" aria-label="Dépendances des modules"><defs>"##
        );
        for k in ["basic", "cycle", "added", "removed", "changed"] {
            write!(out,r##"<marker id="{k}{i}" class="{k}" markerWidth="7" markerHeight="7" refX="6.8" refY="3.5" orient="auto" viewBox="0 0 7 7"><path d="M0 0L7 3.5L0 7Z"/></marker>"##).unwrap();
        }
        out.push_str("</defs>");
        for (idx, link) in view["links"].as_array().unwrap().iter().enumerate() {
            let edge = &view["diagram"]["connections"][idx];
            let (u, v) = (link["from"].as_str().unwrap(), link["to"].as_str().unwrap());
            let [x, y] = self.anchor(u, &edge["fromSide"]);
            let [a, b] = self.anchor(v, &edge["toSide"]);
            let mut d = format!("M{x} {y}");
            for waypoint in edge["via"].as_array().unwrap() {
                write!(d, "L{} {}", waypoint[0], waypoint[1]).unwrap();
            }
            let k = match link["state"].as_str().unwrap() {
                "" if link["cycle"] == true => "cycle",
                "" => "basic",
                state => state,
            };
            write!(out,r##"<path class="arc {k}" d="{d}L{a} {b}" marker-end="url(#{k}{i})"><title>{u} → {v} · poids {}</title></path>"##,link["weight"]).unwrap();
        }
        for (idx, node) in view["nodes"].as_array().unwrap().iter().enumerate() {
            let id = node["id"].as_str().unwrap();
            let [x, y] = self.pos[id];
            let label = escape(
                view["diagram"]["components"][idx]["label"]
                    .as_str()
                    .unwrap(),
            );
            let (class, status) = match node["state"].as_str().unwrap() {
                "added" => ("added", "+ AJOUT"),
                "removed" => ("removed", "− RETRAIT"),
                "moved" => ("changed", "DÉPLACÉ"),
                _ if node["cycle"] == true => ("cycle", "↻ CYCLE"),
                _ => ("basic", "MODULE"),
            };
            let size = format!(r#"width="{W}" height="{H}" rx="9""#);
            write!(out,r##"<g class="node {class}" transform="translate({x} {y})" tabindex="0" role="button" aria-label="{id}"><title>{id}</title><rect class="c-mask" {size}/><rect class="c-backend" {size}/><text x="12" y="18" class="status">{status}</text><text x="172" text-anchor="end" y="18" class="numbers">↓{} ↑{}</text><text x="12" y="41" class="label">{label}</text><text x="12" y="62" class="numbers">Impact · {} module{}</text></g>"##,node["fanIn"],node["fanOut"],node["impact"],if node["impact"]==1{""}else{"s"}).unwrap();
        }
        out.push_str("</svg>");
        out
    }
}
