use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const LEAF: &str = "pub struct A;\n";
const BACK_EDGE: &str = "pub struct A;\nuse crate::b::B;\n";
const FROM_A: &str = "use crate::a::A;\npub struct B;\n";

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=ArchTuner tests",
            "-c",
            "user.email=tests@example.invalid",
            "-c",
            "core.hooksPath=.git/hooks",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

fn repo(a: &str) -> (TempDir, String) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), "pub mod a; pub mod b;\n").unwrap();
    fs::write(root.join("src/a.rs"), a).unwrap();
    fs::write(root.join("src/b.rs"), FROM_A).unwrap();
    let base = commit(root, "base");
    (dir, base)
}

fn run(root: &Path, cmd: &str, base: &str, head: &str, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .arg(cmd)
        .arg("--root")
        .arg(root)
        .args(["--base", base, "--head", head])
        .args(flags)
        .output()
        .unwrap()
}

fn report(output: Output, code: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout {} stderr {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn diff(root: &Path, base: &str, head: &str) -> Value {
    report(run(root, "diff", base, head, &["--json"]), 0)
}

#[test]
fn new_cycle_is_reported_from_commits_and_preserves_a_dirty_checkout() {
    let (dir, base) = repo(LEAF);
    let root = dir.path();
    fs::write(root.join("src/a.rs"), BACK_EDGE).unwrap();
    let head = commit(root, "introduce a cycle");
    fs::write(root.join("src/a.rs"), LEAF).unwrap();
    git(root, &["add", "src/a.rs"]);
    fs::write(root.join("src/a.rs"), "not committed").unwrap();
    let before = git(root, &["status", "--porcelain"]);

    let out = tempdir().unwrap();
    let dest = out.path().join("comparison");
    let flags = ["--json", "--out", dest.to_str().unwrap()];
    let v = report(run(root, "diff", &base, "HEAD", &flags), 0);
    assert_eq!(v["head"]["commit"], head);
    assert_eq!(v["base"]["commit"], base);
    assert_eq!(v["status"], "regression");
    assert_eq!(v["cycles"]["added"], json!([["src/a.rs", "src/b.rs"]]));
    assert_eq!(v["score"]["comparable"], true);
    assert!(v["score"]["delta_bp"].as_i64().unwrap() > 0);
    let saved: Value =
        serde_json::from_slice(&fs::read(dest.join("comparison.json")).unwrap()).unwrap();
    assert_eq!(saved, v);
    let html = fs::read_to_string(dest.join("architecture.html")).unwrap();
    assert!(html.contains("Régression détectée"));
    let data = html
        .split_once(r#"<script id="facts" type="application/json">"#)
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let page: Value = serde_json::from_str(data).unwrap();
    assert_eq!(page["review"], v);
    assert_eq!(
        v["cycles"]["witnesses"][0],
        json!([
        {"from":"src/a.rs","to":"src/b.rs","file":"src/a.rs","line":2},
        {"from":"src/b.rs","to":"src/a.rs","file":"src/b.rs","line":1}])
    );
    let md = fs::read_to_string(dest.join("summary.md")).unwrap();
    assert!(md.contains("src/a.rs") && md.contains("src/b.rs"));
    let stdout = run(root, "diff", &base, &head, &["--markdown"]);
    assert!(stdout.status.success());
    assert_eq!(String::from_utf8(stdout.stdout).unwrap().trim(), md.trim());
    fs::write(dest.join("summary.md"), "keep this file").unwrap();
    assert!(!run(root, "diff", &base, &head, &flags).status.success());
    assert_eq!(
        fs::read_to_string(dest.join("summary.md")).unwrap(),
        "keep this file"
    );
    let gated = run(
        root,
        "diff",
        &base,
        &head,
        &["--fail-on-regression", "--json"],
    );
    assert_eq!(report(gated, 1)["status"], "regression");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["status", "--porcelain"]), before);
    assert_eq!(git(root, &["show", ":src/a.rs"]), LEAF.trim());
    assert_eq!(
        fs::read_to_string(root.join("src/a.rs")).unwrap(),
        "not committed"
    );
}

#[test]
fn existing_cycle_growth_and_actual_removal_are_distinct() {
    let (dir, base) = repo(BACK_EDGE);
    let r = dir.path();
    fs::write(r.join("src/a.rs"), format!("{BACK_EDGE}// unrelated\n")).unwrap();
    let same = commit(r, "leave cycle unchanged");
    let flags = ["--json", "--fail-on-regression"];
    let v = report(run(r, "diff", &base, &same, &flags), 0);
    assert_eq!(v["status"], "clear");
    assert_eq!(v["cycles"]["unchanged"], json!([["src/a.rs", "src/b.rs"]]));
    assert_eq!(v["doubts"], json!([]));
    let existing = json!([
        {"from":"src/a.rs","to":"src/b.rs","file":"src/a.rs","line":2},
        {"from":"src/b.rs","to":"src/a.rs","file":"src/b.rs","line":1}
    ]);
    assert_eq!(v["cycles"]["evidence"]["head"][0]["path"], existing);
    assert_eq!(v["cycles"]["evidence"]["base"][0]["path"], existing);
    assert_eq!(v["score"]["delta_bp"], 0);

    fs::write(r.join("src/lib.rs"), "pub mod a; pub mod b; pub mod c;").unwrap();
    fs::write(r.join("src/b.rs"), format!("{FROM_A}use crate::c::C;")).unwrap();
    fs::write(r.join("src/c.rs"), "use crate::a::A; pub struct C;").unwrap();
    let grown = commit(r, "expand the component");
    let v = diff(r, &same, &grown);
    assert_eq!(v["status"], "regression");
    assert_eq!(
        v["cycles"]["evidence"]["head"][0]["path"],
        json!([
            {"from":"src/b.rs","to":"src/c.rs","file":"src/b.rs","line":3},
            {"from":"src/c.rs","to":"src/a.rs","file":"src/c.rs","line":1},
            {"from":"src/a.rs","to":"src/b.rs","file":"src/a.rs","line":2}
        ])
    );
    assert_eq!(v["cycles"]["grown"].as_array().unwrap().len(), 1);
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["cycles"]["removed"], json!([]));

    fs::write(r.join("src/a.rs"), LEAF).unwrap();
    let fixed = commit(r, "break the cycle");
    let v = diff(r, &grown, &fixed);
    assert_eq!(v["status"], "clear");
    assert_eq!(v["cycles"]["evidence"]["base"][0]["path"], existing);
    assert_eq!(v["cycles"]["evidence"]["head"], json!([]));
    assert_eq!(
        v["cycles"]["removed"],
        json!([["src/a.rs", "src/b.rs", "src/c.rs"]])
    );
    assert!(v["score"]["delta_bp"].as_i64().unwrap() < 0);
}

#[test]
fn rename_preserves_the_component_identity() {
    let (dir, base) = repo(BACK_EDGE);
    let r = dir.path();
    fs::rename(r.join("src/a.rs"), r.join("src/alpha.rs")).unwrap();
    fs::write(r.join("src/lib.rs"), "pub mod alpha; pub mod b;").unwrap();
    fs::write(r.join("src/b.rs"), FROM_A.replace("::a::", "::alpha::")).unwrap();
    let renamed = commit(r, "rename a");
    let v = diff(r, &base, &renamed);
    assert_eq!(v["status"], "clear");
    assert!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["status"] == "R"
                && f["path"] == "src/alpha.rs"
                && f["previous"] == "src/a.rs")
    );
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["cycles"]["removed"], json!([]));
    assert_eq!(v["cycles"]["unchanged"].as_array().unwrap().len(), 1);
}

#[test]
fn losing_import_coverage_never_claims_a_fix() {
    let (dir, base) = repo(BACK_EDGE);
    let r = dir.path();
    fs::write(r.join("src/a.rs"), "pub struct A; use crate::missing::B;").unwrap();
    let head = commit(r, "lose a dependency");
    let flags = ["--fail-on-regression", "--json"];
    let v = report(run(r, "diff", &base, &head, &flags), 1);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["removed"], json!([]));
    assert_eq!(v["cycles"]["uncertain"].as_array().unwrap().len(), 1);
    assert_eq!(v["imports"]["added"].as_array().unwrap().len(), 1);
    assert_eq!(v["doubts"], json!([]));
    assert_eq!(v["score"]["comparable"], false);
    assert_eq!(v["score"].get("delta_bp"), Some(&Value::Null));
}

#[test]
fn different_policies_or_profiles_suppress_score_delta() {
    let (dir, base) = repo(LEAF);
    let r = dir.path();
    fs::create_dir(r.join(".archtuner")).unwrap();
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/default-policy.json")).unwrap();
    policy["metrics"][0]["bad"] = json!(4000);
    fs::write(r.join(".archtuner/policy.json"), policy.to_string()).unwrap();
    let changed = commit(r, "change cycle penalty");
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    let portable = commit(r, "switch capture profiles");
    for (before, after) in [(&base, &changed), (&changed, &portable)] {
        let v = diff(r, before, after);
        assert_eq!(v["score"]["comparable"], false);
        assert_eq!(v["score"].get("delta_bp"), Some(&Value::Null));
    }
}

#[test]
fn pr_uses_the_common_ancestor_and_diff_compares_the_requested_tips() {
    let (dir, base) = repo(LEAF);
    let r = dir.path();
    fs::write(r.join("src/a.rs"), BACK_EDGE).unwrap();
    let target = commit(r, "cycle on target");
    git(r, &["switch", "-qc", "topic", &base]);
    fs::write(r.join("src/a.rs"), format!("{BACK_EDGE}// topic\n")).unwrap();
    let topic = commit(r, "cycle on topic");
    let direct = diff(r, "main", "topic");
    assert_eq!(direct["base"]["commit"], target);
    assert_eq!(direct["status"], "clear");
    let pr = report(run(r, "pr", "main", "topic", &["--json"]), 0);
    assert_eq!(pr["base"]["commit"], base);
    assert_eq!(pr["head"]["commit"], topic);
    assert_eq!(pr["status"], "regression");
    assert_eq!(pr["cycles"]["added"], json!([["src/a.rs", "src/b.rs"]]));
    assert_eq!(pr["cycles"]["witnesses"][0][0]["file"], "src/a.rs");
    assert_eq!(pr["cycles"]["witnesses"][0][0]["line"], 2);
}

#[test]
fn newly_visible_cycle_is_not_proven_new() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join("a.ts"), "import '@/b';\n").unwrap();
    fs::write(r.join("b.ts"), "import './a';\n").unwrap();
    let old = commit(r, "opaque alias");
    fs::write(r.join("a.ts"), "import './b';\n").unwrap();
    let new = commit(r, "make existing link visible");
    let v = diff(r, &old, &new);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["cycles"]["newly_observed"], json!([["a.ts", "b.ts"]]));
}

#[test]
fn a_new_cycle_is_a_regression_despite_a_known_external_import() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join("a.ts"), "import 'react';\n").unwrap();
    fs::write(r.join("b.ts"), "import './a';\n").unwrap();
    let base = commit(r, "external import");
    let scans = tempdir().unwrap();
    let before = scans.path().join("before");
    let after = scans.path().join("after");
    export(r, &before);
    fs::write(r.join("a.ts"), "\nimport 'react';\nimport './b';\n").unwrap();
    let head = commit(r, "close a cycle");
    export(r, &after);
    for v in [
        diff(r, &base, &head),
        report(run(r, "pr", &base, &head, &["--json"]), 0),
        archived(&before, &after),
    ] {
        assert_eq!(v["status"], "regression");
        assert_eq!(v["cycles"]["added"], json!([["a.ts", "b.ts"]]));
        assert_eq!(v["cycles"]["newly_observed"], json!([]));
        assert_eq!(v["edges"]["newly_observed"], json!([]));
    }
}

#[test]
fn a_rust_file_with_an_unresolved_import_stays_uncertain() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    let opaque = "pub struct A;\nuse crate::missing::M;\n";
    fs::write(r.join("src/a.rs"), opaque).unwrap();
    let base = commit(r, "unresolved import");
    fs::write(r.join("src/a.rs"), format!("{opaque}use crate::b::B;\n")).unwrap();
    let head = commit(r, "close a cycle");
    let v = diff(r, &base, &head);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["cycles"]["newly_observed"].as_array().unwrap().len(), 1);
}

#[test]
fn a_replaced_opaque_import_keeps_the_verdict_open() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join("a.ts"), "import '@/b';\n").unwrap();
    fs::write(r.join("b.ts"), "import './a';\n").unwrap();
    let base = commit(r, "opaque alias");
    // The number of unresolved imports is the same on both sides.
    fs::write(r.join("a.ts"), "import './b';\nimport 'react';\n").unwrap();
    let head = commit(r, "reveal the alias and use a package");
    // The source is the same, only the settings make the link visible.
    fs::write(r.join("a.ts"), "import '@/b';\n").unwrap();
    fs::write(
        r.join("tsconfig.json"),
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["./*"]}}}"#,
    )
    .unwrap();
    let configured = commit(r, "configure the alias");
    for new in [&head, &configured] {
        let v = diff(r, &base, new);
        assert_eq!(v["status"], "indeterminate");
        assert_eq!(v["cycles"]["added"], json!([]));
        assert_eq!(v["cycles"]["newly_observed"], json!([["a.ts", "b.ts"]]));
    }
}

#[test]
fn newly_visible_link_cannot_hide_growth_through_added_files() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join("a.ts"), "import './b';\nimport '@/c';\n").unwrap();
    fs::write(r.join("b.ts"), "import './a';\n").unwrap();
    fs::write(r.join("c.ts"), "import './a';\n").unwrap();
    let base = commit(r, "existing cycle and opaque alias");
    let scans = tempdir().unwrap();
    let before = scans.path().join("before");
    let after = scans.path().join("after");
    export(r, &before);

    fs::write(r.join("a.ts"), "import './b';\nimport './c';\n").unwrap();
    let visible = commit(r, "only reveal the alias");
    let v = diff(r, &base, &visible);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["grown"], json!([]));
    assert_eq!(
        v["cycles"]["newly_observed"],
        json!([["a.ts", "b.ts", "c.ts"]])
    );

    fs::write(r.join("b.ts"), "import './a';\nimport './d';\n").unwrap();
    fs::write(r.join("d.ts"), "// new\nimport './e';\n").unwrap();
    fs::write(r.join("e.ts"), "import './b';\n\nimport './d';\n").unwrap();
    let head = commit(r, "expand via a new subcycle");
    export(r, &after);
    for v in [
        diff(r, &base, &head),
        report(
            run(r, "pr", &base, &head, &["--json", "--fail-on-regression"]),
            1,
        ),
        archived(&before, &after),
    ] {
        assert_eq!(v["status"], "regression");
        assert_eq!(
            v["cycles"]["grown"],
            json!([["a.ts", "b.ts", "c.ts", "d.ts", "e.ts"]])
        );
        assert_eq!(v["cycles"]["newly_observed"], json!([]));
        assert_eq!(
            v["edges"]["newly_observed"],
            json!([
                {"from":"a.ts","to":"c.ts","file":"a.ts","line":2}
            ])
        );
        let path = json!([
            {"from":"d.ts","to":"e.ts","file":"d.ts","line":2},
            {"from":"e.ts","to":"d.ts","file":"e.ts","line":3}
        ]);
        assert_eq!(v["cycles"]["witnesses"][0], path);
        assert_eq!(v["cycles"]["evidence"]["head"][0]["path"], path);
        assert_eq!(v["score"]["comparable"], false);
        assert_eq!(v["score"].get("delta_bp"), Some(&Value::Null));
    }
}

#[test]
fn portable_diagnostic_tracks_the_new_specifier_without_exposing_it() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join("a.ts"), "import '@/old';\n").unwrap();
    let old = commit(r, "unknown alias");
    fs::write(r.join("a.ts"), "import '@/new';\nimport '@/old';\n").unwrap();
    let new = commit(r, "insert a second alias");
    let v = diff(r, &old, &new);
    assert_eq!(v["imports"]["added"].as_array().unwrap().len(), 1);
    assert_eq!(v["imports"]["added"][0]["line"], 1);
    assert!(!v.to_string().contains("@/new"));
}

