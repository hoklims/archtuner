//! A Rust module and the modules that it holds use each other as a matter of course:
//! `mod part;` with `part::run()` on one side, `use super::*` on the other. A cycle
//! that stays inside the module at its top is ordinary, and not reported.
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

type Edge = (String, String);

/// The links that can close a cycle, with the module that holds each file.
pub(super) struct Links {
    files: Vec<String>,
    places: Map<String, usize>,
    holder: Vec<Option<usize>>,
    next: Vec<Vec<usize>>,
    /// The cycle of each file, by its first file.
    group: Vec<usize>,
}

impl Links {
    /// `holders` gives the file of the module just above, when there is one.
    pub(super) fn new<'a>(
        links: impl Iterator<Item = &'a Edge> + Clone,
        holders: &Map<String, String>,
    ) -> Self {
        let ends = links.clone().flat_map(|(from, to)| [from, to]);
        let files: Set<_> = ends
            .chain(holders.iter().flat_map(|(a, b)| [a, b]))
            .collect();
        let files: Vec<_> = files.into_iter().cloned().collect();
        let places: Map<_, _> = files.iter().cloned().zip(0..).collect();
        let mut next = vec![Vec::new(); files.len()];
        for (from, to) in links {
            next[places[from]].push(places[to]);
        }
        let holder = files.iter().map(|file| Some(places[holders.get(file)?]));
        let mut links = Self {
            holder: holder.collect(),
            group: Vec::new(),
            files,
            places,
            next,
        };
        links.group = links.components();
        links
    }

    /// Strongly connected components: the first file of each one.
    fn components(&self) -> Vec<usize> {
        let n = self.files.len();
        let mut seen = vec![false; n];
        let mut order = Vec::new();
        for root in 0..n {
            let mut stack = vec![(root, false)];
            while let Some((file, done)) = stack.pop() {
                if done {
                    order.push(file);
                } else if !std::mem::replace(&mut seen[file], true) {
                    stack.push((file, true));
                    stack.extend(self.next[file].iter().map(|&to| (to, false)));
                }
            }
        }
        let mut back = vec![Vec::new(); n];
        for (from, list) in self.next.iter().enumerate() {
            list.iter().for_each(|&to| back[to].push(from));
        }
        let mut group = vec![n; n];
        for root in order.into_iter().rev() {
            let mut stack = vec![root];
            while let Some(file) = stack.pop() {
                if group[file] == n {
                    group[file] = root;
                    stack.extend(&back[file]);
                }
            }
        }
        group
    }

    /// The modules above a file. Saved scans are data: a chain that turns back on
    /// itself must end.
    fn above(&self, file: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(self.holder[file], |&file| self.holder[file]).take(self.files.len())
    }

    /// Whether this module is the file, or holds it.
    fn holds(&self, top: usize, file: usize) -> bool {
        top == file || self.above(file).any(|above| above == top)
    }

    /// The shortest way from one file to another that comes back to neither. With a
    /// `top`, one step at least must be a file that this module does not hold.
    fn way(
        &self,
        [start, end]: [usize; 2],
        top: Option<usize>,
        avoid: &[usize],
    ) -> Option<Vec<usize>> {
        // Each file counts twice: before and after such a step.
        let mut before = vec![usize::MAX; 2 * self.files.len()];
        let first = 2 * start + usize::from(top.is_none());
        before[first] = first;
        let mut queue = VecDeque::from([first]);
        while let Some(at) = queue.pop_front() {
            let (file, out) = (at / 2, at % 2);
            if file == end {
                if out == 0 {
                    continue;
                }
                let back =
                    std::iter::successors(Some(at), |&at| (before[at] != at).then_some(before[at]));
                let mut files: Vec<_> = back.map(|at| at / 2).collect();
                files.reverse();
                return Some(files);
            }
            for &to in &self.next[file] {
                if to == start || self.group[to] != self.group[start] || avoid.contains(&to) {
                    continue;
                }
                let leaves = top.is_some_and(|top| !self.holds(top, to));
                let step = 2 * to + (out | usize::from(leaves));
                if before[step] == usize::MAX {
                    before[step] = at;
                    queue.push_back(step);
                }
            }
        }
        None
    }

    /// Leave out the links that are only in cycles that stay inside a module. A cycle
    /// that also goes through another part of the project keeps all its links.
    pub(super) fn leave_out_inner(&mut self) -> Set<Edge> {
        let mut inside = Vec::new();
        for (from, list) in self.next.iter().enumerate() {
            for &to in list {
                if from != to && self.group[from] == self.group[to] {
                    // From the top down, then the others: it takes fewer rounds.
                    let upward = self.holds(to, from).then(|| self.above(to).count());
                    inside.push((upward.is_none(), upward, from, to));
                }
            }
        }
        inside.sort_unstable();
        let mut found = Set::new();
        loop {
            let known = inside.len();
            inside.retain(|&(_, _, from, to)| {
                let kept = self.cycle(from, to).is_some();
                if !kept {
                    self.next[from].retain(|&file| file != to);
                    found.insert((self.files[from].clone(), self.files[to].clone()));
                }
                kept
            });
            // One link less can close the way out of another.
            if inside.len() == known {
                break;
            }
        }
        self.group = self.components();
        found
    }

    /// The files of each cycle.
    pub(super) fn groups(&self) -> Vec<Vec<String>> {
        let mut groups = Map::<usize, Vec<String>>::new();
        for (file, group) in self.files.iter().zip(&self.group) {
            groups.entry(*group).or_default().push(file.clone());
        }
        let mut groups: Vec<_> = groups.into_values().filter(|list| list.len() > 1).collect();
        groups.sort();
        groups
    }

    /// The files of a cycle that starts with this link, from its end back to its start.
    /// Nothing when one of them would hold all the others.
    fn cycle(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        let top = if self.holds(to, from) {
            Some(to)
        } else {
            self.holds(from, to).then_some(from)
        };
        // The modules above both, from the nearest. The highest one in the cycle must
        // not hold it all, so the cycle leaves it, without those above.
        let shared = |file: &usize| self.above(to).any(|above| above == *file);
        let shared: Vec<_> = self.above(from).filter(shared).collect();
        let highest = std::iter::once(top).chain(shared.iter().copied().map(Some));
        highest
            .enumerate()
            .find_map(|(i, top)| self.way([to, from], top, &shared[i..]))
    }

    pub(super) fn around(&self, (from, to): &Edge) -> Option<Vec<&str>> {
        let files = self.cycle(self.places[from], self.places[to])?;
        Some(
            files
                .into_iter()
                .map(|file| self.files[file].as_str())
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file belongs to the module that its folder names: `a/b` is held by `a`, and
    /// `a` by `lib`.
    fn holder(file: &str) -> Option<&str> {
        let above = file.rsplit_once('/').map(|(above, _)| above);
        above.or((file != "lib").then_some("lib"))
    }

    fn holds(top: &str, file: &str) -> bool {
        std::iter::successors(Some(file), |file| holder(file)).any(|above| above == top)
    }

    fn links(list: &Set<Edge>) -> Links {
        const FILES: [&str; 8] = ["lib", "a", "a/b", "a/c", "a/b/d", "x", "x/y", "x/z"];
        let holders = FILES
            .iter()
            .filter_map(|f| Some(((*f).into(), holder(f)?.into())));
        Links::new(list.iter(), &holders.collect())
    }

    fn list(links: &[&str]) -> Set<Edge> {
        let links = links.iter().map(|link| {
            let (from, to) = link.split_once(" > ").unwrap();
            (from.to_owned(), to.to_owned())
        });
        links.collect()
    }

    /// The files of each cycle that is kept, and the number of links left out.
    fn kept(list: &Set<Edge>) -> (Vec<String>, usize) {
        let mut links = links(list);
        let out = links.leave_out_inner().len();
        (
            links.groups().iter().map(|files| files.join(" ")).collect(),
            out,
        )
    }

    #[test]
    fn a_loop_inside_a_module_is_left_out() {
        for links in [
            &["a > a/b", "a/b > a"][..],
            &["a > a/b", "a/b > a/c", "a/c > a"],
            &["lib > a", "a > a/b", "a/b > lib"],
            &["a > a/b", "a/b > a/b/d", "a/b/d > a"],
            // The way out of `a` goes back through the crate, which holds them all.
            &["a > a/b", "a/b > a", "a/b > lib", "lib > x", "x > a/b"],
        ] {
            assert_eq!(kept(&list(links)), (vec![], links.len()), "{links:?}");
        }
    }

    #[test]
    fn a_loop_through_another_part_is_kept_without_those_beside() {
        let one = |files: &str, out| (vec![files.to_owned()], out);
        let outer = ["a > x", "x > a/b", "a/b > a"];
        assert_eq!(kept(&list(&outer)), one("a a/b x", 0));
        // Two modules side by side.
        assert_eq!(kept(&list(&["a/b > a/c", "a/c > a/b"])), one("a/b a/c", 0));
        // A link that closes both kinds of loops, and one that closes only the inner one.
        let both = ["a > x", "x > a/b", "a/b > a", "a > a/b"];
        assert_eq!(kept(&list(&both)), one("a a/b x", 1));
        // The module above, or another part of it, only meets that loop.
        let beside = ["a > a/b", "a/b > a", "a/b > x", "x > a/b"];
        assert_eq!(kept(&list(&beside)), one("a/b x", 2));
        let twice = ["a > a/b", "a/b > a", "a > x", "x > a"];
        assert_eq!(kept(&list(&twice)), one("a x", 2));
        let sides = ["a > a/b", "a/b > a/c", "a/c > a", "a > x", "x > a/c"];
        assert_eq!(kept(&list(&sides)), one("a a/c x", 2));
    }

    #[test]
    fn the_way_shown_is_the_loop_that_matters() {
        let list = list(&["a > x", "x > a/b", "a/b > a", "a > a/b"]);
        let around = |from: &str, to: &str| {
            let links = links(&list);
            let files = links.around(&(from.to_owned(), to.to_owned()));
            files.map(|files| files.join(" "))
        };
        // Not the shortest one, which stays inside `a`.
        assert_eq!(around("a/b", "a").unwrap(), "a x a/b");
        assert_eq!(around("a", "a/b"), None);
    }

    /// Every simple cycle that starts at its first file.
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
    fn every_cycle_that_no_module_holds_is_kept() {
        const FILES: [&str; 8] = ["lib", "a", "a/b", "a/c", "a/b/d", "x", "x/y", "x/z"];
        let inside = |cycle: &[&str]| cycle.iter().any(|top| cycle.iter().all(|f| holds(top, f)));
        let mut seed = 7_u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let (mut kept, mut hidden, mut extra) = (0, 0, 0);
        for round in 0..3000 {
            // The crate is in some of the graphs only: with it, few cycles are kept.
            let first = usize::from(round % 3 > 0);
            let mut list = Set::new();
            for _ in 0..random(10) + 3 {
                let mut file = || FILES[first + random((FILES.len() - first) as u64) as usize];
                let (from, to) = (file(), file());
                if from != to {
                    list.insert((from.to_owned(), to.to_owned()));
                }
            }
            let mut all = Vec::new();
            for file in FILES {
                cycles(&list, &mut vec![file], &mut all);
            }
            let mut found = links(&list);
            let out = found.leave_out_inner();
            let groups = found.groups();
            let outer: Vec<_> = all.iter().filter(|cycle| !inside(cycle)).collect();
            for cycle in &outer {
                for (from, to) in cycle.iter().zip(cycle.iter().cycle().skip(1)) {
                    let link = ((*from).to_owned(), (*to).to_owned());
                    assert!(!out.contains(&link), "{link:?} is lost from {list:?}");
                    let way = found.around(&link).unwrap();
                    assert!(!inside(&way), "{link:?} {way:?} {list:?}");
                }
                let whole = |g: &Vec<String>| cycle.iter().all(|f| g.iter().any(|x| x == f));
                assert!(groups.iter().any(whole), "{cycle:?} {list:?}");
            }
            // Nothing is left that only closes inner loops.
            for link in list.difference(&out) {
                let whole = |g: &Vec<String>| g.contains(&link.0) && g.contains(&link.1);
                let inner = groups.iter().any(whole) && found.around(link).is_none();
                assert!(!inner, "{link:?} {list:?}");
            }
            let members: Set<_> = outer
                .iter()
                .flat_map(|cycle| cycle.iter().copied())
                .collect();
            let more = groups
                .iter()
                .flatten()
                .filter(|f| !members.contains(f.as_str()));
            extra += more.count();
            if outer.is_empty() {
                assert!(groups.is_empty(), "{list:?}");
            }
            kept += members.len();
            hidden += all.len() - outer.len();
        }
        assert!(kept > 1000 && hidden > 500, "{kept} {hidden}");
        // A file that is only near such a cycle can remain, very rarely.
        assert!(extra * 100 < kept, "{extra} of {kept}");
    }

    #[test]
    fn a_chain_of_holders_that_loops_ends() {
        let list = Set::from([("a".to_owned(), "b".to_owned()), ("b".into(), "a".into())]);
        let holders = Map::from([("a".to_owned(), "b".to_owned()), ("b".into(), "a".into())]);
        let mut found = Links::new(list.iter(), &holders);
        found.leave_out_inner();
        assert!(found.groups().is_empty());
    }
}
