//! The links to cut for the fewest uses, so that no loop remains. This is the
//! minimum feedback arc set: a search that branches on the links of one loop, with
//! a bound from loops that share no use.
use super::links::components;
use std::collections::BTreeMap as Map;

/// A link between two numbered modules. Two arcs never have the same ends.
#[derive(Clone, Copy)]
pub(super) struct Arc {
    pub ends: (usize, usize),
    pub uses: i128,
    /// It has to stay. These links alone never make a loop.
    pub fixed: bool,
}

const NONE: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Free,
    Cut,
    Kept,
}

/// The places of the arcs to cut, for the fewest uses found within `work` steps, and
/// the uses that no other choice can avoid. `None` when this is not enough to find any.
pub(super) fn fewest(n: usize, arcs: &[Arc], work: usize) -> Option<(Vec<usize>, i128)> {
    // Of two opposite links, one always goes: pay the lighter one now, and only
    // search with the difference.
    let mut pairs = Map::<(usize, usize), [Option<usize>; 2]>::new();
    for (i, a) in arcs.iter().enumerate() {
        let (u, v) = a.ends;
        pairs.entry((u.min(v), u.max(v))).or_default()[usize::from(u > v)] = Some(i);
    }
    let mut least = 0;
    let mut left = Vec::new();
    for (&(u, v), found) in &pairs {
        let [there, back] = found.map(|i| i.map(|i| arcs[i]));
        let (Some(there), Some(back)) = (there, back) else {
            left.extend(there.or(back));
            continue;
        };
        let (heavy, light) = if back.fixed || !there.fixed && back.uses > there.uses {
            (
                Arc {
                    ends: (v, u),
                    ..back
                },
                there,
            )
        } else {
            (
                Arc {
                    ends: (u, v),
                    ..there
                },
                back,
            )
        };
        least += light.uses;
        // A fixed link can be the lighter one.
        let uses = (heavy.uses - light.uses).max(0);
        if heavy.fixed || uses > 0 {
            left.push(Arc { uses, ..heavy });
        }
    }
    let mut next = vec![Vec::new(); n];
    for a in &left {
        next[a.ends.0].push(a.ends.1);
    }
    let (component, sizes) = components(&next, None);
    let mut groups = vec![Vec::new(); sizes.len()];
    for a in left {
        let group = component[a.ends.0];
        if group == component[a.ends.1] {
            groups[group].push(a);
        }
    }
    let total: usize = groups.iter().map(Vec::len).sum();
    let mut place = vec![0; n];
    for group in groups.iter().filter(|g| !g.is_empty()) {
        let mut ids = Map::new();
        for v in group.iter().flat_map(|a| [a.ends.0, a.ends.1]) {
            let n = ids.len();
            ids.entry(v).or_insert(n);
        }
        let share = work as u128 * group.len() as u128 / total as u128;
        let local = group.iter().map(|a| Arc {
            ends: (ids[&a.ends.0], ids[&a.ends.1]),
            ..*a
        });
        let mut search = Search::new(ids.len(), local.collect(), share as usize);
        least += search.run()?;
        for (v, i) in ids {
            place[v] = search.place[i];
        }
    }
    // A component comes before those that lead to it.
    let rank = |v: usize| (std::cmp::Reverse(component[v]), place[v]);
    let back = |a: &Arc| rank(a.ends.0) > rank(a.ends.1);
    let cut = (0..arcs.len()).filter(|&i| back(&arcs[i]));
    Some((cut.collect(), least))
}

/// One group, where every module leads to all the others.
struct Search {
    arcs: Vec<Arc>,
    out: Vec<Vec<usize>>,
    around: Vec<Vec<usize>>,
    state: Vec<State>,
    /// The best order so far, and the uses of the links that go backwards in it.
    place: Vec<usize>,
    uses: i128,
    work: usize,
    /// More than all the uses together.
    wall: i128,
}

/// A loop whose links are tried one after the other. The previous ones stay.
struct Branch {
    ring: Vec<usize>,
    at: usize,
    least: i128,
    paid: i128,
}

/// What the loops found in the links that are not cut say. The search goes on from
/// the first one: on real projects, it does better than from the shortest one.
struct Packed {
    least: i128,
    ring: Vec<usize>,
    order: Vec<usize>,
}

