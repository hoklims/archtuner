# ArchTuner

**Review dependency changes between commits, locate cycles and compare refactoring plans.** One local Rust executable. No account, project dependency or background service required for a scan.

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

The first command prints a summary without writing files or executing the project. Open `archtuner-report/architecture.html` in a browser to explore the second command's offline map. Choose a **new** directory for each export. The folder also contains `summary.json`, `module-graph.json`, `coverage.json`, `file-digests.json` and `observed.architecture.json`. The visual overview prioritizes 24 modules and 54 links. The JSON graph preserves the full capture.

The check exits nonzero on input errors, failed or unknown hard rules, insufficient metric coverage, or an upper drift bound above the requested integer threshold. Choose a budget based on your own baseline. The default policy has no hard rules. A passing check only describes the measured graph. A partially resolved graph can hide dependencies.

## Compare commits and review pull requests (0.4)

```sh
archtuner diff v0.2.0 v0.3.0 --out comparison
archtuner pr --base origin/main --head HEAD --markdown
archtuner pr 42 --repo owner/repo --out review
archtuner diff --before scan-before --after scan-after --json
```

`diff BASE [HEAD]` compares the two tips directly. `pr --base TARGET [--head HEAD]` starts at the unique common ancestor, isolating the proposed branch. Local comparisons require Git with `--no-lazy-fetch` and both revisions available. They read committed blobs in temporary directories, without changing branches, the index or uncommitted files. Use `--root DIR` to select the repository. Linked sources, manifests or settings, submodules, nonportable paths and ambiguous merge bases produce errors. Other symbolic links are skipped. The Git reader accepts UTF-8 paths, up to 50,000 input files, 4 MiB per file, 256 MiB in total and 16 MiB of tree or change metadata.

Only a PR number or `https://github.com/owner/repo/pull/42` requests GitHub access. This requires the GitHub CLI (`gh`) and Git HTTPS access to the repository. Without `--repo`, a number uses the repository selected by `gh repo view`. The command pins the target and proposed commits, looks up their merge base and fetches missing revisions into a temporary bare repository. It never posts a comment. A review is a snapshot of those commits. It does not test the prospective merge.

For CI with full branch history, a trusted 0.4 executable and a trusted policy outside the proposed tree, publish a step summary with

```sh
archtuner pr --base "$BASE_SHA" --head "$HEAD_SHA" --policy "$POLICY_PATH" --markdown --fail-on-regression >> "$GITHUB_STEP_SUMMARY"
```

By default both commands exit 0 for a successfully generated report. With `--fail-on-regression`, both `regression` and `indeterminate` exit 1 after the report is written. Invalid input also exits nonzero. Read `status` in the JSON to distinguish a completed review from a command error.

- **regression** · A new or expanded cyclic component, a new internal dependency closing another cycle, or a newly failing hard rule under equivalent settings. The score alone never triggers this status.
- **indeterminate** · An incompatible profile, changed settings, incomplete evidence or an unknown hard rule prevents a conclusion. A newly visible cycle whose added link was previously obscured is flagged for review. Missing dependencies are kept uncertain when coverage deteriorates.
- **clear** · No new structural regression was observed. Existing cycles can remain. Identical analyzed inputs can be clear even when the score is withheld. Check how many changed paths are in the module graph, especially on mixed projects.

When files classified as additions after rename matching expand a cycle, the report flags the regression even if an old import becomes visible at the same time. `edges.newly_observed` lists the subset of `edges.added` that may have existed between older files. Incomplete import coverage still prevents a score comparison.

Choose `--json` or `--markdown` for standard output. `--out NEW_DIR` writes `comparison.json`, `summary.md` and an interactive `architecture.html`. The JSON compares strongly connected components on the full graph and supplies a cycle path beginning at an added dependency with head file and line numbers. Removed evidence uses the base paths. Git similarity detection handles renames. The map uses each revision's own IDs. Two saved 0.4 scan directories can be compared without Git. Their file digests permit unique exact-content rename matching. Regenerate incompatible or incomplete exports. The fingerprints detect mixed files, not malicious replacements.

Each revision reads its own committed `.archtuner` settings. Supply `--policy`, `--forecast` or `--catalog` to apply the same external input to both revisions. `--portable` selects the advisory portable profile on both sides. A score delta is expressed in basis points using the upper bounds. The report explains why a delta is unavailable if the profiles, builds, settings or coverage do not allow it.

### Reading a check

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

In JSON, `cycles.evidence.base` and `cycles.evidence.head` contain one closed path per cyclic group with the file and outgoing line from that revision. This covers pre-existing and resolved groups as well as additions. `cycles.witnesses` focuses on newly observed edges in the proposed revision.