#[test]
fn removed_edge_keeps_the_original_file_and_line_across_a_rename() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    let common = "pub struct A;\n// retained module contents across the move\n// stable text for Git rename detection\n";
    fs::write(r.join("src/a.rs"), format!("{common}use crate::b::B;\n")).unwrap();
    let old = commit(r, "cycle");
    fs::rename(r.join("src/a.rs"), r.join("src/alpha.rs")).unwrap();
    fs::write(r.join("src/alpha.rs"), common).unwrap();
    fs::write(r.join("src/lib.rs"), "pub mod alpha; pub mod b;").unwrap();
    fs::write(r.join("src/b.rs"), FROM_A.replace("::a::", "::alpha::")).unwrap();
    let new = commit(r, "break and rename");
    let v = diff(r, &old, &new);
    assert_eq!(v["edges"]["removed"][0]["file"], "src/a.rs");
    assert_eq!(
        v["cycles"]["evidence"]["base"][0]["path"][0]["file"],
        "src/a.rs"
    );
    assert_eq!(v["cycles"]["evidence"]["base"][0]["path"][0]["line"], 4);
    assert_eq!(v["edges"]["removed"][0]["line"], 4);
    assert_eq!(v["cycles"]["removed"], json!([["src/a.rs", "src/b.rs"]]));
}

#[test]
fn saved_scans_agree_with_commits_and_reject_mixed_files() {
    let (dir, old) = repo(LEAF);
    let r = dir.path();
    let output = tempdir().unwrap();
    let a = output.path().join("before");
    let b = output.path().join("after");
    let scan = |dest: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .arg("scan")
            .arg(r)
            .arg("--out")
            .arg(dest)
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    scan(&a);
    fs::write(r.join("src/a.rs"), BACK_EDGE).unwrap();
    let new = commit(r, "add cycle");
    scan(&b);
    let saved = || {
        Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .args(["diff", "--before"])
            .arg(&a)
            .arg("--after")
            .arg(&b)
            .arg("--json")
            .output()
            .unwrap()
    };
    let v = report(saved(), 0);
    assert_eq!(v["status"], "regression");
    assert_eq!(v["cycles"], diff(r, &old, &new)["cycles"]);
    assert_eq!(v["cycles"]["witnesses"][0][0]["file"], "src/a.rs");
    assert_eq!(v["cycles"]["witnesses"][0][0]["line"], 2);
    fs::copy(a.join("coverage.json"), b.join("coverage.json")).unwrap();
    let bad = saved();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("inconsistent scan"));
}

#[test]
fn new_hard_rule_violation_does_not_need_a_cycle() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::create_dir(r.join(".archtuner")).unwrap();
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/default-policy.json")).unwrap();
    policy["rules"] = json!([{"id":"layer","scope":"app","phase":"invariant","kind":"forbid_edge",
        "parameters":{"from":"a","to":"b","edge_kind":"import"},"reason":"layers"}]);
    fs::write(r.join(".archtuner/policy.json"), policy.to_string()).unwrap();
    let old = commit(r, "fix policy");
    fs::write(r.join("src/a.rs"), BACK_EDGE).unwrap();
    fs::write(r.join("src/b.rs"), "pub struct B;").unwrap();
    let new = commit(r, "reverse dependency");
    let v = report(
        run(r, "pr", &old, &new, &["--json", "--fail-on-regression"]),
        1,
    );
    assert_eq!(v["status"], "regression");
    assert_eq!(v["head"]["cycle_modules"], 0);
    assert_eq!(v["new_rule_failures"], json!(["layer"]));
}

#[test]
fn comparison_keeps_newly_unresolved_qualified_paths_uncertain() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::write(
        r.join("src/a.rs"),
        "pub struct A; pub fn run(_: crate::b::B){}",
    )
    .unwrap();
    let old = commit(r, "qualified dependency");
    fs::write(
        r.join("src/a.rs"),
        "pub struct A; pub fn run(_: crate::b::Missing){}",
    )
    .unwrap();
    let new = commit(r, "missing symbol");
    let v = diff(r, &old, &new);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["removed"], json!([]));
    assert_eq!(v["cycles"]["uncertain"].as_array().unwrap().len(), 1);
    assert_eq!(v["score"]["delta_bp"], Value::Null);
}

