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
