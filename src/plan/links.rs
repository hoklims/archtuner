//! Links that close a cycle, and those worth examining first.
use crate::{
    J,
    model::{Action, type_only},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap as Map, BTreeSet as Set},
};

pub(super) type Link = (String, String);

/// Bound on the steps spent ranking links, or cutting every loop: a few seconds.
pub(super) const MAX_WORK: usize = 300_000_000;

/// Uses observed on each link that exists at runtime. This is a minimum.
pub(super) fn uses(raw: &J) -> Map<Link, u64> {
    let mut found = Map::new();
    let edges = raw["graph"]["edges"].as_array();
    for e in edges.into_iter().flatten().filter(|e| !type_only(e)) {
        if let (Some(a), Some(b)) = (e["from"].as_str(), e["to"].as_str()) {
            let n = found.entry((a.to_owned(), b.to_owned())).or_insert(0u64);
            *n = n.saturating_add(e["weight"].as_u64().unwrap_or(1));
        }
    }
    found
}

/// Whether an action cuts links. A merge redirects them instead.
pub(super) fn cuts(a: &Action) -> bool {
    matches!(
        a.kind.as_str(),
        "import_directly" | "introduce_port" | "move_symbol" | "split_module"
    )
}

/// Uses observed on the links that an action cuts, if it cuts any. Code that
/// leaves a split module takes along the links that it needs: they do not count.
pub(super) fn cut_uses(a: &Action, uses: &Map<Link, u64>) -> Option<u64> {
    let links = a.remove_edges.iter();
    let cut = links.filter(|(from, _)| a.kind != "split_module" || *from != a.subject);
    let sum = |n: u64, uses: &u64| n.saturating_add(*uses);
    cuts(a).then(|| cut.filter_map(|link| uses.get(link)).fold(0, sum))
}

