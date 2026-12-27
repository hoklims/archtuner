//! The path to no loop: the links to cut for the fewest uses, starting with those
//! that free the most modules.
use super::{
    fewest::{Arc, fewest},
    links::{Link, components, cyclic, index},
};
use crate::{
    J,
    model::{site, type_only},
};
use serde_json::json;
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap as Map, BTreeSet as Set, VecDeque},
};

struct Edge<'a> {
    link: &'a Link,
    /// Numbers of the two modules, in natural order of the links.
    ends: (usize, usize),
    uses: u64,
    /// Neither module is one to leave alone.
    free: bool,
}

/// Work left. `None` stops the whole computation.
struct Budget(usize);
impl Budget {
    fn spend(&mut self, steps: usize) -> Option<()> {
        self.0 = self.0.checked_sub(steps)?;
        Some(())
    }
}

/// Links to cut together, and the modules that they free.
struct Move {
    arcs: Vec<usize>,
    uses: i128,
    freed: usize,
}
impl Move {
    /// Most modules for its uses first, then the lightest.
    fn order(&self, other: &Self) -> Ordering {
        let value = |a: &Self, b: &Self| a.freed as i128 * b.uses.max(1);
        let ratio = value(other, self).cmp(&value(self, other));
        ratio.then_with(|| (self.uses, &self.arcs).cmp(&(other.uses, &other.arcs)))
    }
}

/// The modules and their links. Those that no cut can separate count as one.
struct Modules {
    size: Vec<usize>,
    /// They stay in a loop whatever is cut.
    tied: Vec<bool>,
    arcs: Vec<Arc>,
}

impl Modules {
    fn loops(&self, arcs: impl IntoIterator<Item = usize>) -> Vec<Vec<usize>> {
        cyclic(arcs, |i| self.arcs[i].ends)
    }

    /// The best cuts of a loop, the first one last: one link, or all those that enter
    /// or leave a module. A large group gives a few at once.
    fn best(&self, part: &[usize], cut: &Set<usize>, budget: &mut Budget) -> Option<Vec<Move>> {
        let (next, pairs) = index(part.iter().map(|&i| self.arcs[i].ends));
        let n = next.len();
        let mut names = vec![0; n];
        // Links that leave and enter each module, then the one to itself.
        let mut sides = vec![[Vec::new(), Vec::new()]; n];
        let mut own = vec![None; n];
        for (&i, &(a, b)) in part.iter().zip(&pairs) {
            (names[a], names[b]) = self.arcs[i].ends;
            if a == b {
                own[a] = Some(i);
            } else {
                sides[a][0].push(i);
                sides[b][1].push(i);
            }
        }
        let mut next = next;
        // Modules in no loop any more, when `gone` also loses its link to itself.
        let freed = |next: &[Vec<usize>], skip, gone: Option<usize>| -> usize {
            let (component, sizes) = components(next, skip);
            let alone = |v: &usize| {
                let own = own[*v].is_some() && gone != Some(*v);
                sizes[component[*v]] == 1 && !own && !self.tied[names[*v]]
            };
            (0..n).filter(alone).map(|v| self.size[names[v]]).sum()
        };
        let (steps, inner) = trees(&next);
        let step = SORTED * (n + part.len());
        budget.spend(step)?;
        let mut list = Vec::new();
        for (&i, &(a, b)) in part.iter().zip(&pairs).filter(|(i, _)| cut.contains(i)) {
            let mut count = 0;
            if a == b {
                let alone = n == 1 && !self.tied[names[a]];
                count = if alone { self.size[names[a]] } else { 0 };
            } else if steps.contains(&(a, b)) {
                budget.spend(step)?;
                count = freed(&next, Some((a, b)), None);
            }
            list.push(Move {
                arcs: vec![i],
                uses: self.arcs[i].uses,
                freed: count,
            });
        }
        for v in (0..n).filter(|&v| !self.tied[names[v]]) {
            let all = sides[v].iter().map(|side| {
                let mut arcs: Vec<_> = side.iter().chain(&own[v]).copied().collect();
                arcs.sort_unstable();
                (arcs.iter().map(|&i| self.arcs[i].uses).sum::<i128>(), arcs)
            });
            let all =
                all.filter(|(_, arcs)| arcs.len() > 1 && arcs.iter().all(|i| cut.contains(i)));
            let Some((uses, arcs)) = all.min() else {
                continue;
            };
            // Without it, the others still lead to one another.
            let mut count = self.size[names[v]];
            if inner[v] || n < 3 {
                budget.spend(step)?;
                let kept = std::mem::take(&mut next[v]);
                count = freed(&next, None, Some(v));
                next[v] = kept;
            }
            list.push(Move {
                arcs,
                uses,
                freed: count,
            });
        }
        list.sort_by(Move::order);
        list.truncate(1 + n / 100);
        list.reverse();
        Some(list)
    }

