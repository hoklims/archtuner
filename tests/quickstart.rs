use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::tempdir;

fn run(root: &Path, args: &[&str], ok: bool) -> Output {
    let v = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        v.status.success(),
        ok,
        "{:?}: stdout {} stderr {}",
        args,
        String::from_utf8_lossy(&v.stdout),
        String::from_utf8_lossy(&v.stderr)
    );
    v
}

fn fixture(root: &Path) {
    fs::write(root.join("a.ts"), "import './b';").unwrap();
    fs::write(root.join("b.ts"), "import './a';").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"postinstall":"echo executed > unexpected"}}"#,
    )
    .unwrap();
}

fn rust_fixture(root: &Path, source: &str) {
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), source).unwrap();
}

#[test]
fn strict_distinguishes_complete_missing_and_portable_imports() {
    let t = tempdir().unwrap();
    let r = t.path();
    rust_fixture(r, "pub fn f() {}");
    let args = ["check", "--strict", "--json"];
    let out = run(r, &args, true);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["check_status"], "pass");
    assert_eq!(v["check_passed"], true);
    assert_eq!(v["strict"], true);
    assert_eq!(v["cycle_witness"], serde_json::json!([]));

    fs::write(r.join("src/lib.rs"), "use crate::missing::Item;").unwrap();
    let advisory = run(r, &["check", "--json"], true);
    let a: Value = serde_json::from_slice(&advisory.stdout).unwrap();
    assert_eq!(a["check_passed"], true);
    assert_eq!(a["imports_complete"], false);
    assert_eq!(a["score"]["coverage_bp"], 10000);
    let out = run(r, &args, false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["score"], a["score"]);
    assert_eq!(v["check_status"], "indeterminate");
    assert_eq!(v["check_passed"], false);
    assert_eq!(v["reason"], "incomplete import coverage");
    assert!(String::from_utf8_lossy(&out.stderr).contains("indeterminate"));

    let portable = tempdir().unwrap();
    fixture(portable.path());
    let out = run(portable.path(), &args, false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["unresolved_imports"], 0);
    assert_eq!(v["imports_complete"], false);
    assert_eq!(v["advisory"], true);
    assert_eq!(v["check_status"], "indeterminate");
    assert_eq!(v["check_passed"], false);
    assert_eq!(v["cycle_witness"].as_array().unwrap().len(), 2);
    run(r, &["scan", "--strict"], false);
    run(r, &["validate", "--strict"], false);
}

#[test]
fn strict_retains_observed_failures_on_partial_graphs() {
    let t = tempdir().unwrap();
    let r = t.path();
    fixture(r);
    let out = run(
        r,
        &["check", "--strict", "--max-drift", "0", "--json"],
        false,
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["imports_complete"], false);
    assert_eq!(v["check_status"], "fail");
    assert_eq!(v["reason"], "drift exceeds threshold");
    assert_eq!(v["check_passed"], false);
}

#[test]
fn strict_glob_matches_named_at_the_same_drift_threshold() {
    let t = tempdir().unwrap();
    let r = t.path();
    rust_fixture(r, "pub mod a; pub mod b;");
    fs::write(
        r.join("src/b.rs"),
        "use crate::a::from_a; pub fn from_b()->u8{2} pub fn read()->u8{from_a()}",
    )
    .unwrap();
    let check = |import: &str| {
        fs::write(
            r.join("src/a.rs"),
            format!(
                "use crate::b::{import}; pub fn from_a()->u8{{1}} pub fn read()->u8{{from_b()}}"
            ),
        )
        .unwrap();
        let out = run(
            r,
            &["check", "--max-drift", "50", "--strict", "--json"],
            false,
        );
        assert_eq!(out.status.code(), Some(1));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["check_status"], "fail");
        assert_eq!(v["cycle_modules"], 2);
        assert_eq!(v["imports_complete"], true);
        assert_eq!(v["cycle_witness"].as_array().unwrap().len(), 2);
        (v["score"].clone(), v["cycle_witness"].clone())
    };
    assert_eq!(check("from_b"), check("*"));
}