/// Strongly connected component of each node, ignoring one link. A component
/// comes before those that lead to it.
pub(super) fn components(
    next: &[Vec<usize>],
    skip: Option<(usize, usize)>,
) -> (Vec<usize>, Vec<usize>) {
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

/// Links that may break their component. Any other one leaves a chosen module
/// reaching, and reached by, all the others through these two trees.
pub(super) fn candidates(next: &[Vec<usize>]) -> Set<(usize, usize)> {
    let mut previous = vec![Vec::new(); next.len()];
    for (a, list) in next.iter().enumerate() {
        for &b in list {
            previous[b].push(a);
        }
    }
    let tree = |next: &[Vec<usize>]| {
        let mut seen = vec![false; next.len()];
        let (mut found, mut open) = (Vec::new(), vec![0]);
        seen[0] = true;
        while let Some(a) = open.pop() {
            for &b in &next[a] {
                if !seen[b] {
                    seen[b] = true;
                    found.push((a, b));
                    open.push(b);
                }
            }
        }
        found
    };
    let backward = tree(&previous).into_iter().map(|(a, b)| (b, a));
    tree(next).into_iter().chain(backward).collect()
}

/// Numbered modules: the links that leave each one, then the two ends of each link.
pub(super) fn index<T: Ord>(
    links: impl Iterator<Item = (T, T)>,
) -> (Vec<Vec<usize>>, Vec<(usize, usize)>) {
    let mut ids = Map::<T, usize>::new();
    let mut pairs = Vec::new();
    for (a, b) in links {
        let mut id = |s| {
            let n = ids.len();
            *ids.entry(s).or_insert(n)
        };
        pairs.push((id(a), id(b)));
    }
    let mut next = vec![Vec::new(); ids.len()];
    for &(a, b) in &pairs {
        next[a].push(b);
    }
    (next, pairs)
}

/// Links whose two ends belong to one cycle, grouped by component.
pub(super) fn cyclic<L: Copy, T: Ord>(
    links: impl IntoIterator<Item = L>,
    ends: impl Fn(L) -> (T, T),
) -> Vec<Vec<L>> {
    let list: Vec<_> = links.into_iter().collect();
    let (next, pairs) = index(list.iter().map(|link| ends(*link)));
    let (component, _) = components(&next, None);
    let mut groups = Map::<usize, Vec<L>>::new();
    for (link, (a, b)) in list.into_iter().zip(pairs) {
        if component[a] == component[b] {
            groups.entry(component[a]).or_default().push(link);
        }
    }
    groups.into_values().collect()
}

/// Every link that closes a cycle, in natural order.
pub(super) fn closing(links: &Set<Link>) -> Vec<&Link> {
    let mut list = cyclic(links, |(a, b)| (a, b)).concat();
    list.sort();
    list
}

/// The same links, starting with those whose removal frees the most modules,
/// then with those that have the fewest uses.
/// The flag tells whether every component fitted in the allowed work.
pub(super) fn ranked<'a>(
    links: &'a Set<Link>,
    uses: &Map<Link, u64>,
    max_work: usize,
) -> (Vec<&'a Link>, bool) {
    let mut groups = cyclic(links, |(a, b)| (a, b));
    groups.sort_by_key(Vec::len);
    let mut work = 0usize;
    let mut scored = Vec::new();
    for group in groups {
        let (next, pairs) = index(group.iter().map(|(a, b)| (a, b)));
        let useful = candidates(&next);
        work = work.saturating_add(useful.len().saturating_mul(group.len() + next.len()));
        for (link, pair) in group.into_iter().zip(pairs) {
            let freed = if work > max_work || !useful.contains(&pair) {
                0
            } else {
                let (_, sizes) = components(&next, Some(pair));
                sizes.iter().filter(|n| **n == 1).count()
            };
            scored.push((Reverse(freed), uses.get(link), link));
        }
    }
    scored.sort();
    let list = scored.into_iter().map(|(.., link)| link).collect();
    (list, work <= max_work)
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
        let (list, complete) = ranked(&all, &Map::new(), MAX_WORK);
        assert!(complete);
        let order: Vec<_> = list.into_iter().map(|(a, b)| format!("{a}{b}")).collect();
        assert_eq!(order, ["wx", "xy", "yz", "zw", "ab", "bc", "ca", "ba"]);
        assert!(!ranked(&all, &Map::new(), 10).1);
    }

    #[test]
    fn links_that_free_as_much_start_with_the_fewest_uses() {
        let all = links(&[("a", "b"), ("b", "a"), ("c", "d"), ("d", "c"), ("d", "e")]);
        let weight = |(a, b): &Link| match (a.as_str(), b.as_str()) {
            ("d", "c") => 1,
            ("c", "d") => 2,
            _ => 3,
        };
        let uses = all.iter().map(|l| (l.clone(), weight(l))).collect();
        let (list, _) = ranked(&all, &uses, MAX_WORK);
        let order: Vec<_> = list.into_iter().map(|(a, b)| format!("{a}{b}")).collect();
        assert_eq!(order, ["dc", "cd", "ab", "ba"]);
    }

    #[test]
    fn a_split_counts_only_the_links_to_its_module_and_a_merge_none() {
        let list = [("a", "b"), ("c", "b"), ("b", "d")];
        let uses = links(&list).into_iter().zip([1, 10, 100]).collect();
        let mut action = Action {
            subject: "b".into(),
            remove_edges: links(&list).into_iter().collect(),
            ..Action::default()
        };
        for (kind, expected) in [
            ("split_module", Some(101)),
            ("introduce_port", Some(111)),
            ("import_directly", Some(111)),
            ("move_symbol", Some(111)),
            ("merge_modules", None),
        ] {
            action.kind = kind.into();
            assert_eq!(cut_uses(&action, &uses), expected, "{kind}");
        }
    }

    #[test]
    fn a_large_dense_cycle_does_not_hide_its_useful_links() {
        let mut all = Set::new();
        for i in 0..90 {
            for j in (0..90).filter(|j| *j != i) {
                all.insert((format!("m{i}"), format!("m{j}")));
            }
        }
        let ring: Vec<_> = (0..40).map(|i| format!("z{i:02}")).collect();
        all.insert(("m9".into(), ring[0].clone()));
        for pair in ring.windows(2) {
            all.insert((pair[0].clone(), pair[1].clone()));
        }
        all.insert((ring[39].clone(), "m9".into()));
        let (list, complete) = ranked(&all, &Map::new(), MAX_WORK);
        assert!(complete);
        assert!(
            list[..41]
                .iter()
                .all(|(a, b)| a > &"z".into() || b > &"z".into())
        );
    }
}
