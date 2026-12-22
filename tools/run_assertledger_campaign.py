#!/usr/bin/env python3
"""Run a diff-aware, multi-target AssertLedger cryptographic verification campaign for `archtuner`.

Uses AssertLedger's native fail-closed `cargo-test` v6 adapter (AssertLedger >= 3.16.0)
with the persistent Cargo dependency cache pool, read-only hardlink snapshots, precomputed
workspace facts, and parallel worker slots (`ASSERTLEDGER_CONCURRENCY=4`).

Supported targets (`--target auto|search|visual|capture`):
  - `search`  (`arch-search`):  forbidden-edge enforcement + acyclicity constraint in `assign_json`
  - `visual`  (`arch-visual`):  SVG/HTML XSS escaping + 24-module dense overview bound
  - `capture` (`arch-capture`): feature-flag cache invalidation + missing-module gap reporting
  - `auto`:                     selects the target crate from `git diff --name-only <base>...HEAD`
                                (falling back to `search` for engine/tooling/docs changes)

Supported modes (`--mode dev|release`):
  - `dev`:     fast iteration (`requiredAttempts = 1`)
  - `release`: full merge/pre-push rigor (`requiredAttempts = 2`, default)

Writes:
  - `.assertledger/campaign-request.json`
  - `.assertledger/last-manifest.json` (cryptographically sealed manifest bound to `HEAD`)
  - `.assertledger/report.html` (interactive Proof Explorer)
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import subprocess
import sys
import time
from dataclasses import dataclass


REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent

# ---------------------------------------------------------------------------
# Target 1: `arch-search` (constrained static assignment solver)
# ---------------------------------------------------------------------------

SEARCH_ASSIGNMENT_REL = "crates/search/src/assignment.rs"

SEARCH_STRONG_RS = r'''//! AssertLedger strong regression candidate for `arch-search` hard constraints.

use arch_search::assign_json;
use serde_json::{Value, json};

#[test]
fn search_enforces_forbidden_edges_and_acyclicity() {
    // 1. Forbidden edge a -> b must block placing u in a and v in b.
    let forbidden_req = json!({
        "modules": [
            {"id": "a", "max_size": 1},
            {"id": "b", "max_size": 1}
        ],
        "components": [
            {"id": "u", "current": "a", "size": 1, "move_cost": 1, "frozen": true},
            {"id": "v", "current": "b", "size": 1, "move_cost": 1, "frozen": true}
        ],
        "dependencies": [{"from": "u", "to": "v", "cost": 1}],
        "forbidden_edges": [["a", "b"]],
        "acyclic": false,
        "budget": 10,
        "max_nodes": 50
    });
    let forbidden_out: Value =
        serde_json::from_str(&assign_json(&forbidden_req.to_string()).unwrap()).unwrap();
    assert_eq!(
        forbidden_out["status"], "INFEASIBLE",
        "forbidden edge a -> b must make the frozen assignment infeasible"
    );

    // 2. Mutual dependency u <-> v across distinct frozen modules violates acyclic: true.
    let cyclic_req = json!({
        "modules": [
            {"id": "a", "max_size": 1},
            {"id": "b", "max_size": 1}
        ],
        "components": [
            {"id": "u", "current": "a", "size": 1, "move_cost": 1, "frozen": true},
            {"id": "v", "current": "b", "size": 1, "move_cost": 1, "frozen": true}
        ],
        "dependencies": [
            {"from": "u", "to": "v", "cost": 1},
            {"from": "v", "to": "u", "cost": 1}
        ],
        "acyclic": true,
        "budget": 10,
        "max_nodes": 50
    });
    let cyclic_out: Value =
        serde_json::from_str(&assign_json(&cyclic_req.to_string()).unwrap()).unwrap();
    assert_eq!(
        cyclic_out["status"], "INFEASIBLE",
        "module-level 2-cycle must be rejected when acyclic=true"
    );
}
'''

SEARCH_WEAK_RS = r'''//! AssertLedger weak control candidate (must be REJECTED because it catches 0 bugs).

use arch_search::assign_json;

#[test]
fn search_rejects_malformed_json() {
    assert!(assign_json("{").is_err());
}
'''

# ---------------------------------------------------------------------------
# Target 2: `arch-visual` (SVG/HTML escaping & 24-module dense layout bound)
# ---------------------------------------------------------------------------

VISUAL_LAYOUT_REL = "crates/visual/src/layout.rs"
VISUAL_LIB_REL = "crates/visual/src/lib.rs"

VISUAL_STRONG_RS = r'''//! AssertLedger strong regression candidate for `arch-visual` XSS escaping and dense cap.

use arch_visual::render;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn make_graph(n: usize, arcs: &[(usize, usize)]) -> Value {
    let pairs: BTreeSet<_> = arcs.iter().copied().filter(|(u, v)| u != v).collect();
    let modules: Vec<_> = (0..n)
        .map(|id| {
            let fi = pairs.iter().filter(|p| p.1 == id).count();
            let fo = pairs.iter().filter(|p| p.0 == id).count();
            json!({
                "id": id.to_string(),
                "label": format!("module {id}"),
                "path": format!("{id}.rs"),
                "files": 1,
                "loc": 10,
                "fanIn": fi,
                "fanOut": fo,
                "instability": if fi + fo == 0 { None } else { Some(fo as f64 / (fi + fo) as f64) },
                "entry": [format!("{id}.rs")]
            })
        })
        .collect();
    let edges: Vec<_> = arcs
        .iter()
        .map(|(from, to)| {
            json!({
                "from": from.to_string(),
                "to": to.to_string(),
                "weight": 1,
                "kinds": {"import": 1, "eager": 0},
                "evidence": [{"file": format!("{from}.rs"), "to": format!("{to}.rs"), "line": 1}]
            })
        })
        .collect();
    json!({
        "schema_version": 1,
        "repository": {"name": "Atlas", "revision": "a123"},
        "grouping": {"depth": 1, "groups": [], "packageBoundaries": true},
        "excluded": {"roles": [], "files": 0},
        "unresolved": {},
        "modules": modules,
        "edges": edges
    })
}

#[test]
fn visual_escapes_svg_markup_and_caps_dense_overview() {
    let mut g = make_graph(1, &[]);
    let payload = "<img src=x onerror=alert(1)>";
    g["modules"][0]["label"] = json!(payload);
    let (_, html) = render(&g, None).expect("render single-module graph");
    assert!(
        !html.contains("<img"),
        "raw <img markup must never appear unescaped in SVG/HTML output"
    );
    assert!(
        html.contains("&lt;img"),
        "SVG label must HTML-escape angle brackets"
    );

    let arcs: Vec<_> = (0..30).map(|i| (i, (i + 1) % 30)).collect();
    let (diagram, _) = render(&make_graph(30, &arcs), None).expect("render dense graph");
    let count = diagram["components"].as_array().unwrap().len();
    assert_eq!(
        count, 24,
        "dense visual overview must stay capped at 24 modules, got {count}"
    );
}
'''

VISUAL_WEAK_RS = r'''//! AssertLedger weak control candidate (must be REJECTED because it catches 0 bugs).

use arch_visual::validate;
use serde_json::json;

#[test]
fn visual_validates_minimal_graph() {
    let g = json!({
        "schema_version": 1,
        "repository": {"name": "Atlas", "revision": "a123"},
        "grouping": {"depth": 1, "groups": [], "packageBoundaries": true},
        "excluded": {"roles": [], "files": 0},
        "unresolved": {},
        "modules": [{
            "id": "0",
            "label": "module 0",
            "path": "0.rs",
            "files": 1,
            "loc": 10,
            "fanIn": 0,
            "fanOut": 0,
            "instability": null,
            "entry": ["0.rs"]
        }],
        "edges": []
    });
    assert!(validate(&g).is_ok());
}
'''

# ---------------------------------------------------------------------------
# Target 3: `arch-capture` (feature cache invalidation & missing-module gaps)
# ---------------------------------------------------------------------------

CAPTURE_LIB_REL = "crates/capture/src/lib.rs"
CAPTURE_GRAPH_REL = "crates/capture/src/graph.rs"

CAPTURE_STRONG_RS = r'''//! AssertLedger strong regression candidate for `arch-capture` cache invalidation and gap honesty.

use arch_capture::CaptureCache;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempCrate(PathBuf);

impl TempCrate {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "al-archtuner-capture-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }
}

impl Drop for TempCrate {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn capture_invalidates_cache_on_feature_change_and_reports_missing_modules() {
    // 1. Changing default Cargo features must invalidate the CaptureCache entry for unchanged .rs files.
    let repo = TempCrate::new("feat");
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\ndefault = []\nextra = []\n",
    );
    repo.write(
        "src/lib.rs",
        "#[cfg(feature = \"extra\")]\nmod opt;\npub fn base() {}\n",
    );
    repo.write("src/opt.rs", "pub fn bonus() {}\n");

    let mut cache = CaptureCache::default();
    let _first = cache.capture(&repo.0).expect("initial capture");
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\ndefault = [\"extra\"]\nextra = []\n",
    );
    let _second = cache.capture(&repo.0).expect("capture after feature toggle");
    assert!(
        cache.parsed_files > 0,
        "toggling Cargo default features must re-parse cached Rust files instead of reusing stale AST"
    );

    // 2. Missing external `mod ghost;` must be surfaced in unresolved items & incomplete coverage.
    let missing = TempCrate::new("gap");
    missing.write(
        "Cargo.toml",
        "[package]\nname = \"gapdemo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    missing.write("src/lib.rs", "mod ghost;\npub fn ok() {}\n");

    let mut gap_cache = CaptureCache::default();
    let out = gap_cache.capture(&missing.0).expect("capture with missing module");
    assert_eq!(
        out["coverage"]["complete"], false,
        "missing external module must mark coverage.complete = false: {out}"
    );
    let items = out["graph"]["unresolved"]["items"]
        .as_array()
        .expect("graph.unresolved.items array");
    assert!(
        !items.is_empty(),
        "missing external module declaration must record an unresolved item: {out}"
    );
}
'''

CAPTURE_WEAK_RS = r'''//! AssertLedger weak control candidate (must be REJECTED because it catches 0 bugs).

use arch_capture::CaptureCache;
use std::path::Path;

#[test]
fn capture_fails_on_nonexistent_directory() {
    let mut cache = CaptureCache::default();
    assert!(cache.capture(Path::new("__definitely_missing_archtuner_dir__")).is_err());
}
'''


@dataclass(frozen=True)
class BugMutation:
    world_id: str
    provenance: str
    rel_path: str
    needle: str
    replacement: str


@dataclass(frozen=True)
class TargetSpec:
    name: str
    package: str
    base_tests: list[str]
    candidate_root: str
    strong_id: str
    strong_path: str
    strong_src: str
    weak_id: str
    weak_path: str
    weak_src: str
    reason: str
    bugs: list[BugMutation]
    neutral: BugMutation


TARGET_SPECS: dict[str, TargetSpec] = {
    "search": TargetSpec(
        name="search",
        package="arch-search",
        base_tests=["invalid_json_and_references"],
        candidate_root="crates/search/tests",
        strong_id="search_constraints_strong",
        strong_path="crates/search/tests/al_search_constraints_strong.rs",
        strong_src=SEARCH_STRONG_RS,
        weak_id="search_constraints_weak",
        weak_path="crates/search/tests/al_search_constraints_weak.rs",
        weak_src=SEARCH_WEAK_RS,
        reason="fixed HEAD revision for arch-search hard constraint verification",
        bugs=[
            BugMutation(
                world_id="bug_search_ignores_forbidden_edges",
                provenance="Regression: Assignment::assess skips forbidden_edges check",
                rel_path=SEARCH_ASSIGNMENT_REL,
                needle="            if self.forbidden.contains(&(u, v)) {\n                return Ok(reject);\n            }",
                replacement="            if false && self.forbidden.contains(&(u, v)) {\n                return Ok(reject);\n            }",
            ),
            BugMutation(
                world_id="bug_search_ignores_acyclic_constraint",
                provenance="Regression: Assignment::assess skips acyclicity enforcement",
                rel_path=SEARCH_ASSIGNMENT_REL,
                needle="        if self.input.acyclic && !acyclic(&adjacency) {\n            return Ok(reject);\n        }",
                replacement="        if false && self.input.acyclic && !acyclic(&adjacency) {\n            return Ok(reject);\n        }",
            ),
        ],
        neutral=BugMutation(
            world_id="neutral_doc_comment",
            provenance="Unrelated rustdoc comment update in assignment.rs",
            rel_path=SEARCH_ASSIGNMENT_REL,
            needle="/// Lit une demande JSON stricte et renvoie le certificat de coût minimal.",
            replacement="/// Lit une demande JSON stricte et renvoie le certificat de coût minimal (neutral doc world).",
        ),
    ),
    "visual": TargetSpec(
        name="visual",
        package="arch-visual",
        base_tests=["invalid_shapes_and_inconsistent_facts_are_rejected"],
        candidate_root="crates/visual/tests",
        strong_id="visual_security_and_cap_strong",
        strong_path="crates/visual/tests/al_visual_security_and_cap_strong.rs",
        strong_src=VISUAL_STRONG_RS,
        weak_id="visual_security_and_cap_weak",
        weak_path="crates/visual/tests/al_visual_security_and_cap_weak.rs",
        weak_src=VISUAL_WEAK_RS,
        reason="fixed HEAD revision for arch-visual XSS escaping and overview bound verification",
        bugs=[
            BugMutation(
                world_id="bug_visual_svg_unescaped_xss",
                provenance="Regression: layout::escape drops '<' escaping and leaks raw SVG/HTML tags",
                rel_path=VISUAL_LAYOUT_REL,
                needle='        .replace(\'<\', "&lt;")',
                replacement='        .replace(\'<\', "<")',
            ),
            BugMutation(
                world_id="bug_visual_dense_cap_broken",
                provenance="Regression: visual overview cap raised from 24 to 40 modules",
                rel_path=VISUAL_LIB_REL,
                needle="const MODULES: usize = 24;",
                replacement="const MODULES: usize = 40;",
            ),
        ],
        neutral=BugMutation(
            world_id="neutral_doc_comment",
            provenance="Unrelated rustdoc comment update in visual/src/lib.rs",
            rel_path=VISUAL_LIB_REL,
            needle="/// Fournit l'architecture observée et le rapport, éventuellement comparatif.",
            replacement="/// Fournit l'architecture observée et le rapport, éventuellement comparatif (neutral doc world).",
        ),
    ),
    "capture": TargetSpec(
        name="capture",
        package="arch-capture",
        base_tests=["tests_are_hashed_and_excluded"],
        candidate_root="crates/capture/tests",
        strong_id="capture_cache_and_gaps_strong",
        strong_path="crates/capture/tests/al_capture_cache_and_gaps_strong.rs",
        strong_src=CAPTURE_STRONG_RS,
        weak_id="capture_cache_and_gaps_weak",
        weak_path="crates/capture/tests/al_capture_cache_and_gaps_weak.rs",
        weak_src=CAPTURE_WEAK_RS,
        reason="fixed HEAD revision for arch-capture feature invalidation and gap honesty verification",
        bugs=[
            BugMutation(
                world_id="bug_capture_cache_ignores_feature_change",
                provenance="Regression: CaptureCache reuses parsed AST even when Cargo features change",
                rel_path=CAPTURE_LIB_REL,
                needle="                .is_some_and(|(hash, features, _)| hash == &inv.files[file] && *features == f)",
                replacement="                .is_some_and(|(hash, _features, _)| hash == &inv.files[file])",
            ),
            BugMutation(
                world_id="bug_capture_drops_missing_module_gap",
                provenance="Regression: graph::Index::discover silently drops missing_or_ambiguous_module gap",
                rel_path=CAPTURE_GRAPH_REL,
                needle='                if found.len() != 1 {\n                    self.gap(&file, m.line, "missing_or_ambiguous_module");\n                    continue;\n                }',
                replacement="                if found.len() != 1 {\n                    continue;\n                }",
            ),
        ],
        neutral=BugMutation(
            world_id="neutral_doc_comment",
            provenance="Unrelated rustdoc comment update in capture/src/lib.rs",
            rel_path=CAPTURE_LIB_REL,
            needle="    /// La résolution globale est reconstruite pour chaque instantané.",
            replacement="    /// La résolution globale est reconstruite pour chaque instantané (neutral doc world).",
        ),
    ),
}

# Names of local files only: AssertLedger refuses to bind the manifest to HEAD when an excluded
# name leaves out a committed file.
COMMON_EXCLUDES = [
    ".agents",
    ".archtuner",
    ".assertledger",
    ".claude",
    ".cursor",
    ".git",
    ".venv",
    ".vscode",
    "__pycache__",
    "archtuner-report",
    "target",
    # Local Semctx state; the rest of .semctx is committed.
    "context-packs",
    "guard.json",
    "semctx.db",
    "semctx.db-shm",
    "semctx.db-wal",
    "verification-state.json",
    "working",
]

ENV_ALLOWLIST = [
    "APPDATA",
    "CARGO_HOME",
    "COMSPEC",
    "HOME",
    "INCLUDE",
    "LIB",
    "LIBPATH",
    "LOCALAPPDATA",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATH",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "RUSTUP_HOME",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
]


def git(*args: str, failure: str) -> str:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="backslashreplace",
    )
    if proc.returncode != 0:
        raise SystemExit(f"[assertledger-campaign] {failure}\n{proc.stderr.strip()}")
    return proc.stdout


def affects_campaign(path: str) -> bool:
    # AssertLedger skips an excluded name at any depth.
    return not set(path.rstrip("/").split("/")) & set(COMMON_EXCLUDES)


def require_committed_inputs() -> None:
    """Stop unless every file the campaign reads or snapshots is the one committed in HEAD."""
    failure = "refused: cannot compare the working tree with HEAD."
    # Ignored files count too: the snapshot does not follow .gitignore.
    status = git(
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignored=matching",
        failure=failure,
    )
    # `git status` is silent on assume-unchanged (lowercase tag) and skip-worktree (S) files.
    tracked = git("ls-files", "-v", "-z", failure=failure)
    entries = [entry for entry in status.split("\0") if entry]
    entries += [
        f"{entry[0]}  {entry[2:]}"
        for entry in tracked.split("\0")
        if entry and (entry[0].islower() or entry[0] == "S")
    ]
    dirty = [entry for entry in entries if affects_campaign(entry[3:])]
    if dirty:
        raise SystemExit(
            "[assertledger-campaign] refused: the campaign certifies HEAD, but these files are "
            "not known to match it (?? untracked, !! ignored, h/S hidden from git status). "
            "Commit or remove them:\n  " + "\n  ".join(dirty)
        )


def detect_target_from_git(base_ref: str) -> tuple[str, list[str]]:
    failure = (
        f"refused: cannot compare HEAD with --base {base_ref!r}. "
        "Fetch it, pass another --base, or choose an explicit --target."
    )
    base = git(
        "rev-parse", "--verify", "--end-of-options", f"{base_ref}^{{commit}}", failure=failure
    ).strip()
    # -z keeps non-ASCII paths unquoted; --no-renames also lists the crate a file moved out of.
    changed = git(
        "diff", "--name-only", "-z", "--no-renames", f"{base}...HEAD", failure=failure
    ).split("\0")

    unique = sorted({path for path in changed if path})
    if any(p.startswith("crates/capture/") for p in unique):
        return "capture", unique
    if any(p.startswith("crates/visual/") for p in unique):
        return "visual", unique
    return "search", unique


def apply_single_replacement(rel_path: str, needle: str, replacement: str, label: str) -> str:
    src = (REPO_ROOT / rel_path).read_text(encoding="utf-8")
    if needle not in src:
        raise RuntimeError(f"expected anchor for {label} not found in {rel_path}")
    return src.replace(needle, replacement, 1)


def build_request(spec: TargetSpec, mode: str) -> dict:
    head_sha = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=str(REPO_ROOT), text=True
    ).strip()
    head_tree = subprocess.check_output(
        ["git", "rev-parse", "HEAD^{tree}"], cwd=str(REPO_ROOT), text=True
    ).strip()
    ref_provenance = json.dumps(
        {
            "commit": head_sha,
            "format": "assertledger-git-regression/1",
            "objectFormat": "sha1",
            "projection": "SELECTED_TEST_REMOVED_FOR_CONTROLS",
            "reason": spec.reason,
            "role": "reference",
            "tree": head_tree,
        },
        separators=(",", ":"),
        sort_keys=True,
    )

    worlds = [
        {
            "id": "reference_fixed",
            "kind": "REFERENCE",
            "required": True,
            "weight": 0,
            "provenance": ref_provenance,
            "files": [],
        }
    ]

    weight_each = 1000 // len(spec.bugs)
    for bug in spec.bugs:
        mutated = apply_single_replacement(bug.rel_path, bug.needle, bug.replacement, bug.world_id)
        worlds.append(
            {
                "id": bug.world_id,
                "kind": "TARGET",
                "required": True,
                "weight": weight_each,
                "provenance": bug.provenance,
                "files": [{"path": bug.rel_path, "content": mutated}],
            }
        )

    neutral_src = apply_single_replacement(
        spec.neutral.rel_path, spec.neutral.needle, spec.neutral.replacement, spec.neutral.world_id
    )
    worlds.append(
        {
            "id": spec.neutral.world_id,
            "kind": "NEUTRAL",
            "required": True,
            "weight": 0,
            "provenance": spec.neutral.provenance,
            "files": [{"path": spec.neutral.rel_path, "content": neutral_src}],
        }
    )

    required_attempts = 1 if mode == "dev" else 2

    return {
        "schemaVersion": "6.0.0",
        "repository": {
            "root": str(REPO_ROOT),
            "exclude": COMMON_EXCLUDES,
            "includeDependencies": False,
            "git": "excluded",
            "snapshot": "repository",
            "include": [],
        },
        "adapter": {
            "kind": "cargo-test",
            "executable": "cargo",
            "baseTests": spec.base_tests,
            "package": spec.package,
            "extraArgs": [],
        },
        "isolation": {
            "kind": "trusted-local",
            "acknowledgedUnsafeExecution": True,
            "environmentAllowlist": ENV_ALLOWLIST,
        },
        "candidateRoots": [spec.candidate_root],
        "budgets": {
            "maximumCandidates": 4,
            "maximumWorlds": 6,
            "maximumExecutions": 48,
            "maximumRepositoryFiles": 25000,
            "maximumRepositoryBytes": 200_000_000,
            "maximumWorldOverlayBytes": 10_000_000,
            "maximumCandidateBytes": 1_000_000,
            "maximumTotalCandidateBytes": 4_000_000,
            "timeoutMsPerExecution": 180_000,
            "maximumOutputBytes": 4_194_304,
        },
        "policy": {
            "policyVersion": "1.0.0",
            "requiredAttempts": required_attempts,
            "minimumTargetWeightPermille": 1000,
            "maximumSelectedCandidates": 1,
            "acceptedTargetOutcomes": ["ASSERTION_FAILURE"],
        },
        "worlds": worlds,
        "candidates": [
            {
                "id": spec.strong_id,
                "files": [{"path": spec.strong_path, "content": spec.strong_src}],
            },
            {
                "id": spec.weak_id,
                "files": [{"path": spec.weak_path, "content": spec.weak_src}],
            },
        ],
    }


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run a diff-aware AssertLedger cryptographic verification campaign for archtuner."
    )
    parser.add_argument(
        "--target",
        choices=["auto", "search", "visual", "capture"],
        default="auto",
        help="Target crate campaign to run (default: auto-detect from git diff against --base).",
    )
    parser.add_argument(
        "--mode",
        choices=["dev", "release"],
        default="release",
        help="dev = requiredAttempts=1 (fast), release = requiredAttempts=2 (merge/pre-push).",
    )
    parser.add_argument(
        "--base",
        default="origin/main",
        help="Git base ref used by --target auto (default: origin/main).",
    )
    parser.add_argument(
        "--concurrency",
        type=int,
        default=int(os.environ.get("ASSERTLEDGER_CONCURRENCY", "4")),
        help="Parallel AssertLedger worker slots (default: 4).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    require_committed_inputs()

    if args.target == "auto":
        target_name, changed = detect_target_from_git(args.base)
        print(
            f"[assertledger-campaign] auto-selected target={target_name} "
            f"(base={args.base}, changed_files={len(changed)})",
            flush=True,
        )
    else:
        target_name = args.target
        print(f"[assertledger-campaign] explicit target={target_name}", flush=True)

    spec = TARGET_SPECS[target_name]
    al_dir = REPO_ROOT / ".assertledger"
    al_dir.mkdir(parents=True, exist_ok=True)
    req_path = al_dir / "campaign-request.json"
    manifest_path = al_dir / "last-manifest.json"
    report_path = al_dir / "report.html"

    req = build_request(spec, args.mode)
    req_path.write_text(json.dumps(req, indent=2) + "\n", encoding="utf-8")

    cmd = [
        "assertledger",
        "verify",
        str(req_path),
        "--allow-unsafe-execution",
        "--out",
        str(manifest_path),
        "--report-html",
        str(report_path),
        "--brief",
    ]
    print(
        f"Running ({spec.package}, mode={args.mode}, attempts={req['policy']['requiredAttempts']}): "
        f"{' '.join(cmd)}",
        flush=True,
    )
    env = os.environ.copy()
    env["ASSERTLEDGER_CONCURRENCY"] = str(max(1, args.concurrency))
    # A refused run writes nothing: never read back the result of an earlier one.
    for stale in (manifest_path, report_path):
        stale.unlink(missing_ok=True)
    started = time.monotonic()
    proc = subprocess.run(cmd, env=env, text=True, encoding="utf-8")
    elapsed = time.monotonic() - started
    if not manifest_path.is_file():
        sys.stderr.write(
            f"assertledger verify did not write {manifest_path} (rc={proc.returncode}, elapsed={elapsed:.1f}s)\n"
        )
        return proc.returncode or 1

    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    decision = data.get("decision", {})
    print(
        f"Manifest saved to {manifest_path} | target={target_name} | mode={args.mode} "
        f"| status={decision.get('status')} | selected={decision.get('selectedCandidateIds')} "
        f"| elapsed={elapsed:.1f}s | rc={proc.returncode}",
        flush=True,
    )
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
