# Running ArchTuner on ArchTuner

## Remeasurement with 0.3.0

The table below compares the same [initial tree](https://github.com/hoklims/archtuner/tree/1b3fbe23f7f852d0c1aef0ca49d533b37bdd8ba2) and [v0.2.0 tree](https://github.com/hoklims/archtuner/tree/1bfe0c39074c7e02d560b77d7461ee72b7b40418) using the 0.3.0 Rust extractor and default policy. These are fresh scans only. The original prediction and saved graphs below belong to 0.2.0.

| Measurement with 0.3.0 | Before | After |
| --- | ---: | ---: |
| Modules | 31 | 32 |
| Directed dependency pairs | 67 | 68 |
| Modules in cycles | 17 | 12 |
| Drift, upper bound | 72.16 | 71.36 |
| Unresolved imports | 1 | 1 |

On the v0.2.0 tree all 52 previous directed pairs remain and 16 more are visible. All 19 earlier unresolved imports now resolve, including 11 wildcard imports. The remaining diagnostic concerns a different import, `use Side::*` inside a function in `docs/reference/archify_port.rs`. With the default threshold of 100, `check --strict` returns `indeterminate` on this tree. Use the same binary on both sides when setting a new threshold.

## Original experiment with 0.2.0

The [initial release sources](https://github.com/hoklims/archtuner/tree/1b3fbe23f7f852d0c1aef0ca49d533b37bdd8ba2) contained dependencies from low-level parsing code back into its callers. We tested the [eight-file change](https://github.com/hoklims/archtuner/commit/a8a65ee89f1cc37e2df8ff9c1a9796b9c67b2861) against a forecast made before editing. The same executable captured both trees. A rebuild from the changed sources reproduced the second graph byte for byte.

| Observed measurement | Before | Predicted | After |
| --- | ---: | ---: | ---: |
| Modules | 31 | 32 | 32 |
| Directed dependency pairs | 51 | 52 | 52 |
| Modules in cycles | 13 | 6 | 6 |
| Reachable ordered pairs | 13.02% | 11.19% | 11.19% |
| Maximum outgoing degree | 6 | 6 | 6 |
| Drift, lower is better | 63.12–63.13 | 45.26–45.27 | 45.26–45.27 |
| Unresolved imports | 25 | — | 19 |

All 32 identifiers and 52 directed pairs match the proposed graph. File locations, line numbers and edge weights remain observations of the implementation. The Rust extractor identified 146 public declarations on each side. Equal counts alone do not prove compatibility. Some imports remain unresolved and the graph covers the default source profile only.

## Where the choices came from

1. Automatic discovery reached its limit of 500 evaluated states. Its best feasible plan kept the original graph. This search did not establish optimality.
2. We wrote [three concrete options](../examples/self-catalog.json) after inspecting cycles. The [default policy](../examples/default-policy.json) permits two actions per plan. The solver compared the empty plan, three single actions and six ordered pairs. All ten states were admissible.
3. The highest modeled value came from moving language classification to the lexer, passing narrower data to import resolution, and consolidating two hashing implementations into a shared leaf module. Splitting out the hash function added one module. A net increase of one edge reduced the number of modules in cycles and the reach of changes.
4. The estimated gain was 126.5 minutes under the [example forecast](../examples/default-forecast.json). This is a scenario estimate. We did not measure engineering time saved. The live decision was `observe` on a first sample. We applied the selected plan explicitly as an experiment. The example grants no automatic editing rights.
5. On the changed graph the remaining layout refactor modeled only 18 minutes of gain, below the 120-minute policy floor. It remains a review candidate. The remaining cycles involve the CLI, search and rendering.

## Reproduce the comparison

From the v0.2.0 repository root, using the v0.2.0 binary, run the commands below. The two graph files contain source-relative evidence from these public commits.

```sh
archtuner simulate --graph docs/self/before.json --catalog examples/self-catalog.json --out prediction
archtuner render --graph docs/self/before.json --target docs/self/after.json --out comparison
archtuner scan . --json
```

Open `comparison/architecture.html`. In `prediction/target-graph.json` compare the sets of module IDs and ordered `(from,to)` pairs with `docs/self/after.json`. A simulation on an imported graph uses review mode. Live observation history is separate.

To recapture either revision without modifying your checkout, use `git archive` on the commit above, extract into a fresh directory, and scan that directory. Run `archtuner optimize --root PATH --state NEW_STATE --catalog examples/self-catalog.json` to evaluate the curated domain. Omit the catalog to exercise discovery. The state directory must be outside the source.

## Independent project trial

On the published semver 1.0.28 crate, [a scripted MCP client](../tests/pilot_semver.py) exercised nine tools. A client-side edit in an isolated copy reduced dependency pairs from 11 to 10. The rustc runner passed 34 tests on the original and the same 34 on the candidate. A concurrent claim was rejected and decision replay matched. The observed API declaration count changed from 47 to 48 through a re-export. The resulting state was `ready_for_review`. The client left the source crate untouched.