    /// The moves in the order to make them.
    fn sequence(&self, cut: &Set<usize>, budget: &mut Budget) -> Option<Vec<Move>> {
        // A cut only changes the loops it belongs to: keep the best ones of the others.
        let mut parts = Vec::<(Vec<Move>, Vec<usize>)>::new();
        let mut fresh = self.loops(0..self.arcs.len());
        let (mut later, mut moves) = (Vec::<Move>::new(), Vec::new());
        loop {
            for part in std::mem::take(&mut fresh) {
                let inside: Set<_> = part.iter().copied().collect();
                let still = later.iter().filter_map(|m| {
                    let arcs = m.arcs.iter().copied().filter(|i| inside.contains(i));
                    let arcs: Vec<_> = arcs.collect();
                    let uses = arcs.iter().map(|&i| self.arcs[i].uses).sum();
                    (!arcs.is_empty()).then_some(Move { arcs, uses, ..*m })
                });
                let mut list: Vec<_> = still.collect();
                if list.is_empty() {
                    list = self.best(&part, cut, budget)?;
                }
                if !list.is_empty() {
                    parts.push((list, part));
                }
            }
            budget.spend(parts.len())?;
            let first = parts.iter().enumerate();
            let first = first.filter_map(|(i, (list, _))| Some((list.last()?, i)));
            let Some((_, i)) = first.min_by(|(a, _), (b, _)| a.order(b)) else {
                return Some(moves);
            };
            let (mut list, part) = parts.swap_remove(i);
            let best = list.pop()?;
            budget.spend(SORTED * part.len())?;
            fresh = self.loops(part.into_iter().filter(|i| !best.arcs.contains(i)));
            later = list;
            moves.push(best);
        }
    }

    /// The whole path, with the uses that no path can avoid.
    fn path(&self, budget: &mut Budget) -> Option<(Vec<Move>, i128)> {
        let inside = self.loops(0..self.arcs.len()).concat();
        // A module that depends on itself stays in a loop until that link is cut.
        let own = |i: &usize| self.arcs[*i].ends.0 == self.arcs[*i].ends.1;
        let (own, inside): (Vec<_>, Vec<_>) = inside.into_iter().partition(own);
        // A loop that only joins tied modules can stay: nobody pays for their links in
        // the search, and most come back below.
        let tied = |a: &Arc| self.tied[a.ends.0] && self.tied[a.ends.1];
        let list = inside.iter().map(|&i| self.arcs[i]).map(|a| Arc {
            uses: if tied(&a) { 0 } else { a.uses },
            ..a
        });
        let work = budget.0 / 10;
        budget.spend(work)?;
        let (cut, least) = fewest(self.size.len(), &list.collect::<Vec<_>>(), work)?;
        let mut cut: Set<_> = cut.into_iter().map(|i| inside[i]).collect();
        // Leave out a link that frees nobody, the heaviest first.
        let mut next = vec![Vec::new(); self.size.len()];
        let mut previous = next.clone();
        for i in inside.iter().filter(|i| !cut.contains(i)) {
            let (a, b) = self.arcs[*i].ends;
            next[a].push(b);
            previous[b].push(a);
        }
        let mut heavy: Vec<_> = cut.iter().copied().collect();
        heavy.sort_by_key(|&i| (Reverse(self.arcs[i].uses), i));
        for i in heavy {
            budget.spend(2 * inside.len())?;
            let (a, b) = self.arcs[i].ends;
            let (after, before) = (reach(&next, b), reach(&previous, a));
            if after.intersection(&before).all(|&v| self.tied[v]) {
                cut.remove(&i);
                next[a].push(b);
                previous[b].push(a);
            }
        }
        let extra: i128 = own.iter().map(|&i| self.arcs[i].uses).sum();
        cut.extend(own);
        Some((self.sequence(&cut, budget)?, least + extra))
    }
}

/// Steps charged for each link of a pass over a group, against one for a plain walk.
const SORTED: usize = 4;

/// This module and all those that it leads to.
fn reach(next: &[Vec<usize>], from: usize) -> Set<usize> {
    let mut seen = Set::from([from]);
    let mut open = vec![from];
    while let Some(v) = open.pop() {
        open.extend(next[v].iter().filter(|&&w| seen.insert(w)));
    }
    seen
}

