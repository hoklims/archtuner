//! Links to cut until no loop remains, starting with the most useful for their uses.
use super::links::{Link, candidates, components, cyclic, index};
use crate::{
    J,
    model::{site, type_only},
};
use serde_json::json;
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap as Map, BTreeSet as Set},
};

/// Steps charged for each link of a pass that sorts, against one for a plain walk.
const SORTED: usize = 32;

struct Edge<'a> {
    link: &'a Link,
    /// Numbers of the two modules, in natural order of the links.
    ends: (usize, usize),
    uses: u64,
    /// Cutting it is allowed and can open a loop.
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

fn loops<'a>(links: impl IntoIterator<Item = &'a Edge<'a>>) -> Vec<Vec<&'a Edge<'a>>> {
    cyclic(links, |e| e.ends)
}
/// Modules caught in these loops. Each one has a link that leaves it.
fn modules(groups: &[Vec<&Edge>]) -> usize {
    let from: Set<_> = groups.iter().flatten().map(|e| e.ends.0).collect();
    from.len()
}
fn lightest<'a>(links: &[&'a Edge<'a>]) -> Option<&'a Edge<'a>> {
    let free = links.iter().copied().filter(|e| e.free);
    free.min_by_key(|e| (e.uses, e.ends))
}

/// Links that go backwards once the modules are put in the order of Eades, Lin
/// and Smyth (1993), where few uses do.
fn backward<'a>(part: &[&'a Edge<'a>]) -> Vec<&'a Edge<'a>> {
    let (next, pairs) = index(part.iter().map(|e| e.ends));
    let n = next.len();
    // A link that cannot be cut weighs as much as all the others together.
    let total: i128 = part.iter().map(|e| i128::from(e.uses)).sum();
    let mut around = vec![Vec::new(); n];
    let (mut out, mut into) = (vec![0; n], vec![0; n]);
    for (e, &(a, b)) in part.iter().zip(&pairs) {
        let weight = if e.free { e.uses.into() } else { total };
        out[a] += weight;
        into[b] += weight;
        around[a].push((b, 0, weight));
        around[b].push((a, weight, 0));
    }
    // Modules that use nothing left go last, those that nothing left uses go first.
    let key = |v: usize, out: &[i128], into: &[i128]| {
        let rank = if out[v] == 0 {
            0
        } else if into[v] == 0 {
            1
        } else {
            2
        };
        (rank, Reverse(out[v] - into[v]), v)
    };
    let mut queue: Set<_> = (0..n).map(|v| key(v, &out, &into)).collect();
    let mut place = vec![0; n];
    let (mut first, mut last) = (0, n);
    while let Some((rank, _, v)) = queue.pop_first() {
        if rank == 0 {
            last -= 1;
            place[v] = last;
        } else {
            place[v] = first;
            first += 1;
        }
        for &(w, less_out, less_in) in &around[v] {
            if queue.remove(&key(w, &out, &into)) {
                out[w] -= less_out;
                into[w] -= less_in;
                queue.insert(key(w, &out, &into));
            }
        }
    }
    let links = part.iter().zip(pairs);
    links
        .filter(|(_, (a, b))| place[*b] < place[*a])
        .map(|(e, _)| *e)
        .collect()
}

/// Links whose removal opens every loop of a group, without a useless one.
fn choose<'a>(group: &[&'a Edge<'a>], budget: &mut Budget) -> Option<Vec<&'a Edge<'a>>> {
    let mut cuts = Vec::new();
    let mut open = vec![group.to_vec()];
    while let Some(part) = open.pop() {
        budget.spend(part.len().saturating_mul(SORTED))?;
        // One cut changes the order of the others: compute it again each time.
        let Some(cut) = lightest(&backward(&part)).or_else(|| lightest(&part)) else {
            continue;
        };
        cuts.push(cut);
        open.extend(loops(part.into_iter().filter(|e| e.ends != cut.ends)));
    }
    // Put each one back, the heaviest first. It is useless when nothing loops, and
    // a lighter link may open the same loops alone. Each change lowers the total.
    let removed: Set<_> = cuts.iter().map(|e| e.ends).collect();
    let mut kept = group.to_vec();
    kept.retain(|e| !removed.contains(&e.ends));
    let mut changed = true;
    while changed {
        changed = false;
        cuts.sort_by_key(|e| (Reverse(e.uses), e.ends));
        for cut in std::mem::take(&mut cuts) {
            budget.spend(group.len().saturating_mul(SORTED))?;
            kept.push(cut);
            let mut parts = loops(kept.iter().copied()).into_iter();
            let closed = |part: &Vec<&Edge>| part.last().is_some_and(|e| e.ends == cut.ends);
            if let Some(part) = parts.find(closed) {
                let new = lighter(&part, cut);
                changed |= new.ends != cut.ends;
                kept.retain(|e| e.ends != new.ends);
                cuts.push(new);
            }
        }
    }
    Some(cuts)
}

