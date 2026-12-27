# Planning and checking a refactoring

[README](../README.md) · [Français](fr/planning.md)

## Comparing recommendations

```sh
archtuner optimize --root . --state ../archtuner-state --max-nodes 500 --out ../options
archtuner simulate --graph docs/self/before.json --out ../discovery
archtuner simulate --graph docs/self/before.json --catalog examples/self-catalog.json --forecast examples/self-forecast.json --out ../scenario
```

Read `recommendations.md` alongside `decision.json`. The French summary shows up to three distinct interventions plus keeping the current structure. Gain orders them. Among discovered cuts that were examined and leave as many modules in cycles, an `import_directly` comes first, because it moves no code, then the cut with the fewest observed uses, then one without a name that could close a loop again. The selected non-empty plan is always shown, not always first. Steps written by hand in a catalog keep their place. With frequencies or costs of your own in the forecast, gain alone decides. With the default values under a new `forecast_id`, times are shown and the order stays the default one: an option with a negative value can then come before the selected plan. `recommendations.by_uses` is true when uses changed the options shown or their order, and the report says so.

Without your own forecast, the summary shows the least number of files to edit and the modules in cycles before and after, and no time: the default assumptions do not come from your project. Copy `examples/default-forecast.json`, set your own frequencies and costs with a new `forecast_id`, and pass it with `--forecast` to see estimated times. JSON outputs always keep the figures. In `decision.json` and the output of `optimize` and `watch`, `recommendations.default_forecast` tells which case applies. `simulate` and MCP answers do not carry it. Exploratory options can have negative value. The new `split_module` hypothesis redirects imports from multiple reciprocal consumers to a shared Rust module. Check that the consumers actually use a common responsibility. No source file is written by discovery.

The `recommendations` object is also returned by `optimize`, `watch` and stored plan explanations. Each option records its actions, source evidence, blockers, full plan and first step. Only `search.decision` governs the existing service workflow. Alternatives have no claimable plan ID. `NODE_LIMIT` reports a partial search. The 512-action discovery cap preserves the existing families first. When cyclic links exceed the cap, those whose removal frees the most modules are examined first, then those with the fewest uses, and `omitted_links` counts the others. Uses then change the links examined and can change the selected plan. Discovered links follow the same order when the catalog fits but holds more actions than the search can examine. With values of your own in the forecast, uses play no part in this ranking. `omitted_unranked` is true when the graph is too large to rank them all. When a very large graph has more cyclic links than the cap, the search also examines fewer states and `limit` reports the number allowed. Discovered merges never create a module longer than 800 lines, even when several of them share a target. `oversized_merges` counts the pairs left out among the links examined. If `omitted_extractions` or `omitted_links` is positive, optimality refers only to the retained domain and the engine withholds automatic execution.

On the historical graph with the supplied catalog and forecast, the model estimates 126.5 net minutes for the plan and 81.5 for the first step alone. Only the full plan clears the 120-minute threshold. Adding seven minutes of migration in every scenario would change that. `migration_max_min` and `risk_min` are minutes. `net_milli_min` is rounded down in thousandths of a minute, or null when an alternative exceeds the safe JSON integer range. The numerator and denominator strings preserve the exact gain in minutes. The threshold uses the exact value and requires positive gain. `extra_cost_to_miss_min` is zero for an option already below that criterion. Actual time saved requires separate measurement.

Rust scans also recognize local enum wildcards backed by active, unshadowed variant uses, external aliases and named re-exports. `import_coverage` separates local, external and unresolved imports. Check `limitations` even if all listed imports resolve. Build scripts and block-local bindings can still prevent a strict pass.

### What moves with a cut

For TypeScript, JavaScript and Rust, an option that cuts a link names what passes through it. For each name, the report tells whether moving it could close a loop again:

- **Risk of a new loop.** The name depends on a module that leads back to its new place. Find another way, such as moving it next to the code that uses it.
- **No loop found.** Nothing the scan saw leads back. If the name needs other declarations of the same file, they are listed and must move with it. A `let` or a `var` moves with all the code that sets it, because no other file can: the declarations that do so are listed, the other lines are not.
- **Comes from outside.** For Rust, the file only passes on an element of another crate, such as `::std::collections::BTreeMap`. Import it from the path given: it has nothing to move.
- **Impossible to tell.** An import on the way is unresolved, the name uses a `var` declared in a block or a variable that `eval` can change, it is not declared in the file, or the file could not be read with certainty. Check the code.

This reads the text of the files, without a compiler. A `type` or an `interface` adds no risk: both are gone when the program runs. A local variable that shares the name of an import counts as a use, so a risk can be a false alarm. No loop found is only as complete as the map, and does not mean that the code compiles after the move. An import without a name, such as `import "./setup"`, stays where it is: check whether the moved code relies on it. A value that other code fills in through a function or another variable, such as a registry, is not followed, nor is code started in a worker. For Rust, functions, traits and constants are not described: a loop can be reported but never ruled out. For other languages and imported graphs, the report says that the names are unknown. Merges cut no link and name nothing.

