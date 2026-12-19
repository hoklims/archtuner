use arch_search::*;

struct Tree<F>(F);

impl<F: Fn(&[usize]) -> Assessment> Problem for Tree<F> {
    type State = Vec<usize>;
    fn root(&self) -> Result<Self::State, String> {
        Ok(Vec::new())
    }
    fn assess(&self, state: &Self::State, path: &[usize]) -> Result<Assessment, String> {
        assert_eq!(state, path);
        Ok(self.0(path))
    }
    fn actions(&self, _: &Self::State, _: &[usize]) -> Result<Vec<usize>, String> {
        Ok(vec![1, 0, 1])
    }
    fn apply(
        &self,
        state: &Self::State,
        path: &[usize],
        action: usize,
    ) -> Result<Self::State, String> {
        assert_eq!(state, path);
        let mut next = state.clone();
        next.push(action);
        Ok(next)
    }
}

fn limits(depth: usize, nodes: usize) -> Limits {
    Limits {
        max_depth: depth,
        max_nodes: nodes,
        pareto: false,
    }
}
fn terminal(gain: i128, migration: i128) -> Assessment {
    Assessment {
        prefix: Check::Pass,
        terminal: Check::Pass,
        upper: None,
        value: Some(Value {
            gain,
            migration,
            drift: 0,
            risk: 0,
        }),
    }
}
fn incomplete(upper: Option<i128>) -> Assessment {
    Assessment {
        prefix: Check::Pass,
        terminal: Check::Fail,
        upper,
        value: None,
    }
}

#[test]
fn empty_plan_and_ties() {
    let p = Tree(|_: &[usize]| terminal(i128::MIN, 0));
    let out = search(&p, limits(2, 7), || false).unwrap();
    assert_eq!(out.status, Status::Optimal);
    assert_eq!(out.nodes, 7);
    assert_eq!(out.best.unwrap().path, Vec::<usize>::new());
    assert_eq!(out.regret, Some(0));
    let p = Tree(|path: &[usize]| {
        if path.is_empty() {
            incomplete(None)
        } else {
            terminal(12, if path == [0] { 8 } else { 4 })
        }
    });
    assert_eq!(
        search(&p, limits(2, 7), || false)
            .unwrap()
            .best
            .unwrap()
            .path,
        vec![1]
    );
}

#[test]
fn unknown_prefix_blocks_only_its_branch() {
    let p = Tree(|path: &[usize]| match path {
        [] => incomplete(Some(50)),
        [0] => Assessment {
            prefix: Check::Unknown,
            ..incomplete(Some(21))
        },
        [1] => Assessment {
            terminal: Check::Unknown,
            ..incomplete(Some(18))
        },
        [1, 0] | [1, 1] => terminal(10, 0),
        _ => panic!("blocked branch"),
    });
    let r = search(&p, limits(2, 100), || false).unwrap();
    assert_eq!(
        (r.nodes, r.unknown, r.status, r.stop),
        (5, 2, Status::Feasible, Stop::Exhausted)
    );
    assert_eq!((r.lower, r.upper, r.regret), (Some(10), Some(21), Some(11)));
    let q = search(&p, limits(1, 100), || false).unwrap();
    assert_eq!((q.status, q.upper), (Status::Unknown, Some(21)));
}

#[test]
fn distinct_depth_domain_and_budget() {
    let tree = Tree(|path: &[usize]| match path {
        [] => incomplete(Some(17)),
        [0] => Assessment {
            prefix: Check::Fail,
            ..incomplete(None)
        },
        [1] => incomplete(Some(12)),
        [1, 0] => terminal(8, 3),
        [1, 1] => terminal(12, 4),
        _ => panic!("prefix not pruned"),
    });
    let run = |d, n| search(&tree, limits(d, n), || false).unwrap();
    assert_eq!(run(1, 3).status, Status::Infeasible);
    assert_eq!(run(2, 3).status, Status::Unknown);
    let interrupted = run(2, 4);
    assert_eq!(
        (interrupted.regret, interrupted.stop),
        (Some(4), Stop::NodeLimit)
    );
    assert_eq!(run(2, 5).status, Status::Optimal);
    assert_eq!(run(2, 0).status, Status::Unknown);
    let mut calls = 0;
    assert_eq!(
        search(&tree, limits(2, 100), || {
            calls += 1;
            calls > 4
        })
        .unwrap(),
        Report {
            stop: Stop::Cancelled,
            ..interrupted
        }
    );
    let cancelled = search(&tree, limits(2, 100), || true).unwrap();
    assert_eq!(
        (cancelled.nodes, cancelled.status, cancelled.stop),
        (0, Status::Unknown, Stop::Cancelled)
    );
}

#[test]
fn priority_and_incumbent_in_global_bound() {
    let p = Tree(|path: &[usize]| match path {
        [] => Assessment {
            upper: Some(12),
            ..terminal(10, 1)
        },
        [0] => incomplete(Some(3)),
        [1] => incomplete(Some(9)),
        [1, 0] => terminal(8, 1),
        _ => panic!("unexpected order"),
    });
    let r = search(
        &p,
        Limits {
            pareto: true,
            ..limits(2, 4)
        },
        || false,
    )
    .unwrap();
    assert_eq!(
        (r.status, r.lower, r.upper, r.regret),
        (Status::Feasible, Some(10), Some(10), Some(0))
    );
    assert!(!r.pareto_complete);
}

