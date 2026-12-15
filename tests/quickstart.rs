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