#[test]
fn profile_mismatch_alone_suppresses_the_score() {
    let (dir, _) = repo(LEAF);
    let temp = tempdir().unwrap();
    let before = temp.path().join("before");
    let after = temp.path().join("after");
    for path in [&before, &after] {
        let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .arg("scan")
            .arg(dir.path())
            .arg("--out")
            .arg(path)
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    // Simulate another complete extractor profile with byte-identical inputs,
    // policy, engine and graph. Keep the archived scan internally consistent.
    let load =
        |name: &str| serde_json::from_slice::<Value>(&fs::read(after.join(name)).unwrap()).unwrap();
    let mut summary = load("summary.json");
    let mut coverage = load("coverage.json");
    let graph = load("module-graph.json");
    summary.as_object_mut().unwrap().remove("scan_id");
    summary["profile"] = json!("other-rust-profile");
    coverage["profile"] = summary["profile"].clone();
    summary["scan_id"] = json!(arch_engine::hash("scan", &(&graph, &coverage, &summary)));
    arch_engine::save(&after.join("summary.json"), &summary).unwrap();
    arch_engine::save(&after.join("coverage.json"), &coverage).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .args(["diff", "--before"])
        .arg(&before)
        .arg("--after")
        .arg(&after)
        .arg("--json")
        .output()
        .unwrap();
    let v = report(out, 0);
    assert_eq!(v["score"]["delta_bp"], Value::Null);
    assert_eq!(v["score"]["reasons"], json!(["different capture profiles"]));
    assert_eq!(v["status"], "indeterminate");
}

#[test]
fn github_pr_compares_the_returned_ancestor_end_to_end() {
    let (dir, ancestor) = repo(LEAF);
    let r = dir.path();
    fs::write(r.join("src/a.rs"), BACK_EDGE).unwrap();
    let target = commit(r, "cycle already on target");
    git(r, &["switch", "-qc", "feature", &ancestor]);
    fs::write(
        r.join("src/a.rs"),
        format!("// proposed change\n{BACK_EDGE}"),
    )
    .unwrap();
    let head = commit(r, "independent introduction on feature");
    // The local repository already contains all three objects. Put a tiny
    // recorder beside the copied CLI so neither gh nor a network is needed.
    let bin = tempdir().unwrap();
    let suffix = std::env::consts::EXE_SUFFIX;
    let cli = bin.path().join(format!("archtuner{suffix}"));
    fs::copy(env!("CARGO_BIN_EXE_archtuner"), &cli).unwrap();
    let source = bin.path().join("recorder.rs");
    fs::write(&source,r#"
        use std::{env,fs::OpenOptions,io::Write};
        fn main(){
            let args=env::args().skip(1).collect::<Vec<_>>();
            let mut log=OpenOptions::new().create(true).append(true).open(env::var_os("TRACE").unwrap()).unwrap();
            writeln!(log,"{}",args.join(" ")).unwrap();
            if args.iter().any(|s|s.contains("/pulls/")){
                println!("{}\t{}",env::var("TARGET_SHA").unwrap(),env::var("HEAD_SHA").unwrap());
            } else {
                println!("{}",env::var("ANCESTOR_SHA").unwrap());
            }
        }
    "#).unwrap();
    let build = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(bin.path().join(format!("gh{suffix}")))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let trace = bin.path().join("requests.txt");
    let out = Command::new(cli)
        .env("PATH", path)
        .env("TRACE", &trace)
        .env("TARGET_SHA", &target)
        .env("HEAD_SHA", &head)
        .env("ANCESTOR_SHA", &ancestor)
        .args(["pr", "42", "--repo", "org/demo", "--json", "--root"])
        .arg(r)
        .output()
        .unwrap();
    let v = report(out, 0);
    assert_eq!(
        fs::read_to_string(trace).unwrap(),
        format!(
            "api --hostname github.com --method GET repos/org/demo/pulls/42 --jq [.base.sha,.head.sha] | @tsv\napi --hostname github.com --method GET repos/org/demo/compare/{target}...{head}?per_page=1 --jq .merge_base_commit.sha\n"
        )
    );
    assert_eq!(v["base"]["commit"], ancestor);
    assert_eq!(v["head"]["commit"], head);
    assert_eq!(v["pull_request"]["target"], target);
    assert_eq!(v["status"], "regression");
    assert_eq!(
        v["cycles"]["witnesses"][0],
        json!([
            {"from":"src/a.rs","to":"src/b.rs","file":"src/a.rs","line":3},
            {"from":"src/b.rs","to":"src/a.rs","file":"src/b.rs","line":1}
        ])
    );
}

fn export(root: &Path, dir: &Path) {
    let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .arg("scan")
        .arg(root)
        .arg("--out")
        .arg(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn archived(before: &Path, after: &Path) -> Value {
    report(
        Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .args(["diff", "--before"])
            .arg(before)
            .arg("--after")
            .arg(after)
            .arg("--json")
            .output()
            .unwrap(),
        0,
    )
}

#[test]
fn archived_move_preserves_cycle_identity_and_original_lines() {
    let (dir, _) = repo(BACK_EDGE);
    let r = dir.path();
    let out = tempdir().unwrap();
    let (a, b) = (out.path().join("a"), out.path().join("b"));
    export(r, &a);
    fs::rename(r.join("src/a.rs"), r.join("src/alpha.rs")).unwrap();
    fs::write(r.join("src/lib.rs"), "pub mod alpha; pub mod b;").unwrap();
    fs::write(r.join("src/b.rs"), FROM_A.replace("::a::", "::alpha::")).unwrap();
    export(r, &b);
    let v = archived(&a, &b);
    assert_eq!(v["status"], "clear");
    assert_eq!(
        v["cycles"]["unchanged"],
        json!([["src/alpha.rs", "src/b.rs"]])
    );
    assert_eq!(v["cycles"]["removed"], json!([]));
    assert_eq!(v["cycles"]["added"], json!([]));
    assert!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["status"] == "R"
                && f["previous"] == "src/a.rs"
                && f["path"] == "src/alpha.rs")
    );
    for (side, path) in [("base", "src/a.rs"), ("head", "src/alpha.rs")] {
        let edge = &v["cycles"]["evidence"][side][0]["path"][0];
        assert_eq!(edge["file"], path);
        assert_eq!(edge["line"], 2);
    }
}

#[test]
fn truncated_diagnostics_do_not_establish_a_fix() {
    let (dir, _) = repo(BACK_EDGE);
    let r = dir.path();
    let out = tempdir().unwrap();
    let (a, b) = (out.path().join("a"), out.path().join("b"));
    export(r, &a);
    fs::write(r.join("src/a.rs"), LEAF).unwrap();
    export(r, &b);
    // Exercise a bounded diagnostics provider with a complete named-import
    // inventory. Missing qualified paths can be hidden beyond the cutoff.
    let load =
        |name: &str| serde_json::from_slice::<Value>(&fs::read(b.join(name)).unwrap()).unwrap();
    let mut summary = load("summary.json");
    let coverage = load("coverage.json");
    assert_eq!(coverage["imports_complete"], true);
    let mut graph = load("module-graph.json");
    graph["unresolved"]["truncated"] = json!(true);
    summary.as_object_mut().unwrap().remove("scan_id");
    summary["scan_id"] = json!(arch_engine::hash("scan", &(&graph, &coverage, &summary)));
    arch_engine::save(&b.join("summary.json"), &summary).unwrap();
    arch_engine::save(&b.join("module-graph.json"), &graph).unwrap();
    let v = archived(&a, &b);
    assert_eq!(v["cycles"]["removed"], json!([]));
    assert_eq!(v["edges"]["removed"], json!([]));
    assert_eq!(v["cycles"]["uncertain"].as_array().unwrap().len(), 1);
    assert_eq!(v["edges"]["uncertain"][0]["file"], "src/a.rs");
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["score"]["delta_bp"], Value::Null);
}

#[test]
fn incompatible_flags_and_missing_revisions_are_errors() {
    let (dir, base) = repo(LEAF);
    let r = dir.path();
    for output in [
        run(r, "diff", &base, "unknown-ref", &["--json"]),
        run(r, "diff", &base, "HEAD", &["--json", "--markdown"]),
        run(r, "pr", "unknown-ref", "HEAD", &["--json"]),
    ] {
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }
}

fn stage_git_symlink(root: &Path, path: &str, target: &str) {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .current_dir(root)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(target.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let oid = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    git(
        root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{oid},{path}"),
        ],
    );
}

#[test]
fn pr_and_diff_tolerate_non_source_git_symlinks_without_following_them() {
    let dir = tempdir().unwrap();
    let r = dir.path();
    git(r, &["init", "--template=", "-q", "-b", "main"]);
    fs::create_dir_all(r.join("packages/core/src")).unwrap();
    fs::create_dir_all(r.join("packages/service/src")).unwrap();
    fs::write(
        r.join("package.json"),
        r#"{"name":"acme","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        r.join("packages/core/package.json"),
        r#"{"name":"@acme/core","exports":{".":"./src/index.ts"}}"#,
    )
    .unwrap();
    fs::write(
        r.join("packages/service/package.json"),
        r#"{"name":"@acme/service","exports":{".":"./src/index.ts"}}"#,
    )
    .unwrap();
    fs::write(
        r.join("packages/core/src/index.ts"),
        "export const core = 1;\n",
    )
    .unwrap();
    fs::write(
        r.join("packages/service/src/index.ts"),
        "import { core } from '@acme/core';\nexport const service = core;\n",
    )
    .unwrap();
    git(r, &["add", "-A"]);
    stage_git_symlink(r, ".claude/rules", "../outside-untrusted");
    stage_git_symlink(r, ".claude/skills", "../outside-skills");
    git(r, &["commit", "-qm", "base with non-source symlinks"]);
    let base = git(r, &["rev-parse", "HEAD"]);

    git(r, &["switch", "-qc", "topic", &base]);
    fs::write(
        r.join("packages/core/src/index.ts"),
        "import { service } from '@acme/service';\nexport const core = service;\n",
    )
    .unwrap();
    git(r, &["add", "packages/core/src/index.ts"]);
    git(r, &["commit", "-qm", "introduce cross-package cycle"]);

    let pr = report(run(r, "pr", "main", "topic", &["--json"]), 0);
    assert_eq!(pr["status"], "regression");
    assert_eq!(
        pr["cycles"]["added"],
        json!([[
            "packages/core/src/index.ts",
            "packages/service/src/index.ts"
        ]])
    );
    assert!(
        pr["head"]["limitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "skipped_non_source_symlinks")
    );
    assert!(!pr.to_string().contains("outside-untrusted"));

    let direct = diff(r, "main", "topic");
    assert_eq!(direct["status"], "regression");
    assert_eq!(direct["cycles"]["added"], pr["cycles"]["added"]);
}

#[test]
fn revisions_follow_referenced_configs_like_a_working_directory_scan() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    for part in ["config/shared", "src/one", "src/two", "data"] {
        fs::create_dir_all(root.join(part)).unwrap();
    }
    let paths = |dir: &str| {
        format!(r#"{{"compilerOptions":{{"paths":{{"@lib/*":["../../src/{dir}/*"]}}}}}}"#)
    };
    for (path, text) in [
        ("tsconfig.json", r#"{"extends":"./config/base.json"}"#),
        ("config/base.json", r#"{"extends":"./shared/defaults"}"#),
        ("src/one/a.ts", "export const a = 1;\n"),
        ("src/two/a.ts", "export const a = 2;\n"),
        (
            "src/main.ts",
            "import { a } from '@lib/a';\nexport const b = a;\n",
        ),
    ] {
        fs::write(root.join(path), text).unwrap();
    }
    let defaults = root.join("config/shared/defaults.json");
    fs::write(&defaults, paths("one")).unwrap();
    // JSON that no config references must stay out, even above the per-file limit.
    fs::write(root.join("data/large.json"), " ".repeat(5 * 1024 * 1024)).unwrap();
    let base = commit(root, "base");
    fs::write(&defaults, paths("two")).unwrap();
    let head = commit(root, "only the inherited config changes");

    let v = diff(root, &base, &head);
    let scan = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .args(["scan", root.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let scan = report(scan, 0);
    assert_eq!(scan["edges"], 1);
    for field in ["edges", "unresolved_imports", "source_id"] {
        assert_eq!(v["head"][field], scan[field], "{field}");
    }
    assert_eq!(v["base"]["unresolved_imports"], 0);
    let targets = |kind: &str| {
        v["edges"][kind]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["from"].clone(), e["to"].clone()))
            .collect::<Vec<_>>()
    };
    // The portable profile is advisory, so a vanished link is never a confirmed removal.
    assert_eq!(
        targets("uncertain"),
        [(json!("src/main.ts"), json!("src/one/a.ts"))]
    );
    assert_eq!(
        targets("added"),
        [(json!("src/main.ts"), json!("src/two/a.ts"))]
    );
}

type Files<'a> = [(&'a str, &'a str)];

/// Compare two TypeScript trees with `diff` and `pr`, then from saved scans.
/// In `head`, an empty text deletes the file.
fn web(base: &Files, head: &Files) -> [Value; 3] {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    let write = |files: &Files| {
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            if text.is_empty() {
                fs::remove_file(path).unwrap();
            } else {
                fs::write(path, text).unwrap();
            }
        }
    };
    let scans = tempdir().unwrap();
    let (before, after) = (scans.path().join("before"), scans.path().join("after"));
    write(base);
    let old = commit(root, "base");
    export(root, &before);
    write(head);
    let new = commit(root, "head");
    export(root, &after);
    let v = diff(root, &old, &new);
    let pr = report(run(root, "pr", &old, &new, &["--json"]), 0);
    [v, pr, archived(&before, &after)]
}

/// Each doubt as `reason file:line`.
fn doubts(v: &Value) -> Vec<String> {
    let list = v["doubts"].as_array().expect("a list of doubts");
    list.iter()
        .map(|d| {
            let file = d["file"].as_str().unwrap_or("-");
            format!("{} {file}:{}", d["reason"].as_str().unwrap(), d["line"])
        })
        .collect()
}

#[track_caller]
fn verdict(base: &Files, head: &Files, status: &str, expected: &[&str]) -> [Value; 3] {
    let all = web(base, head);
    for (v, way) in all.iter().zip(["diff", "pr", "saved scans"]) {
        assert_eq!(v["status"], status, "{way}: {:?}", v["doubts"]);
        assert_eq!(doubts(v), expected, "{way}");
        assert_eq!(v["score"]["comparable"], false);
        assert_eq!(v["base"]["imports_complete"], false);
        assert_eq!(v["head"]["imports_complete"], false);
    }
    all
}

/// Loads any plugin: its import can lead to every file.
const OPEN: (&str, &str) = (
    "open.ts",
    "export type Load = () => void;\nexport const load = (n: string) => import(`./plugins/${n}`);\n",
);
const EMPTY: &str = "export {};\n";
const REACHES: &str = "new_link_reaches_open_import open.ts:2";

#[test]
fn a_change_away_from_open_imports_is_clear() {
    let base = [OPEN, ("a.ts", EMPTY), ("b.ts", EMPTY)];
    verdict(&base, &[("a.ts", "import './b';\n")], "clear", &[]);
    // Packages, built-in modules, styles, a new file and an unrelated loader.
    let base = [
        ("package.json", r#"{"dependencies":{"zod":"^3.22.0"}}"#),
        OPEN,
        ("main.ts", "import './open';\nimport './page';\n"),
        ("page.ts", EMPTY),
        ("format.ts", EMPTY),
    ];
    let price = "import 'node:util';\nimport 'zod';\nimport './price.css';\nimport './format';\n";
    let head = [("price.ts", price), ("page.ts", "import './price';\n")];
    let all = verdict(&base, &head, "clear", &[]);
    assert_eq!(all[0]["imports"]["added"].as_array().unwrap().len(), 3);
    // The body changes and a line moves, next to an absent file.
    let base = [
        ("api.ts", "import { client } from './generated/client';\n"),
        ("view.ts", "import './api';\n"),
    ];
    let head = [(
        "api.ts",
        "// Retries.\nimport { client } from './generated/client';\nclient();\n",
    )];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn a_new_link_toward_an_open_import_names_it() {
    let base = [
        OPEN,
        ("host.ts", "import './open';\n"),
        ("api.ts", "import './host';\n"),
        ("plugins/audit.ts", EMPTY),
    ];
    for target in ["../api", "../open"] {
        let text = format!("import '{target}';\n");
        let head = [("plugins/audit.ts", text.as_str())];
        for v in verdict(&base, &head, "indeterminate", &[REACHES]) {
            let to = format!("{}.ts", &target[3..]);
            assert_eq!(
                v["doubts"][0]["link"],
                json!({"from":"plugins/audit.ts","to":to,"file":"plugins/audit.ts","line":1})
            );
        }
    }
}

#[test]
fn doubts_are_explained_in_every_report() {
    let (dir, _) = repo(LEAF);
    let r = dir.path();
    fs::remove_file(r.join("Cargo.toml")).unwrap();
    fs::write(r.join(OPEN.0), OPEN.1).unwrap();
    for i in 0..10 {
        fs::write(r.join(format!("f{i}.ts")), EMPTY).unwrap();
    }
    let old = commit(r, "loader");
    for i in 0..10 {
        fs::write(r.join(format!("f{i}.ts")), "import './open';\n").unwrap();
    }
    let new = commit(r, "use the loader");
    let md = run(r, "diff", &old, &new, &["--markdown"]).stdout;
    let md = String::from_utf8(md).unwrap();
    let section = md
        .split_once("### Why this is not clear")
        .expect("a section that explains the status")
        .1;
    assert_eq!(section.matches("- <code>open.ts:2</code> · ").count(), 8);
    assert!(
        section.contains("<code>f0.ts:1</code> → <code>open.ts</code>"),
        "{section}"
    );
    assert!(section.contains("10 in total"), "{section}");
    let text = String::from_utf8(run(r, "diff", &old, &new, &[]).stdout).unwrap();
    assert_eq!(text.matches("Doubt: open.ts:2 · ").count(), 5, "{text}");
    assert!(text.contains("Doubts: 10 in total"), "{text}");
    // A clear status leaves nothing to explain.
    let same = run(r, "diff", &new, &new, &["--markdown"]).stdout;
    assert!(!String::from_utf8(same).unwrap().contains("not clear"));
}

#[test]
fn a_type_link_becoming_runtime_is_a_new_link() {
    let base = [OPEN, ("a.ts", "import type { Load } from './open';\n")];
    let head = [("a.ts", "import { load } from './open';\n")];
    let all = verdict(&base, &head, "indeterminate", &[REACHES]);
    assert_eq!(all[0]["edges"]["added"], json!([]));
    verdict(&[OPEN, ("a.ts", EMPTY)], &base[1..], "clear", &[]);
}

#[test]
fn open_imports_are_compared_one_by_one() {
    let old = [("a.ts", "import '@/old';\n")];
    let both = "import '@/old';\nimport '@/new';\n";
    let all = verdict(
        &old,
        &[("a.ts", both)],
        "indeterminate",
        &["open_import_changed a.ts:2"],
    );
    assert!(!all[0].to_string().contains("@/new"));
    let new = [("a.ts", "import '@/new';\n")];
    verdict(&old, &new, "indeterminate", &["open_import_changed a.ts:1"]);
    verdict(&[("a.ts", both)], &old, "clear", &[]);
    verdict(
        &old,
        &[("a.ts", "// moved\nimport '@/old';\n")],
        "clear",
        &[],
    );
    // An undeclared package, a reexport through an alias that is not read.
    let undeclared = [("a.ts", "import 'x-lib';\n")];
    let doubt = ["open_import_changed a.ts:1"];
    verdict(&[("a.ts", EMPTY)], &undeclared, "indeterminate", &doubt);
    let reexport = [("a.ts", "export * from '@/session';\n")];
    verdict(&[("a.ts", EMPTY)], &reexport, "indeterminate", &doubt);
}

#[test]
fn a_computed_import_follows_the_whole_file() {
    let text = |folder| {
        format!("const FOLDER = './{folder}/';\nexport const load = n => import(FOLDER + n);\n")
    };
    verdict(
        &[
            ("a.ts", &text("plugins")),
            ("features/b.ts", "import '../a';\n"),
        ],
        &[("a.ts", &text("features"))],
        "indeterminate",
        &["open_import_changed a.ts:2"],
    );
    // Moving the only open import of the project is not neutral.
    let load = "export const load = n => import(n);\n";
    verdict(
        &[
            ("cli.ts", load),
            ("core.ts", EMPTY),
            ("plugin.ts", "import './core';\n"),
        ],
        &[("cli.ts", "import './core';\n"), ("core.ts", load)],
        "indeterminate",
        &[
            "open_import_changed core.ts:1",
            "new_link_reaches_open_import core.ts:1",
        ],
    );
}

#[test]
fn a_first_open_import_without_known_importer_stays_open() {
    verdict(
        &[
            ("main.ts", EMPTY),
            ("App.vue", "<script>\nimport './main';\n</script>\n"),
        ],
        &[("main.ts", "import App from './App.vue';\n")],
        "indeterminate",
        &["open_import_changed main.ts:1"],
    );
}

#[test]
fn deleted_and_renamed_files() {
    let long = "export const upper = (s: string) => s.toUpperCase();\nexport const lower = (s: string) => s.toLowerCase();\n";
    let base = [OPEN, ("a.ts", "import './b';\n"), ("b.ts", long)];
    verdict(&base, &[("a.ts", EMPTY), ("b.ts", "")], "clear", &[]);
    let head = [("a.ts", "import './c';\n"), ("b.ts", ""), ("c.ts", long)];
    verdict(&base, &head, "clear", &[]);
    // In another folder, the same path leads to another file.
    let panel = format!("import Panel from './Panel.vue';\n{long}");
    verdict(
        &[
            ("index.ts", "import './ui/entry';\n"),
            ("ui/entry.ts", &panel),
        ],
        &[
            ("index.ts", "import './app/entry';\n"),
            ("ui/entry.ts", ""),
            ("app/entry.ts", &panel),
        ],
        "indeterminate",
        &["open_import_changed app/entry.ts:1"],
    );
    // Another file takes the place of the deleted one.
    verdict(
        &[
            ("a.ts", "import './x';\n"),
            ("x.ts", EMPTY),
            ("x.js", EMPTY),
            ("x/index.ts", "import '../a';\n"),
        ],
        &[("x.ts", "")],
        "indeterminate",
        &["open_import_changed a.ts:1"],
    );
}

#[test]
fn a_moved_file_can_become_the_target_of_an_open_import() {
    let body = "export const upper = (s: string) => s.toUpperCase();\nexport const lower = (s: string) => s.toLowerCase();\n";
    let (here, there) = (
        format!("import './api';\n{body}"),
        format!("import '../api';\n{body}"),
    );
    // The loader reads `plugins`, and nothing else changes.
    let base = [
        OPEN,
        ("api.ts", "import './open';\n"),
        ("audit.ts", here.as_str()),
    ];
    let head = [("audit.ts", ""), ("plugins/audit.ts", there.as_str())];
    let [v, pr, _] = web(&base, &head);
    for v in [v, pr] {
        assert_eq!(v["files"][0]["status"], "R");
        assert_eq!(v["edges"]["added"], json!([]));
        assert_eq!(v["status"], "indeterminate");
        assert_eq!(doubts(&v), [REACHES]);
    }
    // Two loaders can now lead to each other.
    let other = format!("{body}export const other = n => import(n);\n");
    let base = [OPEN, ("audit.ts", other.as_str())];
    let head = [("audit.ts", ""), ("log.ts", other.as_str())];
    let doubt = ["open_import_changed log.ts:3"];
    verdict(&base, &head, "indeterminate", &doubt);
}

#[test]
fn settings_matter_only_where_they_govern() {
    let base = [
        (
            "package.json",
            r#"{"version":"1.0.0","dependencies":{"x":"1","y":"1"}}"#,
        ),
        ("p/a.ts", "import '@/x';\n"),
        ("p/tsconfig.json", r#"{"extends":"@x/a"}"#),
        ("q/b.ts", "import 'x';\n"),
        ("q/tsconfig.json", "{}"),
    ];
    let strict = r#"{"compilerOptions":{"strict":true}}"#;
    verdict(&base, &[("q/tsconfig.json", strict)], "clear", &[]);
    verdict(
        &base,
        &[("p/tsconfig.json", r#"{"extends":"@x/b"}"#)],
        "indeterminate",
        &["open_import_changed p/a.ts:1"],
    );
    let release = r#"{"version":"1.0.1","dependencies":{"x":"1","y":"2"}}"#;
    verdict(&base, &[("package.json", release)], "clear", &[]);
    // The same import, no longer from a registry.
    for package in [
        r#"{"version":"1.0.0","dependencies":{"y":"1"}}"#,
        r#"{"version":"1.0.0","dependencies":{"x":"file:./vendor/x","y":"1"}}"#,
    ] {
        verdict(
            &base,
            &[("package.json", package)],
            "indeterminate",
            &["open_import_changed q/b.ts:1"],
        );
    }
}

#[test]
fn project_code_is_not_taken_for_external() {
    // npm links a workspace package without any prefix in the version.
    let app = r#"{"name":"@acme/app","dependencies":{"@acme/keys":"^1.0.0"}}"#;
    let base = [
        ("package.json", r#"{"workspaces":["packages/*"]}"#),
        ("packages/app/package.json", app),
        ("packages/app/a.ts", EMPTY),
        ("packages/keys/package.json", r#"{"name":"@acme/keys"}"#),
        ("packages/keys/index.ts", "import '@acme/app';\n"),
    ];
    let head = [("packages/app/a.ts", "import '@acme/keys';\n")];
    let doubt = ["open_import_changed packages/app/a.ts:1"];
    verdict(&base, &head, "indeterminate", &doubt);
    let base = [
        ("tokens.ts", EMPTY),
        ("theme.css.ts", "import './tokens';\n"),
    ];
    let head = [("tokens.ts", "import '~/theme.css';\n")];
    let doubt = ["open_import_changed tokens.ts:1"];
    verdict(&base, &head, "indeterminate", &doubt);
}

#[test]
fn imports_that_the_graph_overlooks_raise_a_doubt() {
    let base = [("a.tsx", EMPTY), ("b.ts", "import './a';\n")];
    let quote =
        "export const A = () => <p>Don't</p>;\nexport const L = lazy(() => import('./b'));\n";
    for (text, line) in [
        ("export const m = import.meta.glob('./*.ts');\n", 1),
        (quote, 2),
    ] {
        let doubt = format!("open_import_changed a.tsx:{line}");
        let all = verdict(&base, &[("a.tsx", text)], "indeterminate", &[&doubt]);
        assert_eq!(all[0]["edges"]["added"], json!([]));
    }
}

#[test]
fn files_that_are_not_read_raise_a_doubt_when_they_change() {
    let big = "x;".repeat(110_000);
    let changed = format!("import './a';\n{big}");
    let head = [("big.ts", changed.as_str())];
    let base = [("a.ts", "import './big';\n"), ("big.ts", &big)];
    let doubt = ["unread_file_changed big.ts:null"];
    let all = verdict(&base, &head, "indeterminate", &doubt);
    assert_eq!(all[0]["doubts"][0]["open"], json!({"file":"a.ts","line":1}));
    // No import can lead to it.
    verdict(&[("a.ts", EMPTY), ("big.ts", &big)], &head, "clear", &[]);
}

#[test]
fn files_left_out_of_the_capture_raise_a_doubt_when_they_change() {
    // The analyzed inputs look unchanged.
    for (file, import) in [
        ("generated/c.ts", "generated/c.ts"),
        ("generated/q.graphql.ts", "generated/q.graphql"),
        ("vendor/c.js", "vendor/c.js"),
        ("c.vue", "c.vue"),
    ] {
        let import = format!("import './{import}';\n");
        let base = [("a.ts", import.as_str()), (file, EMPTY)];
        let [v, pr, _] = web(&base, &[(file, "import '../a';\n")]);
        for v in [v, pr] {
            assert_eq!(v["status"], "indeterminate", "{file}");
            assert_eq!(v["unchanged_inputs"], true);
            assert_eq!(doubts(&v), [format!("unread_file_changed {file}:null")]);
        }
        let base = [("a.ts", EMPTY), (file, EMPTY)];
        let [v, ..] = web(&base, &[(file, "import '../a';\n")]);
        assert_eq!(v["status"], "clear", "{file}");
    }
}

#[test]
fn test_files_count_only_when_the_program_uses_them() {
    let used = [
        ("m.ts", "import './a';\n"),
        ("a.ts", "import './tests/h';\n"),
        ("tests/h.ts", EMPTY),
    ];
    let doubt = ["unread_file_changed tests/h.ts:null"];
    verdict(
        &used,
        &[("tests/h.ts", "import '../m';\n")],
        "indeterminate",
        &doubt,
    );
    // No known file imports `a.ts`, but the test does.
    verdict(
        &used[1..],
        &[("tests/h.ts", "import '../a';\n")],
        "indeterminate",
        &doubt,
    );
    // Nothing leads from the test back to the program that uses it.
    verdict(
        &used,
        &[("tests/h.ts", "export const h = 1;\n")],
        "clear",
        &[],
    );
    let unused = [OPEN, ("a.ts", EMPTY), ("a.test.ts", EMPTY)];
    verdict(
        &unused,
        &[("a.test.ts", "import './open';\n")],
        "clear",
        &[],
    );
}

#[test]
fn a_used_test_follows_every_target_of_its_imports() {
    for (exports, other) in [
        (r#"{"import":"./node.ts","browser":"./main.ts"}"#, "x.ts"),
        // Another file that is not read can load anything.
        (r#"{"import":"./node.ts","browser":"./App.vue"}"#, "App.vue"),
        (
            r#"{"import":"./node.ts","browser":"./spec/w.ts"}"#,
            "spec/w.ts",
        ),
    ] {
        let manifest = format!(r#"{{"name":"core","exports":{exports}}}"#);
        let base = [
            ("package.json", manifest.as_str()),
            ("main.ts", "import './tests/h';\n"),
            ("node.ts", EMPTY),
            (other, "export const x = 1;\n"),
            ("tests/h.ts", EMPTY),
        ];
        let doubt = ["unread_file_changed tests/h.ts:null"];
        let head = [("tests/h.ts", "import 'core';\n")];
        let v = commits(&base, &head, "indeterminate", &doubt);
        assert_eq!(v["doubts"][0]["open"], json!({"file":"main.ts","line":1}));
    }
    // A single target that leads nowhere.
    let base = [
        ("package.json", r#"{"name":"core","exports":"./node.ts"}"#),
        ("main.ts", "import './tests/h';\n"),
        ("node.ts", EMPTY),
        ("tests/h.ts", EMPTY),
    ];
    let head = [("tests/h.ts", "import 'core';\n")];
    verdict(&base, &head, "clear", &[]);
}

/// Rewrite one file of a saved scan and keep the scan consistent.
fn edit_scan(dir: &Path, change: impl Fn(&mut Value)) {
    let load =
        |name: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(name)).unwrap()).unwrap();
    let (graph, mut coverage, mut summary) = (
        load("module-graph.json"),
        load("coverage.json"),
        load("summary.json"),
    );
    change(&mut coverage);
    summary.as_object_mut().unwrap().remove("scan_id");
    summary["scan_id"] = json!(arch_engine::hash("scan", &(&graph, &coverage, &summary)));
    arch_engine::save(&dir.join("coverage.json"), &coverage).unwrap();
    arch_engine::save(&dir.join("summary.json"), &summary).unwrap();
}

#[test]
fn incomplete_lists_of_open_imports_prevent_a_conclusion() {
    let dir = tempdir().unwrap();
    let r = dir.path();
    let scans = tempdir().unwrap();
    let scan = |name: &str| {
        let path = scans.path().join(name);
        export(r, &path);
        path
    };
    fs::write(r.join("a.ts"), EMPTY).unwrap();
    fs::write(r.join("b.ts"), EMPTY).unwrap();
    let (old, same) = (scan("old"), scan("same"));
    fs::write(r.join("a.ts"), "import './b';\n").unwrap();
    let new = scan("new");
    assert_eq!(archived(&old, &new)["status"], "clear");
    fs::write(r.join("b.ts"), "import './a';\n").unwrap();
    let cycle = scan("cycle");
    let strip = |c: &mut Value| {
        c.as_object_mut().unwrap().remove("open_imports");
    };
    let missing = ["open_imports_not_listed -:null"];
    edit_scan(&old, strip);
    let v = archived(&old, &new);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), missing);
    // Unchanged inputs need no list.
    assert_eq!(archived(&old, &old)["status"], "clear");
    edit_scan(&new, strip);
    assert_eq!(doubts(&archived(&new, &same)), missing);
    assert_eq!(archived(&new, &same)["status"], "indeterminate");
    assert_eq!(archived(&new, &cycle)["status"], "regression");
}

#[test]
fn only_truncated_open_imports_prevent_a_conclusion() {
    let many = |name: &str| -> String {
        (0..1001)
            .map(|i| format!("import '{name}{i}';\n"))
            .collect()
    };
    let packages: Vec<_> = (0..1001).map(|i| format!("\"x{i}\":\"1\"")).collect();
    let packages = format!("{{\"dependencies\":{{{}}}}}", packages.join(","));
    let (declared, unknown) = (many("x"), many("@/x"));
    let head = [("b.ts", "import './c';\n")];
    let base = [
        ("a.ts", declared.as_str()),
        ("b.ts", EMPTY),
        ("c.ts", EMPTY),
        ("package.json", &packages),
    ];
    let all = verdict(&base, &head, "clear", &[]);
    let reasons = all[0]["score"]["reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!("truncated import diagnostics")));
    let base = [("a.ts", unknown.as_str()), ("b.ts", EMPTY), ("c.ts", EMPTY)];
    verdict(
        &base,
        &head,
        "indeterminate",
        &["open_imports_not_listed -:null"],
    );
}

#[test]
fn other_languages_keep_the_verdict_open_only_when_they_change() {
    let base = [
        ("a.ts", EMPTY),
        ("b.ts", EMPTY),
        ("m.py", "import missing\n"),
    ];
    let python = ["language_without_open_imports m.py:null"];
    verdict(
        &base,
        &[("m.py", "import other\n")],
        "indeterminate",
        &python,
    );
    verdict(&base, &[("a.ts", "import './b';\n")], "clear", &[]);
    let go = [
        ("a.ts", EMPTY),
        ("m.go", "package m\n"),
        ("go.mod", "module x.y/z\n"),
    ];
    let module = ["language_without_open_imports go.mod:null"];
    verdict(
        &go,
        &[("go.mod", "module x.y/w\n")],
        "indeterminate",
        &module,
    );
}

#[test]
fn hard_rules_that_are_not_decided_prevent_a_conclusion() {
    let policy = |rules: &Value| {
        let mut policy: Value =
            serde_json::from_str(include_str!("../examples/default-policy.json")).unwrap();
        policy["rules"] = rules.clone();
        policy.to_string()
    };
    // The policy names modules by identifier.
    let id = |file: &str| {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join(file), EMPTY).unwrap();
        export(dir.path(), &dir.path().join(".scan"));
        let graph = fs::read(dir.path().join(".scan/module-graph.json")).unwrap();
        let graph: Value = serde_json::from_slice(&graph).unwrap();
        graph["fileModules"][file].as_str().unwrap().to_owned()
    };
    let (a, b, c) = (id("a.ts"), id("b.ts"), id("c.ts"));
    let forbid = |name: &str, to: &str| {
        json!({"id":name,"scope":"app","phase":"invariant","kind":"forbid_edge",
            "parameters":{"from":a,"to":to,"edge_kind":"import"},"reason":"layers"})
    };
    let path = ".archtuner/policy.json";
    let one = policy(&json!([forbid("layer", &b)]));
    let base = [
        (path, one.as_str()),
        ("a.ts", EMPTY),
        ("b.ts", EMPTY),
        ("c.ts", EMPTY),
    ];
    let head = [("c.ts", "import './b';\n")];
    let all = web(&base, &head);
    assert_eq!(all[0]["status"], "indeterminate");
    assert_eq!(doubts(&all[0]), ["hard_rule_not_decided -:null"]);
    assert_eq!(all[0]["doubts"][0]["detail"], "layer");
    // Another rule already failed, so `hard` says nothing about this one.
    let two = policy(&json!([forbid("layer", &b), forbid("old", &c)]));
    let base = [
        (path, two.as_str()),
        ("a.ts", "import './c';\n"),
        ("b.ts", EMPTY),
        ("c.ts", EMPTY),
    ];
    let all = web(&base, &head);
    assert_eq!(all[0]["head"]["score"]["hard"], "fail");
    assert_eq!(all[0]["status"], "indeterminate");
    assert_eq!(doubts(&all[0]), ["hard_rule_not_decided -:null"]);
    let all = web(&base, &[("a.ts", "import './c';\nimport './b';\n")]);
    assert_eq!(all[0]["status"], "regression");
    assert_eq!(all[0]["new_rule_failures"], json!(["layer"]));
}

#[test]
fn a_regression_wins_over_a_doubt() {
    let base = [OPEN, ("a.ts", "import './b';\n"), ("b.ts", EMPTY)];
    let head = [("b.ts", "import './a';\nimport './open';\n")];
    // Both links of `b.ts` are new, and the cycle leads to the loader too.
    let all = verdict(&base, &head, "regression", &[REACHES, REACHES]);
    assert_eq!(all[0]["cycles"]["added"], json!([["a.ts", "b.ts"]]));
}

#[test]
fn breaking_a_cycle_is_clear_but_not_a_confirmed_fix() {
    let base = [
        OPEN,
        ("a.ts", "import './b';\n"),
        ("b.ts", "import './a';\n"),
    ];
    for v in verdict(&base, &[("b.ts", EMPTY)], "clear", &[]) {
        assert_eq!(v["cycles"]["removed"], json!([]));
        assert_eq!(v["cycles"]["uncertain"], json!([["a.ts", "b.ts"]]));
    }
}

/// Files left out of the capture are only known when comparing commits.
#[track_caller]
fn commits(base: &Files, head: &Files, status: &str, expected: &[&str]) -> Value {
    let [v, pr, _] = web(base, head);
    for v in [&v, &pr] {
        assert_eq!(v["status"], status, "{base:?} {head:?} {:?}", v["doubts"]);
        assert_eq!(doubts(v), expected, "{base:?} {head:?}");
    }
    v
}

#[test]
fn a_declared_package_that_disappears_does_not_hide_a_new_cycle() {
    let base = [
        ("package.json", r#"{"dependencies":{"clsx":"^2.0.0"}}"#),
        ("a.ts", "import clsx from 'clsx';\n"),
        ("b.ts", "import './a';\n"),
    ];
    let all = verdict(&base, &[("a.ts", "import './b';\n")], "regression", &[]);
    for v in all {
        assert_eq!(v["cycles"]["added"], json!([["a.ts", "b.ts"]]));
        assert_eq!(v["edges"]["newly_observed"], json!([]));
    }
    // Another package of the repository declares it, so it is installed too.
    let clsx = r#"{"name":"ui","dependencies":{"clsx":"^2.0.0"}}"#;
    let app = r#"{"name":"app"}"#;
    let base = [("app/package.json", app), ("ui/package.json", clsx)];
    let import = "import clsx from 'clsx';\n";
    let base = [
        base[0],
        base[1],
        ("app/a.ts", import),
        ("app/b.ts", "import './a';\n"),
    ];
    verdict(&base, &[("app/a.ts", "import './b';\n")], "regression", &[]);
    let head = [("app/b.ts", import)];
    let doubt = ["open_import_changed app/b.ts:1"];
    verdict(&base, &head, "indeterminate", &doubt);
    // An import that could already lead there keeps the doubt.
    let base = [("a.ts", "import '@/b';\n"), ("b.ts", "import './a';\n")];
    let all = verdict(&base, &[("a.ts", "import './b';\n")], "indeterminate", &[]);
    assert_eq!(
        all[0]["cycles"]["newly_observed"],
        json!([["a.ts", "b.ts"]])
    );
}

#[test]
fn a_spread_import_is_a_link() {
    let base = [("a.js", "require('./b');\n"), ("b.js", EMPTY)];
    for text in [
        "module.exports = { ...require('./a'), x: 1 };\n",
        "module.exports = [\n  ...require('./a'),\n];\n",
        "export const l = async () => [...(await import('./a')).x, ...import('./a')];\n",
    ] {
        let all = verdict(&base, &[("b.js", text)], "regression", &[]);
        assert_eq!(all[0]["cycles"]["added"], json!([["a.js", "b.js"]]));
    }
    // The spread was there before, and another file closes the cycle.
    let base = [
        base[0],
        base[1],
        ("c.js", "module.exports = {...require('./a')};\n"),
    ];
    let head = [("b.js", "module.exports = require('./c');\n")];
    verdict(&base, &head, "regression", &[]);
}

#[test]
fn unusual_ways_to_load_a_file_raise_a_doubt() {
    let base = [("a.ts", "import './b';\n"), ("b.ts", EMPTY)];
    for (text, line) in [
        ("const load = require;\nload('./a');\n", 1),
        ("(0, require)('./a');\n", 1),
        (
            "const { createRequire: cr } = require('node:module');\ncr(__filename)('./a');\n",
            1,
        ),
        ("export const m = (import.meta as any).glob('./*.ts');\n", 1),
        ("const { id, require: load } = module;\nload('./a');\n", 1),
        ("module['require']('./a');\n", 1),
        ("module.constructor._load('./a', module);\n", 1),
        ("Module._load('./a', module);\n", 1),
        (
            "require.extensions['.js'](module, `${__dirname}/a.js`);\n",
            1,
        ),
        ("System.import('./a');\n", 1),
        // A cast, `?.` or another name hides the module object.
        (
            "const { require: load } = (module as any);\nload('./a');\n",
            1,
        ),
        ("const { require: load } = <any>module;\nload('./a');\n", 1),
        ("const { require: load }: any = module;\nload('./a');\n", 1),
        ("const { require: load } = require.main;\nload('./a');\n", 1),
        (
            "const { require: load } = process.mainModule;\nload('./a');\n",
            1,
        ),
        (
            "const { require: load } = (window as any);\nload('./a');\n",
            1,
        ),
        (
            "const m = module;\nconst { require: load } = m;\nload('./a');\n",
            2,
        ),
        ("const load = (module as any).require;\nload('./a');\n", 1),
        ("(module as any)['require']('./a');\n", 1),
        ("module['require' as any]('./a');\n", 1),
        ("window['require']('./a');\n", 1),
        ("(module as any).constructor._load('./a', module);\n", 1),
        ("module?.constructor._load('./a', module);\n", 1),
        ("module['constructor']._load('./a', module);\n", 1),
        ("require.main.constructor._load('./a');\n", 1),
        ("require('node:module')._load('./a');\n", 1),
        ("const { _load: load } = Module;\nload('./a');\n", 1),
        ("(System as any).import('./a');\n", 1),
        // The name of the loader in a template, or as a key.
        ("module[`require`]('./a');\n", 1),
        ("(module as any)[`require`]('./a');\n", 1),
        ("window[`require`]('./a');\n", 1),
        ("Module[`_load`]('./a', module);\n", 1),
        ("const { 'require': load } = module;\nload('./a');\n", 1),
        (
            "const m = module;\nconst { [`require`]: load } = m;\nload('./a');\n",
            2,
        ),
        (
            "const key = 'require';\nconst load = module[key];\nload('./a');\n",
            1,
        ),
        (
            "import * as Module from 'module';\nModule['createRequire'](__filename)('./a');\n",
            2,
        ),
        (
            "const load = Reflect.get(module, 'require');\nload('./a');\n",
            1,
        ),
        // Through the global object, or a value whose origin is not known.
        (
            "const g = globalThis;\nconst load = g['require'];\nload('./a');\n",
            2,
        ),
        ("const load = (given as any)['require'];\nload('./a');\n", 1),
        ("const load = (given as any).require;\nload('./a');\n", 1),
        ("$given['require']('./a');\n", 1),
        ("requirejs(['./a'], () => {});\n", 1),
        ("__non_webpack_require__('./a');\n", 1),
        ("System['import']('./a');\n", 1),
        ("System[`import`]('./a');\n", 1),
        // Inside a template.
        (
            "export const s = `${Module._load('./a', module).name}`;\n",
            1,
        ),
    ] {
        let doubt = format!("open_import_changed b.ts:{line}");
        verdict(&base, &[("b.ts", text)], "indeterminate", &[&doubt]);
    }
    for text in [
        "export const o: { require: boolean } = { require: true };\n",
        "const { require: files } = options;\n",
        "export class S { go() { return this.constructor._load('b'); } }\n",
        "class S { _load() {} }\nnew S()._load();\nmodule.exports = S;\n",
        "export const c = { conditions: ['require'], r: pkg['require'] };\n",
        "export const c = { conditions: [`require`, 'import'], r: pkg[`import`] };\n",
        "export const t = module[`exports`];\n",
        "export const s = `require`;\n",
        "export const c = { module: { rules: [] }, resolve: { conditionNames: ['import', 'require'] } };\n",
        "export const c = { mainFields: ['module', 'main'], conditions: ['require'] };\n",
    ] {
        verdict(&base, &[("b.ts", text)], "clear", &[]);
    }
}

#[test]
fn an_unresolved_import_can_lead_to_a_folder_of_tests() {
    let exam = "import { run } from '@/test/runner';\nrun();\n";
    let doubt = ["unread_file_changed src/test/runner.ts:null"];
    let open = json!({"file":"src/exam.ts","line":1});
    let base = [
        ("tsconfig.json", r#"{"extends":"@cfg/base"}"#),
        ("src/exam.ts", exam),
        ("src/test/runner.ts", "export const run = () => 1;\n"),
        ("src/test/other.ts", EMPTY),
    ];
    let back = "import '../exam';\nexport const run = () => 1;\n";
    let all = verdict(
        &base,
        &[("src/test/runner.ts", back)],
        "indeterminate",
        &doubt,
    );
    assert_eq!(all[0]["doubts"][0]["open"], open);
    // The alias names another file.
    let other = [("src/test/other.ts", "import '../exam';\n")];
    verdict(&base, &other, "clear", &[]);
    // A new file, then a folder that the alias names.
    let base = [("src/exam.ts", "import '@/spec/engine';\n")];
    for file in ["src/spec/engine.ts", "src/spec/engine/index.ts"] {
        let depth = "../".repeat(file.matches('/').count() - 1);
        let text = format!("import '{depth}exam';\n");
        let doubt = format!("unread_file_changed {file}:null");
        verdict(&base, &[(file, &text)], "indeterminate", &[&doubt]);
    }
    // Code that writes imports, and generated files, load no test.
    let writer = "const s = `${names.map((n) => `import { ${n} } from './${n}';`)}`;\n";
    for text in [writer, "import './generated/client';\n"] {
        let base = [("a.ts", text), ("test/h.ts", EMPTY)];
        verdict(&base, &[("test/h.ts", "import '../a';\n")], "clear", &[]);
    }
    // An alias of one name says nothing about the file, nor does a file that is
    // not read. Neither loads a file named like a test.
    for (import, name) in [("#kit", "t.ts"), ("./T.vue", "T.vue"), ("./T", "T.vue")] {
        let import = format!("import '{import}';\n");
        let base = [
            ("a.ts", import.as_str()),
            (name, "x\n"),
            ("test/h.ts", EMPTY),
            ("a.test.ts", EMPTY),
        ];
        let doubt = ["unread_file_changed test/h.ts:null"];
        let head = [("test/h.ts", "import '../a';\n")];
        commits(&base, &head, "indeterminate", &doubt);
        commits(&base, &[("a.test.ts", "import './a';\n")], "clear", &[]);
    }
}

#[test]
fn local_packages_that_are_not_read_are_not_external() {
    let root = ("package.json", r#"{"workspaces":["packages/*"]}"#);
    let doubt = ["open_import_changed packages/app/index.ts:1"];
    let app = |dependencies: &str| {
        format!(r#"{{"name":"app","main":"index.ts","dependencies":{{{dependencies}}}}}"#)
    };
    for (folder, manifest, version) in [
        ("test", r#"{"name":"test","main":"index.ts"}"#, "*"),
        ("test", r#"{"name":"test","main":"index.ts"}"#, "^1.0.0"),
        ("keys", r#"{"name":"keys","main":"index.ts"}"#, "^1.0.0"),
        ("private_key", r#"{"name":"vault","main":"index.ts"}"#, "*"),
        ("core", "{ broken", "^1.0.0"),
    ] {
        let name = if folder == "private_key" {
            "vault"
        } else {
            folder
        };
        let app = app(&format!(r#""{name}":"{version}""#));
        let base = [
            root,
            ("packages/app/package.json", app.as_str()),
            ("packages/app/index.ts", EMPTY),
            (&format!("packages/{folder}/package.json"), manifest),
            (&format!("packages/{folder}/index.ts"), "import 'app';\n"),
        ];
        let import = format!("import '{name}';\n");
        let head = [("packages/app/index.ts", import.as_str())];
        verdict(&base, &head, "indeterminate", &doubt);
    }
    // An invisible mark at the start does not make a manifest unreadable.
    let core = app(r#""core":"^1.0.0""#);
    let base = [
        root,
        ("packages/app/package.json", core.as_str()),
        ("packages/app/index.ts", EMPTY),
        (
            "packages/core/package.json",
            "\u{feff}{\"name\":\"core\",\"main\":\"index.ts\"}",
        ),
        ("packages/core/index.ts", "import 'app';\n"),
    ];
    let head = [("packages/app/index.ts", "import 'core';\n")];
    verdict(&base, &head, "regression", &[]);
    // A real version in the project tells that the package is published.
    let ui = r#"{"name":"ui","peerDependencies":{"react":"*"},"dependencies":{"dotenv":"^16"}}"#;
    let web = r#"{"name":"web","dependencies":{"react":"^19.0.0"}}"#;
    let base = [
        root,
        ("packages/ui/package.json", ui),
        ("packages/ui/index.ts", EMPTY),
        ("packages/web/package.json", web),
    ];
    let head = [(
        "packages/ui/index.ts",
        "import 'react';\nimport 'dotenv/config';\n",
    )];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn a_base_folder_comes_before_a_package_of_the_same_name() {
    let settings = r#"{"compilerOptions":{"baseUrl":"src"}}"#;
    let packages = r#"{"dependencies":{"config":"1","react":"19"}}"#;
    let base = [
        ("tsconfig.json", settings),
        ("package.json", packages),
        ("src/a.ts", EMPTY),
        ("src/config/b.ts", EMPTY),
    ];
    let doubt = ["open_import_changed src/a.ts:1"];
    for path in ["config/X.vue", "config/x", "react/generated/x"] {
        let import = format!("import '{path}';\n");
        verdict(&base, &[("src/a.ts", &import)], "indeterminate", &doubt);
    }
    let alone = [base[0], base[1], base[2]];
    let component = [("src/a.ts", "import 'config/X.vue';\n")];
    verdict(&alone, &component, "indeterminate", &doubt);
    let head = [("src/a.ts", "import 'react';\nimport 'react/jsx-runtime';\n")];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn unread_code_of_any_extension_raises_a_doubt_when_it_changes() {
    for (file, import) in [
        ("b.gts", "./b.gts"),
        ("b.coffee", "./b"),
        ("b.civet", "@/b"),
        ("b/index.imba", "./b"),
        // An extension that nothing here knows.
        ("b.unheard", "./b.unheard"),
        ("b.unheard", "~/b"),
        ("b/index.unheard", "./b"),
    ] {
        let import = format!("import '{import}';\n");
        let base = [
            ("a.ts", import.as_str()),
            (file, "x\n"),
            ("q.ts", EMPTY),
            ("0.ts", "import './missing';\n"),
        ];
        let doubt = format!("unread_file_changed {file}:null");
        let body = ("q.ts", "export const q = 1;\n");
        for head in [&[(file, "y\n"), body][..], &[(file, "y\n")]] {
            let v = commits(&base, head, "indeterminate", &[&doubt]);
            assert_eq!(
                v["doubts"][0]["open"],
                json!({"file":"a.ts","line":1}),
                "{file}"
            );
        }
    }
    // Nothing names these files, or they hold no code.
    let base = [
        ("a.ts", "import './b';\n"),
        ("c.unheard", "x\n"),
        ("b.md", "x\n"),
        (".b", "x\n"),
        ("b.yml", "x\n"),
        ("data/b.sql", "x\n"),
        ("d.ts", "import './q.graphql';\n"),
        ("q.graphql", "x\n"),
        ("b.toml", "x\n"),
        ("b.sh", "x\n"),
    ];
    let files = [
        "c.unheard",
        "b.md",
        ".b",
        "b.yml",
        "data/b.sql",
        "q.graphql",
        "b.toml",
        "b.sh",
    ];
    commits(&base, &files.map(|f| (f, "y\n")), "clear", &[]);
}

#[test]
fn an_import_with_several_targets_can_lead_to_each_of_them() {
    let conditions = r##"{"imports":{"#b":{"node":"./node.ts","browser":"./web.ts"}}}"##;
    let map = r#"{"browser":{"./node.ts":"./web.ts"}}"#;
    let replaced = r#"{"dependencies":{"net":"1"},"browser":{"net":"./web.ts"}}"#;
    let back = "import './a';\n";
    for (base, file) in [
        (
            &[
                ("a.ts", "import './b';\n"),
                ("b.ts", EMPTY),
                ("b.ios.ts", EMPTY),
            ][..],
            "b.ios.ts",
        ),
        (
            &[
                ("package.json", conditions),
                ("a.ts", "import '#b';\n"),
                ("node.ts", EMPTY),
                ("web.ts", EMPTY),
            ],
            "web.ts",
        ),
        (
            &[
                ("package.json", map),
                ("a.ts", "import './node';\n"),
                ("node.ts", EMPTY),
                ("web.ts", EMPTY),
            ],
            "web.ts",
        ),
        (
            &[
                ("package.json", replaced),
                ("a.ts", "import 'net';\n"),
                ("web.ts", EMPTY),
            ],
            "web.ts",
        ),
        (
            &[
                ("a.ts", "import './lib';\n"),
                ("lib/package.json", r#"{"main":"real.js"}"#),
                ("lib/index.js", EMPTY),
                ("lib/real.js", EMPTY),
            ],
            "lib/real.js",
        ),
        (
            &[
                ("a.ts", "import './b';\n"),
                ("b/index.ts", EMPTY),
                ("b.ios.ts", EMPTY),
            ],
            "b.ios.ts",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"react-native":{"./node.ts":"./rn.ts"}}"#,
                ),
                ("a.ts", "import './node';\n"),
                ("node.ts", EMPTY),
                ("rn.ts", EMPTY),
            ],
            "rn.ts",
        ),
    ] {
        let back = if file.contains('/') {
            "import '../a';\n"
        } else {
            back
        };
        let doubt = ["new_link_reaches_open_import a.ts:1"];
        let all = verdict(base, &[(file, back)], "indeterminate", &doubt);
        assert_eq!(all[0]["cycles"]["added"], json!([]));
    }
    // `./b/index` names the folder, so `b.ios.ts` cannot take its place.
    let base = [
        ("a.ts", "import './b/index';\n"),
        ("b/index.ts", EMPTY),
        ("b.ios.ts", EMPTY),
    ];
    verdict(&base, &[("b.ios.ts", back)], "clear", &[]);
    // A folder can be called `index`, and then `./index` comes to `index.ios.ts` first.
    let doubt = ["new_link_reaches_open_import a.ts:1"];
    let base = [
        ("a.ts", "import './index';\n"),
        ("index/index.ts", EMPTY),
        ("index.ios.ts", EMPTY),
    ];
    verdict(&base, &[("index.ios.ts", back)], "indeterminate", &doubt);
    let base = [
        ("a.ts", "import './index';\n"),
        (
            "index/package.json",
            r#"{"main":"index.ts","module":"other.ts"}"#,
        ),
        ("index/index.ts", EMPTY),
        ("index/other.ts", EMPTY),
    ];
    let head = [("index/other.ts", "import '../a';\n")];
    verdict(&base, &head, "indeterminate", &doubt);
    // Only the manifest tells where a replaced package leads.
    let native = |to: &str| {
        format!(r#"{{"dependencies":{{"net":"1"}},"react-native":{{"net":"./{to}.vue"}}}}"#)
    };
    let (old, new) = (native("b"), native("c"));
    let base = [("package.json", old.as_str()), ("a.ts", "import 'net';\n")];
    let doubt = ["open_import_changed a.ts:1"];
    verdict(&base, &[("package.json", &new)], "indeterminate", &doubt);
    // Entries of one package that end at different sources.
    let package = |entry: &str| format!(r#"{{"name":"@acme/core",{entry}}}"#);
    for entry in [
        r#""exports":{".":{"types":"./t.ts","import":"./index.ts","react-server":"./rsc.ts"}}"#,
        r#""main":"./index.ts","module":"./rsc.ts""#,
        r#""main":"./index.ts","browser":"./rsc.ts""#,
        r#""main":"./index.ts","react-native":"./rsc.ts""#,
    ] {
        let manifest = package(entry);
        let base = [
            ("packages/core/package.json", manifest.as_str()),
            ("packages/core/index.ts", EMPTY),
            ("packages/core/rsc.ts", EMPTY),
            ("packages/core/t.ts", EMPTY),
            ("a.ts", "import '@acme/core';\n"),
        ];
        let back = "import '../../a';\n";
        for file in ["packages/core/index.ts", "packages/core/rsc.ts"] {
            let [v, ..] = web(&base, &[(file, back)]);
            assert_ne!(v["status"], "clear", "{entry} {file}");
        }
        verdict(
            &base,
            &[("packages/core/t.ts", back)],
            "indeterminate",
            &["new_link_reaches_open_import a.ts:1"],
        );
    }
    // The types and the formats of one source are a single target.
    let formats = package(
        r#""exports":{".":{"types":"./dist/index.d.ts","import":"./dist/index.mjs","require":"./dist/index.cjs"}}"#,
    );
    let base = [
        ("packages/core/package.json", formats.as_str()),
        ("packages/core/src/index.ts", EMPTY),
        ("a.ts", "import '@acme/core';\n"),
        ("b.ts", EMPTY),
    ];
    verdict(&base, &[("b.ts", "import './a';\n")], "clear", &[]);
    // A platform file that appears changes where the import leads.
    let base = [("a.ts", "import './b';\n"), ("b.ts", EMPTY)];
    let head = [("b.web.ts", "import './a';\n")];
    let doubt = [
        "open_import_changed a.ts:1",
        "new_link_reaches_open_import a.ts:1",
    ];
    verdict(&base, &head, "indeterminate", &doubt);
}

#[test]
fn the_manifest_of_a_named_local_package_decides_where_its_import_leads() {
    let app = r#"{"name":"@acme/app","dependencies":{"@acme/core":"workspace:*"}}"#;
    let core = |main: &str| format!(r#"{{"name":"@acme/core","main":"{main}"}}"#);
    let base = [
        ("package.json", r#"{"workspaces":["packages/*"]}"#),
        ("packages/app/package.json", app),
        ("packages/app/a.ts", "import '@acme/core';\n"),
        ("packages/core/package.json", &core("./dist/index.js")),
        (
            "packages/core/generated/index.ts",
            "import '../../app/a';\n",
        ),
    ];
    // Not above the importer, yet the import now leads to the generated file.
    let main = core("./generated/index.ts");
    let doubt = ["open_import_changed packages/app/a.ts:1"];
    let head = [("packages/core/package.json", main.as_str())];
    verdict(&base, &head, "indeterminate", &doubt);
}

#[test]
fn a_test_too_large_to_read_can_lead_back_to_the_program() {
    let big = "x;".repeat(110_000);
    let base = [
        ("m.ts", "import './a';\n"),
        ("a.ts", "import './tests/h';\n"),
        ("tests/h.ts", big.as_str()),
    ];
    let head = format!("import '../m';\n{big}");
    let doubt = ["unread_file_changed tests/h.ts:null"];
    let all = verdict(&base, &[("tests/h.ts", &head)], "indeterminate", &doubt);
    assert_eq!(all[0]["doubts"][0]["open"], json!({"file":"a.ts","line":1}));
}

#[test]
fn a_manifest_can_also_lead_to_a_file_that_is_not_read() {
    let big = "x;".repeat(110_000);
    let core = |exports: &str| format!(r#"{{"name":"core","exports":{exports}}}"#);
    let entry = ("core/node.ts", EMPTY);
    for (manifest, import, unread) in [
        (
            core(r#"{"node":"./node.ts","browser":"./App.vue"}"#),
            "core",
            "core/App.vue",
        ),
        (
            core(r#"{"browser":"./generated/web.ts","default":"./node.ts"}"#),
            "core",
            "core/generated/web.ts",
        ),
        (
            core(r#"{"browser":"./big.ts","default":"./node.ts"}"#),
            "core",
            "core/big.ts",
        ),
        (
            core(r#"{"browser":"./big.js","default":"./node.ts"}"#),
            "core",
            "core/big.ts",
        ),
        (
            core(r#"{"browser":"./password.ts","default":"./node.ts"}"#),
            "core",
            "core/password.ts",
        ),
        (
            r#"{"browser":{"./node.ts":"./spec/web.ts"}}"#.to_owned(),
            "./core/node",
            "core/spec/web.ts",
        ),
        (
            r#"{"browser":{"./node.ts":"./App.vue"}}"#.to_owned(),
            "./core/node",
            "core/App.vue",
        ),
        (
            r#"{"main":"node.ts","browser":"App.vue"}"#.to_owned(),
            "./core",
            "core/App.vue",
        ),
    ] {
        let text = match unread {
            "core/big.ts" => big.as_str(),
            _ => EMPTY,
        };
        let import = format!("import '{import}';\n");
        let base = [
            ("package.json", r#"{"workspaces":["core"]}"#),
            ("core/package.json", &manifest),
            ("main.ts", &import),
            ("core/other.ts", EMPTY),
            entry,
            (unread, text),
        ];
        let up = "../".repeat(unread.matches('/').count());
        let back = format!("import '{up}main';\n{text}");
        let doubt = format!("unread_file_changed {unread}:null");
        let v = commits(&base, &[(unread, &back)], "indeterminate", &[&doubt]);
        assert_eq!(v["doubts"][0]["open"], json!({"file":"main.ts","line":1}));
        commits(&base, &[("core/other.ts", "f();\n")], "clear", &[]);
    }
    // A compiled file stands for its source, and declarations hold no code.
    let manifest = core(
        r#"{"types":"./vendor/a.d.ts","import":"./dist/x.js","style":"./vendor/a.css","default":"./node.ts"}"#,
    );
    let base = [
        ("package.json", r#"{"workspaces":["core"]}"#),
        ("core/package.json", manifest.as_str()),
        ("main.ts", "import 'core';\n"),
        ("other.ts", EMPTY),
        entry,
    ];
    let head = [("other.ts", "import './main';\n")];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn an_alias_does_not_hide_the_other_entries_of_a_package() {
    // Node.js reads the manifest and not the compiler settings.
    let exports = r#"{"name":"@acme/core","exports":{"react-server":"./src/rsc.ts","default":"./src/index.ts"}}"#;
    let browser = r#"{"name":"@acme/core","main":"src/index.ts","browser":"src/rsc.ts"}"#;
    let main = r#"{"name":"@acme/core","main":"src/rsc.ts"}"#;
    let source = r#"{"compilerOptions":{"paths":{"@acme/*":["./packages/*/src"]}}}"#;
    let types = r#"{"compilerOptions":{"paths":{"@acme/core":["./packages/core/types.d.ts"]}}}"#;
    let base_url = r#"{"compilerOptions":{"baseUrl":"./lib"}}"#;
    let doubt = ["new_link_reaches_open_import app/main.ts:1"];
    for (settings, manifest) in [
        (source, exports),
        (source, browser),
        (source, main),
        (types, exports),
        (base_url, exports),
    ] {
        let base = [
            ("tsconfig.json", settings),
            ("packages/core/package.json", manifest),
            ("packages/core/src/index.ts", EMPTY),
            ("packages/core/src/rsc.ts", EMPTY),
            ("packages/core/types.d.ts", EMPTY),
            ("lib/@acme/core/index.ts", EMPTY),
            ("app/main.ts", "import '@acme/core';\n"),
        ];
        let head = [("packages/core/src/rsc.ts", "import '../../../app/main';\n")];
        verdict(&base, &head, "indeterminate", &doubt);
    }
    // The alias and the manifest agree.
    let same = r#"{"name":"@acme/core","main":"./dist/index.js","types":"./dist/index.d.ts"}"#;
    let base = [
        ("tsconfig.json", source),
        ("packages/core/package.json", same),
        ("packages/core/src/index.ts", EMPTY),
        ("app/main.ts", "import '@acme/core';\n"),
        ("app/other.ts", EMPTY),
    ];
    let head = [("app/other.ts", "import './main';\n")];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn an_alias_can_lead_to_a_file_that_is_not_read_before_a_source() {
    let big = "x;".repeat(110_000);
    for (first, import, unread) in [
        ("./generated/*", "@/x", "generated/x.ts"),
        ("./fixtures/*", "@/x", "fixtures/x.ts"),
        ("./over/*", "@/x", "over/x.ts"),
        ("./over/*", "@/x.js", "over/x.ts"),
        ("./generated/*", "#/x", "generated/x.ts"),
    ] {
        let text = if first == "./over/*" { &big } else { EMPTY };
        let alias = &import[..1];
        let settings =
            |list: &str| format!(r#"{{"compilerOptions":{{"paths":{{"{alias}/*":[{list}]}}}}}}"#);
        let (before, after) = (
            settings(&format!(r#""{first}","./src/*""#)),
            settings(&format!(r#""./src/*","{first}""#)),
        );
        let import = format!("import '{import}';\n");
        let base = |settings| {
            [
                ("tsconfig.json", settings),
                ("main.ts", import.as_str()),
                ("src/x.ts", EMPTY),
                (unread, text),
            ]
        };
        let back = format!("import '../main';\n{text}");
        let doubt = format!("unread_file_changed {unread}:null");
        let head = [(unread, back.as_str())];
        commits(&base(&before), &head, "indeterminate", &[&doubt]);
        // A source that comes first is the one that runs.
        commits(&base(&after), &head, "clear", &[]);
    }
    // `baseUrl` comes before a package of the same name.
    let base = [
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":"./src"}}"#,
        ),
        ("packages/core/package.json", r#"{"name":"core"}"#),
        ("packages/core/index.ts", EMPTY),
        ("src/core.ts", big.as_str()),
        ("main.ts", "import 'core';\n"),
    ];
    let back = format!("import '../main';\n{big}");
    let doubt = ["unread_file_changed src/core.ts:null"];
    commits(&base, &[("src/core.ts", &back)], "indeterminate", &doubt);
    // It also comes before an installed package.
    let base = [
        base[0],
        ("package.json", r#"{"dependencies":{"core":"1"}}"#),
        base[3],
        base[4],
    ];
    commits(&base, &[("src/core.ts", &back)], "indeterminate", &doubt);
    // The first target is a folder whose manifest names its entry.
    let settings = r#"{"compilerOptions":{"paths":{"@/*":["./a/*","./src/*"]}}}"#;
    let base = [
        ("tsconfig.json", settings),
        ("a/x/package.json", r#"{"main":"m.ts"}"#),
        ("a/x/m.ts", EMPTY),
        ("src/x.ts", EMPTY),
        ("main.ts", "import '@/x';\n"),
    ];
    let head = [("a/x/m.ts", "import '../../main';\n")];
    let doubt = ["new_link_reaches_open_import main.ts:1"];
    verdict(&base, &head, "indeterminate", &doubt);
    let base = [
        base[0],
        ("a/x/package.json", r#"{"main":"m.vue"}"#),
        ("a/x/m.vue", "x\n"),
        base[3],
        base[4],
    ];
    let head = [("a/x/m.vue", "import '../../main';\n")];
    let doubt = ["unread_file_changed a/x/m.vue:null"];
    commits(&base, &head, "indeterminate", &doubt);
    // Installed packages are never read, and their changes are not reported.
    let settings =
        r#"{"compilerOptions":{"baseUrl":".","paths":{"*":["node_modules/*","src/*"]}}}"#;
    let base = [
        ("tsconfig.json", settings),
        ("src/x.ts", EMPTY),
        ("main.ts", "import 'x';\n"),
        ("other.ts", EMPTY),
    ];
    let head = [("other.ts", "import './main';\n")];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn rare_forms_of_a_manifest_lead_to_each_of_their_files() {
    let reaches = ["new_link_reaches_open_import app/main.ts:1"];
    // Node.js replaces every star.
    let stars =
        r#"{"name":"core","exports":{"./*":{"browser":"./web/*/*.ts","default":"./node/*.ts"}}}"#;
    let base = [
        ("core/package.json", stars),
        ("core/node/x.ts", EMPTY),
        ("core/web/x/x.ts", EMPTY),
        ("app/main.ts", "import 'core/x';\n"),
    ];
    let head = [("core/web/x/x.ts", "import '../../../app/main';\n")];
    verdict(&base, &head, "indeterminate", &reaches);
    // The manifest of the importer replaces another package.
    let base = [
        ("core/package.json", r#"{"name":"core","main":"index.ts"}"#),
        ("core/index.ts", EMPTY),
        (
            "app/package.json",
            r#"{"name":"app","browser":{"core":"./shim.ts"}}"#,
        ),
        ("app/shim.ts", EMPTY),
        ("app/main.ts", "import 'core';\n"),
    ];
    let head = [("app/shim.ts", "import './main';\n")];
    verdict(&base, &head, "indeterminate", &reaches);
    // It also replaces a file of a folder that has its own manifest.
    let base = [
        (
            "package.json",
            r#"{"browser":{"./lib/index.js":"./web.js"}}"#,
        ),
        ("main.js", "import './lib/index.js';\n"),
        ("web.js", EMPTY),
        ("lib/package.json", r#"{"name":"lib"}"#),
        ("lib/index.js", EMPTY),
    ];
    let head = [("web.js", "import './main.js';\n")];
    let doubt = ["new_link_reaches_open_import main.js:1"];
    verdict(&base, &head, "indeterminate", &doubt);
    // A minified bundle comes from the source, like the rest of its folder.
    let bundle = r#"{"name":"core","main":"dist/index.js","browser":"dist/index.min.js"}"#;
    let base = [
        ("core/package.json", bundle),
        ("core/src/index.ts", EMPTY),
        ("app/main.ts", "import 'core';\n"),
        ("app/other.ts", EMPTY),
    ];
    let head = [("app/other.ts", "import './main';\n")];
    verdict(&base, &head, "clear", &[]);
    // A file comes before the folder of the same name.
    let big = "x;".repeat(110_000);
    let back = format!("import './main';\n{big}");
    let base = [
        ("main.ts", "import './b';\n"),
        ("b/index.ts", EMPTY),
        ("b.js", big.as_str()),
    ];
    let doubt = ["unread_file_changed b.js:null"];
    verdict(&base, &[("b.js", &back)], "indeterminate", &doubt);
}

#[test]
fn a_manifest_can_replace_a_file_that_is_not_read() {
    let files = [
        ("main.js", "import './vendor/entry.js';\n"),
        ("vendor/entry.js", "x();\n"),
        ("vendor/loop.js", "import '../main.js';\n"),
    ];
    let doubt = ["open_import_changed main.js:1"];
    for field in ["browser", "react-native"] {
        let map = format!(
            r#"{{"version":"1.0.1","{field}":{{"./vendor/entry.js":"./vendor/loop.js"}}}}"#
        );
        let base = [
            &[("package.json", r#"{"version":"1.0.0"}"#)][..],
            &files[..],
        ]
        .concat();
        let head = [("package.json", map.as_str())];
        verdict(&base, &head, "indeterminate", &doubt);
        // The first manifest of the project counts too.
        verdict(&files, &head, "indeterminate", &doubt);
        // The same map in another release.
        let next = map.replace("1.0.1", "1.0.2");
        let base = [&[("package.json", map.as_str())][..], &files[..]].concat();
        verdict(&base, &[("package.json", &next)], "clear", &[]);
    }
    // A map beside the replaced file, then the entry of a folder.
    let base = [
        ("main.ts", "import './ui/view.vue';\n"),
        ("ui/package.json", r#"{"name":"ui"}"#),
        ("ui/view.vue", "x\n"),
        ("ui/web.vue", "import '../main';\n"),
    ];
    let map = r#"{"name":"ui","browser":{"./view.vue":"./web.vue"}}"#;
    let doubt = ["open_import_changed main.ts:1"];
    let head = [("ui/package.json", map)];
    verdict(&base, &head, "indeterminate", &doubt);
    let base = [
        ("main.ts", "import './ui';\n"),
        ("ui/package.json", r#"{"main":"view.vue"}"#),
        base[2],
        base[3],
    ];
    let head = [("ui/package.json", r#"{"main":"web.vue"}"#)];
    verdict(&base, &head, "indeterminate", &doubt);
    // The entry of the project itself says nothing about its files.
    let base = [
        ("package.json", r#"{"main":"a.js"}"#),
        ("main.ts", "import './view.vue';\n"),
    ];
    verdict(
        &base,
        &[("package.json", r#"{"main":"b.js"}"#)],
        "clear",
        &[],
    );
}

#[test]
fn an_alias_of_a_manifest_can_lead_to_another_package() {
    let core = |file: &str| format!(r#"{{"name":"core","exports":"./vendor/{file}.js"}}"#);
    let (entry, back) = (core("entry"), core("loop"));
    let base = [
        (
            "package.json",
            r##"{"name":"app","imports":{"#core":"core"}}"##,
        ),
        ("main.js", "require('#core');\n"),
        ("packages/core/package.json", entry.as_str()),
        ("packages/core/vendor/entry.js", EMPTY),
        (
            "packages/core/vendor/loop.js",
            "require('../../../main.js');\n",
        ),
    ];
    let head = [("packages/core/package.json", back.as_str())];
    let doubt = ["open_import_changed main.js:1"];
    verdict(&base, &head, "indeterminate", &doubt);
}

#[test]
fn a_used_test_does_not_run_the_imports_of_types() {
    let settings = |keep| format!(r#"{{"compilerOptions":{{"verbatimModuleSyntax":{keep}}}}}"#);
    let (dropped, kept) = (settings(false), settings(true));
    let head = [("tests/h.ts", "import { type A } from '../main';\n")];
    let doubt = ["unread_file_changed tests/h.ts:null"];
    for (settings, status, doubts) in [
        (&dropped, "clear", &[][..]),
        (&kept, "indeterminate", &doubt[..]),
    ] {
        let base = [
            ("tsconfig.json", settings.as_str()),
            ("main.ts", "import './tests/h';\nexport type A = 1;\n"),
            ("tests/h.ts", EMPTY),
        ];
        verdict(&base, &head, status, doubts);
    }
}

#[test]
fn a_deleted_file_that_was_not_read_can_leave_its_place_to_another() {
    let big = "x;".repeat(110_000);
    for (file, next, text) in [
        ("vendor/a.js", "vendor/a/index.js", EMPTY),
        ("lib/a.js", "lib/a/index.unheard.js", big.as_str()),
    ] {
        let import = format!("import './{}';\n", file.trim_end_matches(".js"));
        let base = [
            ("main.js", import.as_str()),
            (file, text),
            (next, "import '../../main.js';\n"),
            ("other.js", EMPTY),
        ];
        let doubt = format!("unread_file_changed {file}:null");
        commits(&base, &[(file, "")], "indeterminate", &[&doubt]);
        // Its import went away too.
        let head = [(file, ""), ("main.js", EMPTY)];
        commits(&base, &head, "clear", &[]);
    }
}

#[test]
fn an_import_of_types_that_starts_to_run_is_a_new_open_import() {
    let settings = |keep| format!(r#"{{"compilerOptions":{{"verbatimModuleSyntax":{keep}}}}}"#);
    let (dropped, kept) = (settings(false), settings(true));
    let base = [
        ("tsconfig.json", dropped.as_str()),
        ("main.ts", "import { type A } from './vendor/b';\n"),
        ("vendor/b.ts", "import '../main';\n"),
        ("other.ts", EMPTY),
    ];
    let doubt = ["open_import_changed main.ts:1"];
    let head = [("tsconfig.json", kept.as_str())];
    verdict(&base, &head, "indeterminate", &doubt);
    // It loads nothing before that.
    let head = [("other.ts", "import './main';\n")];
    verdict(&base, &head, "clear", &[]);
}

#[test]
fn a_package_that_imports_itself_can_lead_to_its_other_entries() {
    let manifest =
        r#"{"name":"core","exports":{"react-server":"./rsc.ts","default":"./index.ts"}}"#;
    let base = [
        ("package.json", manifest),
        ("index.ts", "import 'core';\n"),
        ("rsc.ts", EMPTY),
    ];
    let head = [("rsc.ts", "import './index';\n")];
    let doubt = ["new_link_reaches_open_import index.ts:1"];
    verdict(&base, &head, "indeterminate", &doubt);
    let alone = [
        ("package.json", r#"{"name":"core","exports":"./index.ts"}"#),
        base[1],
        base[2],
    ];
    verdict(&alone, &head, "clear", &[]);
}

#[test]
fn a_file_moved_to_a_folder_that_is_not_read_raises_a_doubt() {
    let body = "export const value = 'the same text';\n".repeat(20);
    let moved = format!("import '../main';\n{body}");
    let base = [("main.ts", "import './vendor/a';\n"), ("a.ts", &body)];
    let doubt = ["unread_file_changed vendor/a.ts:null"];
    let head = [("a.ts", ""), ("vendor/a.ts", moved.as_str())];
    commits(&base, &head, "indeterminate", &doubt);
    // Nothing can lead to it.
    let base = [("main.ts", EMPTY), base[1]];
    commits(&base, &head, "clear", &[]);
}

const ENGINE: &str = "[package]\nname='engine'\nversion='1.0.0'\nedition='2021'\n";
/// Two modules of a Rust project in a folder, next to other languages.
const MIXED: [(&str, &str); 6] = [
    ("web/a.ts", EMPTY),
    ("web/b.ts", EMPTY),
    ("engine/Cargo.toml", ENGINE),
    ("engine/src/lib.rs", "pub mod a; pub mod b;\n"),
    ("engine/src/a.rs", LEAF),
    ("engine/src/b.rs", FROM_A),
];
/// Closes a cycle with `b.rs`, by a path that only the Rust profile follows.
const CLOSES: (&str, &str) = (
    "engine/src/a.rs",
    "pub struct A;\npub fn run(_: crate::b::B) {}\n",
);
/// Leaves Rust incomplete.
const LOST: &str = "use crate::b::Missing;\npub struct A;\n";

#[test]
fn a_rust_cycle_in_a_folder_is_a_regression() {
    for v in verdict(&MIXED, &[CLOSES], "regression", &[]) {
        assert_eq!(
            v["cycles"]["added"],
            json!([["engine/src/a.rs", "engine/src/b.rs"]])
        );
        assert_eq!(
            v["cycles"]["witnesses"][0],
            json!([
                {"from":"engine/src/a.rs","to":"engine/src/b.rs","file":"engine/src/a.rs","line":2},
                {"from":"engine/src/b.rs","to":"engine/src/a.rs","file":"engine/src/b.rs","line":1}
            ])
        );
    }
}

/// The same Rust project at the root and in a folder.
#[test]
fn a_rust_project_has_the_same_verdict_in_a_folder() {
    let holder = "pub mod part;\npub struct A;\npub fn run() { part::go() }\n";
    let changes: [(&str, &[(&str, &str)]); 7] = [
        ("regression", &[CLOSES]),
        (
            "clear",
            &[("engine/src/a.rs", "pub struct A;\npub struct C;\n")],
        ),
        // A module and one that it holds.
        (
            "clear",
            &[
                ("engine/src/a.rs", holder),
                (
                    "engine/src/a/part.rs",
                    "use super::A;\npub fn go() { let _ = A; }\n",
                ),
            ],
        ),
        // The same through another part.
        (
            "regression",
            &[
                ("engine/src/a.rs", holder),
                ("engine/src/a/part.rs", "pub fn go(_: crate::b::B) {}\n"),
            ],
        ),
        ("indeterminate", &[("engine/src/a.rs", LOST)]),
        (
            "indeterminate",
            &[(
                "engine/src/a.rs",
                "pub struct A;\npub fn f() { crate::b::C::new() }\n",
            )],
        ),
        (
            "clear",
            &[(
                "engine/Cargo.toml",
                "[package]\nname='engine'\nversion='2.0.0'\nedition='2021'\n",
            )],
        ),
    ];
    for (status, change) in changes {
        let [mixed, ..] = web(&MIXED, change);
        let alone = |files: &[(&'static str, &'static str)]| -> Vec<(&'static str, &'static str)> {
            let files = files.iter();
            files
                .filter_map(|(f, t)| Some((f.strip_prefix("engine/")?, *t)))
                .collect()
        };
        let base = alone(&MIXED);
        let change: Vec<_> = change
            .iter()
            .map(|(f, t)| (f.strip_prefix("engine/").unwrap(), *t))
            .collect();
        let [alone, ..] = web(&base, &change);
        assert_eq!(mixed["status"], status, "{change:?} {:?}", mixed["doubts"]);
        assert_eq!(alone["status"], status, "{change:?}");
        for kind in [
            "added",
            "grown",
            "changed",
            "unchanged",
            "inside_rust_modules",
        ] {
            let there = mixed["cycles"][kind].to_string().replace("engine/", "");
            assert_eq!(
                there,
                alone["cycles"][kind].to_string(),
                "{change:?} {kind}"
            );
        }
    }
}

#[test]
fn a_cycle_inside_a_rust_module_is_counted_but_not_reported() {
    let change = [
        (
            "engine/src/a.rs",
            "pub mod part;\npub struct A;\npub fn run() { part::go() }\n",
        ),
        (
            "engine/src/a/part.rs",
            "use super::A;\npub fn go() { let _ = A; }\n",
        ),
    ];
    for v in verdict(&MIXED, &change, "clear", &[]) {
        assert_eq!(
            v["cycles"]["inside_rust_modules"],
            json!({"base":0,"head":2})
        );
        assert_eq!(v["cycles"]["added"], json!([]));
        assert_eq!(v["cycles"]["evidence"]["head"], json!([]));
        assert_eq!(v["head"]["cycle_modules"], 2);
    }
    let (dir, base) = repo("pub mod part;\npub struct A;\npub fn run() { part::go() }\n");
    let root = dir.path();
    fs::create_dir(root.join("src/a")).unwrap();
    fs::write(root.join("src/a/part.rs"), change[1].1).unwrap();
    let head = commit(root, "a part uses the module that holds it");
    let text = run(root, "diff", &base, &head, &["--markdown"]).stdout;
    let text = String::from_utf8(text).unwrap();
    assert!(text.contains("| Modules in cycles | 0 | 2 |\n| Of which only inside a Rust module, not reported | 0 | 2 |\n"), "{text}");
    assert!(text.contains("No cycle observed."), "{text}");
}

#[test]
fn a_part_that_joins_its_holder_does_not_make_an_older_cycle_grow() {
    let mut base = MIXED.to_vec();
    base[4] = CLOSES;
    let part = (
        "engine/src/a/part.rs",
        "use super::A;\npub fn go() { let _ = A; }\n",
    );
    let joined = "pub mod part;\npub struct A;\npub fn run(_: crate::b::B) { part::go() }\n";
    for v in verdict(&base, &[("engine/src/a.rs", joined), part], "clear", &[]) {
        assert_eq!(
            v["cycles"]["unchanged"],
            json!([["engine/src/a.rs", "engine/src/b.rs"]])
        );
        assert_eq!(v["cycles"]["grown"], json!([]));
        assert_eq!(
            v["cycles"]["inside_rust_modules"],
            json!({"base":0,"head":1})
        );
    }
    // The other part of the cycle now uses it as well.
    let user = (
        "engine/src/b.rs",
        "use crate::a::{A, part::go};\npub struct B;\npub fn f(_: A) { go() }\n",
    );
    let head = [("engine/src/a.rs", joined), part, user];
    for v in verdict(&base, &head, "regression", &[]) {
        let all = json!([["engine/src/a.rs", "engine/src/a/part.rs", "engine/src/b.rs"]]);
        assert_eq!(v["cycles"]["grown"], all);
    }
}

#[test]
fn a_new_link_inside_a_module_leaves_the_cycle_of_its_files_as_it_was() {
    let mut base = MIXED.to_vec();
    base[4].1 =
        "pub mod one;\npub mod two;\npub struct A;\npub fn f(_: crate::b::B) { one::go() }\n";
    base[5].1 = "pub struct B;\npub fn g() { crate::a::two::go() }\n";
    base.extend([
        (
            "engine/src/a/one.rs",
            "pub fn go() { crate::a::two::go() }\n",
        ),
        (
            "engine/src/a/two.rs",
            "pub fn go() { let _ = crate::a::A; }\n",
        ),
    ]);
    // `one` only meets the cycle through `b`, and now also uses the module above.
    let head = "use super::A;\npub fn go() { crate::a::two::go(); let _ = A; }\n";
    let all = json!([["engine/src/a.rs", "engine/src/a/two.rs", "engine/src/b.rs"]]);
    for v in verdict(&base, &[("engine/src/a/one.rs", head)], "clear", &[]) {
        assert_eq!(v["edges"]["added"].as_array().unwrap().len(), 1);
        assert_eq!(v["cycles"]["unchanged"], all);
        assert_eq!(v["cycles"]["changed"], json!([]));
    }
}

#[test]
fn a_change_of_reading_does_not_make_old_rust_cycles_new() {
    let mut base = MIXED.to_vec();
    base[2].1 = "[package\n";
    base[4] = CLOSES;
    let head = [("engine/Cargo.toml", ENGINE)];
    for v in verdict(&base, &head, "indeterminate", &[]) {
        let reasons = v["score"]["reasons"].as_array().unwrap();
        assert!(reasons.contains(&json!("different readings of Rust")));
        assert_eq!(v["cycles"]["added"], json!([]));
    }
    // A project that is new as a whole is read once.
    let new = [MIXED[2], MIXED[3], CLOSES, MIXED[5]];
    verdict(&MIXED[..2], &new, "regression", &[]);
}

#[test]
fn rust_that_is_not_all_resolved_keeps_the_verdict_open_only_when_it_changes() {
    let mut base = MIXED.to_vec();
    base[4].1 = LOST;
    let change = [("engine/src/b.rs", "pub struct B;\n")];
    let doubt = ["language_without_open_imports engine/src/b.rs:null"];
    for v in verdict(&base, &change, "indeterminate", &doubt) {
        assert_eq!(v["doubts"][0]["detail"], "unresolved_rust_imports");
    }
    verdict(&base, &[("web/a.ts", "import './b';\n")], "clear", &[]);
    // Once all of it is resolved, nothing is hidden.
    verdict(&base, &[("engine/src/a.rs", LEAF)], "clear", &[]);
    // A manifest can decide where an import leads, but not by its version.
    let version = ENGINE.replace("1.0.0", "2.0.0");
    verdict(&base, &[("engine/Cargo.toml", &version)], "clear", &[]);
    let package = format!("{ENGINE}[dependencies]\nserde='1'\n");
    let doubt = ["language_without_open_imports engine/Cargo.toml:null"];
    verdict(
        &base,
        &[("engine/Cargo.toml", &package)],
        "indeterminate",
        &doubt,
    );
}

#[test]
fn unresolved_imports_hide_a_rust_cycle_only_when_they_can() {
    let closes = |start: &str| format!("{start}pub struct A;\npub fn run(_: crate::b::B) {{}}\n");
    let case = |start: &str, after: &str, status: &str| {
        let mut base = MIXED.to_vec();
        let old = format!("{start}pub struct A;\n");
        base[4].1 = &old;
        let new = closes(after);
        for v in web(&base, &[("engine/src/a.rs", &new)]) {
            assert_eq!(v["status"], status, "{start} {after}");
            let seen = v["cycles"]["newly_observed"].as_array().unwrap().len();
            assert_eq!(
                seen,
                usize::from(status == "indeterminate"),
                "{start} {after}"
            );
        }
    };
    let one = "use crate::b::Missing;\n";
    case(one, one, "regression");
    case(one, "", "indeterminate");
    // A wildcard gives names that nothing lists.
    let all = "use crate::nowhere::*;\n";
    case(all, all, "indeterminate");
}

#[test]
fn many_unresolved_imports_elsewhere_do_not_hide_a_rust_cycle() {
    let many: String = (0..1100).map(|i| format!("import missing{i}\n")).collect();
    let mut base = MIXED.to_vec();
    base.extend([
        ("tool.py", many.as_str()),
        ("one.py", "import two\n"),
        ("two.py", "two = 2\n"),
    ]);
    let [v, ..] = web(&base, &[CLOSES]);
    assert_eq!(v["status"], "regression");
    let [v, ..] = web(&base, &[("two.py", "import one\n")]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["newly_observed"], json!([["one.py", "two.py"]]));
}

#[test]
fn a_rust_project_that_cannot_be_followed_is_announced() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    for (path, text) in MIXED {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let scan = || {
        let mut scan = Command::new(env!("CARGO_BIN_EXE_archtuner"));
        let output = scan.arg("scan").arg(root).output().unwrap();
        [output.stdout, output.stderr].map(|text| String::from_utf8(text).unwrap())
    };
    let [text, notes] = scan();
    let line = "Rust · 3 modules read with the Cargo.toml of engine · 0 unresolved imports";
    assert!(text.contains(line), "{text}");
    assert_eq!(notes, "");
    let base = commit(root, "base");
    fs::write(root.join("engine/Cargo.toml"), "[package\n").unwrap();
    let note =
        "note: many Rust links are missing in engine, as its Cargo.toml cannot be followed: ";
    let [text, notes] = scan();
    assert!(
        notes.contains(note) && notes.contains("engine/Cargo.toml"),
        "{notes}"
    );
    assert!(!text.contains("Rust ·"), "{text}");
    let head = commit(root, "broken");
    let output = run(root, "diff", &base, &head, &[]);
    let notes = String::from_utf8(output.stderr).unwrap();
    assert_eq!(notes.matches(note).count(), 1, "{notes}");
}

#[test]
fn a_folder_that_loses_its_manifest_does_not_borrow_the_trust_of_another() {
    let mut base = MIXED.to_vec();
    base.extend([("tools/Cargo.toml", ENGINE), ("tools/src/lib.rs", LEAF)]);
    let loose = [
        ("tools/gen/main.rs", "mod p;\nmod q;\n"),
        ("tools/gen/p.rs", "pub fn go() { crate::q::stop(1) }\n"),
        (
            "tools/gen/q.rs",
            "pub fn stop(n: u8) { if n > 1 { crate::p::go() } }\n",
        ),
    ];
    let doubts = ["main", "p", "q"]
        .map(|name| format!("language_without_open_imports tools/gen/{name}.rs:null"));
    let doubts = doubts.each_ref().map(String::as_str);
    for manifest in ["", "[package\n"] {
        let mut head = loose.to_vec();
        head.extend([("tools/Cargo.toml", manifest), ("tools/src/lib.rs", "")]);
        commits(&base, &head, "indeterminate", &doubts);
    }
}

#[test]
fn a_rust_path_without_a_target_can_hide_a_cycle() {
    let mut base = MIXED.to_vec();
    // It takes a name of the standard library through `b`, which nothing tells.
    base[4].1 = "pub struct A;\npub fn f() { crate::b::HashMap::<u8, u8>::new(); }\n";
    base[5].1 = "pub use std::collections::*;\n";
    let head = "pub use std::collections::*;\nuse crate::a::A;\npub fn t(_: A) {}\n";
    let doubt = ["new_link_reaches_open_import engine/src/a.rs:2"];
    verdict(&base, &[("engine/src/b.rs", head)], "indeterminate", &doubt);
}

#[test]
fn a_name_that_a_module_passes_on_is_a_use_of_its_file() {
    let facade = "mod orders;\nmod users;\npub use orders::Order;\npub use users::User;\n";
    let base = [
        ("web/a.ts", EMPTY),
        ("engine/Cargo.toml", ENGINE),
        ("engine/src/lib.rs", "pub mod svc;\n"),
        ("engine/src/svc/mod.rs", facade),
        (
            "engine/src/svc/orders.rs",
            "use super::User;\npub struct Order(pub Option<Box<User>>);\n",
        ),
        ("engine/src/svc/users.rs", "pub struct User;\n"),
    ];
    let both = json!([["engine/src/svc/orders.rs", "engine/src/svc/users.rs"]]);
    for path in ["super::orders::Order", "super::Order", "crate::svc::Order"] {
        let user = format!("use {path};\npub struct User(pub Option<Box<Order>>);\n");
        let head = [("engine/src/svc/users.rs", user.as_str())];
        for v in verdict(&base, &head, "regression", &[]) {
            assert_eq!(v["cycles"]["added"], both, "{path}");
            // The path shows the links of the graph, through the module.
            let steps = v["cycles"]["witnesses"][0].as_array().unwrap().iter();
            let steps = steps.map(|s| format!("{}:{}", s["file"].as_str().unwrap(), s["line"]));
            let steps: Vec<_> = steps.map(|s| s.replace("engine/src/svc/", "")).collect();
            let back = ["orders.rs:1", "mod.rs:4"];
            let start = match path {
                "super::orders::Order" => &["users.rs:1"][..],
                _ => &["users.rs:1", "mod.rs:3"],
            };
            assert_eq!(steps, [start, &back].concat(), "{path}");
        }
    }
    // By a wildcard, with the names that the module imports for itself.
    let mut base = base;
    base[3].1 = "mod orders;\nmod users;\nuse orders::Order;\nuse users::User;\npub fn f(_: Order, _: User) {}\n";
    base[4].1 = "use super::*;\npub struct Order(pub Option<Box<User>>);\n";
    let user = "use super::*;\npub struct User(pub Option<Box<Order>>);\n";
    for v in verdict(
        &base,
        &[("engine/src/svc/users.rs", user)],
        "regression",
        &[],
    ) {
        assert_eq!(v["cycles"]["added"], both);
    }
    // What the module defines itself is not passed on.
    base[3].1 =
        "mod orders;\nmod users;\npub struct Id;\npub fn f(_: orders::Order, _: users::User) {}\n";
    base[4].1 = "use super::*;\npub struct Order(pub Id);\n";
    let user = "use super::*;\npub struct User(pub Id);\n";
    verdict(&base, &[("engine/src/svc/users.rs", user)], "clear", &[]);
}

/// What `a` adds to take a name of `b` through the crate, which passes it on. A star
/// stands for a wildcard that another name already explains.
const CERTAIN: [&str; 6] = [
    "pub fn f() { crate::run(); }",
    "pub fn f() -> u8 { crate::N + crate::S }",
    "use crate::run;\npub fn f() { run(); }",
    "use super::*;\npub fn f() { run(); }",
    "use super::*;\npub fn f(_: B) {}",
    "*pub fn f(w: [W; 0]) { for W(_) in w {} }",
];
const POSSIBLE: [&str; 19] = [
    "*impl Go for A {}",
    "*pub fn f() { println!(\"{}\", run()) }",
    "*pub fn f() { println!(\"{}\", super::run()) }",
    "*pub fn f() { println!(\"{}\", crate::run()) }",
    "*pub fn f() { println!(\"{N}\") }",
    "*pub fn f(x: u8) { println!(\"{x:N$}\") }",
    "*pub fn f() { println!(\"{:?}\", 0 as *const B) }",
    "*pub fn f() { println!(\"{:?}\", None::<&'static B>) }",
    "*pub fn f(x: u8) { if let N = x {} }",
    "*pub fn f() { let _ = |k| match k { One => (), _ => () }; }",
    "*pub fn f() { 1u8.go() }",
    "*pub fn f() { 1u8.hush() }",
    "*pub fn f() { <u8>::make() }",
    "*pub fn f() -> u8 { u8::LIMIT }",
    "*pub mod run {}\npub fn f() { run(); }",
    // It is a parameter, but nothing here tells.
    "*pub fn f(run: u8) -> u8 { run }",
    "pub fn f() { use super::*; run(); }",
    "pub fn f() { use super::*; let _: Option<B> = None; }",
    "pub fn f(x: &dyn std::any::Any) { use super::*; let _ = x.is::<Own>(); 1u8.go() }",
];
const NOTHING: [&str; 7] = [
    "*",
    "*struct B;\npub fn f() { let _ = B; }",
    "*use std::fmt::Debug as B;\npub fn f(_: &dyn B) {}",
    "*pub fn f(x: Own) { x.run() }",
    "*pub fn f() { other::run() }\nmod other { pub fn run() {} }",
    "*/// Like `run` and `B`.\npub fn f() {}",
    "*#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { run(); }\n}",
];

#[test]
fn every_way_to_take_a_name_that_is_passed_on_is_seen() {
    let b = "use crate::a::A;\npub struct B;\npub struct W(pub u8);\npub enum K { One, Two }\npub trait Go { fn go(&self) {} }\nimpl Go for u8 {}\npub trait Quiet { fn hush(&self) {} }\nimpl Quiet for u8 {}\npub trait Make { const LIMIT: u8 = 1; fn make() {} }\nimpl Make for u8 {}\npub const N: u8 = 1;\npub static S: u8 = 1;\npub fn run() -> u8 { 1 }\npub fn ua(_: A) {}\n";
    let named =
        "pub use b::{B, Go, K, Make, N, S, W, run};\npub use b::K::One;\npub use b::Quiet as _;\n";
    let star = "pub use b::*;\npub use b::K::One;\n";
    let cases = CERTAIN.iter().map(|a| (a, "regression"));
    let cases = cases.chain(POSSIBLE.iter().map(|a| (a, "indeterminate")));
    let cases: Vec<_> = cases.chain(NOTHING.iter().map(|a| (a, "clear"))).collect();
    for names in [named, star] {
        let own = "pub struct Own;\nimpl Own { fn run(&self) {} }\n";
        let lib = format!("pub mod a;\npub mod b;\n{names}{own}");
        let mut base = MIXED.to_vec();
        base[3].1 = &lib;
        base[5].1 = b;
        let dir = tempdir().unwrap();
        let root = dir.path();
        for (path, text) in &base {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let scans = tempdir().unwrap();
        let before = scans.path().join("before");
        export(root, &before);
        for (i, (a, expected)) in cases.iter().enumerate() {
            let a = a.replacen(
                '*',
                "use super::*;\npub fn own(_: Own) {}\n",
                usize::from(a.starts_with('*')),
            );
            fs::write(
                root.join("engine/src/a.rs"),
                format!("pub struct A;\n{a}\n"),
            )
            .unwrap();
            let after = scans.path().join(i.to_string());
            export(root, &after);
            let v = archived(&before, &after);
            // Only the cycles matter here, not the other doubts.
            let found = match &v["cycles"] {
                c if c["added"] != json!([]) => "regression",
                c if c["newly_observed"] != json!([]) => "indeterminate",
                _ => "clear",
            };
            assert_eq!(found, *expected, "{names}{a}");
            assert_eq!(
                v["status"] == "regression",
                *expected == "regression",
                "{names}{a}"
            );
        }
    }
}

/// The crate has `b::*`, and an element of its own with a name of `b`.
#[test]
fn a_name_of_the_module_above_comes_before_its_wildcards() {
    let b =
        "use crate::a::A;\npub struct B;\npub struct Other;\npub fn run() {}\npub fn g(_: A) {}\n";
    let case = |own: &str, a: &str, status: &str| {
        let mut base = MIXED.to_vec();
        let lib = format!("pub mod a;\npub mod b;\npub use b::*;\n{own}\n");
        base[3].1 = &lib;
        base[5].1 = b;
        let a = format!("use super::*;\npub struct A;\n{a}\n");
        let [v, ..] = web(&base, &[("engine/src/a.rs", &a)]);
        assert_eq!(v["status"], status, "{own} {a}");
    };
    case("", "pub fn f(_: B) {}", "regression");
    case("pub struct B;", "pub fn f(_: B) {}", "clear");
    let outside = "pub use std::fmt::Error as B;\npub struct Own;";
    case(outside, "pub fn f(_: Own, _: B) {}", "clear");
    case("pub struct B;", "pub fn f(_: Other) {}", "regression");
    // A module and a function can have the same name.
    case(
        "pub mod run {}\npub struct Own;",
        "pub fn f(_: Own) { run() }",
        "indeterminate",
    );
}

/// A parameter of `a` has the name of a function that the crate passes on.
#[test]
fn a_cycle_that_only_a_word_suggests_is_never_certain() {
    let lib = "pub mod a;\npub mod b;\npub mod c;\npub use b::run;\npub struct Own;\n";
    let word = "use super::*;\npub struct A;\npub fn f(_: Own, run: u8) -> u8 { run }\n";
    let mut base = MIXED.to_vec();
    base[3].1 = lib;
    base[4].1 = word;
    base[5].1 = "pub fn run() {}\n";
    base.push(("engine/src/c.rs", "pub struct C;\n"));
    let back = (
        "engine/src/b.rs",
        "pub fn run() {}\npub fn g(_: crate::a::A) {}\n",
    );
    let group = json!([["engine/src/a.rs", "engine/src/b.rs"]]);
    let [v, ..] = verdict(&base, &[back], "indeterminate", &[]);
    assert_eq!(v["cycles"]["newly_observed"], group);
    let evidence = &v["cycles"]["evidence"]["head"][0];
    assert_eq!(evidence["modules"], group[0]);
    assert_eq!(evidence["changed_edge"], false);
    assert_eq!(evidence["path"].as_array().unwrap().len(), 3);
    assert_eq!(v["cycles"]["witnesses"], json!([]));
    // The file with this word is new.
    let mut without = base.clone();
    without[3].1 = "pub mod b;\npub use b::run;\npub struct Own;\n";
    without.remove(4);
    let head = [("engine/src/lib.rs", lib), ("engine/src/a.rs", word), back];
    let [v, ..] = verdict(&without, &head, "indeterminate", &[]);
    assert_eq!(v["cycles"]["newly_observed"], group);
    // It was there, and another file joins.
    let mut old = base.clone();
    old[5] = back;
    verdict(&old, &[("web/a.ts", "import './b';\n")], "clear", &[]);
    let joined = "pub fn run() { crate::c::go() }\npub fn g(_: crate::a::A) {}\n";
    let head = [
        ("engine/src/b.rs", joined),
        (
            "engine/src/c.rs",
            "pub struct C;\npub fn go() { crate::a::f(crate::Own, 1); }\n",
        ),
    ];
    // `b` and `a` meet through `c` only if the word uses `run`.
    let [v, ..] = verdict(&old, &head, "indeterminate", &[]);
    assert_eq!(
        v["cycles"]["newly_observed"][0].as_array().unwrap().len(),
        3
    );
    // The three files are in that cycle, and two of them now use each other as well.
    let mut old = base.clone();
    old[5].1 = "pub fn run() { crate::c::go() }\n";
    old[6].1 = "pub struct C;\npub fn go() {}\npub fn g(_: crate::a::A) {}\n";
    let direct = "pub fn run() { crate::c::go() }\npub fn g(_: crate::a::A) {}\n";
    let [v, ..] = verdict(&old, &[("engine/src/b.rs", direct)], "indeterminate", &[]);
    assert_eq!(
        v["cycles"]["newly_observed"][0].as_array().unwrap().len(),
        3
    );
    // Now it does.
    let mut old = base.clone();
    old[5] = back;
    let sure = "use super::*;\npub struct A;\npub fn f(_: Own) { run() }\n";
    let [v, ..] = verdict(&old, &[("engine/src/a.rs", sure)], "indeterminate", &[]);
    assert_eq!(v["cycles"]["newly_observed"], group);
    // It does not hide a certain cycle.
    let certain =
        "use super::*;\npub struct A;\npub fn f(_: Own, run: u8, _: crate::c::C) -> u8 { run }\n";
    let head = [
        back,
        ("engine/src/a.rs", certain),
        (
            "engine/src/c.rs",
            "pub struct C;\npub fn g(_: crate::a::A) {}\n",
        ),
    ];
    let [v, ..] = verdict(&base, &head, "regression", &[]);
    assert_eq!(
        v["cycles"]["added"],
        json!([["engine/src/a.rs", "engine/src/c.rs"]])
    );
    assert_eq!(v["cycles"]["newly_observed"], json!([]));
}

#[test]
fn taking_a_name_from_its_file_instead_of_the_module_above_is_not_a_new_link() {
    let lib = "pub mod a;\npub mod b;\npub use b::B;\n";
    let ways = [
        "use crate::B;\npub struct A;\npub fn f(_: B) {}\n",
        "use super::*;\npub struct A;\npub fn f(_: B) {}\n",
        "use crate::b::B;\npub struct A;\npub fn f(_: B) {}\n",
    ];
    for (i, old) in ways.into_iter().enumerate() {
        let mut base = MIXED.to_vec();
        base[3].1 = lib;
        base[4].1 = old;
        let new = ways[(i + 1) % 3];
        for v in verdict(&base, &[("engine/src/a.rs", new)], "clear", &[]) {
            assert_eq!(
                v["cycles"]["unchanged"].as_array().unwrap().len(),
                1,
                "{old}"
            );
        }
    }
}

#[test]
fn a_link_that_closes_only_an_inner_loop_does_not_change_an_outer_one() {
    let base = [
        ("web/a.ts", EMPTY),
        ("engine/Cargo.toml", ENGINE),
        ("engine/src/lib.rs", "pub mod a;\npub mod x;\n"),
        (
            "engine/src/a.rs",
            "pub mod part;\npub struct A;\npub fn f() { crate::x::go() }\n",
        ),
        (
            "engine/src/a/part.rs",
            "pub fn go(_: super::A) {}\npub fn own() {}\n",
        ),
        ("engine/src/x.rs", "pub fn go() { crate::a::part::own() }\n"),
    ];
    let down = "pub mod part;\npub struct A;\npub fn f() { crate::x::go(); part::own() }\n";
    for v in verdict(&base, &[("engine/src/a.rs", down)], "clear", &[]) {
        assert_eq!(v["edges"]["added"].as_array().unwrap().len(), 1);
        assert_eq!(v["cycles"]["unchanged"].as_array().unwrap().len(), 1);
        // The path shown goes through the other part.
        let path = v["cycles"]["evidence"]["head"][0]["path"]
            .as_array()
            .unwrap();
        assert_eq!(path.len(), 3);
    }
    // The part is in a cycle with `x`, which its holder does not join.
    let mut base = base;
    base[3].1 = "pub mod part;\npub struct A;\npub fn f() { part::go() }\n";
    base[4].1 = "pub fn go() { crate::x::go() }\npub fn own() {}\n";
    let up = "pub fn go() { crate::x::go() }\npub fn own() { let _ = super::A; }\n";
    for v in verdict(&base, &[("engine/src/a/part.rs", up)], "clear", &[]) {
        assert_eq!(
            v["cycles"]["unchanged"],
            json!([["engine/src/a/part.rs", "engine/src/x.rs"]])
        );
        assert_eq!(
            v["cycles"]["inside_rust_modules"],
            json!({"base":0,"head":1})
        );
    }
}

#[test]
fn a_call_that_finds_its_target_later_is_not_a_new_link() {
    let base = [
        ("web/a.ts", EMPTY),
        ("engine/Cargo.toml", ENGINE),
        ("engine/src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
        (
            "engine/src/a.rs",
            // The second call never has a known target.
            "pub struct A;\npub fn f(x: &dyn std::fmt::Debug) { crate::c::make().go(A); x.other() }\n",
        ),
        (
            "engine/src/b.rs",
            "use crate::a::A;\npub struct B;\nimpl B { pub fn go(&self, _: A) {} }\n",
        ),
        (
            "engine/src/c.rs",
            "use crate::b::B;\npub fn make() -> impl std::ops::Deref<Target = B> { Box::new(B) }\n",
        ),
    ];
    let known = "use crate::b::B;\npub fn make() -> B { B }\n";
    let [v, ..] = web(&base, &[("engine/src/c.rs", known)]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["cycles"]["newly_observed"].as_array().unwrap().len(), 1);
    // In a file that changes, the call is new as well.
    let base = [
        base[0],
        base[1],
        base[2],
        (
            "engine/src/a.rs",
            "pub struct A;\npub fn f(x: &dyn std::fmt::Debug) { x.other() }\n",
        ),
        (
            "engine/src/b.rs",
            "impl crate::c::C {\n    pub fn go(&self, _: crate::a::A) {}\n}\n",
        ),
        ("engine/src/c.rs", "pub struct C;\n"),
    ];
    let new = "pub struct A;\npub fn f(x: crate::c::C) { x.go(A) }\n";
    let [v, ..] = verdict(&base, &[("engine/src/a.rs", new)], "regression", &[]);
    assert_eq!(
        v["cycles"]["added"],
        json!([["engine/src/a.rs", "engine/src/b.rs"]])
    );
}

#[test]
fn an_excluded_manifest_does_not_change_the_reading_of_the_others() {
    let policy = include_str!("../examples/default-policy.json");
    let mut policy: Value = serde_json::from_str(policy).unwrap();
    policy["exclude_paths"] = json!(["engine/old"]);
    let policy = policy.to_string();
    let mut base = MIXED.to_vec();
    base.extend([
        (".archtuner/policy.json", policy.as_str()),
        ("engine/old/Cargo.toml", ENGINE),
        ("engine/old/src/lib.rs", "use crate::nowhere::Lost;\n"),
    ]);
    // Its unresolved import does not count either.
    verdict(
        &base,
        &[("engine/src/b.rs", "pub struct B;\n")],
        "clear",
        &[],
    );
    let v = commits(
        &base,
        &[("engine/old/Cargo.toml", "{{template}}\n"), CLOSES],
        "regression",
        &[],
    );
    assert!(!v.to_string().contains("engine/old"), "{v:#}");
}
