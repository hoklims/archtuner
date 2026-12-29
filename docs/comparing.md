# Comparing commits and pull requests

[README](../README.md) · [Français](fr/comparing.md)

```sh
archtuner diff --worktree
archtuner diff v0.2.0 v0.3.0 --out comparison
archtuner pr --base origin/main --head HEAD --markdown
archtuner pr 42 --repo owner/repo --out review
archtuner diff --before scan-before --after scan-after --json
```

`diff BASE [HEAD]` compares the two tips directly. `pr --base TARGET [--head HEAD]` starts at the unique common ancestor, isolating the proposed branch. Local comparisons require Git with `--no-lazy-fetch` and both revisions available. They read committed blobs in temporary directories, without changing branches, the index or uncommitted files. Use `--root DIR` to select the repository. Linked sources, manifests or settings, submodules, nonportable paths and ambiguous merge bases produce errors. Other symbolic links are skipped. The Git reader accepts UTF-8 paths, up to 50,000 input files, 4 MiB per file, 256 MiB in total and 16 MiB of tree or change metadata.

`--worktree` replaces the head with the files as they are now, committed or not. New files count, and those that Git ignores do not. `diff --worktree` compares them with the last commit, `diff BASE --worktree` with another one, and `pr --base main --worktree` with the point where the branch started. The answer is the one that committing everything would give. Nothing is written in the project, and no filter, hook or monitor of Git runs. A file that a filter would change is therefore read as it is on disk. Files marked `assume-unchanged` or `skip-worktree` count as unchanged, as they do for Git, and a repository inside the project is left out. Settings in `.archtuner` that Git ignores apply to both versions. When those at the top of the repository replace those of the folder given with `--root`, the answer says so. During a merge, resolve and stage the conflicts first. With a sparse index, Git can update the date of its own objects. [Coding agents](agents.md#checking-a-change-before-you-read-it) get the same comparison.

Only a PR number or `https://github.com/owner/repo/pull/42` requests GitHub access. This requires the GitHub CLI (`gh`) and Git HTTPS access to the repository. Without `--repo`, a number uses the repository selected by `gh repo view`. The command pins the target and proposed commits, looks up their merge base and fetches missing revisions into a temporary bare repository. It never posts a comment. A review is a snapshot of those commits. It does not test the prospective merge.

For CI with full branch history, a trusted 0.4 executable and a trusted policy outside the proposed tree, publish a step summary with

```sh
archtuner pr --base "$BASE_SHA" --head "$HEAD_SHA" --policy "$POLICY_PATH" --markdown --fail-on-regression >> "$GITHUB_STEP_SUMMARY"
```

By default both commands exit 0 for a successfully generated report. With `--fail-on-regression`, both `regression` and `indeterminate` exit 1 after the report is written. With the portable profile, a change to a source other than TypeScript, JavaScript or [Rust with a `Cargo.toml`](#rust) is `indeterminate` unless a regression is found, so this option blocks most pull requests in those languages. To fail only on regressions, test `status` in `comparison.json`, as in the [README example](../README.md#review-pull-requests-in-ci). Invalid input also exits nonzero. Read `status` in the JSON to distinguish a completed review from a command error.

- **regression** · A new or expanded cyclic component other than one [inside a Rust module](#rust), a new internal dependency closing another cycle, a new link that the project [forbids](checks.md#keeping-two-parts-apart), or a newly failing hard rule under equivalent settings. The score alone never triggers this status.
- **indeterminate** · An incompatible profile, changed settings, incomplete evidence or an unknown hard rule prevents a conclusion. A newly visible cycle whose added link was previously obscured is flagged for review. With the portable profile, this applies only when an unresolved import of the same file disappeared, so an external package that is still imported does not hide a new cycle. In TypeScript and JavaScript, neither does a declared package that is no longer imported. Missing dependencies are kept uncertain when coverage deteriorates.
- **clear** · No new structural regression was observed. It means no new cycle or forbidden link, not a confirmed fix: existing ones can remain, and one that vanished from a portable capture stays in `cycles.uncertain`. Identical analyzed inputs can be clear even when the score is withheld. Check how many changed paths are in the module graph, especially on mixed projects.

### TypeScript and JavaScript

ArchTuner cannot resolve every import, for example `import(name)` or an alias set in a bundler. Others have several targets, such as `b.ts` and `b.ios.ts`, or one per condition of a `package.json`. Such an import could lead to any file of the project. A comparison doubts only what the change touches, so the ones that it neither edits nor reaches do not matter. `doubts` in the JSON gives each reason with the file and line that explain it.

| `reason` | Meaning |
|---|---|
| `open_import_changed` | The change adds, moves or alters such an import, its settings, or a file with a computed import. |
| `new_link_reaches_open_import` | A new link, or a link of a moved file, leads to such an import. `link` gives it. |
| `unread_file_changed` | A changed file is not read, such as a `.vue` file, a generated file, one that is too large or one of an unknown kind that an import names, and `open` gives an import that could lead to it. A test counts only when it leads back to the program and an import leads to it, could name it, or leads to a file that is not read. |
| `language_without_open_imports` | The change touches another language, `go.mod`, or what a `Cargo.toml` says of the links. Rust gives no such doubt when [all its imports are resolved](#rust). Otherwise `detail` is `unresolved_rust_imports`. |
| `hard_rule_not_decided` | A hard rule of the policy cannot be decided. |
| `open_imports_not_listed` | A scan does not list these imports, or has more than 1,000. |
| `forbidden_link_newly_visible` | A link that the project forbids is new, or was already there and could not be seen. `to` and `rule` give it. |
| `rule_removed` | The change removes `rule` or edits its paths. `detail` is the reason that it gave. |
| `rule_without_effect` | With this change, no file matches a part of `rule`, so it protects nothing. |
| `type_import_in_rule` | A new or moved import of types cannot be resolved, and it could break `rule`. |
| `unread_file_in_rule` | A changed file that is not read, such as a `.vue` or a `.kt` file, could break `rule`. |

The last five come from [your own rules](checks.md#keeping-two-parts-apart), in any language. Declared packages, Node.js modules, styles and images give no doubt, nor does a change to a data file such as `.yml` or `.sql`. Some changes stay invisible:

- Saved scans do not record files that the capture leaves out, such as `.vue` files and generated folders. Compare commits to see them.
- Files that are not read, such as two `.vue` files, can form a cycle among themselves. Without an unresolved import in the files that are read, changing them gives no doubt.
- Settings of Vite, webpack or Babel, and a `tsconfig` inherited from a package, are not read. A change to their content alone gives no doubt.
- A computed import can receive a new value from a file that changes without any new link.
- A computed import is assumed not to load a test. Neither is a generated file, nor an alias whose last part is not the name of the test. Only an import that names `x.test.ts` loads it.
- A package that a manifest declares with a real version counts as external, even if a folder that is not read holds a package of that name. Names that such folders often have, such as `keys`, are the exception.
- The settings of a bundler can replace a declared package or a Node.js module with a file of the project.
- A file of `dist`, `build` or `out` that a `package.json` names counts as built from the sources that are read, even if it is written by hand or comes from a file that is not read.
- A `package.json` in a folder that is not read, such as `vendor/x/package.json`, can change where it leads. Fields that only some tools use, such as `svelte` or `source`, are not followed.
- Very rare forms can be missed, such as `require` written with an escape sequence, a platform file like `b.ios.ts` that is too large to read, or two conditions of a `package.json` that only change places.
- Code can load files through a loader that it builds itself or finds indirectly, for example with the `Module` class of Node.js or a list of names computed for AMD `define`.

### Rust

A Rust module and the modules that it holds often use each other: `mod part;` with a call to `part::run()` on one side, `use super::*` on the other. A cycle that stays inside the module at its top is not reported, neither as new nor as part of a cycle that grows. The top can also be the root of the crate, `lib.rs` or `main.rs`, that its modules use with `crate::`. A cycle that goes through another module, such as `a.rs` → `x.rs` → `a/part.rs` → `a.rs` where nothing in the cycle holds `x.rs`, is reported with all its links. A name that a module only passes on, for example with `pub use users::User;`, counts as a use of the file that defines it: when `orders.rs` takes it with `use super::User;` and `users.rs` uses `orders.rs`, the two files form a cycle that is reported, with a path through that module. After `use super::*`, a word of the file can only suggest such a use, for example in a macro, a pattern or a method of a trait. A cycle that depends on it is in `cycles.newly_observed`, and the answer `indeterminate` unless another cycle is certain. A name that only the text of a macro of the project uses stays invisible. When the cycles of a project are too dense to be told apart in a bounded time, they are all reported. So are they when its modules pass on too many names to follow, and a change to its code is then never `clear`. `cycles.inside_rust_modules` counts, on each side, the modules that are only in cycles left out this way. The score, `cycle_modules` and the map still count them.

In a repository without a `Cargo.toml` at its root, the Rust of each folder with one is [read like a project at the root](rust.md#projects-in-a-folder), and the rest with the portable profile. A change to that Rust can be `clear` once all its imports are resolved, unless a new link leads to a path without a known target. A new link that comes from a method call in an unchanged file may have been there unseen, so it does not count as new. When only one side could read a file with its `Cargo.toml`, the comparison stays `indeterminate` with `different readings of Rust`, so that links seen for the first time do not count as new.

When files classified as additions after rename matching expand a cycle, the report flags the regression even if an old import becomes visible at the same time. `edges.newly_observed` lists the subset of `edges.added` that may have existed between older files. Incomplete import coverage still prevents a score comparison.

Choose `--json` or `--markdown` for standard output. `--out NEW_DIR` writes `comparison.json`, `summary.md` and an interactive `architecture.html`. The JSON compares strongly connected components on the full graph and supplies a cycle path beginning at an added dependency with head file and line numbers. Removed evidence uses the base paths. Git similarity detection handles renames. The map uses each revision's own IDs. Two saved 0.4 scan directories can be compared without Git. Their file digests permit unique exact-content rename matching. Regenerate incompatible or incomplete exports. The fingerprints detect mixed files, not malicious replacements.

Each revision reads its own committed `.archtuner` settings: those at the top of the repository, or else those of the folder given with `--root`, whose paths then start at that folder. Supply `--policy`, `--forecast` or `--catalog` to apply the same external input to both revisions. `--portable` selects the advisory portable profile on both sides. A score delta is expressed in basis points using the upper bounds. The report explains why a delta is unavailable if the profiles, builds, settings or coverage do not allow it.