#[test]
fn pareto_keeps_lesser_gain_and_coalesces_ties() {
    let p = Tree(|path: &[usize]| match path {
        [] => terminal(0, 0),
        [0] => Assessment {
            upper: Some(4),
            ..terminal(4, 3)
        },
        [1] => Assessment {
            upper: Some(5),
            ..terminal(5, 2)
        },
        [0, 0] | [0, 1] => terminal(4, 1),
        _ => terminal(5, 2),
    });
    let scalar = search(&p, limits(2, 100), || false).unwrap();
    assert_eq!(scalar.pruned, 1);
    let multi = search(
        &p,
        Limits {
            pareto: true,
            ..limits(2, 100)
        },
        || false,
    )
    .unwrap();
    assert_eq!(scalar.best, multi.best);
    assert_eq!(
        multi
            .frontier
            .iter()
            .map(|x| x.path.clone())
            .collect::<Vec<_>>(),
        [vec![1], vec![0, 0], vec![]]
    );
    assert_eq!(multi.alternatives.len(), 2);
    assert!(multi.pareto_complete);
}

#[test]
fn only_pareto_exposes_invalid_bound_in_pruned_subtree() {
    let tree = Tree(|path: &[usize]| match path {
        [0] => terminal(10, 0),
        [1] => incomplete(Some(9)),
        [1, 0] => terminal(11, 0),
        _ => incomplete(None),
    });
    let mut limits = limits(2, 7);
    let scalar = search(&tree, limits, || false).unwrap();
    assert!(scalar.pruned >= 1);
    assert_eq!(scalar.best.unwrap().value.gain, 10);

    limits.pareto = true;
    assert_eq!(
        search(&tree, limits, || false),
        Err("INVALID_UPPER_BOUND".into())
    );
}

fn search_with_unknown_branch(gain: i128) -> Result<Report, String> {
    let tree = Tree(|path: &[usize]| match path {
        [] => incomplete(None),
        [0] => terminal(gain, 0),
        [1] => Assessment {
            prefix: Check::Unknown,
            ..incomplete(Some(0))
        },
        _ => unreachable!(),
    });
    search(&tree, limits(1, 3), || false)
}

#[test]
fn unknown_branch_allows_regret_at_i128_max() {
    let r = search_with_unknown_branch(i128::MIN + 1).unwrap();
    assert_eq!((r.stop, r.unknown), (Stop::Exhausted, 1));
    assert_eq!((r.lower, r.upper), (Some(i128::MIN + 1), Some(0)));
    assert_eq!(r.regret, Some(i128::MAX));
}

#[test]
fn unknown_branch_rejects_regret_one_past_i128_max() {
    assert_eq!(
        search_with_unknown_branch(i128::MIN),
        Err("NUMERIC_OVERFLOW".into())
    );
}

#[test]
fn invalid_model_is_not_a_proof() {
    let bad = Tree(|p: &[usize]| {
        if p.is_empty() {
            incomplete(Some(-2))
        } else {
            terminal(1, 0)
        }
    });
    assert_eq!(
        search(&bad, limits(1, 3), || false).unwrap_err(),
        "INVALID_UPPER_BOUND"
    );
    let missing = Tree(|_: &[usize]| Assessment {
        terminal: Check::Pass,
        ..incomplete(None)
    });
    assert_eq!(
        search(&missing, limits(1, 3), || false).unwrap_err(),
        "MISSING_VALUE"
    );
    let overflow = Tree(|_: &[usize]| Assessment {
        upper: Some(i128::MAX),
        ..terminal(i128::MIN, 0)
    });
    assert_eq!(
        search(&overflow, limits(1, 1), || false).unwrap_err(),
        "NUMERIC_OVERFLOW"
    );
}

#[test]
fn exhaustive_oracle_and_each_partial_certificate() {
    // Oracle par entiers binaires de longueur fixe, hors recherche par préfixes.
    for seed in 0u32..40 {
        let eval = |n: u32| -> (i128, i128) {
            (
                i128::from((n * 13 + seed * 3) % 23) - 10,
                i128::from((n + seed) % 7),
            )
        };
        let oracle = (0u32..32)
            .filter(|n| (n + seed) % 4 != 0)
            .map(|n| {
                let (g, m) = eval(n);
                (-g, m, n)
            })
            .min()
            .unwrap();
        let problem = Tree(|path: &[usize]| {
            let bits = path.iter().fold(0u32, |n, &a| 2 * n + a as u32);
            if path.len() != 5 || (bits + seed) % 4 == 0 {
                incomplete(Some(12))
            } else {
                let (g, m) = eval(bits);
                terminal(g, m)
            }
        });
        for budget in 1..=63 {
            let r = search(&problem, limits(5, budget), || false).unwrap();
            assert!(r.upper.unwrap() >= -oracle.0);
            if let Some(lo) = r.lower {
                assert!(lo <= -oracle.0);
            }
            if budget == 63 {
                let b = r.best.unwrap();
                let n = b.path.iter().fold(0u32, |n, &a| 2 * n + a as u32);
                assert_eq!((-b.value.gain, b.value.migration, n), oracle);
                assert_eq!(r.regret, Some(0));
            }
        }
    }
}
