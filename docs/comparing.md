# Comparing commits and pull requests

[README](../README.md) · [Français](fr/comparing.md)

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

By default both commands exit 0 for a successfully generated report. With `--fail-on-regression`, both `regression` and `indeterminate` exit 1 after the report is written. With the portable profile, a change to an analyzed source is `indeterminate` unless a regression is found, so this option blocks most pull requests. To fail only on regressions, test `status` in `comparison.json`, as in the [README example](../README.md#review-pull-requests-in-ci). Invalid input also exits nonzero. Read `status` in the JSON to distinguish a completed review from a command error.

- **regression** · A new or expanded cyclic component, a new internal dependency closing another cycle, or a newly failing hard rule under equivalent settings. The score alone never triggers this status.
- **indeterminate** · An incompatible profile, changed settings, incomplete evidence or an unknown hard rule prevents a conclusion. A newly visible cycle whose added link was previously obscured is flagged for review. With the portable profile, this applies only when an unresolved import of the same file disappeared, so an external package that is still imported does not hide a new cycle. Missing dependencies are kept uncertain when coverage deteriorates.
- **clear** · No new structural regression was observed. Existing cycles can remain. Identical analyzed inputs can be clear even when the score is withheld. Check how many changed paths are in the module graph, especially on mixed projects.

When files classified as additions after rename matching expand a cycle, the report flags the regression even if an old import becomes visible at the same time. `edges.newly_observed` lists the subset of `edges.added` that may have existed between older files. Incomplete import coverage still prevents a score comparison.

Choose `--json` or `--markdown` for standard output. `--out NEW_DIR` writes `comparison.json`, `summary.md` and an interactive `architecture.html`. The JSON compares strongly connected components on the full graph and supplies a cycle path beginning at an added dependency with head file and line numbers. Removed evidence uses the base paths. Git similarity detection handles renames. The map uses each revision's own IDs. Two saved 0.4 scan directories can be compared without Git. Their file digests permit unique exact-content rename matching. Regenerate incompatible or incomplete exports. The fingerprints detect mixed files, not malicious replacements.

Each revision reads its own committed `.archtuner` settings. Supply `--policy`, `--forecast` or `--catalog` to apply the same external input to both revisions. `--portable` selects the advisory portable profile on both sides. A score delta is expressed in basis points using the upper bounds. The report explains why a delta is unavailable if the profiles, builds, settings or coverage do not allow it.