/// The links of two trees that join the first module to all the others, both ways,
/// and whether each module leads to another one there. Without any other link or
/// module, the first one still reaches, and is reached by, all the others.
fn trees(next: &[Vec<usize>]) -> (Set<(usize, usize)>, Vec<bool>) {
    let mut previous = vec![Vec::new(); next.len()];
    for (a, list) in next.iter().enumerate() {
        for &b in list {
            previous[b].push(a);
        }
    }
    let mut inner = vec![false; next.len()];
    inner[0] = true;
    let mut links = Set::new();
    for (lists, forward) in [(next, true), (&previous, false)] {
        let mut seen = vec![false; next.len()];
        let mut open = VecDeque::from([0]);
        seen[0] = true;
        while let Some(a) = open.pop_front() {
            for &b in &lists[a] {
                if !std::mem::replace(&mut seen[b], true) {
                    inner[a] = true;
                    links.insert(if forward { (a, b) } else { (b, a) });
                    open.push_back(b);
                }
            }
        }
    }
    (links, inner)
}

/// Modules caught in the loops of these links. Each of them has a link that leaves it.
fn caught(inside: &[&Edge]) -> usize {
    inside.iter().map(|e| e.ends.0).collect::<Set<_>>().len()
}

/// Each cut with the number of its move and the modules still in loops after it.
/// Never trust the count of a move: look for loops again without these links.
fn recount<'a>(
    mut inside: Vec<&'a Edge<'a>>,
    moves: Vec<Vec<&'a Edge<'a>>>,
    budget: &mut Budget,
) -> Option<Vec<(usize, &'a Edge<'a>, usize)>> {
    let mut steps = Vec::new();
    for (i, mut together) in moves.into_iter().enumerate() {
        together.sort_by_key(|e| (e.uses, e.ends));
        for cut in together {
            budget.spend(SORTED * inside.len())?;
            inside.retain(|e| e.ends != cut.ends);
            inside = cyclic(inside, |e| e.ends).concat();
            steps.push((i + 1, cut, caught(&inside)));
        }
    }
    Some(steps)
}

