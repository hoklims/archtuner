use arch_search::{Assessment, Check, Limits, Problem, Status, Value, search};

// Root = incumbent, middle = bounded prefix, leaf = cheaper migration.
// Only expansion of the middle node can be pruned.
#[derive(Debug)]
struct Branch {
    upper: Option<i128>,
    incumbent: Option<i128>,
    leaf: i128,
}

impl Problem for Branch {
    type State = ();

    fn root(&self) -> Result<(), String> {
        Ok(())
    }

    fn actions(&self, _: &(), _: &[usize]) -> Result<Vec<usize>, String> {
        Ok(vec![0])
    }

    fn apply(&self, _: &(), _: &[usize], _: usize) -> Result<(), String> {
        Ok(())
    }

    fn assess(&self, _: &(), path: &[usize]) -> Result<Assessment, String> {
        let (gain, migration, upper) = match path {
            [] => (self.incumbent, 2, None),
            [0] => (None, 0, self.upper),
            [0, 0] => (Some(self.leaf), 1, None),
            _ => unreachable!(),
        };
        Ok(Assessment {
            prefix: Check::Pass,
            terminal: if gain.is_some() {
                Check::Pass
            } else {
                Check::Fail
            },
            upper,
            value: gain.map(|gain| Value {
                gain,
                migration,
                drift: 0,
                risk: 0,
            }),
        })
    }
}

fn observed_cut(branch: Branch, pareto: bool) -> bool {
    let limits = Limits {
        max_depth: 2,
        max_nodes: 3,
        pareto,
    };
    let report = search(&branch, limits, || false).unwrap();
    // Enumerate the two possible endpoints independently of the bound.
    let root_wins = branch.incumbent.is_some_and(|gain| gain > branch.leaf);
    let winner = if root_wins { vec![] } else { vec![0, 0] };
    assert_eq!(report.status, Status::Optimal, "{branch:?}");
    assert_eq!(report.best.unwrap().path, winner, "{branch:?}");
    if pareto {
        // A winning root and the cheaper leaf are incomparable.
        assert_eq!(
            report.frontier.len(),
            if root_wins { 2 } else { 1 },
            "{branch:?}"
        );
    }
    match (report.nodes, report.pruned) {
        (2, 1) => true,
        (3, 0) => false,
        counts => panic!("unexpected (nodes, pruned) {counts:?} for {branch:?}"),
    }
}

#[test]
fn branches_are_cut_only_when_they_cannot_win() {
    let gains = [i128::MIN, -1, 0, 1, i128::MAX];
    for upper in gains {
        for incumbent in gains {
            // An admissible bound is never below what the branch can reach.
            for leaf in gains.into_iter().filter(|gain| *gain <= upper) {
                for pareto in [false, true] {
                    let branch = Branch {
                        upper: Some(upper),
                        incumbent: Some(incumbent),
                        leaf,
                    };
                    // At equality the leaf can still win on migration.
                    let expected = !pareto && upper < incumbent;
                    let context = format!("{branch:?} pareto={pareto}");
                    assert_eq!(observed_cut(branch, pareto), expected, "{context}");
                }
            }
        }
    }
}

#[test]
fn missing_bound_or_incumbent_keeps_the_branch() {
    for (upper, incumbent) in [
        (None, Some(i128::MAX)),
        (Some(i128::MIN), None),
        (None, None),
    ] {
        assert!(!observed_cut(
            Branch {
                upper,
                incumbent,
                leaf: i128::MIN
            },
            false
        ));
    }
}
