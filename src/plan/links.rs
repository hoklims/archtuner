//! Links that close a cycle, and those worth examining first.
use std::{
    cmp::Reverse,
    collections::{BTreeMap as Map, BTreeSet as Set},
};

pub(super) type Link = (String, String);

/// Bound on the steps spent ranking. Links of a component beyond it keep their
/// natural order after the ranked ones.
const MAX_WORK: usize = 50_000_000;

/// Strongly connected component of each node, ignoring one link.
fn components(next: &[Vec<usize>], skip: Option<(usize, usize)>) -> (Vec<usize>, Vec<usize>) {
    const NEW: usize = usize::MAX;
    let n = next.len();
    let (mut order, mut low) = (vec![NEW; n], vec![0; n]);
    let mut component = vec![NEW; n];
    let (mut sizes, mut open, mut calls) = (Vec::new(), Vec::new(), Vec::new());
    let mut count = 0;
    for root in 0..n {
        if order[root] != NEW {
            continue;
        }
        calls.push((root, 0));
        while let Some((v, i)) = calls.pop() {
            if i == 0 {
                order[v] = count;
                low[v] = count;
                count += 1;
                open.push(v);
            }
            if let Some(&w) = next[v].get(i) {
                calls.push((v, i + 1));
                if skip == Some((v, w)) {
                    continue;
                }
                if order[w] == NEW {
                    calls.push((w, 0));
                } else if component[w] == NEW {
                    low[v] = low[v].min(order[w]);
                }
                continue;
            }
            if low[v] == order[v] {
                let mut size = 0;
                while let Some(w) = open.pop() {
                    component[w] = sizes.len();
                    size += 1;
                    if w == v {
                        break;
                    }
                }
                sizes.push(size);
            }
            if let Some(&(parent, _)) = calls.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }
    (component, sizes)
}

fn index(links: &[&Link]) -> (Vec<Vec<usize>>, Vec<(usize, usize)>) {
    let mut ids = Map::<&str, usize>::new();
    let mut pairs = Vec::new();
    for (a, b) in links {
        let mut id = |s| {
            let n = ids.len();
            *ids.entry(s).or_insert(n)
        };
        pairs.push((id(a.as_str()), id(b.as_str())));
    }
    let mut next = vec![Vec::new(); ids.len()];
    for &(a, b) in &pairs {
        next[a].push(b);
    }
    (next, pairs)
}

/// Links whose two ends belong to one cycle, grouped by component.
fn cyclic(links: &Set<Link>) -> Vec<Vec<&Link>> {
    let list: Vec<_> = links.iter().collect();
    let (next, pairs) = index(&list);
    let (component, _) = components(&next, None);
    let mut groups = Map::<usize, Vec<&Link>>::new();
    for (link, (a, b)) in list.into_iter().zip(pairs) {
        if component[a] == component[b] {
            groups.entry(component[a]).or_default().push(link);
        }
    }
    groups.into_values().collect()
}

/// Every link that closes a cycle, in natural order.
pub(super) fn closing(links: &Set<Link>) -> Vec<&Link> {
    let mut list = cyclic(links).concat();
    list.sort();
    list
}

/// The same links, starting with those whose removal frees the most modules.
pub(super) fn ranked(links: &Set<Link>) -> Vec<&Link> {
    let mut groups = cyclic(links);
    groups.sort_by_key(Vec::len);
    let mut work = 0usize;
    let mut scored = Vec::new();
    for group in groups {
        let (next, pairs) = index(&group);
        work = work.saturating_add(group.len().saturating_mul(group.len() + next.len()));
        for (link, pair) in group.into_iter().zip(pairs) {
            let freed = if work > MAX_WORK {
                0
            } else {
                let (_, sizes) = components(&next, Some(pair));
                sizes.iter().filter(|n| **n == 1).count()
            };
            scored.push((Reverse(freed), link));
        }
    }
    scored.sort();
    scored.into_iter().map(|(_, link)| link).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(list: &[(&str, &str)]) -> Set<Link> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn only_links_inside_a_cycle_are_kept_and_the_most_useful_come_first() {
        let all = links(&[
            // Two loops sharing `b`: cutting b -> c frees one module, a -> b frees all three.
            ("a", "b"),
            ("b", "a"),
            ("b", "c"),
            ("c", "a"),
            ("c", "out"),
            ("in", "a"),
            // A ring: cutting any link frees four modules.
            ("w", "x"),
            ("x", "y"),
            ("y", "z"),
            ("z", "w"),
        ]);
        let natural: Vec<_> = closing(&all).into_iter().cloned().collect();
        let expected: Vec<_> = all
            .iter()
            .filter(|(a, b)| a != "in" && b != "out")
            .cloned()
            .collect();
        assert_eq!(natural, expected);
        let order: Vec<_> = ranked(&all)
            .into_iter()
            .map(|(a, b)| format!("{a}{b}"))
            .collect();
        assert_eq!(order, ["wx", "xy", "yz", "zw", "ab", "bc", "ca", "ba"]);
    }
}
