# ArchTuner

**Find dependency cycles, compare refactoring plans and give coding agents an architecture signal.** One local Rust executable. No account, project dependency or background service required for a scan.

[Download](https://github.com/hoklims/archtuner/releases/latest) · [Français](README.fr.md) · [CLI and MCP](#connect-a-coding-agent) · [Solver](crates/search/README.md) · [MIT](LICENSE)

ArchTuner uses **[Archify](https://github.com/tt-a1i/archify)** by tt-a1i, based on work by [Cocoon AI](https://github.com/Cocoon-AI/architecture-diagram-generator), for its architecture representation and diagram conventions. Its dependency graphs follow **Archify Code Analysis** by theshyfan and tt-a1i. The Rust extraction, optimization and MCP service live in this repository. [Credits and notices](#credits).

## What changed when we ran it here

With the 0.3.0 extractor, the original refactoring takes the number of modules in cycles **from 17 to 12**. Version 0.2.0 reported 13 and 6 on the same sources. Local wildcard imports and aliases now reveal more dependencies. Recompute both sides of any comparison with the same executable. [See the original experiment and the new measurements](docs/self-review.md).

## Try it on a repository

Extract the archive for your platform and put `archtuner` or `archtuner.exe` on your PATH. Check `archtuner --version` for 0.3.0 or later before using `--strict`. To build this checkout, use a recent stable Rust toolchain and a native C compiler for bundled SQLite.

```sh
cargo install --locked --path .
```

From your project directory, run any of the following.

```sh
archtuner
archtuner scan . --out archtuner-report
archtuner check . --max-drift 50 --json
archtuner check . --strict --max-drift 50 --json
```

The first command prints a summary without writing files or executing the project. Open `archtuner-report/architecture.html` in a browser to explore the second command's offline map. Choose a **new** directory for each export. The folder also contains `summary.json`, `module-graph.json`, `coverage.json` and `observed.architecture.json`. The visual overview prioritizes 24 modules and 54 links. The JSON graph preserves the full capture.

The check exits nonzero on input errors, failed or unknown hard rules, insufficient metric coverage, or an upper drift bound above the requested integer threshold. Choose a budget based on your own baseline. The default policy has no hard rules. A passing check only describes the measured graph. A partially resolved graph can hide dependencies.

### Reading a check in 0.3

`check --strict` additionally requires `imports_complete`. A definite violation takes precedence over missing evidence. The portable profile stays advisory even with zero unresolved imports. The Rust profile is syntax based. Complete import coverage does not guarantee complete semantic analysis.

| JSON `check_status` | `check_passed` | Exit code for a completed check |
|---|---|---|
| `pass` | true | 0 |
| `fail` | false | 1 |
| `indeterminate` | false | 1 |

`scan` still succeeds when it can produce a report. Both commands show up to five import diagnostics in `import_issues`. For the complete captured list, inspect `module-graph.json` under `unresolved.items`. The metric coverage in `score.coverage_bp` is separate from import coverage.

For a cycle such as `src/a.rs:1 → src/b.rs:2 → src/a.rs`, each line identifies the outgoing dependency. The JSON `cycle_witness` lists the ordered steps with `from`, `to`, `file` and `line`. It shows one shortest cycle through the first ranked cyclic module, an empty array if no cycle is observed, or null for a map without scoring.

### What gets measured

| Project | Automatic profile | Limits |
| --- | --- | --- |
| Root `Cargo.toml` | Rust syntax via `syn`, local dependencies, API declarations, default features | No compiler expansion or guarantee of runtime behavior. [Rust capture](crates/capture/README.md) |
| JavaScript, TypeScript, Python, Go, Ruby, Java, PHP, C#, C, C++, standalone Rust | Static local import patterns, one node per production file | Advisory only. Ambiguous links stay unresolved. [Language matrix and limits](crates/capture/PORTABLE.md) |
| Other tools and languages | `archtuner simulate --graph graph.json --out simulation` | Supply a [module graph v1](docs/contrats/module-graph.schema.json). Imported graphs cannot authorize execution. |

Use `archtuner scan . --portable` for a mixed repository with a root Cargo manifest. Large scans give a map without a score when `V × (V + E) > 30,000,000`. Narrow the directory before running a full optimization. Paths, dependency examples and repository metadata can appear in reports. Review before sharing. The report UI and some diagnostics are in French.

## Tune the policy

```sh
archtuner init .
archtuner check . --max-drift 50
archtuner optimize --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json --out plan
```

`init` creates three editable JSON files and keeps existing files. `scan` and `check` read those settings automatically. Explicit file options take precedence. Stateful commands use built-in defaults unless the host passes the files. Use the same options for the watcher and the agent.

- **Drift** is a weighted loss from 0 to 100. Lower is better. The [default policy](examples/default-policy.json) weights modules in cycles at 45%, reachable ordered pairs at 35% and maximum outgoing degree at 20%. Loss is linear between each good and bad bound and clamped beyond them. JSON uses basis points. Missing measurements widen the interval. Metric coverage and import completeness are separate.
- **Planning** compares the unchanged graph and bounded sequences of candidate operations. Hard constraints, file and migration budgets and per-metric tolerances limit the search. The [forecast](examples/default-forecast.json) models future work, migration effort and risk. Estimates need calibration. An optimum only covers the declared domain. Inspect status, bounds and rejected options in `decision.json`.
- **Signals** distinguish observation, missing evidence, policy conflicts, manual review, deferral and actionable proposals. Persistence, rearming and cooldown reduce churn. A high score alone does not grant permission to edit.

For a small reproducible example, from a checkout run `archtuner assign --input crates/search/examples/assignment.json`. For a graph comparison run `archtuner render --graph before.json --target after.json --out comparison`. The [reference code](docs/reference/) implements graph statistics and decision arithmetic.

## Connect a coding agent

```sh
archtuner mcp-config . --client codex
archtuner mcp-config . --client vscode
archtuner mcp-config . --client cursor
archtuner mcp-config . --client claude
```

Merge the printed entry into your client's MCP configuration. For [Codex](https://developers.openai.com/codex/mcp/), use the TOML block in your Codex config. Other clients receive JSON. The snippet pins the current executable and absolute project root, includes existing project settings and leaves the test runner disabled. Review paths locally and avoid committing machine-specific entries. One server serves one root. Restart after changing settings.

The underlying command is `archtuner mcp --stdio --root .`. To produce events continuously, run `archtuner watch --root . --interval 60` separately with matching settings. The local SQLite journal defaults to a per-root directory under LOCALAPPDATA, XDG_STATE_HOME or ~/.local/state. Set `--state DIR` outside the source and candidate for an explicit location.

An agent can use this instruction in its project rules.

> At the start of a task, read arch_events from the last saved cursor. Use arch_analyze, arch_job and arch_optimize to refresh the plan if necessary. Read the supporting evidence with arch_read. Treat incomplete evidence and compliance.review as requests for review. Only claim eligible work in a host-approved isolated candidate. Verify the candidate and record the result before finishing.

The [nine MCP tools](docs/contrats/tools-list.json) also support claim renewal, verification and completion. Clients can subscribe to `arch://local/signals` or poll the journal. **The server does not wake a dormant agent or edit code.** A client must consume the event, apply the change and run the checks. [Protocol details](crates/protocol/README.md).

Keep the runner disabled on untrusted code. Enabling `--runner rustc` or `--runner cargo` and `--candidate DIR` authorizes executing project code. Use a separate trusted environment. The candidate must be outside the original source. Isolation by directory is not an OS sandbox. The default policy is advisory.

## Develop and reproduce

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release --bin archtuner
```

The optional [SemVer pilot](tests/pilot_semver.py) needs Python 3, rustc and a trusted copy of the published semver 1.0.28 crate. It copies the input to two new directories, uses a scripted MCP client, checks the change, runs tests and replays the decision.

```sh
python tests/pilot_semver.py --source /path/to/semver-1.0.28 --arch target/release/archtuner --out ../semver-trial
```

Contributions are welcome. Include a small reproducible example, the expected graph or decision and regression tests. Avoid private source and machine-specific logs.

## Credits

The Rust renderer adapts [Archify 2.6.0](https://github.com/tt-a1i/archify/tree/v2.6.0) geometry, masking and theme conventions. The graph contract comes from [Archify Code Analysis](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json). The upstream Python analyzer is not bundled. See the [Archify MIT license](licences/Archify-MIT.txt), [Code Analysis MIT license](licences/Code-Analysis-MIT.txt) and [upstream notice](licences/Code-Analysis-NOTICE.txt).

The idea of preparing code for the next change follows [Martin Fowler's preparatory refactoring example](https://martinfowler.com/articles/preparatory-refactoring-example.html).

ArchTuner is released under the [MIT license](LICENSE).