## Rust imports and qualified paths

Capture reads each package’s edition, including workspace inheritance. Rust 2015 bare imports start at the target root. In newer editions a child module can shadow an external dependency, while `::` selects the external crate. Capture tracks declared `extern crate` aliases and maps explicitly imported `#[macro_export]` macros to their defining file within the target. User-defined macro calls remain opaque. A direct, unshadowed unit variant in a match arm can establish use of a local enum glob in the same block.

Block imports apply to the entire enclosing block and its descendants. Capture follows named and grouped aliases, including forward references. It checks active, unshadowed uses before accepting wildcard imports. Several enum globs can coexist in one block if their active variants have distinct names.

```rust
fn read() {
    use crate::catalog as api;
    api::load();
}
```

The alias above stays inside `read`. A direct path like `crate::catalog::Product::new()` can identify a dependency on the file providing the type. If the import already supplies the type, `Product::new()` does not count the same reference twice. Capture also recognizes generic type parameters, `Self` in traits and implementations, primitive types and common prelude names. It determines the dependency owner without checking that the associated member exists.

For Rust, `scan --json` and `check --json` report `block_imports`, `unresolved_block_imports`, `qualified_paths` and `unresolved_paths`. Block imports are a subset of imports. Qualified paths are counted separately. `path_issues` lists up to five locations. The reconciliation report includes the candidate counters under `observed`. Strict checking still requires complete imports. With `reconcile --fail-on-mismatch`, only a complete match succeeds.

## Rust methods and macros

```rust
use crate::domain::Gauge;

fn check(g: &Gauge) {
    assert!(g.read() > 0);
}
```

If `domain.rs` defines the type and `provider.rs` contains its unique accessible inherent method `read`, the graph records both dependencies. The edge to the implementation carries the `method` context and call line. A data extraction retains links to methods that stay in the original module. See `projection.method_clients` for the affected callers.

Capture tracks `self`, concrete parameter and variable types, direct fields and selected constructors returning `Self`. It checks the receiver, name, argument count and visibility. Traits, external types, unproven specializations and unknown return chains may still report `method_dispatch`. Static dependency capture does not type-check the project.

For recognized forms of `vec!`, `assert!`, `matches!`, `format!`, `write!` and related standard macros, capture visits the argument expressions without expansion or execution. This may expose new dependencies or unresolved calls. Shadowed, custom and unsupported invocations remain `opaque_macro`. Includes still prevent a complete match.

| Rust counters | Total | Handled | Uncertain |
|---|---|---|---|
| Methods | `method_calls` | `resolved_method_calls` | `unresolved_method_calls` |
| Macros | `macro_calls` | `analyzed_macro_calls` | `opaque_macro_calls` |

The counters in `scan --json`, `check --json`, `coverage.json` and the `observed` section of `reconcile` count visited occurrences, including multiple calls on one line. Public diagnostics are grouped by file, line and reason. Calls hidden inside opaque macro arguments are not counted separately.

## Following TypeScript and JavaScript monorepos in 0.19

```jsonc
// packages/core/package.json, whose source is src/index.ts
{ "name": "@acme/core", "exports": { ".": "./dist/index.js" } }

// apps/web/package.json
{ "name": "web", "imports": { "#env": "./src/env.ts" } }

// apps/web/tsconfig.json
{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }
```

```ts
// apps/web/src/main.ts
import { load } from "@acme/core";
import { button } from "@/ui/button";
import { env } from "#env";
```

Running `archtuner scan .` at the workspace root links `main.ts` to `packages/core/src/index.ts`, `apps/web/src/ui/button.ts` and `apps/web/src/env.ts`. Capture reads `package.json`, `tsconfig.json` and `jsconfig.json` statically. It runs no package manager, compiler or bundler.

- Capture applies `baseUrl` and `paths` from the nearest `tsconfig.json` or `jsconfig.json`, then local package names with `exports`, `main` and `module`. A `#` import uses `imports` from the nearest `package.json` first. A `package.json` target missing from a build directory such as `dist` is looked up in the package sources.
- Relative `extends` are followed up to four levels, including in `diff` and `pr`. A package specifier such as `"extends": "@acme/tsconfig/base.json"` is not supported. Aliases defined only there stay unresolved.
- A source above 200,000 tokens is skipped and reported as `token_limit_exceeded` instead of stopping the scan. When a scan of several modules finds unresolved imports but no link, `check` returns `indeterminate`.
- The optional `exclude_paths` policy array, for example `["packages/legacy", "**/*.stories.ts"]`, removes files or directories from portable capture. The Rust profile ignores it, as do `inspect` and `reconcile`.

