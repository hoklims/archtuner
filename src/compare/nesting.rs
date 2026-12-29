//! A Rust module and the modules that it holds use each other as a matter of course:
//! `mod part;` with `part::run()` on one side, `use super::*` on the other. A cycle
//! that stays inside the module at its top is ordinary, and not reported.
use std::{
    cell::Cell,
    collections::{BTreeMap as Map, BTreeSet as Set, VecDeque},
};

type Edge = (String, String);

/// Steps allowed to sort out the cycles of one side, about a second of work.
const LIMIT: u64 = 200_000_000;

/// The links that can close a cycle, with the module that holds each file.
pub(super) struct Links {
    files: Vec<String>,
    places: Map<String, usize>,
    holder: Vec<Option<usize>>,
    /// A module comes before those that it holds, which end at the second number.
    span: Vec<(usize, usize)>,
    next: Vec<Vec<usize>>,
    /// The cycle of each file, by its first file.
    group: Vec<usize>,
    left: Cell<u64>,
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
            span: Vec::new(),
            group: Vec::new(),
            left: Cell::new(LIMIT),
            files,
            places,
            next,
        };
        links.nest();
        links.group = links.components();
        links
    }

    /// Number the files so that a module and those that it holds follow each other.
    fn nest(&mut self) {
        let n = self.files.len();
        let mut held = vec![Vec::new(); n];
        for (file, holder) in self.holder.iter().enumerate() {
            held[holder.unwrap_or(file)].push(file);
        }
        self.span = vec![(usize::MAX, 0); n];
        let mut count = 0;
        // Saved scans are data: in a chain that turns back on itself, no file holds
        // another.
        for turning in [false, true] {
            for root in 0..n {
                if self.span[root].0 != usize::MAX || self.holder[root].is_some() && !turning {
                    continue;
                }
                if turning {
                    self.holder[root] = None;
                    self.span[root] = (count, count);
                    count += 1;
                    continue;
                }
                let mut stack = vec![(root, false)];
                while let Some((file, done)) = stack.pop() {
                    if done {
                        self.span[file].1 = count - 1;
                        continue;
                    }
                    self.span[file].0 = count;
                    count += 1;
                    stack.push((file, true));
                    let inside = held[file].iter().filter(|&&other| other != file);
                    stack.extend(inside.map(|&other| (other, false)));
                }
            }
        }
    }

    /// Whether this module is the file, or holds it.
    fn holds(&self, top: usize, file: usize) -> bool {
        let (start, end) = self.span[top];
        (start..=end).contains(&self.span[file].0)
    }

    /// Whether some work can still be done.
    fn spend(&self, steps: usize) -> bool {
        self.left.set(self.left.get().saturating_sub(steps as u64));
        self.left.get() > 0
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

    /// The shortest way from one file to another that comes back to neither. With a
    /// `top`, one step at least must be a file that this module does not hold. The way
    /// goes neither through `above` nor through the modules that hold it.
    fn way(
        &self,
        [start, end]: [usize; 2],
        top: Option<usize>,
        above: Option<usize>,
    ) -> Option<Vec<usize>> {
        // Each file counts twice: before and after such a step.
        let mut before = vec![usize::MAX; 2 * self.files.len()];
        self.spend(self.files.len() / 8);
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
            self.spend(self.next[file].len());
            for &to in &self.next[file] {
                let avoided = above.is_some_and(|above| self.holds(to, above));
                if to == start || self.group[to] != self.group[start] || avoided {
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
    /// that also goes through another part of the project keeps all its links. Gives
    /// nothing when these cycles are too dense to be sorted out.
    pub(super) fn leave_out_inner(&mut self) -> Option<Set<Edge>> {
        let mut found = Vec::new();
        // One link less can close the way out of another.
        loop {
            let known = found.len();
            self.leave_out_tops(&mut found)?;
            for from in 0..self.files.len() {
                for to in self.next[from].clone() {
                    if from == to || self.group[from] != self.group[to] {
                        continue;
                    }
                    if self.cycle(from, to).is_none() {
                        self.next[from].retain(|&file| file != to);
                        found.push((from, to));
                    }
                    if !self.spend(1) {
                        return None;
                    }
                }
            }
            if found.len() == known {
                break;
            }
            self.group = self.components();
        }
        // What shows the cycles that remain starts afresh.
        self.left.set(LIMIT);
        let name = |file: usize| self.files[file].clone();
        Some(found.into_iter().map(|(a, b)| (name(a), name(b))).collect())
    }

    /// When one file of a group holds all the others, so does every cycle through it.
    fn leave_out_tops(&mut self, found: &mut Vec<(usize, usize)>) -> Option<()> {
        loop {
            // The first file of each group, and the last place in it.
            let mut groups = Map::<usize, (usize, usize)>::new();
            for (file, group) in self.group.iter().enumerate() {
                let place = self.span[file].0;
                let (first, last) = groups.entry(*group).or_insert((file, place));
                if place < self.span[*first].0 {
                    *first = file;
                }
                *last = place.max(*last);
            }
            let tops = groups
                .into_iter()
                .filter(|(_, (first, last))| *last <= self.span[*first].1);
            let tops: Map<_, _> = tops.map(|(group, (first, _))| (group, first)).collect();
            let known = found.len();
            let mut size = self.files.len();
            for (from, list) in self.next.iter_mut().enumerate() {
                size += list.len();
                let group = self.group[from];
                let Some(&top) = tops.get(&group) else {
                    continue;
                };
                list.retain(|&to| {
                    let inner = self.group[to] == group && (from == top || to == top);
                    if inner {
                        found.push((from, to));
                    }
                    !inner
                });
            }
            if !self.spend(size) {
                return None;
            }
            if found.len() == known {
                return Some(());
            }
            self.group = self.components();
        }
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
        let mut top = if self.holds(to, from) {
            Some(to)
        } else {
            self.holds(from, to).then_some(from)
        };
        // The nearest module above both. The highest one in the cycle must not hold it
        // all, so the cycle leaves it, without those above.
        let mut above = self.holder[from];
        while above.is_some_and(|above| above == to || !self.holds(above, to)) {
            above = self.holder[above?];
        }
        loop {
            let way = self.way([to, from], top, above);
            if way.is_some() || self.left.get() == 0 {
                return way;
            }
            top = Some(above?);
            above = self.holder[above?];
        }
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
        let out = links.leave_out_inner().unwrap().len();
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
            assert!(kept(&list(links)).0.is_empty(), "{links:?}");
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
            let out = found.leave_out_inner().unwrap();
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
        // Neither of them holds the other, so the cycle is an ordinary one.
        assert_eq!(found.leave_out_inner(), Some(Set::new()));
        assert_eq!(found.groups(), [["a", "b"]]);
    }

    #[test]
    fn dense_cycles_take_a_bounded_time() {
        // Every module of a deep chain uses all the others.
        let name = |i: usize| format!("{i:03}");
        let chain = |n: usize| -> Set<Edge> {
            let all = (0..n).flat_map(|a| (0..n).map(move |b| (a, b)));
            all.filter(|(a, b)| a != b)
                .map(|(a, b)| (name(a), name(b)))
                .collect()
        };
        let holders: Map<_, _> = (1..200).map(|i| (name(i), name(i - 1))).collect();
        let list = chain(200);
        let mut found = Links::new(list.iter(), &holders);
        assert_eq!(found.leave_out_inner().unwrap().len(), list.len());
        assert!(found.left.get() > LIMIT / 2);
        // A file apart that only uses the first one, and is used by it, hides that.
        let mut list = chain(40);
        list.extend([("x".to_owned(), name(0)), (name(0), "x".to_owned())]);
        let mut found = Links::new(list.iter(), &holders);
        assert_eq!(found.leave_out_inner().unwrap().len(), list.len() - 2);
        assert_eq!(found.groups(), [["000", "x"]]);
        let mut found = Links::new(list.iter(), &holders);
        found.left.set(100_000);
        assert_eq!(found.leave_out_inner(), None);
    }
}
