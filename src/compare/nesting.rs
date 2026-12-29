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

    /// Leave out the links from a module up to one that holds it, when every cycle
    /// through them stays inside that one. A cycle that also goes through another part
    /// of the project keeps all its links.
    pub(super) fn leave_out_inner(&mut self) -> Set<Edge> {
        let mut upward = Vec::new();
        for (from, list) in self.next.iter().enumerate() {
            for &to in list {
                if from != to && self.group[from] == self.group[to] && self.holds(to, from) {
                    upward.push((self.above(to).count(), to, from));
                }
            }
        }
        // From the top down: a link left out can free those below, never the reverse.
        upward.sort_unstable();
        let mut found = Set::new();
        for (_, top, user) in upward {
            if self.way([top, user], Some(top), &[]).is_none() {
                self.next[user].retain(|&to| to != top);
                found.insert((self.files[user].clone(), self.files[top].clone()));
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
    /// Nothing when all of them stay inside a module.
    pub(super) fn around(&self, (from, to): &Edge) -> Option<Vec<&str>> {
        let [from, to] = [from, to].map(|file| self.places[file]);
        let top = if self.holds(to, from) {
            Some(to)
        } else {
            self.holds(from, to).then_some(from)
        };
        // A module above both could hold the whole cycle.
        let shared = |file: &usize| self.above(to).any(|above| above == *file);
        let shared: Vec<_> = self.above(from).filter(shared).collect();
        let way = self.way([to, from], top, &shared);
        let way = way.or_else(|| self.way([to, from], top, &[]))?;
        Some(
            way.into_iter()
                .map(|file| self.files[file].as_str())
                .collect(),
        )
    }

    /// Whether some cycle through this link does not stay inside a module.
    pub(super) fn matters(&self, link: &Edge) -> bool {
        let [from, to] = [&link.0, &link.1].map(|file| self.places[file]);
        !(self.holds(from, to) || self.holds(to, from)) || self.around(link).is_some()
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

    /// The links that are left out.
    fn left_out(list: &[&str]) -> Vec<String> {
        let list = list.iter().map(|link| {
            let (from, to) = link.split_once(" > ").unwrap();
            (from.to_owned(), to.to_owned())
        });
        let found = links(&list.collect()).leave_out_inner();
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
        let deep = ["a > a/b", "a/b > a/b/d", "a/b/d > a"];
        assert_eq!(left_out(&deep), ["a/b/d > a"]);
        // Its file is also in another loop, which does not need this link.
        let beside = ["a > a/b", "a/b > a", "a/b > x", "x > a/b"];
        assert_eq!(left_out(&beside), ["a/b > a"]);
    }

    #[test]
    fn a_loop_through_another_part_keeps_its_links() {
        assert!(left_out(&["a > x", "x > a/b", "a/b > a"]).is_empty());
        // Two modules side by side have no link upward.
        assert!(left_out(&["a/b > a/c", "a/c > a/b"]).is_empty());
        // The same link closes both kinds of loops.
        assert!(left_out(&["a > a/b", "a > x", "x > a/b", "a/b > a"]).is_empty());
    }

    #[test]
    fn a_link_that_is_left_out_can_free_another() {
        // The only way out of `a` goes back through the crate, which holds them all.
        let links = ["a > a/b", "a/b > a", "a/b > lib", "lib > x", "x > a/b"];
        assert_eq!(left_out(&links), ["a/b > a", "a/b > lib"]);
    }

    #[test]
    fn a_new_link_matters_only_in_a_loop_through_another_part() {
        let list = ["a > x", "x > a/b", "a/b > a", "a > a/b"].map(|link| {
            let (from, to) = link.split_once(" > ").unwrap();
            (from.to_owned(), to.to_owned())
        });
        let mut found = links(&list.clone().into());
        assert!(found.leave_out_inner().is_empty());
        let [out, back, up, down] = &list;
        assert!([out, back, up].iter().all(|link| found.matters(link)));
        assert!(!found.matters(down));
        // The way shown is the loop that matters, not the shortest one.
        assert_eq!(found.around(up).unwrap(), ["a", "x", "a/b"]);
        assert_eq!(found.around(down), None);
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
                    assert!(found.matters(&link), "{link:?} {list:?}");
                }
                let whole = |g: &Vec<String>| cycle.iter().all(|f| g.iter().any(|x| x == f));
                assert!(groups.iter().any(whole), "{cycle:?} {list:?}");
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