/// The lightest link that opens alone every loop closed by the last one, `cut`.
fn lighter<'a>(part: &[&'a Edge<'a>], cut: &'a Edge<'a>) -> &'a Edge<'a> {
    let (next, mut pairs) = index(part.iter().map(|e| e.ends));
    // Without `cut`, every link goes down in this order. One of them opens all the
    // loops when no other passes over the same step.
    let (place, sizes) = components(&next, pairs.pop());
    let mut over = vec![0isize; sizes.len() + 1];
    for &(a, b) in &pairs {
        over[place[b]] += 1;
        over[place[a]] -= 1;
    }
    for i in 1..over.len() {
        over[i] += over[i - 1];
    }
    let alone = part
        .iter()
        .zip(pairs)
        .filter(|(_, (_, b))| over[place[*b]] == 1);
    let alone: Vec<_> = alone.map(|(e, _)| *e).collect();
    lightest(&alone)
        .filter(|e| e.uses < cut.uses)
        .unwrap_or(cut)
}

/// A cut, with the modules it frees.
type Cut<'a> = (usize, &'a Edge<'a>);
/// Most modules for its uses first, then the lightest.
fn compare(x: &Cut, y: &Cut) -> Ordering {
    let value = |a: &Cut, b: &Cut| a.0 as u128 * u128::from(b.1.uses);
    let ratio = value(y, x).cmp(&value(x, y));
    ratio.then_with(|| (x.1.uses, x.1.ends).cmp(&(y.1.uses, y.1.ends)))
}
fn best<'a>(
    part: &[&'a Edge<'a>],
    cuts: &Set<(usize, usize)>,
    budget: &mut Budget,
) -> Option<Option<Cut<'a>>> {
    let (next, pairs) = index(part.iter().map(|e| e.ends));
    let mut useful = candidates(&next);
    // A module that depends on itself stays in a loop until that link is cut.
    let own: Set<_> = pairs.iter().filter(|(a, b)| a == b).copied().collect();
    useful.extend(&own);
    let list = part
        .iter()
        .zip(pairs)
        .filter(|(e, _)| cuts.contains(&e.ends));
    let list: Vec<_> = list.collect();
    let tried = list
        .iter()
        .filter(|(_, pair)| useful.contains(pair))
        .count();
    budget.spend(part.len().saturating_mul(SORTED + tried))?;
    let freed = |pair: (usize, usize)| {
        if !useful.contains(&pair) {
            return 0;
        }
        let (component, sizes) = components(&next, Some(pair));
        let alone = (0..next.len()).filter(|v| sizes[component[*v]] == 1);
        alone
            .filter(|&v| pair == (v, v) || !own.contains(&(v, v)))
            .count()
    };
    let list = list.into_iter().map(|(e, pair)| (freed(pair), *e));
    Some(list.min_by(compare))
}

/// The cuts in the order to make them.
fn sequence<'a>(groups: Vec<Vec<&'a Edge<'a>>>, budget: &mut Budget) -> Option<Vec<Cut<'a>>> {
    let mut cuts = Set::new();
    for group in &groups {
        cuts.extend(choose(group, budget)?.iter().map(|e| e.ends));
    }
    // A cut only changes the loops it belongs to: keep the best one of the others.
    let (mut parts, mut fresh, mut steps) = (Vec::new(), groups, Vec::new());
    loop {
        for part in fresh {
            if let Some(cut) = best(&part, &cuts, budget)? {
                parts.push((cut, part));
            }
        }
        budget.spend(parts.len())?;
        let order = parts.iter().enumerate();
        let Some((i, _)) = order.min_by(|(_, (x, _)), (_, (y, _))| compare(x, y)) else {
            return Some(steps);
        };
        let (cut, part) = parts.swap_remove(i);
        steps.push(cut);
        fresh = loops(part.into_iter().filter(|e| e.ends != cut.1.ends));
    }
}

