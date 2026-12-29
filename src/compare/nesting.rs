//! A Rust module and the modules that it holds use each other as a matter of course:
//! `mod part;` with `part::run()` on one side, `use super::*` on the other.
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

type Edge = (String, String);

/// The links from a module up to one that holds it, when every loop through them
/// stays inside that one. A loop that also goes through another part of the project
/// keeps all its links. `group` gives the loop of a file, and `holders` the file of
/// the module just above.
pub(super) fn inner(
    links: &Set<Edge>,
    group: impl Fn(&str) -> Option<usize>,
    holders: &Map<String, String>,
) -> Set<Edge> {
    // Saved scans are data: a chain that turns back on itself must end.
    let above = |file: &str| {
        let next = |file: &&String| holders.get(*file);
        std::iter::successors(holders.get(file), next).take(holders.len())
    };
    let mut next = Map::<&str, Vec<&str>>::new();
    // The links to test, by the module that they reach, from the top down.
    let mut upward = Map::<(usize, &str), Vec<&str>>::new();
    for (from, to) in links {
        if group(from).is_none() || group(from) != group(to) {
            continue;
        }
        next.entry(from).or_default().push(to);
        if above(from).any(|file| file == to) {
            let depth = above(to).count();
            upward.entry((depth, to)).or_default().push(from);
        }
    }
    let mut found = Set::new();
    loop {
        let known = found.len();
        for (&(_, top), users) in &mut upward {
            // Follow the uses of `top` without coming back to it, and note which files
            // are reached through one that it does not hold.
            let mut reached = Set::from([(top, false)]);
            let mut queue = VecDeque::from([(top, false)]);
            while let Some((file, left)) = queue.pop_front() {
                for &to in next.get(file).into_iter().flatten() {
                    if to == top || found.contains(&(file, to)) {
                        continue;
                    }
                    let step = (to, left || !above(to).any(|file| file == top));
                    if reached.insert(step) {
                        queue.push_back(step);
                    }
                }
            }
            users.retain(|user| {
                let outside = reached.contains(&(*user, true));
                if !outside {
                    found.insert((*user, top));
                }
                outside
            });
        }
        // Fewer links can leave fewer ways out for the others.
        if found.len() == known {
            break;
        }
    }
    let owned = |(from, to): (&str, &str)| (from.to_owned(), to.to_owned());
    found.into_iter().map(owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Give the links that are left out. A file belongs to the module that its folder
    /// names: `a/b` is held by `a`, and `a` by `lib`.
    fn left_out(links: &[&str]) -> Vec<String> {
        let links = links.iter().map(|link| {
            let (from, to) = link.split_once(" > ").unwrap();
            (from.to_owned(), to.to_owned())
        });
        let links: Set<Edge> = links.collect();
        let files: Set<_> = links.iter().flat_map(|(a, b)| [a, b]).collect();
        let holder = |file: &str| match file.rsplit_once('/') {
            Some((folder, _)) => folder.to_owned(),
            None => "lib".to_owned(),
        };
        let mut holders = Map::new();
        for file in files {
            let mut file = file.clone();
            while file != "lib" && !file.contains("::") {
                let above = holder(&file);
                holders.insert(file, above.clone());
                file = above;
            }
        }
        let found = inner(&links, |_| Some(0), &holders);
        found.iter().map(|(a, b)| format!("{a} > {b}")).collect()
    }

    #[test]
    fn a_loop_inside_a_module_is_left_out() {
        assert_eq!(left_out(&["a > a/b", "a/b > a"]), ["a/b > a"]);
        assert_eq!(left_out(&["a > a/b", "a/b > a/c", "a/c > a"]), ["a/c > a"]);
        assert_eq!(
            left_out(&["lib > a", "a > a/b", "a/b > lib"]),
            ["a/b > lib"]
        );
        assert_eq!(
            left_out(&["a > a/b", "a/b > a/b/c", "a/b/c > a"]),
            ["a/b/c > a"]
        );
    }

    #[test]
    fn a_loop_through_another_part_keeps_its_links() {
        assert!(left_out(&["a > x", "x > a/b", "a/b > a"]).is_empty());
        // Two modules side by side have no link upward.
        assert!(left_out(&["a/b > a/c", "a/c > a/b"]).is_empty());
        // The same link closes both kinds of loops.
        assert!(left_out(&["a > a/b", "a > x", "x > a/b", "a/b > a"]).is_empty());
        // Another crate, which nothing holds.
        assert!(left_out(&["a > x::lib", "x::lib > a/b", "a/b > a"]).is_empty());
    }

    #[test]
    fn a_link_that_is_left_out_can_free_another() {
        // The only way out of `a` goes back through the crate, which holds them all.
        let links = ["a > a/b", "a/b > a", "a/b > lib", "lib > x", "x > a/b"];
        assert_eq!(left_out(&links), ["a/b > a", "a/b > lib"]);
    }

    /// Every simple cycle that starts at its smallest file.
    fn cycles<'a>(links: &'a Set<Edge>, path: &mut Vec<&'a str>, found: &mut Vec<Vec<&'a str>>) {
        for (from, to) in links {
            if from != path[path.len() - 1] || to.as_str() < path[0] {
                continue;
            }
            if to == path[0] {
                found.push(path.clone());
            } else if !path.contains(&to.as_str()) {
                path.push(to);
                cycles(links, path, found);
                path.pop();
            }
        }
    }

    #[test]
    fn only_cycles_under_one_of_their_modules_disappear() {
        const FILES: [&str; 7] = ["lib", "a", "a/b", "a/c", "a/b/d", "x", "x/y"];
        fn holder(file: &str) -> Option<&str> {
            let above = file.rsplit_once('/').map(|(above, _)| above);
            above.or((file != "lib").then_some("lib"))
        }
        let holders = FILES
            .iter()
            .filter_map(|f| Some(((*f).into(), holder(f)?.into())));
        let holders: Map<String, String> = holders.collect();
        let holds = |top: &str, file: &str| {
            std::iter::successors(Some(file), |file| holder(file)).any(|above| above == top)
        };
        let mut seed = 7_u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let (mut kept, mut hidden) = (0, 0);
        for round in 0..4000 {
            // The crate is in half of the graphs only: with it, few cycles are kept.
            let first = round % 2;
            let mut links = Set::new();
            for _ in 0..random(10) + 3 {
                let mut file = || FILES[first + random((FILES.len() - first) as u64) as usize];
                let (from, to) = (file(), file());
                if from != to {
                    links.insert((from.to_owned(), to.to_owned()));
                }
            }
            let found = |links: &Set<Edge>| -> Vec<Vec<String>> {
                let mut found = Vec::new();
                for file in FILES {
                    cycles(links, &mut vec![file], &mut found);
                }
                let owned = |cycle: Vec<&str>| cycle.into_iter().map(str::to_owned).collect();
                found.into_iter().map(owned).collect()
            };
            let all = found(&links);
            // One group is enough here: a link outside any cycle is never needed.
            let out = inner(&links, |_| Some(0), &holders);
            let left = found(&links.difference(&out).cloned().collect());
            let (inside, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|cycle| {
                let tops = cycle
                    .iter()
                    .filter(|top| cycle.iter().all(|f| holds(top, f)));
                tops.count() > 0
            });
            for cycle in &others {
                assert!(left.contains(cycle), "{cycle:?} is lost from {links:?}");
            }
            if others.is_empty() {
                assert_eq!(left, Vec::<Vec<String>>::new(), "{links:?}");
            }
            kept += others.len();
            hidden += inside.len();
        }
        assert!(kept > 1000 && hidden > 1000, "{kept} {hidden}");
    }

    #[test]
    fn a_chain_of_holders_that_loops_ends() {
        let links = Set::from([("a".to_owned(), "b".to_owned()), ("b".into(), "a".into())]);
        let holders = Map::from([("a".to_owned(), "b".to_owned()), ("b".into(), "a".into())]);
        assert_eq!(inner(&links, |_| Some(0), &holders).len(), 2);
    }
}