impl Search {
    fn new(n: usize, arcs: Vec<Arc>, work: usize) -> Self {
        let mut out = vec![Vec::new(); n];
        let mut around = vec![Vec::new(); n];
        for (i, a) in arcs.iter().enumerate() {
            out[a.ends.0].push(i);
            around[a.ends.0].push(i);
            around[a.ends.1].push(i);
        }
        let wall = 1 + arcs.iter().map(|a| a.uses).sum::<i128>();
        for list in &mut out {
            list.sort_by_key(|&i| (!arcs[i].fixed, -arcs[i].uses, arcs[i].ends));
        }
        let state = arcs.iter().map(|a| match a.fixed {
            true => State::Kept,
            false => State::Free,
        });
        Self {
            state: state.collect(),
            out,
            around,
            place: Vec::new(),
            uses: i128::MAX,
            work,
            wall,
            arcs,
        }
    }

    fn weight(&self, i: usize) -> i128 {
        if self.arcs[i].fixed {
            self.wall
        } else {
            self.arcs[i].uses
        }
    }

    /// Keep this order if it is the best one, after moving each module to its best
    /// place.
    fn offer(&mut self, order: &[usize]) {
        let mut place = vec![0; order.len()];
        for (i, &v) in order.iter().enumerate() {
            place[v] = i;
        }
        let back = |s: &Self, place: &[usize]| -> i128 {
            let arcs = s.arcs.iter().enumerate();
            let back = arcs.filter(|(_, a)| place[a.ends.0] > place[a.ends.1]);
            back.map(|(i, _)| s.weight(i)).sum()
        };
        let mut uses = back(self, &place);
        let mut order = order.to_vec();
        loop {
            let before = uses;
            for v in 0..order.len() {
                let at = place[v];
                // What each step over a neighbour changes, on both sides.
                let mut near: Vec<_> = self.around[v]
                    .iter()
                    .map(|&i| {
                        let (a, b) = self.arcs[i].ends;
                        let (other, uses) = if a == v {
                            (b, -self.weight(i))
                        } else {
                            (a, self.weight(i))
                        };
                        (place[other], uses)
                    })
                    .collect();
                self.work = self.work.saturating_sub(near.len() * 8);
                near.sort_unstable();
                let split = near.partition_point(|(p, _)| *p < at);
                let mut best = (0, at);
                let mut sum = 0;
                for (p, uses) in &near[split..] {
                    sum += uses;
                    if sum > best.0 {
                        best = (sum, *p);
                    }
                }
                sum = 0;
                for (p, uses) in near[..split].iter().rev() {
                    sum -= uses;
                    if sum > best.0 {
                        best = (sum, *p);
                    }
                }
                let (gain, to) = best;
                if gain > 0 {
                    uses -= gain;
                    let (low, high) = (at.min(to), at.max(to));
                    self.work = self.work.saturating_sub(high - low);
                    if at < to {
                        order[low..=high].rotate_left(1);
                    } else {
                        order[low..=high].rotate_right(1);
                    }
                    for (i, &v) in order[low..=high].iter().enumerate() {
                        place[v] = low + i;
                    }
                }
            }
            if uses == before || self.work == 0 {
                break;
            }
        }
        if uses < self.uses {
            self.uses = uses;
            self.place = place;
        }
    }