/// The whole path, or null without a loop. `fixed` tells the modules to leave alone.
pub(super) fn plan(
    raw: &J,
    uses: &Map<Link, u64>,
    fixed: impl Fn(&str) -> bool,
    max_work: usize,
) -> J {
    let (_, pairs) = index(uses.keys().map(|(a, b)| (a, b)));
    let mut edges: Vec<_> = uses
        .iter()
        .zip(pairs)
        .map(|((link, uses), ends)| Edge {
            link,
            ends,
            uses: *uses,
            free: !fixed(&link.0) && !fixed(&link.1),
        })
        .collect();
    // Modules that a loop without any free link ties together stay in it whatever
    // is cut between them.
    let mut tied = Map::new();
    for (i, group) in loops(edges.iter().filter(|e| !e.free)).iter().enumerate() {
        tied.extend(group.iter().map(|e| (e.ends.0, i)));
    }
    for e in &mut edges {
        let group = tied.get(&e.ends.0);
        e.free &= group.is_none() || group != tied.get(&e.ends.1);
    }
    let groups = loops(&edges);
    let cycle = modules(&groups);
    if cycle == 0 {
        return J::Null;
    }
    let found = sequence(groups, &mut Budget(max_work));
    let too_large = found.is_none();
    let path = found.unwrap_or_default();
    // Never trust the running count: look for loops again without these links.
    let cut: Set<_> = path.iter().map(|(_, e)| e.ends).collect();
    let remaining = modules(&loops(edges.iter().filter(|e| !cut.contains(&e.ends))));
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
    let mut left = cycle;
    let steps: Vec<_> = path
        .iter()
        .map(|(freed, e)| {
            left -= freed;
            let (from, to) = e.link;
            let site = sites[&(Some(from.as_str()), Some(to.as_str()))];
            json!({"from":from,"to":to,"file":site["file"],"line":site["line"],
                "uses":e.uses,"cycle_modules":left})
        })
        .collect();
    let uses = path.iter().fold(0u64, |n, (_, e)| n.saturating_add(e.uses));
    json!({"status":status,"links":steps.len(),"uses":uses,
        "cycle_modules":cycle,"remaining":remaining,"steps":steps})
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
        // Putting any of these links back closes a loop again.
        for s in steps {
            let links: Set<_> = left.keys().cloned().collect();
            let (a, b) = (s["from"].as_str().unwrap(), s["to"].as_str().unwrap());
            assert!(a == b || path(&links, b, a), "{a} {b}");
        }
    }

    #[test]
    fn a_ring_loses_its_lightest_link() {
        let raw = graph(&[("a", "b", 4), ("b", "c", 2), ("c", "a", 3), ("in", "a", 1)]);
        let p = compute(&raw);
        assert_eq!(
            p,
            json!({"status":"complete","links":1,"uses":2,"cycle_modules":3,"remaining":0,
                "steps":[{"from":"b","to":"c","file":"b.rs","line":2,"uses":2,"cycle_modules":0}]})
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
        assert_eq!(cuts(&p), ["d-b", "c-b"]);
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
        let step = json!({"from":"a","to":"b","file":"a.rs","line":3,"uses":7,"cycle_modules":0});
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
        let p = plan(&raw, &uses(&raw), |_| false, 100);
        assert_eq!(
            p,
            json!({"status":"too_large","links":0,"uses":0,"cycle_modules":2,"remaining":2,"steps":[]})
        );
        // Choosing the cuts, putting them back and ordering them all count: each one
        // takes more than the difference between these two limits.
        let spokes: Vec<_> = (0..60).map(|i| format!("m{i:02}")).collect();
        let spokes = spokes.iter().map(|m| &m[..]);
        let links: Vec<_> = spokes
            .flat_map(|m| [("hub", m, 1), (m, "hub", 1)])
            .collect();
        let raw = graph(&links);
        let status = |work| plan(&raw, &uses(&raw), |_| false, work)["status"].clone();
        assert_eq!(status(600_000), "too_large");
        assert_eq!(status(620_000), "complete");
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
                        links.push((&a[..], &b[..], 1 + next(6)));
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
}
