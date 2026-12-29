<div align="center">

# ArchTuner

**See how your code really depends on itself. Catch new dependency cycles before they merge.**

[![CI](https://github.com/hoklims/archtuner/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hoklims/archtuner/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/hoklims/archtuner)](https://github.com/hoklims/archtuner/releases/latest)
[![MIT license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

[Install](#install) · [Quick start](#quick-start) · [Documentation](#documentation) · [Français](README.fr.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/map-dark.png">
  <img src="docs/assets/map-light.png" width="920" alt="Interactive ArchTuner map of its own source code: 49 modules and 130 dependencies, with modules in cycles outlined in orange">
</picture>

<sub>ArchTuner's map of its own source code. The report interface is in French.</sub>

</div>

ArchTuner is a single local executable. Point it at a repository and it maps the dependencies between files, finds cycles down to the line, and compares two commits. It can also rank possible refactorings and serve the results to a coding agent.

- **Local.** No account, and a scan never runs your project's code.
- **Precise.** Links and cycles come with a file and a line number.
- **Honest.** What it cannot resolve is counted and reported. When a comparison lacks evidence, the verdict is `indeterminate`, not a green check.

## It caught us first

Adding TypeScript support to ArchTuner introduced a cycle in ArchTuner itself. Tests and CI passed. Comparing the two commits showed the problem:

```console
$ archtuner diff v0.18.0 4cea1f8 --markdown

ArchTuner · Comparison · Regression detected

Observed             Base   Head
Modules                47     48
Dependency pairs      124    128
Modules in cycles      10     12

portable/js_config.rs:6 → portable/resolve.rs:3 → portable/js_config.rs
```

<sub>Output shortened and reformatted. The [fix](https://github.com/hoklims/archtuner/pull/7) moved two helper functions.</sub>

## Install

Download the archive for Linux, macOS or Windows from the [latest release](https://github.com/hoklims/archtuner/releases/latest) and put the executable on your PATH. For example, on Linux x64:

```sh
curl -fsSL https://github.com/hoklims/archtuner/releases/latest/download/archtuner-x86_64-unknown-linux-gnu.tar.gz | tar -xz archtuner
./archtuner --version
```

Or build it with a recent stable Rust toolchain and a C compiler:

```sh
cargo install --locked --git https://github.com/hoklims/archtuner archtuner
```

Each release includes a `SHA256SUMS` file. The binaries are not signed or notarized.

## Quick start

Run it from your project directory. This writes nothing to disk:

```sh
archtuner
```

```text
ArchTuner   49 modules   130 dependencies   syn-rust-local-default-v1
Drift 61.72–61.73/100 (lower is better)   10 modules in cycles   hard rules: pass
Cycle: crates/capture/src/graph.rs:2 → crates/capture/src/cargo.rs:2 → crates/capture/src/lib.rs:14 → …
```

Then pick what you need:

| I want to… | Command |
|---|---|
| Explore an interactive map, offline | `archtuner scan . --out report`, then open `report/architecture.html` |
| See what my branch changes | `archtuner pr --base origin/main` |
| Compare any two commits | `archtuner diff v1.0.0 HEAD` |
| Review a GitHub pull request | `archtuner pr 42 --repo owner/repo` |
| Fail when drift exceeds a budget | `archtuner check . --max-drift 50` |
| Forbid a part of the project to use another one | One line in `.archtuner/policy.json`, [as explained here](docs/checks.md#keeping-two-parts-apart) |
| Rank possible refactorings | `archtuner optimize --root . --state ../state --out ../plan` |

**Drift** combines three measurements into a score from 0 to 100: modules in cycles, how far a change can spread, and the largest number of outgoing dependencies. Compare it with your own baseline rather than with another project. [How it is computed](docs/checks.md#tuning-the-policy)

## Review pull requests in CI

This GitHub Actions job writes a review to the job summary and fails only on a structural regression, such as a new cycle or a link that you [forbid](docs/checks.md#keeping-two-parts-apart):

```yaml
name: Architecture
on: pull_request
permissions:
  contents: read
jobs:
  archtuner:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Install ArchTuner
        run: curl -fsSL https://github.com/hoklims/archtuner/releases/latest/download/archtuner-x86_64-unknown-linux-gnu.tar.gz | tar -xz -C "$RUNNER_TEMP" archtuner
      - name: Compare with the target branch
        env:
          BASE: ${{ github.event.pull_request.base.sha }}
          HEAD: ${{ github.event.pull_request.head.sha }}
        run: |
          "$RUNNER_TEMP/archtuner" pr --base "$BASE" --head "$HEAD" --out "$RUNNER_TEMP/review" --markdown >> "$GITHUB_STEP_SUMMARY"
          jq -e '.status != "regression"' "$RUNNER_TEMP/review/comparison.json"
```

The stricter `--fail-on-regression` option also fails on `indeterminate`. In TypeScript and JavaScript, that happens only when the change could hide a new cycle or a forbidden link, and the report names the file to look at. In the other languages outside Rust, it is the usual result as soon as a source file changes. In a repository that accepts outside contributions, pin a release and supply your own policy. [Comparing commits and pull requests](docs/comparing.md)

## What it understands

| Project | Support |
|---|---|
| **Rust** with a `Cargo.toml`, at the root or in folders next to other languages | Imports, qualified paths, many method calls and standard macros. Reads syntax, without compiling. [Details](docs/rust.md) |
| **TypeScript, JavaScript** | Static imports, workspaces, `exports`, `#` imports, `tsconfig` paths and relative `extends`. [Details](docs/typescript.md) |
| **Python, Go, Ruby, Java, PHP, C#, C, C++** | Common static imports between local files. [Details](crates/capture/PORTABLE.md) |
| **Anything else** | Supply a [module graph](docs/contrats/module-graph.schema.json) in JSON. |

Use `--portable` for a mixed repository that has a root `Cargo.toml`.

## Work with a coding agent

An agent can check its own change before you read it: does it close a cycle or cross a boundary that you set, and where? ArchTuner includes a local MCP server with ten tools. Print the configuration for your client, review it, then merge it into your settings:

```sh
archtuner mcp-config . --client claude   # or codex, cursor, vscode
```

The agent can then call `arch_diff` on its work in progress, read the graph and request a plan. `archtuner diff --worktree` gives you the same answer. The server never edits your code, and running project tests stays off until you enable it. [Connecting a coding agent](docs/agents.md)

## Know the limits

- Analysis is static. Dependencies created at run time, by dependency injection or in generated code can be missing.
- Outside Rust, results are advisory. `check --strict` never passes there.
- The recommendations report shows time savings only with your own forecast. They are model estimates, not measurements. The JSON output always contains them.
- Reports contain file paths and names from the code. Review them before sharing.

## Documentation

| Guide | What you will find |
|---|---|
| [Scans, checks and policy](docs/checks.md) | Outputs, exit codes, drift, thresholds and forbidden links |
| [Comparing commits and pull requests](docs/comparing.md) | Verdicts, renames, limits and trusted CI |
| [Planning a refactoring](docs/planning.md) | Recommendations, and checking a result against its forecast |
| [Coding agents](docs/agents.md) | MCP setup, events and test runners |
| [Rust](docs/rust.md) · [TypeScript](docs/typescript.md) · [Other languages](crates/capture/PORTABLE.md) | What is resolved and what is not |
| [Self review](docs/self-review.md) | An early experiment on this repository, with its data |
| [Solver](crates/search/README.md) · [Protocol](crates/protocol/README.md) · [Rust capture](crates/capture/README.md) | Internals, mostly in French |

Release notes are on the [releases page](https://github.com/hoklims/archtuner/releases).

## Contributing

Bug reports and pull requests are welcome, ideally with a small example that reproduces the problem. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

ArchTuner's diagrams and architecture format build on **[Archify](https://github.com/tt-a1i/archify)** by tt-a1i, itself based on work by [Cocoon AI](https://github.com/Cocoon-AI/architecture-diagram-generator). The dependency graph follows the [Archify Code Analysis](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json) contract by theshyfan and tt-a1i. The Rust renderer adapts the geometry, masking and theme conventions of [Archify 2.6.0](https://github.com/tt-a1i/archify/tree/v2.6.0). The upstream Python analyzer is not bundled. The idea of preparing code for the next change follows Martin Fowler's [preparatory refactoring](https://martinfowler.com/articles/preparatory-refactoring-example.html).

[MIT license](LICENSE) · [Archify license](licences/Archify-MIT.txt) · [Code Analysis license](licences/Code-Analysis-MIT.txt) and [notice](licences/Code-Analysis-NOTICE.txt) · [Rust dependencies](licences/Rust-dependencies.txt)
