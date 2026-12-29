# Scans, checks and policy

[README](../README.md) · [Français](fr/checks.md)

## Scan outputs and thresholds

```sh
archtuner
archtuner scan . --out archtuner-report
archtuner check . --max-drift 50 --json
archtuner check . --strict --max-drift 50 --json
```

The first command prints a summary without writing files or executing the project. Open `archtuner-report/architecture.html` in a browser to explore the second command's offline map. Choose a **new** directory for each export. The folder also contains `summary.json`, `module-graph.json`, `coverage.json`, `file-digests.json` and `observed.architecture.json`. The visual overview prioritizes 24 modules and 54 links. The JSON graph preserves the full capture.

The check exits nonzero on input errors, failed or unknown hard rules, insufficient metric coverage, or an upper drift bound above the requested integer threshold. Choose a budget based on your own baseline. The default policy has no hard rules. A passing check only describes the measured graph. A partially resolved graph can hide dependencies.

## Reading a check

`check --strict` additionally requires `imports_complete`. A definite violation takes precedence over missing evidence. The portable profile stays advisory even with zero unresolved imports. The Rust profile is syntax based. Complete import coverage does not guarantee complete semantic analysis.

| JSON `check_status` | `check_passed` | Exit code for a completed check |
|---|---|---|
| `pass` | true | 0 |
| `fail` | false | 1 |
| `indeterminate` | false | 1 |

`scan` still succeeds when it can produce a report. Both commands show up to five import diagnostics in `import_issues`. For the complete captured list, inspect `module-graph.json` under `unresolved.items`. The metric coverage in `score.coverage_bp` is separate from import coverage.

For a cycle such as `src/a.rs:1 → src/b.rs:2 → src/a.rs`, each line identifies the outgoing dependency. The JSON `cycle_witness` lists the ordered steps with `from`, `to`, `file` and `line`. It shows one shortest cycle through the first ranked cyclic module, an empty array if no cycle is observed, or null for a map without scoring.

## What gets measured