#[test]
fn strict_explains_ambiguous_imports_in_both_formats() {
    let t = tempdir().unwrap();
    let r = t.path();
    rust_fixture(r, "mod a; mod b; mod c;");
    fs::write(
        r.join("src/a.rs"),
        "use crate::b::*;\nuse crate::c::*;\nfn run(){f()}",
    )
    .unwrap();
    for file in ["src/b.rs", "src/c.rs"] {
        fs::write(r.join(file), "pub fn f(){}").unwrap();
    }
    let out = run(r, &["check", "--strict", "--json"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["check_status"], "indeterminate");
    assert_eq!(
        v["import_issues"][0],
        serde_json::json!({"file":"src/a.rs","line":1,"reason":"ambiguous_glob"})
    );
    let text = run(r, &["check", "--strict"], false);
    assert!(String::from_utf8_lossy(&text.stdout).contains("src/a.rs:2   ambiguous_glob"));
}

#[test]
fn cycle_witness_closes_the_path_and_locates_each_edge() {
    let t = tempdir().unwrap();
    let r = t.path();
    rust_fixture(r, "pub mod a; pub mod b; pub mod c;");
    fs::write(r.join("src/a.rs"), "use crate::b::B;\npub struct A;").unwrap();
    fs::write(r.join("src/b.rs"), "pub struct B;\nuse crate::c::C;").unwrap();
    fs::write(r.join("src/c.rs"), "pub struct C;\n\nuse crate::a::A;").unwrap();
    let expected = serde_json::json!([
        {"from":"a","to":"b","file":"src/a.rs","line":1},
        {"from":"b","to":"c","file":"src/b.rs","line":2},
        {"from":"c","to":"a","file":"src/c.rs","line":3}
    ]);
    for cmd in ["scan", "check"] {
        let out = run(r, &[cmd, "--json"], true);
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["cycle_witness"], expected);
        let text = run(r, &[cmd], true);
        assert!(
            String::from_utf8_lossy(&text.stdout)
                .contains("src/a.rs:1 → src/b.rs:2 → src/c.rs:3 → src/a.rs")
        );
    }
}

#[test]
fn no_setup_and_no_overwrite() {
    let t = tempdir().unwrap();
    let r = t.path();
    fixture(r);
    let no_args = run(r, &[], true);
    assert!(String::from_utf8_lossy(&no_args.stdout).contains("2 modules in cycles"));
    assert_eq!(fs::read_dir(r).unwrap().count(), 3);
    let report = run(r, &[".", "--json", "--out", "map"], true);
    let v: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(v["cycle_modules"], 2);
    assert_eq!(v["edges"], 2);
    assert_eq!(v["imports_complete"], false);
    assert_eq!(v["profile"], "portable-static-v1");
    assert_eq!(v["advisory"], true);
    for f in [
        "summary.json",
        "architecture.html",
        "observed.architecture.json",
        "module-graph.json",
        "coverage.json",
    ] {
        assert!(r.join("map").join(f).is_file());
    }
    fs::write(r.join("map/summary.json"), "preserve").unwrap();
    run(r, &["scan", ".", "--out", "map"], false);
    assert_eq!(
        fs::read_to_string(r.join("map/summary.json")).unwrap(),
        "preserve"
    );
}

