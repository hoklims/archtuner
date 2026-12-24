//! An excluded area is excluded for every command that reads a project.
use arch_engine::{
    model::Config,
    plan,
    service::{Options, Service},
    verify,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const CYCLE: [(&str, &str); 2] = [("a.ts", "import './b';\n"), ("b.ts", "import './a';\n")];

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn policy(root: &Path, excluded: &[&str]) {
    let text = include_str!("../examples/default-policy.json");
    let mut value: Value = serde_json::from_str(text).unwrap();
    if !excluded.is_empty() {
        value["exclude_paths"] = json!(excluded);
    }
    write(root, ".archtuner/policy.json", &value.to_string());
}

/// A cycle in `src`, and an old one in `legacy`.
fn project(root: &Path, excluded: &[&str]) {
    for (file, text) in CYCLE {
        write(root, &format!("src/{file}"), text);
        write(root, &format!("legacy/{file}"), text);
    }
    policy(root, excluded);
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn json_of(out: &Output) -> Value {
    let error = String::from_utf8_lossy(&out.stderr);
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{error}"))
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn owners(raw: &Value) -> Vec<String> {
    let files = raw["graph"]["fileModules"].as_object().unwrap();
    files.keys().cloned().collect()
}

#[test]
fn inspect_leaves_out_what_the_project_excludes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    project(root, &["legacy"]);
    let raw = json_of(&run(root, &["inspect", "--root", "."]));
    assert_eq!(owners(&raw), ["src/a.ts", "src/b.ts"]);
    assert!(raw["files"]["legacy/a.ts"].is_null());

    // An explicit policy replaces the one of the project, as for a scan.
    policy(&root.join("other"), &["src"]);
    let explicit = "other/.archtuner/policy.json";
    let raw = json_of(&run(
        root,
        &["inspect", "--root", ".", "--policy", explicit],
    ));
    assert_eq!(owners(&raw), ["legacy/a.ts", "legacy/b.ts"]);

    // Nothing changes without exclusions, with or without a policy.
    policy(root, &[]);
    let with = run(root, &["inspect", "--root", "."]);
    assert_eq!(owners(&json_of(&with)).len(), 4);
    fs::remove_dir_all(root.join(".archtuner")).unwrap();
    let without = run(root, &["inspect", "--root", "."]);
    assert_eq!(with.stdout, without.stdout);
    assert_eq!(stderr(&with), "");
}

/// A plan made on `base`, and its untouched `copy`.
fn planned(excluded: &[&str]) -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    project(&root.join("base"), excluded);
    project(&root.join("copy"), excluded);
    let out = run(
        root,
        &[
            "optimize",
            "--root",
            "base",
            "--state",
            "state",
            "--policy",
            "base/.archtuner/policy.json",
            "--out",
            "plan",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    dir
}

fn reconcile(root: &Path) -> Output {
    let mut args = vec!["reconcile", "--root", "base", "--candidate", "copy"];
    args.extend(["--decision", "plan/decision.json", "--option", "1"]);
    args.extend(["--full-plan", "--json"]);
    run(root, &args)
}

#[test]
fn reconcile_reuses_the_exclusions_of_the_plan() {
    let dir = planned(&["legacy"]);
    let root = dir.path();
    let before = json_of(&reconcile(root));
    assert_eq!(before["base"]["modules"], 2);
    assert_eq!(before["exclude_paths"], json!(["legacy"]));
    // Neither source, nor another file, nor a new cycle there matters.
    write(&root.join("copy"), "legacy/a.ts", "export const a = 1;\n");
    write(&root.join("copy"), "legacy/c.ts", "import './b';\n");
    write(&root.join("copy"), "legacy/notes.txt", "old");
    assert_eq!(json_of(&reconcile(root)), before);
    // The rest of the copy still counts.
    write(&root.join("copy"), "src/notes.txt", "new");
    let after = json_of(&reconcile(root));
    assert_eq!(after["outside_scope"], json!(["src/notes.txt"]));

    // A plan without exclusions says nothing about them.
    let dir = planned(&[]);
    let root = dir.path();
    let text = fs::read_to_string(root.join("plan/decision.json")).unwrap();
    assert!(!text.contains("exclude_paths"));
    write(&root.join("copy"), "legacy/notes.txt", "old");
    let v = json_of(&reconcile(root));
    assert_eq!(v["base"]["modules"], 4);
    assert_eq!(v["outside_scope"], json!(["legacy/notes.txt"]));
    assert!(v.get("exclude_paths").is_none());
}

#[test]
fn verification_ignores_changes_in_an_excluded_area() {
    let dir = tempdir().unwrap();
    let (base, copy) = (dir.path().join("base"), dir.path().join("copy"));
    project(&base, &["legacy"]);
    project(&copy, &["legacy"]);
    let file = base.join(".archtuner/policy.json");
    let cfg = Config::load(Some(&file), None, None).unwrap();
    let raw = arch_capture::capture_with_excludes(&base, &cfg.p.exclude_paths).unwrap();
    let mut report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    let action = report["recommendations"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| o["actions"].as_array().unwrap())
        .next()
        .unwrap()
        .clone();
    report["first"] = json!({"operation":action,"score":null,"value_milli_min":0});
    let check = || {
        let verifier = verify::Verifier {
            cfg: &cfg,
            root: &base,
            candidate: &copy,
            runner: "off",
            dir: &dir.path().join("logs"),
        };
        verifier.check(&raw, &report, "current").unwrap()
    };
    let before = check();
    assert_eq!(before["proof"]["verdict"], "fail");
    assert_eq!(before["proof"]["changes"], json!([]));
    write(&copy, "legacy/a.ts", "export const a = 1;\n");
    write(&copy, "legacy/notes.txt", "old");
    assert_eq!(check(), before);
    write(&copy, "src/notes.txt", "new");
    assert_eq!(check()["proof"]["changes"], json!(["src/notes.txt"]));
}

fn git(root: &Path, args: &[&str]) -> String {
    let mut all = vec!["-c", "user.name=ArchTuner tests"];
    all.extend(["-c", "user.email=tests@example.invalid"]);
    all.extend([
        "-c",
        "core.hooksPath=.git/hooks",
        "-c",
        "core.autocrlf=false",
    ]);
    all.extend(["-c", "commit.gpgSign=false"]);
    all.extend(args);
    let out = Command::new("git")
        .current_dir(root)
        .args(all)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "step"]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn comparisons_use_one_perimeter_for_both_sides() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    project(root, &["legacy"]);
    let excluded = commit(root);
    write(root, "legacy/c.ts", "import './a';\n");
    write(root, "src/c.ts", "export const c = 1;\n");
    let changed = commit(root);
    policy(root, &[]);
    let open = commit(root);
    let diff = |a: &str, b: &str| json_of(&run(root, &["diff", a, b, "--json"]));

    // A change in the excluded area is not part of the comparison.
    let v = diff(&excluded, &changed);
    let files = v["files"].as_array().unwrap();
    let files: Vec<_> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(files, ["src/c.ts"]);
    // Lifting an exclusion does not make an old cycle look new.
    let v = diff(&changed, &open);
    assert_eq!(v["cycles"]["added"], json!([]), "{v}");
    assert_eq!(v["base"]["modules"], 6);
    assert_eq!(v["status"], "indeterminate");
    // Adding one does not make a cycle look repaired.
    let v = diff(&open, &changed);
    assert_eq!(v["cycles"]["removed"], json!([]), "{v}");
    assert_eq!(v["base"]["modules"], 3);
    assert_eq!(v["status"], "indeterminate");

    // Saved scans cannot be read again, so the difference is announced.
    for (revision, name) in [(&changed, "one"), (&open, "two")] {
        git(root, &["checkout", "-q", revision]);
        let out = dir.path().join(".git").join(name);
        let out = run(root, &["scan", ".", "--out", out.to_str().unwrap()]);
        assert!(out.status.success(), "{}", stderr(&out));
    }
    let saved = [
        "diff", "--before", ".git/one", "--after", ".git/two", "--json",
    ];
    let v = json_of(&run(root, &saved));
    assert_eq!(v["cycles"]["added"], json!([]), "{v}");
    assert_eq!(v["status"], "indeterminate");
    let reasons = v["score"]["reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!("different excluded paths")), "{v}");
}

#[test]
fn a_command_says_when_an_exclusion_has_no_effect() {
    let rust = tempdir().unwrap();
    let root = rust.path();
    write(
        root,
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\n",
    );
    write(root, "src/lib.rs", "mod old;\n");
    write(root, "src/old.rs", "pub struct Old;\n");
    policy(root, &["src/old.rs"]);
    let ts = tempdir().unwrap();
    project(ts.path(), &["legacy"]);
    let state = tempdir().unwrap();
    let state = state.path().to_str().unwrap();
    let analyze = ["analyze", "--root", ".", "--state", state];
    for (root, args, notice) in [
        (root, &["scan", ".", "--json"][..], "Rust profile"),
        (root, &["inspect", "--root", "."][..], "Rust profile"),
        (ts.path(), &analyze[..], "--policy ./.archtuner/policy.json"),
    ] {
        let out = run(root, args);
        assert!(out.status.success(), "{args:?} {}", stderr(&out));
        assert!(stderr(&out).contains("exclude_paths"), "{args:?}");
        assert!(stderr(&out).contains(notice), "{args:?} {}", stderr(&out));
        policy(root, &[]);
        assert_eq!(stderr(&run(root, args)), "", "{args:?}");
        policy(root, &["src/old.rs"]);
    }
    let out = run(ts.path(), &["scan", ".", "--json"]);
    assert_eq!(stderr(&out), "");
}

#[test]
fn notes_name_the_right_remedy() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    project(&root.join("ts"), &["legacy"]);
    let rust = root.join("rust");
    write(
        &rust,
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\n",
    );
    write(&rust, "src/lib.rs", "pub struct A;\n");
    policy(&rust, &["old"]);
    let analyze = |dir: &str, more: &[&str]| {
        let state = format!("state-{dir}");
        let mut args = vec!["analyze", "--root", dir, "--state", &state];
        args.extend(more);
        let out = run(root, &args);
        assert!(out.status.success(), "{}", stderr(&out));
        stderr(&out)
    };
    // The advice works from the folder where the command was typed.
    let note = analyze("ts", &[]);
    let path = note.trim().rsplit("--policy ").next().unwrap();
    assert!(root.join(path).is_file(), "{note}");
    assert_eq!(analyze("ts", &["--policy", path]), "");
    // Naming the policy would not help in a Rust project.
    let own = "rust/.archtuner/policy.json";
    for note in [analyze("rust", &[]), analyze("rust", &["--policy", own])] {
        assert!(note.contains("Rust profile"), "{note}");
        assert!(!note.contains("--policy"), "{note}");
    }
    // The summary lists only the exclusions that were followed.
    let summary = |dir: &str| json_of(&run(root, &["scan", dir, "--json"]));
    assert_eq!(summary("ts")["exclude_paths"], json!(["legacy"]));
    assert!(summary("rust").get("exclude_paths").is_none());
    // An imported graph has no files to leave out.
    run(root, &["inspect", "--root", "ts", "--out", "graph"]);
    let graph = ["simulate", "--graph", "graph/module-graph.json"];
    let given = ["--policy", "ts/.archtuner/policy.json"];
    assert_eq!(stderr(&run(root, &graph)), "");
    let out = run(root, &[&graph[..], &given[..]].concat());
    assert!(stderr(&out).contains("imported graph"), "{}", stderr(&out));

    git(&rust, &["init", "--template=", "-q", "-b", "main"]);
    let sha = commit(&rust);
    let out = run(&rust, &["diff", &sha, &sha, "--json"]);
    assert_eq!(stderr(&out).matches("Rust profile").count(), 1);
}

#[test]
fn rust_projects_keep_their_whole_perimeter() {
    let dir = tempdir().unwrap();
    let (rust, ts) = (dir.path().join("rust"), dir.path().join("ts"));
    write(&rust, "Cargo.toml", "");
    write(&ts, "a.ts", "");
    let old = ["old".to_owned()];
    assert_eq!(verify::perimeter(&old, &[&ts, &ts]), old);
    for roots in [[&rust, &rust], [&rust, &ts], [&ts, &rust]] {
        let roots = roots.map(|r| r.as_path());
        assert!(verify::perimeter(&old, &roots).is_empty());
    }
}

#[test]
fn reconcile_rejects_an_invalid_exclusion() {
    let dir = planned(&["legacy"]);
    let file = dir.path().join("plan/decision.json");
    let plan: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    for bad in [json!(["../src"]), json!([""]), json!("src"), json!([1])] {
        let mut plan = plan.clone();
        plan["exclude_paths"] = bad;
        fs::write(&file, plan.to_string()).unwrap();
        let error = stderr(&reconcile(dir.path()));
        assert!(error.contains("INVALID_PLAN: exclude_paths"), "{error}");
    }
}

#[test]
fn comparisons_survive_a_move_out_of_an_excluded_area() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    for (file, text) in CYCLE {
        write(root, &format!("legacy/{file}"), text);
    }
    let only_old = commit(root);
    project(root, &["legacy"]);
    write(root, "src/moved.ts", "export const moved = 'one';\n");
    let both = commit(root);
    fs::rename(root.join("src/moved.ts"), root.join("legacy/moved.ts")).unwrap();
    let moved = commit(root);
    let diff = |a: &str, b: &str| {
        let out = run(root, &["diff", a, b, "--json"]);
        assert!(out.status.success(), "{}", stderr(&out));
        json_of(&out)
    };
    // The base has nothing else to read: the two sides cannot be compared.
    let v = diff(&only_old, &both);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["base"]["modules"], 2);
    let reasons = v["score"]["reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!("different excluded paths")), "{v}");
    // Then nothing is hidden from the list of files either.
    write(root, "legacy/a.ts", "export const a = 1;\n");
    let edited = commit(root);
    let v = diff(&only_old, &edited);
    let files = v["files"].as_array().unwrap();
    assert!(files.iter().any(|f| f["path"] == "legacy/a.ts"), "{v}");
    // A file that leaves the perimeter is still part of the change.
    let v = diff(&both, &moved);
    assert_eq!(v["files"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["files"][0]["previous"], "src/moved.ts");
}

#[test]
fn the_service_checks_a_copy_within_the_same_perimeter() {
    let dir = tempdir().unwrap();
    let (base, copy) = (dir.path().join("base"), dir.path().join("copy"));
    project(&base, &["legacy"]);
    project(&copy, &["legacy"]);
    write(&copy, "legacy/notes.ts", "import './a';\n");
    let service = Service::open(Options {
        policy: Some(base.join(".archtuner/policy.json")),
        root: base,
        state: dir.path().join("state"),
        candidate: Some(copy.clone()),
        runner: "off".into(),
        forecast: None,
        catalog: None,
        actor: "client".into(),
    })
    .unwrap();
    let cfg = &service.config;
    let args = json!({"source_id":"current","policy_id":"current","forecast_id":"current"});
    let snapshot = service.cli_job("arch_analyze", args).unwrap().1;
    let raw = service.raw().unwrap();
    let mut report = plan::compute(cfg, &raw, 10, "maintenance", 500, true).unwrap();
    let action = report["recommendations"]["options"][0]["actions"][0].clone();
    report["first"] = json!({"operation":action,"score":null,"value_milli_min":0});
    // Advisory projects never open a claim by themselves, so hold one here.
    let db = service.db().unwrap();
    db.put("report", "p", &report).unwrap();
    let opts = &service.opts;
    let host = json!([cfg, opts.candidate, opts.runner, arch_engine::build_id()]);
    let lease = json!({"claim_id":"c","epoch":1,"actor":"client","zone":cfg.zone(),"plan_id":"p",
        "host":arch_engine::hash("host", &host),"until":arch_engine::now() + 600,
        "snapshot_id":snapshot["snapshot_id"]});
    db.put("meta", "active", &lease).unwrap();
    // The identifier is the one a scan of the copy would give.
    let seen = arch_capture::capture_with_excludes(&copy, &cfg.p.exclude_paths).unwrap();
    let args =
        json!({"claim_id":"c","epoch":1,"plan_id":"p","candidate_id":Config::source_id(&seen)});
    let (_, proof) = service.cli_job("arch_verify", args).unwrap();
    assert_eq!(proof["result"], "fail", "{proof}");
}