    /// Give each loop a part of the uses of its links, until none remains: these
    /// parts add up to uses that nobody can avoid. `None` when this branch cannot
    /// do better than the best order, or without any work left.
    fn pack(&mut self, paid: i128) -> Option<Packed> {
        let n = self.out.len();
        let arcs = self.arcs.iter().zip(&self.state);
        let mut room: Vec<_> = arcs
            .map(|(a, state)| match state {
                State::Cut => 0,
                State::Kept => 1,
                State::Free => a.uses,
            })
            .collect();
        let mut path = Vec::with_capacity(n);
        let mut on = vec![NONE; n];
        let mut closed = vec![false; n];
        let mut next = vec![0; n];
        let mut found = Packed {
            least: paid,
            ring: Vec::new(),
            order: Vec::with_capacity(n),
        };
        for root in 0..n {
            if closed[root] {
                continue;
            }
            on[root] = 0;
            path.push(root);
            while let Some(&u) = path.last() {
                self.work = self.work.checked_sub(1)?;
                let Some(&i) = self.out[u].get(next[u]) else {
                    closed[u] = true;
                    found.order.push(u);
                    on[u] = NONE;
                    path.pop();
                    continue;
                };
                let v = self.arcs[i].ends.1;
                if room[i] == 0 || closed[v] {
                    next[u] += 1;
                    continue;
                }
                if on[v] == NONE {
                    on[v] = path.len();
                    path.push(v);
                    continue;
                }
                // Each module of this part of the path points at the next one.
                let start = on[v];
                let ring = path[start..].iter().map(|&u| self.out[u][next[u]]);
                let free: Vec<_> = ring.filter(|&i| self.state[i] == State::Free).collect();
                self.work = self.work.saturating_sub(path.len() - start);
                let part = free.iter().map(|&i| room[i]).min()?;
                if found.least + part >= self.uses {
                    return None;
                }
                found.least += part;
                for &i in &free {
                    room[i] -= part;
                }
                // Links only disappear: what comes before the first one that is
                // gone still holds.
                let gone = |&u: &usize| room[self.out[u][next[u]]] == 0;
                let stay = start + 1 + path[start..].iter().position(gone).unwrap_or(0);
                for u in path.drain(stay..) {
                    on[u] = NONE;
                }
                if found.ring.is_empty() {
                    found.ring = free;
                }
            }
        }
        found.order.reverse();
        Some(found)
    }

    /// Look for the best order. The result is what nobody can avoid.
    fn run(&mut self) -> Option<i128> {
        let mut open: Vec<Branch> = Vec::new();
        let (mut paid, mut least) = (0, 0);
        let mut cut_short = i128::MAX;
        'search: loop {
            let found = if least.max(paid) < self.uses {
                self.pack(paid)
            } else {
                None
            };
            if self.work == 0 && found.is_none() {
                cut_short = least.max(paid);
                break;
            }
            if let Some(found) = found {
                least = least.max(found.least);
                self.offer(&found.order);
                if least < self.uses && !found.ring.is_empty() {
                    let mut ring = found.ring;
                    let place = &self.place;
                    let arcs = &self.arcs;
                    ring.sort_by_key(|&i| {
                        let (a, b) = arcs[i].ends;
                        (place[a] < place[b], arcs[i].uses, i)
                    });
                    self.state[ring[0]] = State::Cut;
                    let cut = self.arcs[ring[0]].uses;
                    open.push(Branch {
                        ring,
                        at: 0,
                        least,
                        paid,
                    });
                    paid += cut;
                    continue;
                }
            }
            while let Some(branch) = open.last_mut() {
                let last = branch.ring[branch.at];
                if branch.least < self.uses && branch.at + 1 < branch.ring.len() {
                    self.state[last] = State::Kept;
                    branch.at += 1;
                    let i = branch.ring[branch.at];
                    self.state[i] = State::Cut;
                    paid = branch.paid + self.arcs[i].uses;
                    least = branch.least;
                    continue 'search;
                }
                for &i in &branch.ring[..=branch.at] {
                    self.state[i] = State::Free;
                }
                open.pop();
            }
            break;
        }
        // The branches that were not tried could still do better.
        for branch in &open {
            for &i in &branch.ring[branch.at + 1..] {
                cut_short = cut_short.min(branch.least.max(branch.paid + self.arcs[i].uses));
            }
        }
        (!self.place.is_empty()).then(|| cut_short.min(self.uses))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fewest uses over every order of the modules.
    fn exact(n: usize, arcs: &[Arc]) -> i128 {
        const FIXED: i128 = 1 << 40;
        let mut uses = vec![vec![0; n]; n];
        for a in arcs {
            uses[a.ends.0][a.ends.1] = if a.fixed { FIXED } else { a.uses };
        }
        let mut best = vec![i128::MAX; 1 << n];
        best[0] = 0;
        for set in 1..1usize << n {
            for last in (0..n).filter(|v| set & (1 << v) != 0) {
                let before = set & !(1 << last);
                let back = (0..n).filter(|v| before & (1 << v) != 0);
                let back: i128 = back.map(|v| uses[last][v]).sum();
                best[set] = best[set].min(best[before] + back);
            }
        }
        best[(1 << n) - 1]
    }