/// The whole path, or null without a loop. `fixed` tells the modules to leave alone.
pub(super) fn plan(
    raw: &J,
    uses: &Map<Link, u64>,
    fixed: impl Fn(&str) -> bool,
    max_work: usize,
) -> J {
    let (next, pairs) = index(uses.keys().map(|(a, b)| (a, b)));
    let edges: Vec<_> = uses
        .iter()
        .zip(pairs)
        .map(|((link, uses), ends)| Edge {
            link,
            ends,
            uses: *uses,
            free: !fixed(&link.0) && !fixed(&link.1),
        })
        .collect();
    let inside = cyclic(&edges, |e| e.ends).concat();
    let cycle = caught(&inside);
    if cycle == 0 {
        return J::Null;
    }
    // Modules that a loop without any free link ties together stay in it whatever
    // is cut between them.
    let n = next.len();
    let mut group: Vec<_> = (0..n).collect();
    let mut modules = Modules {
        size: vec![0; n],
        tied: vec![false; n],
        arcs: Vec::new(),
    };
    for part in cyclic(edges.iter().filter(|e| !e.free), |e| e.ends) {
        let first = part[0].ends.0;
        modules.tied[first] = true;
        for e in part {
            group[e.ends.0] = first;
        }
    }
    for &first in &group {
        modules.size[first] += 1;
    }
    let mut links = Vec::<Vec<&Edge>>::new();
    let mut known = Map::new();
    for e in &edges {
        let ends = (group[e.ends.0], group[e.ends.1]);
        if ends.0 == ends.1 && modules.tied[ends.0] {
            continue;
        }
        let i = *known.entry(ends).or_insert(links.len());
        if i == links.len() {
            links.push(Vec::new());
            modules.arcs.push(Arc {
                ends,
                uses: 0,
                fixed: false,
            });
        }
        links[i].push(e);
        modules.arcs[i].uses += i128::from(e.uses);
        modules.arcs[i].fixed |= !e.free;
    }
    let budget = &mut Budget(max_work);
    let found = modules.path(budget).and_then(|(moves, least)| {
        let cut = |m: Move| m.arcs.iter().flat_map(|&i| links[i].clone()).collect();
        let steps = recount(inside, moves.into_iter().map(cut).collect(), budget)?;
        Some((steps, least))
    });
    let too_large = found.is_none();
    let (cuts, least) = found.unwrap_or_default();
    let remaining = cuts.last().map_or(cycle, |(_, _, left)| *left);
    let status = match remaining {
        _ if too_large => "too_large",
        0 => "complete",
        _ => "partial",
    };
    let list = raw["graph"]["edges"].as_array().into_iter().flatten().rev();
    let sites: Map<_, _> = list
        .filter(|e| !type_only(e))
        .map(|e| ((e["from"].as_str(), e["to"].as_str()), site(e)))
        .collect();
    let step = |(group, e, left): &(usize, &Edge, usize)| {
        let (from, to) = e.link;
        let site = sites[&(Some(from.as_str()), Some(to.as_str()))];
        json!({"from":from,"to":to,"file":site["file"],"line":site["line"],
            "uses":e.uses,"cycle_modules":left,"group":group})
    };
    let total: i128 = cuts.iter().map(|(_, e, _)| i128::from(e.uses)).sum();
    // Two numbers too large to be written never look equal by accident.
    let most = u64::MAX - u64::from(least < total);
    json!({"status":status,"links":cuts.len(),"uses":u64::try_from(total).unwrap_or(u64::MAX),
        "least_uses":u64::try_from(least).map_or(most, |n| n.min(most)),"cycle_modules":cycle,
        "remaining":remaining,"steps":cuts.iter().map(step).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::super::links::{MAX_WORK, uses};
    use super::*;
    use crate::model::path;

    fn graph(links: &[(&str, &str, u64)]) -> J {
        let edges: Vec<_> = links
            .iter()
            .map(|(a, b, n)| {
                json!({"from":a,"to":b,"weight":n,"kinds":{"import":n},
                "evidence":[{"file":format!("{a}.rs"),"line":n}]})
            })
            .collect();
        json!({"graph":{"edges":edges}})
    }
    fn compute(raw: &J) -> J {
        plan(raw, &uses(raw), |id| id.starts_with("gen"), MAX_WORK)
    }
    fn cuts(p: &J) -> Vec<String> {
        let steps = p["steps"].as_array().unwrap().iter();
        steps
            .map(|s| format!("{}-{}", s["from"], s["to"]).replace('"', ""))
            .collect()
    }

    /// Follow the path on the map, counting loops in another way.
    fn follow(raw: &J, p: &J) {
        let mut left = Map::new();
        for e in raw["graph"]["edges"].as_array().unwrap() {
            if !type_only(e) {
                let pair = |k: &str| e[k].as_str().unwrap().to_owned();
                *left.entry((pair("from"), pair("to"))).or_insert(0) +=
                    e["weight"].as_u64().unwrap();
            }
        }
        let cycle = |left: &Map<(String, String), u64>| {
            let links: Set<_> = left.keys().cloned().collect();
            let ids: Set<_> = links.iter().map(|(a, _)| a).collect();
            ids.into_iter().filter(|id| path(&links, id, id)).count()
        };
        assert_eq!(p["cycle_modules"], cycle(&left));
        let mut uses = 0;
        let steps = p["steps"].as_array().unwrap();
        for s in steps {
            let pair = |k: &str| s[k].as_str().unwrap().to_owned();
            let n = left.remove(&(pair("from"), pair("to"))).unwrap();
            assert_eq!(s["uses"], n);
            assert_eq!(s["cycle_modules"], cycle(&left));
            uses += n;
        }
        assert_eq!(p["links"], steps.len());
        assert_eq!(p["uses"], uses);
        assert_eq!(p["remaining"], cycle(&left));
        assert_eq!(p["status"] == "complete", cycle(&left) == 0);
        // Putting any of these links back catches a module again.
        let end = cycle(&left);
        for s in steps {
            let link = ["from", "to"].map(|k| s[k].as_str().unwrap().to_owned());
            let link: (String, String) = link.into();
            left.insert(link.clone(), 1);
            assert!(cycle(&left) > end, "{link:?} {p}");
            left.remove(&link);
        }
    }

    #[test]
    fn a_ring_loses_its_lightest_link() {
        let raw = graph(&[("a", "b", 4), ("b", "c", 2), ("c", "a", 3), ("in", "a", 1)]);
        let p = compute(&raw);
        assert_eq!(
            p,
            json!({"status":"complete","links":1,"uses":2,"least_uses":2,"cycle_modules":3,
                "remaining":0,"steps":[{"from":"b","to":"c","file":"b.rs","line":2,"uses":2,
                    "cycle_modules":0,"group":1}]})
        );
        follow(&raw, &p);
    }

    #[test]
    fn two_loops_lose_the_link_they_share() {
        let raw = graph(&[
            ("a", "b", 3),
            ("b", "c", 2),
            ("c", "a", 2),
            ("b", "d", 2),
            ("d", "a", 2),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["a-b"]);
        follow(&raw, &p);
    }

    #[test]
    fn a_new_cut_can_make_room_for_a_lighter_one() {
        let raw = graph(&[
            ("a", "b", 1),
            ("a", "c", 3),
            ("a", "d", 4),
            ("b", "a", 3),
            ("b", "e", 2),
            ("c", "b", 1),
            ("d", "e", 2),
            ("e", "c", 5),
        ]);
        let p = compute(&raw);
        // A single pass over the cuts leaves b -> a, which has three uses.
        assert_eq!(cuts(&p), ["c-b", "a-b"]);
        follow(&raw, &p);
    }

    #[test]
    fn heavy_links_stay_and_light_ones_go() {
        // Counting links rather than uses would cut b -> c alone, with nine uses.
        let raw = graph(&[
            ("b", "c", 9),
            ("c", "b", 1),
            ("c", "d", 3),
            ("d", "b", 3),
            ("gen", "b", 8),
        ]);
        let p = compute(&raw);
        // Both leave c: neither one frees anything alone.
        assert_eq!(cuts(&p), ["c-b", "c-d"]);
        assert_eq!([0, 1].map(|i| p["steps"][i]["group"].clone()), [1, 1]);
        follow(&raw, &p);
        // Putting the lightest cuts back first would leave fifteen uses to rework.
        let raw = graph(&[
            ("gen", "b", 6),
            ("gen", "c", 8),
            ("gen", "d", 9),
            ("gen", "e", 5),
            ("b", "gen", 2),
            ("b", "e", 5),
            ("c", "b", 2),
            ("c", "e", 6),
            ("d", "c", 2),
            ("e", "b", 7),
            ("e", "c", 1),
            ("e", "d", 5),
        ]);
        let p = compute(&raw);
        assert_eq!(p["uses"], 12, "{p}");
        follow(&raw, &p);
    }

    #[test]
    fn entries_of_one_link_add_up_and_the_first_one_gives_the_place() {
        let mut raw = graph(&[("a", "b", 2), ("a", "b", 3), ("a", "b", 4), ("b", "a", 9)]);
        raw["graph"]["edges"][0]["kinds"]["typeOnly"] = json!(2);
        let step = json!({"from":"a","to":"b","file":"a.rs","line":3,"uses":7,
            "cycle_modules":0,"group":1});
        assert_eq!(compute(&raw)["steps"], json!([step]));
        // An entry without a count is still one use.
        for e in raw["graph"]["edges"].as_array_mut().unwrap() {
            e.as_object_mut().unwrap().remove("weight");
        }
        let p = compute(&raw);
        assert_eq!((cuts(&p), &p["uses"]), (vec!["b-a".into()], &json!(1)));
    }

    #[test]
    fn the_best_ratio_comes_first_then_the_lightest() {
        // One use frees two modules, two uses free three, three uses free two.
        let raw = graph(&[
            ("a", "b", 3),
            ("b", "a", 9),
            ("c", "d", 2),
            ("d", "e", 9),
            ("e", "c", 9),
            ("x", "y", 1),
            ("y", "x", 9),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["x-y", "c-d", "a-b"]);
        follow(&raw, &p);
        // One module for each use in both loops.
        let raw = graph(&[
            ("a", "b", 3),
            ("b", "c", 9),
            ("c", "a", 9),
            ("x", "y", 2),
            ("y", "x", 9),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["x-y", "a-b"]);
        follow(&raw, &p);
    }

    #[test]
    fn a_dense_group_keeps_half_of_its_links() {
        let names: Vec<_> = (0..12).map(|i| format!("m{i:02}")).collect();
        let mut links = Vec::new();
        for a in &names {
            links.extend(
                names
                    .iter()
                    .filter(|b| *b != a)
                    .map(|b| (&a[..], &b[..], 1)),
            );
        }
        let raw = graph(&links);
        let p = compute(&raw);
        // One link of each pair has to go, and one is enough.
        assert_eq!(p["links"], 12 * 11 / 2);
        follow(&raw, &p);
    }

    #[test]
    fn generated_files_are_left_alone_and_the_rest_is_still_cut() {
        // Even far heavier, the only link that may be cut is the one proposed.
        let raw = graph(&[("a", "b", 50), ("b", "gen", 1), ("gen", "a", 1)]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["a-b"]);
        follow(&raw, &p);
        // `a` stays tied to two generated files: cutting around it frees `b` alone.
        let raw = graph(&[
            ("gen1", "gen2", 1),
            ("gen2", "a", 1),
            ("a", "gen1", 1),
            ("a", "b", 1),
            ("b", "a", 2),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["a-b"]);
        assert_eq!(
            (&p["status"], &p["remaining"]),
            (&json!("partial"), &json!(3))
        );
        follow(&raw, &p);
        // The same holds between two modules tied by generated files.
        let raw = graph(&[
            ("gen1", "a", 1),
            ("a", "gen2", 1),
            ("gen2", "b", 1),
            ("b", "gen1", 1),
            ("a", "b", 1),
        ]);
        let p = compute(&raw);
        assert_eq!((&p["links"], &p["remaining"]), (&json!(0), &json!(4)));
        let raw = graph(&[("gen1", "gen2", 1), ("gen2", "gen1", 1)]);
        let p = compute(&raw);
        assert_eq!((&p["status"], &p["links"]), (&json!("partial"), &json!(0)));
        follow(&raw, &p);
    }

    #[test]
    fn without_a_loop_at_runtime_there_is_no_path() {
        assert_eq!(compute(&graph(&[])), J::Null);
        assert_eq!(compute(&graph(&[("a", "b", 1), ("b", "c", 1)])), J::Null);
        let mut raw = graph(&[("a", "b", 1), ("b", "a", 1)]);
        raw["graph"]["edges"][0]["kinds"]["typeOnly"] = json!(1);
        assert_eq!(compute(&raw), J::Null);
        // Another entry says that the same link also exists at runtime.
        let more = json!({"from":"a","to":"b","weight":3,"kinds":{"import":3}});
        raw["graph"]["edges"].as_array_mut().unwrap().push(more);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["b-a"]);
        follow(&raw, &p);
    }

    #[test]
    fn a_module_that_depends_on_itself_is_free_once_that_link_goes() {
        let raw = graph(&[("a", "a", 3), ("a", "b", 1), ("b", "a", 2), ("c", "c", 1)]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["a-b", "c-c", "a-a"]);
        assert_eq!((&p["uses"], &p["least_uses"]), (&json!(5), &json!(5)));
        follow(&raw, &p);
        let p = compute(&graph(&[("gen", "gen", 1)]));
        assert_eq!(
            (&p["status"], &p["remaining"]),
            (&json!("partial"), &json!(1))
        );
    }

    #[test]
    fn too_much_work_gives_no_path_at_all() {
        let raw = graph(&[("a", "b", 1), ("b", "a", 1)]);
        let p = plan(&raw, &uses(&raw), |_| false, 10);
        assert_eq!(
            p,
            json!({"status":"too_large","links":0,"uses":0,"least_uses":0,"cycle_modules":2,
                "remaining":2,"steps":[]})
        );
        let spokes: Vec<_> = (0..60).map(|i| format!("m{i:02}")).collect();
        let spokes = spokes.iter().map(|m| &m[..]);
        let links: Vec<_> = spokes
            .flat_map(|m| [("hub", m, 1), (m, "hub", 1)])
            .collect();
        let raw = graph(&links);
        let status = |work| plan(&raw, &uses(&raw), |_| false, work)["status"].clone();
        assert_eq!(status(80_000), "too_large");
        assert_eq!(status(85_000), "complete");
    }

    #[test]
    fn any_graph_gives_a_path_that_holds_whatever_the_order_of_its_links() {
        let names: Vec<_> = (0..14)
            .map(|i| format!("{}{i}", if i % 5 == 0 { "gen" } else { "m" }))
            .collect();
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let mut partial = 0;
        for round in 0..200 {
            let mut links = Vec::new();
            for a in &names {
                // A few modules also depend on themselves.
                for b in names.iter().filter(|b| *b != a || a.starts_with('m')) {
                    if next(100) < 5 + round / 8 {
                        links.push((&a[..], &b[..], next(6)));
                    }
                }
            }
            let raw = graph(&links);
            let p = compute(&raw);
            links.reverse();
            assert_eq!(compute(&graph(&links)), p);
            if !p.is_null() {
                follow(&raw, &p);
                partial += usize::from(p["status"] == "partial");
            }
        }
        assert!(partial > 10 && partial < 190, "{partial}");
    }

    #[test]
    fn links_that_only_free_a_module_together_are_one_step() {
        // Three light links enter a: cutting one or two of them frees nothing.
        let raw = graph(&[
            ("a", "b", 9),
            ("b", "c", 9),
            ("c", "d", 9),
            ("d", "b", 5),
            ("b", "a", 2),
            ("c", "a", 1),
            ("d", "a", 1),
        ]);
        let p = compute(&raw);
        // The lightest one first.
        assert_eq!(cuts(&p), ["c-a", "d-a", "b-a", "d-b"]);
        let part = |key: &str| -> Vec<u64> {
            let steps = p["steps"].as_array().unwrap().iter();
            steps.map(|s| s[key].as_u64().unwrap()).collect()
        };
        assert_eq!(part("group"), [1, 1, 1, 2]);
        assert_eq!(part("cycle_modules"), [4, 4, 3, 0]);
        follow(&raw, &p);
    }

    #[test]
    fn a_loop_between_modules_that_stay_in_one_anyway_is_left_alone() {
        // Each generated file holds a or b in a loop, whatever is cut.
        let tied = [
            ("gen1", "a", 1),
            ("a", "gen1", 1),
            ("gen2", "b", 1),
            ("b", "gen2", 1),
            ("a", "b", 100),
            ("b", "a", 100),
        ];
        let p = compute(&graph(&tied));
        assert_eq!(
            p,
            json!({"status":"partial","links":0,"uses":0,"least_uses":0,"cycle_modules":4,
                "remaining":4,"steps":[]})
        );
        // The search may cut two links here, and only one has to go: the lightest.
        for (first, second, cut) in [(2, 1, "d-b"), (1, 2, "a-d")] {
            let raw = graph(&[
                ("gen1", "a", 1),
                ("a", "gen1", 1),
                ("gen2", "b", 1),
                ("b", "gen2", 1),
                ("gen3", "d", 1),
                ("d", "gen3", 1),
                ("a", "d", first),
                ("d", "b", second),
                ("b", "x", 3),
                ("x", "a", 3),
            ]);
            let p = compute(&raw);
            assert_eq!(cuts(&p), [cut]);
            follow(&raw, &p);
        }
        // Now x is free once one of these links goes: b -> a costs far more than a -> x,
        // and nothing says that this path is the lightest.
        let raw = graph(&[&tied[..], &[("a", "x", 1), ("x", "b", 50)]].concat());
        let p = compute(&raw);
        assert_eq!(
            (&p["cycle_modules"], &p["remaining"]),
            (&json!(5), &json!(4))
        );
        assert!(p["least_uses"].as_u64() <= Some(1), "{p}");
        follow(&raw, &p);
    }

    #[test]
    fn every_choice_of_links_confirms_the_path() {
        let names = ["gen1", "gen2", "gen3", "a", "b", "c", "d"];
        let mut seed = 3u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let mut open = 0;
        let mut extra = 0;
        let mut seen = 0;
        for round in 0..1_500 {
            let mut links = Vec::new();
            for a in names {
                for b in names {
                    let dense = if a == b { 10 } else { 20 + round % 30 };
                    if next(100) < dense {
                        links.push((a, b, next(7)));
                    }
                }
            }
            let is_free =
                |l: &(&str, &str, u64)| !l.0.starts_with("gen") && !l.1.starts_with("gen");
            let (free, fixed): (Vec<_>, Vec<_>) = links.iter().copied().partition(is_free);
            let raw = graph(&links);
            let p = compute(&raw);
            if p.is_null() || free.len() > 9 {
                continue;
            }
            follow(&raw, &p);
            // Modules in loops and uses, for every set of links to cut.
            let results = (0..1usize << free.len()).map(|set| {
                let cut = |i: &usize| set & (1 << i) != 0;
                let uses: u64 = (0..free.len()).filter(cut).map(|i| free[i].2).sum();
                let kept = (0..free.len()).filter(|i| !cut(i)).map(|i| free[i]);
                let kept: Vec<_> = fixed.iter().copied().chain(kept).collect();
                let caught: Set<_> = cyclic(&kept, |l| (l.0, l.1))
                    .concat()
                    .iter()
                    .map(|l| l.0)
                    .collect();
                (caught.len() as u64, uses)
            });
            let (left, best) = results.min().unwrap();
            let [remaining, least, uses] =
                ["remaining", "least_uses", "uses"].map(|k| p[k].as_u64().unwrap());
            assert_eq!(remaining, left, "{p}");
            assert!(
                least <= best && best <= uses,
                "{least} {best} {uses} {links:?}"
            );
            seen += 1;
            open += usize::from(least < uses);
            extra += uses - best;
        }
        // With several groups of generated files, the bound can be loose.
        assert!(
            seen > 1_400 && open < 20 && extra < 20,
            "{seen} {open} {extra}"
        );
    }

    #[test]
    fn numbers_too_large_to_be_written_prove_nothing() {
        let max = u64::MAX;
        let p = compute(&graph(&[
            ("a", "b", max),
            ("b", "a", max),
            ("c", "d", max),
            ("d", "c", max),
        ]));
        assert_eq!((&p["uses"], &p["least_uses"]), (&json!(max), &json!(max)));
        // Here a -> x would do instead of b -> a.
        let p = compute(&graph(&[
            ("gen1", "a", 1),
            ("a", "gen1", 1),
            ("gen2", "b", 1),
            ("b", "gen2", 1),
            ("a", "b", 100),
            ("b", "a", 100),
            ("a", "x", 1),
            ("x", "b", 50),
            ("c", "d", max),
            ("d", "c", max),
        ]));
        assert_eq!(
            (&p["uses"], &p["least_uses"]),
            (&json!(max), &json!(max - 1))
        );
    }

    #[test]
    fn a_module_that_stays_in_a_loop_does_not_count_as_free() {
        // Two uses for each module of the other pair, against three for y alone: x
        // depends on itself.
        let raw = graph(&[
            ("c", "d", 4),
            ("d", "c", 9),
            ("x", "x", 9),
            ("x", "y", 9),
            ("y", "x", 3),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["c-d", "y-x", "x-x"]);
        follow(&raw, &p);
        // Here the generated files keep a in a loop.
        let raw = graph(&[
            ("c", "d", 4),
            ("d", "c", 9),
            ("gen1", "gen2", 1),
            ("gen2", "a", 1),
            ("a", "gen1", 1),
            ("a", "b", 3),
            ("b", "a", 9),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["c-d", "a-b"]);
        follow(&raw, &p);
        // Cutting every link that enters t frees nobody either.
        let raw = graph(&[
            ("gen1", "gen2", 1),
            ("gen2", "t", 1),
            ("t", "gen1", 1),
            ("t", "b", 9),
            ("t", "c", 9),
            ("b", "t", 1),
            ("c", "t", 1),
            ("b", "c", 9),
            ("c", "b", 5),
            ("x", "y", 4),
            ("y", "x", 9),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["x-y", "c-t", "c-b", "b-t"]);
        follow(&raw, &p);
        // Without y, x is alone: both are free.
        let raw = graph(&[
            ("c", "d", 5),
            ("d", "c", 9),
            ("x", "y", 9),
            ("y", "x", 3),
            ("y", "y", 1),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["y-y", "y-x", "c-d"]);
        follow(&raw, &p);
        // The link of a module to itself goes with those that enter it.
        let raw = graph(&[
            ("a", "a", 1),
            ("a", "b", 9),
            ("a", "c", 9),
            ("b", "a", 1),
            ("c", "a", 1),
            ("b", "c", 9),
            ("c", "b", 5),
        ]);
        let p = compute(&raw);
        assert_eq!(cuts(&p), ["a-a", "b-a", "c-a", "c-b"]);
        assert_eq!(
            [0, 1, 2, 3].map(|i| p["steps"][i]["group"].clone()),
            [1, 1, 1, 2]
        );
        follow(&raw, &p);
    }

    #[test]
    fn a_very_large_loop_gets_a_path() {
        // Each module uses the next one, and often one that comes just before.
        let names: Vec<_> = (0..900).map(|i| format!("m{i:03}")).collect();
        let mut links = Vec::new();
        for i in 0..names.len() {
            links.push((&names[i][..], &names[(i + 1) % names.len()][..], 9));
            for back in [2, 5, 11, 23] {
                if i >= back && (i * 7 + back) % 3 == 0 {
                    links.push((&names[i][..], &names[i - back][..], 1 + (i % 4) as u64));
                }
            }
        }
        let raw = graph(&links);
        // Looking at every cut again after each one would take three times more.
        let p = plan(&raw, &uses(&raw), |_| false, 70_000_000);
        assert_eq!(
            (&p["status"], &p["cycle_modules"]),
            (&json!("complete"), &json!(900))
        );
        assert!(p["least_uses"].as_u64() <= p["uses"].as_u64(), "{p}");
        let mut left: Set<_> = links.iter().map(|(a, b, _)| (*a, *b)).collect();
        for s in p["steps"].as_array().unwrap() {
            assert!(left.remove(&(s["from"].as_str().unwrap(), s["to"].as_str().unwrap())));
        }
        assert!(cyclic(&left, |(a, b)| (*a, *b)).is_empty());
    }
}
