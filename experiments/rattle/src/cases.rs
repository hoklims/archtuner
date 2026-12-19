// Both compilers run these cases. The parent provides either the contracted
// Rattle function or the decision observed through arch_search::search.
pub fn check() {
    let gains = [i128::MIN, -1, 0, 1, i128::MAX];
    for upper in gains {
        for incumbent in gains {
            for pareto in [false, true] {
                for descendant in gains {
                    if descendant <= upper {
                        let cut = super::prune(upper, incumbent, pareto, descendant);
                        // A branch that can tie may still win on migration.
                        let keep = pareto || upper >= incumbent;
                        assert_eq!(cut, !keep);
                        if cut {
                            assert!(descendant < incumbent);
                        }
                    }
                }
            }
        }
    }
}