| Project | Automatic profile | Limits |
| --- | --- | --- |
| `Cargo.toml`, at the root or [in folders](rust.md#projects-in-a-folder) of a mixed repository | Rust syntax via `syn`, local dependencies, API declarations, default features | No compiler expansion or guarantee of runtime behavior. [Rust capture](../crates/capture/README.md) |
| JavaScript, TypeScript, Python, Go, Ruby, Java, PHP, C#, C, C++, standalone Rust | Static local import patterns, one node per production file | Advisory only. Ambiguous links stay unresolved. [Language matrix and limits](../crates/capture/PORTABLE.md) |
| Other tools and languages | `archtuner simulate --graph graph.json --out simulation` | Supply a [module graph v1](contrats/module-graph.schema.json). Imported graphs cannot authorize execution. |

Use `archtuner scan . --portable` for a mixed repository with a root Cargo manifest. Large scans give a map without a score when `V × (V + E) > 30,000,000`. Narrow the directory before running a full optimization. Paths, dependency examples and repository metadata can appear in reports. Review before sharing. The report UI and some diagnostics are in French.

In JSON, `cycles.evidence.base` and `cycles.evidence.head` contain one closed path per cyclic group with the file and outgoing line from that revision. This covers pre-existing and resolved groups as well as additions. `cycles.witnesses` focuses on newly observed edges in the proposed revision.

## Keeping two parts apart

Write once that a part of the project must not use another one, and ArchTuner reports each link that does. Run `archtuner init .` if there is no `.archtuner/policy.json` yet, then add a line per rule to it:

```json
"forbid_links": [
  { "from": "src/ui", "to": "src/data", "reason": "Screens go through the services." },
  { "from": "src/billing", "to": "src/shop", "reason": "Billing stays independent." }
]
```

`from` and `to` are a folder, a file or a pattern such as `**/*.view.ts`, written from the folder that holds `.archtuner`. In a policy given with `--policy`, they start at the project directory, or at the top of the repository for a comparison. A rule covers everything below a folder, in one direction only.

- **A comparison judges the change.** In `diff`, `pr` and [`arch_diff`](agents.md#checking-a-change-before-you-read-it), a new forbidden link is a `regression`, with its file, its line and your reason. The links that were already there are counted and never blamed on a new change. When a file moves, the rules of its new place apply.
- **`scan` and `check` judge the whole project.** They list the forbidden links, old ones included, and `check` fails if there is one. In CI, use `pr` while old links remain. They also count the unresolved imports that could break a rule unseen, which `check` accepts, but not the files that are not read. In Go, an import of a package with several files is one of them.
- **A rule that protects nothing is reported**, for example when a name is wrong or a folder has moved. A change that makes it so is `indeterminate`, like one that removes a rule, and `check` does not pass.
- **The advice follows the rules that you give it.** With `--policy .archtuner/policy.json`, `optimize` proposes neither a link that they forbid nor a merge of the two parts. Without it, a note says that they are ignored.

Limits:

- Only direct links count. If `src/ui` uses `src/shared`, which uses `src/data`, no rule is broken.
- An import of types only counts as a link, so turning it into a real import adds none. So does a link that Rust code makes without `use`, when ArchTuner [resolves it](rust.md).
- When one part contains the other, such as `src` and `src/data`, the smaller one can still use itself.
- Only links between code files count. Importing a style, an image or a JSON file breaks no rule.
- A rule sees what the map shows. An import that ArchTuner cannot resolve gives a doubt, and so does a changed file of `from` that is not read, such as `.vue` or `.kt`. Some links leave no trace: in Rust, the body of a macro of the project, a file added with `include!` or code behind a feature that is off, and elsewhere an alias set in a bundler, a script in an HTML page, `new Worker(new URL(…))`, `/// <reference path>` or a folder reached through a symbolic link.
- Tests are not read, so the rules do not cover them.
- Git recognizes a moved file by its content. If most of it changes at the same time, its old links count as new.
- In Rust, `src/ui.rs` is not in the folder `src/ui`. The pattern `src/ui*` covers both.

## Tuning the policy

The `settings` object in scan/check JSON and service snapshots records the origin and content fingerprint of the policy, forecast and catalog. Stateful commands keep host-controlled settings. Check `ignored_project_files` for local files that did not take effect. On an `observe` decision, `snapshot.observation` explains the opening threshold, current streak, required count and cooldown. Repeating the same source does not increment the streak.

```sh
archtuner init .
archtuner check . --max-drift 50
archtuner optimize --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json --out plan
```

`init` creates three editable JSON files and keeps existing files. `scan` and `check` read those settings automatically. Explicit file options take precedence. Stateful commands use built-in defaults unless the host passes the files. Use the same options for the watcher and the agent.

- **Drift** is a weighted loss from 0 to 100. Lower is better. The [default policy](../examples/default-policy.json) weights modules in cycles at 45%, reachable ordered pairs at 35% and maximum outgoing degree at 20%. Loss is linear between each good and bad bound and clamped beyond them. JSON uses basis points. Missing measurements widen the interval. Metric coverage and import completeness are separate.
- **Planning** compares the unchanged graph and bounded sequences of candidate operations. Hard constraints, file and migration budgets and per-metric tolerances limit the search. The [forecast](../examples/default-forecast.json) models future work, migration effort and risk. Estimates need calibration. An optimum only covers the declared domain. Inspect status, bounds and rejected options in `decision.json`.
- **Signals** distinguish observation, missing evidence, policy conflicts, manual review, deferral and actionable proposals. Persistence, rearming and cooldown reduce churn. A high score alone does not grant permission to edit.

For a small reproducible example, from a checkout run `archtuner assign --input crates/search/examples/assignment.json`. For a graph comparison run `archtuner render --graph before.json --target after.json --out comparison`. The [reference code](reference/) implements graph statistics and decision arithmetic.