When everything that passes through a Rust link comes from outside, the option becomes `import_directly`: change the imports and the full paths of one file, without a new file or any code to move. Its default cost is half that of a move. The path starts with `::`, so that nothing in the file can hide the crate. ArchTuner gives it in edition 2018 or later, for names that can only mean one thing. It keeps the usual advice on doubt: an import under a condition such as `#[cfg(feature = "std")]`, or a `use x::*` or a macro that can bring the same name. Only the active configuration is read, so check that the project compiles, with its other features too. A policy file that lists its own `operators` must include `import_directly` to get this advice. In every other case, the names only settle a tie: between cuts that leave as many modules in cycles with as many uses, one without a risk of a new loop is shown first.

In `decision.json`, each step carries `crossing`, one entry per link. `elements` lists at most 40 names per step with a `status` of `may_loop`, `no_loop_found`, `unknown`, `external` or `type_only`, and `count` gives the total. `unnamed` counts the uses whose name is not known, such as `import * as`, and `known` is false when nothing is known of the link. An `external` element gives its path in `source`. For `import_directly`, the same list is in `projection` instead, with `mode` set to `direct`.

### Uses, and the way to no loop

A use is one place in the code that goes through a link, such as an import, a full path or a method call. Counts are a minimum: a use that the scan does not see is missing. Type imports count too when the same link carries code that runs. They never stand for a duration. In `decision.json`, each step that cuts links carries `uses`, their observed total. Merges cut nothing and do not carry it.

`recommendations.cut_plan` lists the links to cut, in order, until no cycle remains. It is null when the project has none.

| Field | Meaning |
|---|---|
| `status` | `complete` when a last check finds no cycle left. `partial` when `remaining` modules stay in cycles that go through generated files, which are never a target. `too_large` when the graph is too large to compute the path: `steps` is then empty. |
| `links`, `uses` | Totals of the whole path. |
| `least_uses` | No path leads to the same result with fewer observed uses. When it equals `uses`, this path is one of the lightest. |
| `cycle_modules`, `remaining` | Modules in cycles before the first step and after the last one. |
| `steps` | For each link, `from`, `to`, the `file` and `line` of its first use, its `uses` and the `cycle_modules` left once it is cut. Links with the same `group` number go together. |

The report shows the totals and the first twelve links. The search looks for the fewest uses, then for the best order. Each step cuts one link, or all the links of this path that enter or leave a module. The step that frees the most modules for its uses comes first. It can free nothing yet and prepare the next. A lighter path can exist when the search reaches its limit of work, or when several groups of generated files keep modules in loops. The report then says so. The path covers the whole graph, whatever the focus or the policy, and supposes that each link goes away without creating another: check what passes through it first.

## Checking a forecast against a copy

Keep the original project in `before`, edit a separate copy in `after`, and keep the state and report directories outside both trees. Generate a forecast first.

```sh
archtuner optimize --root before --state state --out forecast
```

Read `forecast/recommendations.md` and apply the first operation of an option to the copy. Then run

```sh
archtuner reconcile --root before --candidate after --decision forecast/decision.json --option 1 --out delta --json --fail-on-mismatch
```

The command reports the original, predicted and observed graphs in `delta/reconciliation.md` and `delta/reconciliation.json`. It locates unexpected links on the candidate and lists missing links, new or missing modules, changed file ownership, cycle membership and out-of-scope edits. Missing evidence can also mean lost coverage. The scope comparison includes non-source files with the same exclusions as verification (Git metadata, build outputs, node_modules and environment files). Outside Rust projects, it also leaves out the `exclude_paths` recorded in the plan.

- Select a one-based `--option N` or the first operation’s `--action ID`. A projected but rejected extraction is inspectable by ID. With neither selector, the chosen intervention is used. If keeping wins, specify a selector.
- The default compares just the first step. Pass `--full-plan` to apply the entire ordered sequence to the model. The candidate itself is only read.
- A fresh report is bound to the engine build, source inventory and recorded decision. This detects accidental mixing of files. It does not authenticate the author. A saved 0.5 report requires `--legacy-v05` and matching original sources. Legacy reports cannot produce a conclusive match.
- Regenerate forecasts from 0.6 through 0.9 with this build. `matches_topology` describes exact module IDs, directed edge pairs and file-to-module assignments. A produced report exits 0 by default. Invalid inputs fail before a report is issued.

| Status | Meaning | Exit with `--fail-on-mismatch` |
|---|---|---:|
| `match` | Topology and scope agree with complete capture. | 0 |
| `observed_match` | Topology and scope agree. The same syntactic uncertainties remain with identical multiplicity. | 1 |
| `indeterminate` | Topology agrees but uncertainty changed or a blocker remains, such as an unknown import or code inclusion. | 1 |
| `mismatch` | Topology differs or edits exceed the declared scope. This takes precedence. | 1 |

`coverage_evidence` counts stable, added and removed comparable occurrences, lists blockers and shows up to 30 changes. Identification uses the file, module, syntactic context and tokens, allowing line shifts. Unresolved methods, some qualified paths and unexpanded macros remain uncertain. Item macro invocations additionally require an unchanged file. This comparison cannot determine runtime types or macro expansions.

This static check does not run the project, prove behavioral equivalence, compare edge weights or grant a lease. Existing verification still enforces the full set of checks. Its stored receipt includes `proof.graph_delta` for the first step.

With Rust sources, shared-module discovery traces dependencies of moved declarations, including local types used transitively. It retains dependencies still used by the provider. A proposed type parameter is an explicit assumption to review. Generated extractions with unsupported bindings or a cyclic new module appear in `recommendations.excluded` and stay out of the search. Imported graphs lack declaration data and carry the `graph_only` label.
