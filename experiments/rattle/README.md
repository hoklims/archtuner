# Scalar pruning experiment

Can ArchTuner skip a branch without losing a better plan? For a finite upper
bound `U`, an incumbent gain `B` and a descendant gain `G`, the
[model](src/main.rt) asks Rattle to check two statements.

- Prune exactly when Pareto mode is off and `U < B`.
- If the branch is pruned and `G ≤ U`, then `G < B`.

The second statement depends on the caller supplying a valid bound. At equality
the descendant could win on migration. In Pareto mode even a lower gain can
be worth keeping if it costs less to migrate.

## Run the Rust side

From the repository root, run `cargo test --locked --test rattle_pruning`.
The [integration test](../../tests/rattle_pruning.rs) calls the public
[search engine](../../crates/search/src/lib.rs) with a root candidate, a
bounded prefix and a cheaper leaf. Two visits and one prune mean the prefix
was cut. Three visits and zero prunes mean the leaf was evaluated. The test
also checks the winner independently of the bound and the Pareto front size.

Both entry points consume [the same 150 finite cases](src/cases.rs), including
negative gains, ties and both signed 128-bit limits. Rust also checks three
cases with a missing incumbent or an unbounded prefix. Cargo runs this side
without Bazel or Rattle.

## Run the Rattle side

Use trusted inputs on x86-64 Linux. The [research preview](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)
is unaudited. The module expects a sibling checkout named `rattle` with its
[compiler built from source](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/README.md#building-from-source)
and Bazelisk available as `bazel`. From the ArchTuner root, run the following
as one command so a failed step stops the comparison.

```sh
test "$(git -C ../rattle rev-parse HEAD)" = 3237c1496bb7566637d2bacf51c67d8c984d4e56 &&
cargo test --locked --test rattle_pruning &&
cd experiments/rattle &&
bazel run //:pruning
```

Bazel must check both contracts and the executable must pass the shared cases.
A Rust test pass alone says nothing about proof checking. A successful Rattle
run would cover the local predicate under Rattle's assumptions. It would leave
bound construction, the Rust implementation and global optimality unproved.