The portable profile remains advisory. `check --strict` never passes with it, even when every import resolves. See the [language matrix and limits](crates/capture/PORTABLE.md).

## Following enum fields and iterator items in 0.18

```rust
struct Row(u8);
impl Row {
    fn read(&self) -> u8 { self.0 }
}

enum Entry<T> {
    Ready(T, Row),
    Pending,
}

fn sample<T>(entry: &Entry<T>) -> Option<u8> {
    match entry {
        Entry::Ready(_, row) => Some(row.read()),
        Entry::Pending => None,
    }
}
```

The second field of `Entry::Ready` is a `Row` even when the first field has an unknown generic type. ArchTuner can link `read` to its implementation file. The shared borrow of `entry` still prevents mutation of `row`.

- Capture follows both slices from `split_at`, nested tuples in `enumerate`, and items after `skip`, `take` or `filter` on supported iterators. It keeps the accumulator and the current item of `fold` separate. A `map` that can change the item type ends that inference.
- A concrete local type can supply methods through `Box<T>` or `RefMut<T>`. A competing method on the box, a possible accumulator coercion or dynamic dispatch may leave the provider unresolved.
- The resolver recognizes more intermediate results on strings, paths and time values. It also checks the types of fields used as indices.

Regenerate the forecast with `archtuner optimize` before calling `reconcile`. Only `match` exits 0 in strict mode. Agreement on the observed graph cannot prove behavioral equivalence.

## Finding a Rust method implementation in 0.17

```rust
struct Row(u8);
trait Read {
    fn read(&self) -> u8;
}
impl Read for Row {
    fn read(&self) -> u8 { self.0 }
}

fn total<I: IntoIterator<Item = Row>>(rows: I) -> u64 {
    let mut sum = 0;
    for row in rows {
        sum += u64::from(row.read());
    }
    sum
}
```

The `Item = Row` bound identifies the loop variable. When `Read` is in scope and its implementation is the only compatible one, ArchTuner attributes `row.read()` to the file containing `impl Read for Row`. Competing traits, an incompatible signature or a `dyn Read` receiver leave the call unresolved.

The scanner also follows named fields in the loop pattern and distinguishes values consumed by `Vec::into_iter` from shared references yielded by `iter`. After `enumerate`, the first element is an index. After `map`, the output type may change, so the input type is discarded. For raw pointers to primitive numbers, support is limited to local `as_usize` and `distance` extensions implemented for all sized pointees with the same pointer mutability.

Regenerate decisions with `archtuner optimize` before comparing a copy. If uncertainty remains, `reconcile --fail-on-mismatch` still exits with code 1 for `observed_match`.

## Following Rust trait returns in 0.16

```rust
trait Load {
    fn row(&self) -> Option<Row>;
}

trait Store: Load {}

fn sample(store: &dyn Store) -> Option<u8> {
    Some(store.row()?.read())
}
```

The implementation of `row()` is chosen at runtime. Its declared return type still tells ArchTuner that `read()` applies to a `Row`. Capture follows a single chain of local supertraits and leaves the original dynamic call unresolved. A competing declaration, an associated output or an unsupported signature can stop propagation.

- Single-field enum variants, shared map iteration and simple `let ... else` bindings preserve the origin of the extracted value. A shared lookup never grants write access.
- Floating-point expressions require compatible primitive operands. The resolver also checks integer ranges, selected filesystem results and explicitly typed raw pointers. It distinguishes `*const` from `*mut` and stops at a pointer read. These checks do not establish pointer safety.
- A local macro that can introduce a binding can also shadow a name through an alias or wrapper. Capture tracks these cases without executing macros.

Regenerate decisions with `archtuner optimize` before using `reconcile`. Only `match` passes the strict check. A visible graph can agree with the forecast while some calls remain unresolved.

## Following Rust values in 0.15

```rust
use std::collections::HashMap;

fn sample(rows: &HashMap<u8, Meter>) -> Option<u8> {
    Some(rows.get(&0)?.read())
}
```

The value type in this map is `Meter`. Capture follows a shared lookup through `?` or `unwrap()` to find the module implementing `read`. A writable entry can supply a mutable value. A transformation such as `map` can change its type and stops this inference.

- For simple two-element type aliases, the substituted type is resolved where the alias is used. The fixed element is resolved where the alias is defined. This works through selected `Result` and `Option` returns.
- A local trait signature can establish that a method returns a reference to `dyn Any`. Capture can recognize a subsequent downcast while leaving the dynamic call unresolved.
- The standard library checks now cover formatting builders, filesystem metadata, time and selected numeric constants. Unix metadata extensions require an in-scope import. A competing trait, a shadowed name or insufficient write access can leave a call unresolved.