    /// The uses of these cuts, once checked: nothing fixed, and no loop left.
    fn check(n: usize, arcs: &[Arc], cut: &[usize]) -> i128 {
        assert!(cut.iter().all(|&i| !arcs[i].fixed));
        let mut next = vec![Vec::new(); n];
        for (_, a) in arcs.iter().enumerate().filter(|(i, _)| !cut.contains(i)) {
            next[a.ends.0].push(a.ends.1);
        }
        assert_eq!(components(&next, None).1.len(), n, "a loop is left");
        cut.iter().map(|&i| arcs[i].uses).sum()
    }

    fn random(n: usize, dense: u64, seed: &mut u64) -> Vec<Arc> {
        let mut next = |n: u64| {
            *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (*seed >> 33) % n
        };
        let mut arcs = Vec::new();
        let up = next(2) == 0;
        for a in 0..n {
            for b in (0..n).filter(|b| *b != a) {
                if next(100) < dense {
                    // Fixed links that all go one way never make a loop alone.
                    let fixed = (a < b) == up && next(6) == 0;
                    let uses = i128::from(next(9));
                    let ends = (a, b);
                    arcs.push(Arc { ends, uses, fixed });
                }
            }
        }
        arcs
    }

    #[test]
    fn the_search_finds_the_fewest_uses_of_small_graphs() {
        let mut seed = 11;
        for round in 0..1_000 {
            let n = 2 + round % 10;
            let arcs = random(n, 15 + (round as u64 % 7) * 12, &mut seed);
            let (cut, least) = fewest(n, &arcs, 10_000_000).unwrap();
            let uses = check(n, &arcs, &cut);
            assert_eq!((uses, least), (exact(n, &arcs), uses), "{round}");
        }
    }

    #[test]
    fn a_search_cut_short_gives_a_valid_answer_and_an_honest_bound() {
        let mut seed = 5;
        let mut all = [(0, 0, 0); 4];
        for round in 0..150 {
            let arcs = random(12, 45, &mut seed);
            let best = exact(12, &arcs);
            assert_eq!(fewest(12, &arcs, 10), None);
            for (work, (extra, missing, proven)) in
                [400, 1_000, 5_000, 20_000].into_iter().zip(&mut all)
            {
                let (cut, least) = fewest(12, &arcs, work).unwrap();
                let uses = check(12, &arcs, &cut);
                assert!(
                    least <= best && best <= uses,
                    "{round} {work}: {least} {best} {uses}"
                );
                assert_eq!(fewest(12, &arcs, work), Some((cut, least)));
                *extra += uses - best;
                *missing += best - least;
                *proven += usize::from(least == uses);
            }
        }
        // Uses above the fewest, uses missing in the bound, and graphs that are sure.
        let (first, last) = (all[0], all[3]);
        assert!(first.0 < 260 && last.0 < 20, "{all:?}");
        assert!(last.1 < 330 && last.2 > 105, "{all:?}");
    }

    #[test]
    fn opposite_links_pay_the_lighter_one_unless_it_has_to_stay() {
        let arc = |a, b, uses, fixed| Arc {
            ends: (a, b),
            uses,
            fixed,
        };
        let arcs = [arc(0, 1, 3, false), arc(1, 0, 5, false)];
        assert_eq!(fewest(2, &arcs, 100).unwrap(), (vec![0], 3));
        let arcs = [arc(0, 1, 3, true), arc(1, 0, 5, false)];
        assert_eq!(fewest(2, &arcs, 100).unwrap(), (vec![1], 5));
        // A light link that stays never pays for the heavy one that it opposes.
        let more = [arc(1, 2, 1, false), arc(2, 0, 1, false)];
        let arcs = [&[arc(0, 1, 1, true), arc(1, 0, 50, false)], &more[..]].concat();
        assert_eq!(fewest(3, &arcs, 100).unwrap(), (vec![1, 2], 51));
        // The usual example of a ring that shares nothing with another pair.
        let ring = [arc(0, 1, 8, false), arc(1, 2, 5, false), arc(2, 0, 2, true)];
        assert_eq!(fewest(3, &ring, 100).unwrap(), (vec![1], 5));
        assert_eq!(fewest(3, &[], 100).unwrap(), (vec![], 0));
    }
}