#[test]
fn threshold_and_project_settings() {
    let t = tempdir().unwrap();
    let r = t.path();
    fixture(r);
    run(r, &["check", "--max-drift", "100"], true);
    let out = run(r, &["check", "--json", "--max-drift", "0"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["check_passed"], false);
    assert_eq!(v["reason"], "drift exceeds threshold");
    run(r, &["check", "--max-drift", "101"], false);
    run(r, &["init"], true);
    let path = r.join(".archtuner/policy.json");
    fs::write(&path, "{}").unwrap();
    run(r, &["init"], true);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    run(r, &["scan"], false);
    run(r, &["check", "--policy", "missing.json"], false);
}

#[test]
fn mcp_configs_are_scoped_and_never_request_a_runner() {
    let t = tempdir().unwrap();
    let r = t.path().join("two words");
    fs::create_dir(&r).unwrap();
    run(&r, &["init"], true);
    for client in ["codex", "vscode", "cursor", "claude"] {
        let out = run(&r, &["mcp-config", "--client", client], true);
        let (doc, key): (Value, _) = match client {
            "codex" => (
                toml::from_str(std::str::from_utf8(&out.stdout).unwrap()).unwrap(),
                "mcp_servers",
            ),
            _ => (
                serde_json::from_slice(&out.stdout).unwrap(),
                if client == "vscode" {
                    "servers"
                } else {
                    "mcpServers"
                },
            ),
        };
        let server = &doc[key]["archtuner"];
        assert!(Path::new(server["command"].as_str().unwrap()).is_file());
        assert_eq!(
            server["args"][3],
            r.canonicalize().unwrap().to_str().unwrap()
        );
        let a = server["args"].as_array().unwrap();
        assert!(a.contains(&Value::from("--policy")));
        assert!(!a.contains(&Value::from("--runner")));
    }
}

#[test]
fn unsupported_and_mixed_repositories() {
    let t = tempdir().unwrap();
    let r = t.path();
    run(r, &["scan"], false);
    fixture(r);
    fs::write(r.join("Cargo.toml"), "invalid manifest").unwrap();
    run(r, &["scan"], false);
    run(r, &["scan", "--portable"], true);
    run(r, &["mcp-config", "--client", "invalid"], false);
    run(r, &["init", "--runner", "cargo"], false);
    assert!(!r.join(".archtuner").exists());
    assert!(!r.join("unexpected").exists());
}

#[cfg(unix)]
#[test]
fn init_rejects_linked_settings() {
    let local = tempdir().unwrap();
    let outside = tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), local.path().join(".archtuner")).unwrap();
    run(local.path(), &["init"], false);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn portable_zero_edge_unresolved_guard_prevents_false_green() {
    let t = tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("src")).unwrap();
    fs::write(
        r.join("src/a.ts"),
        "import { b } from '@unconfigured/b';\nexport const a = b;\n",
    )
    .unwrap();
    fs::write(r.join("src/b.ts"), "export const b = 1;\n").unwrap();

    // `scan` succeeds (exit 0) but must not claim check_passed=true on an empty unresolved graph.
    let scan_out = run(r, &["scan", "--json"], true);
    let s: Value = serde_json::from_slice(&scan_out.stdout).unwrap();
    assert_eq!(s["modules"], 2);
    assert_eq!(s["edges"], 0);
    assert_eq!(s["unresolved_imports"], 1);
    assert_eq!(s["check_status"], "indeterminate");
    assert_eq!(s["check_passed"], false);
    assert!(
        s["reason"]
            .as_str()
            .unwrap()
            .contains("no local imports resolved")
    );

    // `check` must exit nonzero with indeterminate verdict instead of false green.
    let check_out = run(r, &["check", "--json"], false);
    let c: Value = serde_json::from_slice(&check_out.stdout).unwrap();
    assert_eq!(c["check_status"], "indeterminate");
    assert_eq!(c["check_passed"], false);

    // Adding tsconfig paths resolves the local edge and allows non-strict check to pass.
    fs::write(
        r.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@unconfigured/*":["src/*"]}}}"#,
    )
    .unwrap();
    let resolved_out = run(r, &["check", "--json"], true);
    let ok: Value = serde_json::from_slice(&resolved_out.stdout).unwrap();
    assert_eq!(ok["edges"], 1);
    assert_eq!(ok["unresolved_imports"], 0);
    assert_eq!(ok["check_status"], "pass");
    assert_eq!(ok["check_passed"], true);
}

#[test]
fn portable_token_limit_resilience_and_policy_exclude_paths() {
    let t = tempdir().unwrap();
    let r = t.path();
    fs::create_dir(r.join("src")).unwrap();
    fs::create_dir(r.join("docs")).unwrap();
    fs::write(
        r.join("src/a.ts"),
        "import { b } from './b.js';\nexport const a = b;\n",
    )
    .unwrap();
    fs::write(r.join("src/b.ts"), "export const b = 1;\n").unwrap();
    fs::write(r.join("docs/bundle.js"), "x;".repeat(100_005)).unwrap();

    // Scan succeeds gracefully even with an oversized token file, recording the limitation.
    let scan_out = run(r, &["scan", "--json"], true);
    let s: Value = serde_json::from_slice(&scan_out.stdout).unwrap();
    assert_eq!(s["modules"], 2);
    assert_eq!(s["edges"], 1);
    assert_eq!(s["unresolved_imports"], 1);
    assert_eq!(s["import_issues"][0]["reason"], "token_limit_exceeded");

    // Strict check still fails closed because capture is incomplete.
    let strict_out = run(r, &["check", "--strict", "--json"], false);
    let st: Value = serde_json::from_slice(&strict_out.stdout).unwrap();
    assert_eq!(st["check_status"], "indeterminate");
    assert_eq!(st["check_passed"], false);

    // Configuring exclude_paths in .archtuner/policy.json skips docs/ cleanly.
    run(r, &["init"], true);
    let mut policy: Value =
        serde_json::from_str(&fs::read_to_string(r.join(".archtuner/policy.json")).unwrap())
            .unwrap();
    policy["exclude_paths"] = serde_json::json!(["docs/"]);
    fs::write(r.join(".archtuner/policy.json"), policy.to_string()).unwrap();

    let clean_out = run(r, &["scan", "--json"], true);
    let clean: Value = serde_json::from_slice(&clean_out.stdout).unwrap();
    assert_eq!(clean["modules"], 2);
    assert_eq!(clean["edges"], 1);
    assert_eq!(clean["unresolved_imports"], 0);
}