Regenerate decisions with `archtuner optimize` before using `reconcile`. Only `match` passes the strict check. A static match does not establish behavioral equivalence.

## Tracking Rust method calls in 0.14

```rust
fn sample(pair: Option<(Meter, u8)>) -> Result<u8, ()> {
    let (meter, _) = pair.ok_or(())?;
    Ok(meter.read())
}
```

The declared tuple position identifies the type of `meter`. Capture follows simple tuple bindings and numeric fields, selected `Option` and `Result` operations that preserve the success type, and explicit returns of associated functions called through `Self`. Shared access stays shared. A transformation such as `map` can change the type, so the input type is discarded.

Capture also checks explicit concrete `Clone` implementations, integer conversions and the outer family of simple generic aliases. An alias can reorder its type parameters. Its first argument alone does not establish a method target.

The new `forwarded_macro_calls` counter is a subset of `analyzed_macro_calls`. It counts local exported macros with one recognized arm forwarding a receiver, an event and formatted arguments to one method. Each forwarded call and each method in the arguments enters the method totals once. This can expose additional unresolved calls. No macro code runs. Ambiguous imports, extra statements and unsupported definitions stay opaque.

Regenerate the decision with `optimize` before using `reconcile`. The strict check still requires `match`. An `observed_match` means the visible graph agrees but coverage is incomplete.

## Following Rust receivers in 0.13

```rust
pub fn sample(rows: &[Meter], i: usize) -> Option<u8> {
    let meter = rows.get(i)?;
    Some(meter.read())
}
```

With a proven scalar index, ArchTuner can link `read()` to the module implementing the method on `Meter`. A range selects a slice. An unknown index type, custom indexing, a transformed iterator item or a possible competing method can leave the destination unresolved.

Capture also follows simple closure parameters on shared slice iterators, explicit `Option<Self>`, `Result<Self, E>`, `Rc<Self>` and `Arc<Self>` returns on non-generic implementations, and implementations over distinct unconstrained lifetimes. It uses the declared type in the provider's scope. Selected string, numeric, time and shared cell operations are recognized. A `format!` or `vec!` result is used only when the standard macro checks succeed. No user macro is expanded.

After upgrading, run `archtuner optimize` again on the original tree. Only `match` passes the strict reconciliation check. Rust inference remains a static approximation.

## Rust collection and path calls in 0.12

```rust
fn sample(values: &[Meter]) -> Option<u64> {
    let first = values.first()?;
    Some(first.read())
}
```

With a known element type, the slice lookup counts as a standard library call. The call to `read` can add a dependency on the module implementing `Meter::read(&self)`. Capture follows shared elements from `first()`, `last()` and simple loops over borrowed slices, vectors and their shared iterators. It also checks shared access through standard `Rc` and `Arc`.

The resolver recognizes selected iterator adapters, paths and path buffers, string literals, collection methods and integer operations. It checks the receiver, argument count and competing method names. It does not infer a transformed item from `map`, a collection type from `collect`, or an element from an arbitrary range. Unknown signatures, layered references and competing traits can leave a call unresolved. This static projection does not type-check arguments or analyze external trait implementations.

Recreate your forecast with `archtuner optimize` on the original tree after upgrading. Only `match` passes `reconcile --fail-on-mismatch`. The counters `local_method_calls` and `standard_method_calls` distinguish the two origins.

## Rust method resolution and platform checks in 0.11

For `load()?.read()`, capture follows the declared success type of an accessible, synchronous, non-generic function. The same rule applies to simple `Some(x)` and `Ok(x)` bindings in `if let` and `match`. For a borrowed container, explicit `mut` bindings and borrowed payloads remain unresolved. A mutable local can call an inherent method requiring `&mut self`. An implementation of a trait can also call inherent methods on its concrete `self`.

`resolved_method_calls` combines `local_method_calls` and `standard_method_calls`. Only the former can create a local method dependency. The standard library subset checks the receiver path, method, argument count and borrow. It covers selected synchronization, collection, string, option and result operations. This is static attribution. It does not check argument types, expand arbitrary macros or resolve dynamic dispatch.

When unchanged files contain the remaining unknown `cfg(target_os = …)` conditions and other uncertain sites are stable, `reconcile` can replay the action for each named OS (up to eight) and all remaining values together. The JSON report lists the successful projections in `coverage_evidence.target_os_checks`, with `null` for the remaining values. Each projection needs complete imports, matching topology and unchanged uncertainty. The neutral capture retains its limits and `neutral_blockers`. The strongest verdict from this check is `observed_match` (strict exit 1). These projections do not compile or run the project on those systems.

## Return types and moved implementations in 0.10

```rust
let meter = Meter::new();
let value = meter.read().value();
```

The type, its constructor and its methods can live in separate files. The `factory` context identifies the provider of a recognized associated function. The `method` context identifies the provider of an attributed method call. Capture follows explicit local and `Self` return types, including references, and successive fields. Propagation stops at an uncertain step or after 32 steps.

For `let x: Container<_> = TEXT.parse()?;`, a string literal or a local literal constant and a unique active implementation of `std::str::FromStr` or `core::str::FromStr` can establish the type arguments. The standard call on the string may remain unresolved. Unconstrained implementations over distinct generic parameters can apply uniformly. A method name alone never selects a specialization.

For a generated port based on a single imported, self-contained type, the forecast can model moving its implementation with the type. Identified calls follow the port. Imports that still use the original facade keep their dependency. Call-only links are separate from imports. A port leaving the endpoints in the same cycle is excluded with `port_cycle_remains` and remains available through `reconcile --action ID` for review.

The `coverage_evidence.relocated` counter separates unresolved calls moved with their implementation from added and removed occurrences. Up to 30 pairs appear in `relocation_examples`. The changed context remains a blocker. Replaying a legacy 0.5 decision preserves the original projection.

## Check a refactoring forecast against a copy (0.19)

Keep the original project in `before`, edit a separate copy in `after`, and keep the state and report directories outside both trees. Generate a forecast first.

```sh
archtuner optimize --root before --state state --out forecast
```

Read `forecast/recommendations.md` and apply the first operation of an option to the copy. Then run

```sh
archtuner reconcile --root before --candidate after --decision forecast/decision.json --option 1 --out delta --json --fail-on-mismatch
```

The command reports the original, predicted and observed graphs in `delta/reconciliation.md` and `delta/reconciliation.json`. It locates unexpected links on the candidate and lists missing links, new or missing modules, changed file ownership, cycle membership and out-of-scope edits. Missing evidence can also mean lost coverage. The scope comparison includes non-source files with the same exclusions as verification (Git metadata, build outputs, node_modules and environment files).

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

## Compare recommendations

```sh
archtuner optimize --root . --state ../archtuner-state --max-nodes 500 --out ../options
archtuner simulate --graph docs/self/before.json --out ../discovery
archtuner simulate --graph docs/self/before.json --catalog examples/self-catalog.json --out ../scenario
```

Read `recommendations.md` alongside `decision.json`. The French summary shows up to three distinct interventions plus keeping the current structure. The selected non-empty plan comes first, followed by distinct trade-offs and eligible single steps. Exploratory options can have negative value. The new `split_module` hypothesis redirects imports from multiple reciprocal consumers to a shared Rust module. Check that the consumers actually use a common responsibility. No source file is written by discovery.

The `recommendations` object is also returned by `optimize`, `watch` and stored plan explanations. Each option records its actions, source evidence, blockers, full plan and first step. Only `search.decision` governs the existing service workflow. Alternatives have no claimable plan ID. `NODE_LIMIT` reports a partial search. The 512-action discovery cap preserves the existing families first. If `omitted_extractions` is positive, optimality refers only to the retained domain and the engine withholds automatic execution.

On the historical graph with the supplied catalog, the model estimates 126.5 net minutes for the plan and 81.5 for the first step alone. Only the full plan clears the 120-minute threshold. Adding seven minutes of migration in every scenario would change that. `migration_max_min` and `risk_min` are minutes. `net_milli_min` is rounded down in thousandths of a minute, or null when an alternative exceeds the safe JSON integer range. The numerator and denominator strings preserve the exact gain in minutes. The threshold uses the exact value and requires positive gain. `extra_cost_to_miss_min` is zero for an option already below that criterion. Actual time saved requires separate measurement.

Rust scans also recognize local enum wildcards backed by active, unshadowed variant uses, external aliases and named re-exports. `import_coverage` separates local, external and unresolved imports. Check `limitations` even if all listed imports resolve. Build scripts and block-local bindings can still prevent a strict pass.

## Tune the policy

The `settings` object in scan/check JSON and service snapshots records the origin and content fingerprint of the policy, forecast and catalog. Stateful commands keep host-controlled settings. Check `ignored_project_files` for local files that did not take effect. On an `observe` decision, `snapshot.observation` explains the opening threshold, current streak, required count and cooldown. Repeating the same source does not increment the streak.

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
