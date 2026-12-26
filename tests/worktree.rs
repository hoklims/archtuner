//! Comparisons of files that are not committed yet, from the command line and from
//! a coding agent.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::{TempDir, tempdir};

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=ArchTuner tests"])
        .args(["-c", "user.email=tests@example.invalid"])
        .args(["-c", "core.hooksPath=.git/hooks"])
        .args(["-c", "commit.gpgSign=false"])
        .args(args)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "git {args:?}: {error}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn commit(root: &Path) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "state"]);
    git(root, &["rev-parse", "HEAD"])
}

fn repo(files: &[(&str, &str)]) -> (TempDir, String) {
    let dir = tempdir().unwrap();
    git(dir.path(), &["init", "--template=", "-q", "-b", "main"]);
    git(dir.path(), &["config", "core.autocrlf", "false"]);
    write(dir.path(), files);
    let base = commit(dir.path());
    (dir, base)
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .args(args)
        .arg("--root")
        .arg(root)
        .output()
        .unwrap()
}

#[track_caller]
fn json_of(root: &Path, args: &[&str]) -> Value {
    let output = run(root, args);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {error}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Every file with its content and date, to see that nothing was written.
fn state(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut all = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                folders.push(path);
            } else {
                let date = entry.metadata().unwrap().modified().unwrap();
                all.insert(path.clone(), (fs::read(path).unwrap(), date));
            }
        }
    }
    all
}

/// The answer before a commit, checked against the same files once committed.
#[track_caller]
fn compare(root: &Path, base: &str) -> Value {
    let before = state(root);
    let v = json_of(root, &["diff", base, "--worktree", "--json"]);
    let after = state(root);
    let same = |path: &&PathBuf| before.get(*path) == after.get(*path);
    let written: Vec<_> = before
        .keys()
        .chain(after.keys())
        .filter(|p| !same(p))
        .collect();
    assert!(written.is_empty(), "written: {written:?}");
    assert_eq!(v["head"]["commit"], Value::Null);
    assert_eq!(v["head"]["worktree"], true);
    assert_eq!(v["base"]["commit"], base);
    let head = commit(root);
    let mut later = json_of(root, &["diff", base, &head, "--json"]);
    assert_eq!(later["head"]["worktree"], false);
    later["head"]["commit"] = Value::Null;
    later["head"]["worktree"] = json!(true);
    assert_eq!(v, later);
    v
}

const A: &str = "import './b';\n";
const B: &str = "export const b = 1;\n";
const LOOP: &str = "import './a';\nexport const b = 1;\n";

#[test]
fn a_loop_is_seen_before_any_commit_then_gone_once_fixed() {
    let (dir, base) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    write(root, &[("b.ts", LOOP)]);
    // The last commit is the default base.
    let v = json_of(root, &["diff", "--worktree", "--json"]);
    assert_eq!(v["status"], "regression");
    let first = &v["cycles"]["witnesses"][0][0];
    assert_eq!(first["file"], "b.ts");
    assert_eq!(first["line"], 1);
    assert_eq!(first["to"], "a.ts");
    write(root, &[("b.ts", "export const b = 2;\n")]);
    let v = json_of(root, &["diff", "--worktree", "--json"]);
    assert_eq!(v["status"], "clear");
    assert_eq!(compare(root, &base)["files"].as_array().unwrap().len(), 1);
}

#[test]
fn every_kind_of_change_gives_the_answer_of_the_commit() {
    let long = "export const text = 'the same words';\n".repeat(20);
    let (dir, base) = repo(&[
        ("a.ts", A),
        ("b.ts", B),
        ("old.ts", &long),
        ("gone.ts", "import './a';\n"),
        ("staged.ts", B),
        ("App.vue", "x\n"),
        ("folder/index.ts", B),
        (".gitignore", "ignored.ts\nbuild-output/\n"),
    ]);
    let root = dir.path();
    fs::remove_file(root.join("gone.ts")).unwrap();
    fs::remove_file(root.join("old.ts")).unwrap();
    // A folder becomes a file.
    fs::remove_dir_all(root.join("folder")).unwrap();
    write(
        root,
        &[
            ("b.ts", LOOP),
            ("moved/new name.ts", &long),
            ("staged.ts", "import './a';\n"),
            ("folder", "x\n"),
            ("né.ts", "import './b';\n"),
            ("App.vue", "y\n"),
            ("ignored.ts", "import './a';\n"),
            ("build-output/x.ts", "import '../a';\n"),
        ],
    );
    // What is staged does not matter, only the files do.
    git(root, &["add", "staged.ts"]);
    write(root, &[("staged.ts", "import './b';\n")]);
    let v = compare(root, &base);
    assert_eq!(v["status"], "regression");
    let files = v["files"].as_array().unwrap();
    let paths: Vec<_> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    let expected = [
        "App.vue",
        "b.ts",
        "folder",
        "folder/index.ts",
        "gone.ts",
        "moved/new name.ts",
        "né.ts",
        "staged.ts",
    ];
    assert_eq!(paths, expected);
}

#[test]
fn an_edit_of_the_same_size_right_after_the_commit_is_seen() {
    for _ in 0..5 {
        let (dir, base) = repo(&[("a.ts", A), ("b.ts", "import './c';\n"), ("c.ts", B)]);
        write(dir.path(), &[("b.ts", "import './a';\n")]);
        assert_eq!(compare(dir.path(), &base)["status"], "regression");
    }
}

#[test]
fn line_endings_follow_the_settings_of_the_project() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B), ("App.vue", "x\n")]);
    let root = dir.path();
    git(root, &["config", "core.autocrlf", "true"]);
    let base = commit_empty(root);
    // Only the line endings change, so Git sees no change.
    write(root, &[("App.vue", "x\r\n"), ("a.ts", "import './b';\r\n")]);
    let v = json_of(root, &["diff", "--worktree", "--json"]);
    assert_eq!(v["files"], json!([]));
    write(
        root,
        &[("b.ts", "import './a';\r\nexport const b = 1;\r\n")],
    );
    assert_eq!(compare(root, &base)["status"], "regression");
}

fn commit_empty(root: &Path) -> String {
    git(root, &["commit", "-q", "--allow-empty", "-m", "settings"]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn no_command_of_the_project_runs() {
    let (dir, base) = repo(&[
        ("a.ts", A),
        ("b.ts", B),
        (".gitattributes", "*.ts filter=spy\n"),
    ]);
    let root = dir.path();
    let spy = root
        .join(".git/spy")
        .display()
        .to_string()
        .replace('\\', "/");
    let mark = format!("sh -c 'echo x >> \"{spy}\"; cat'");
    git(root, &["config", "filter.spy.clean", &mark]);
    git(root, &["config", "filter.spy.required", "true"]);
    let hook = root.join(".git/hooks/post-index-change");
    let monitor = root.join(".git/hooks/monitor");
    for file in [&hook, &monitor] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, format!("#!/bin/sh\necho x >> '{spy}'\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let monitor = monitor.display().to_string().replace('\\', "/");
    git(root, &["config", "core.fsmonitor", &monitor]);
    write(root, &[("b.ts", LOOP), ("new.ts", "import './a';\n")]);
    let before = state(root);
    let v = json_of(root, &["diff", &base, "--worktree", "--json"]);
    assert_eq!(v["status"], "regression");
    assert!(before == state(root), "a command ran or a file was written");
    // The spy works: adding the same files with Git calls it.
    git(root, &["add", "-A"]);
    assert!(root.join(".git/spy").is_file());
}

#[test]
fn a_branch_is_compared_from_where_it_started() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "work"]);
    write(root, &[("c.ts", "import './a';\n")]);
    commit(root);
    git(root, &["checkout", "-q", "main"]);
    write(root, &[("only-main.ts", "import './a';\n")]);
    commit(root);
    git(root, &["checkout", "-q", "work"]);
    write(root, &[("b.ts", "import './c';\n")]);
    let args = ["pr", "--base", "main", "--worktree", "--json"];
    let v = json_of(root, &args);
    assert_eq!(v["status"], "regression");
    let files = v["files"].as_array().unwrap();
    let paths: Vec<_> = files.iter().map(|f| &f["path"]).collect();
    assert_eq!(paths, ["b.ts", "c.ts"]);
    let output = run(root, &["pr", "--base", "main", "--worktree", "--markdown"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("→ Head working tree"), "{text}");
    // A folder and a linked checkout read the same project.
    let folder = root.join("folder");
    fs::create_dir(&folder).unwrap();
    let mut inside = json_of(&folder, &args);
    assert_eq!(inside["status"], "regression");
    inside["head"] = v["head"].clone();
    assert_eq!(inside, v);
    let other = tempdir().unwrap();
    let linked = other.path().join("linked");
    let path = linked.to_str().unwrap();
    git(root, &["worktree", "add", "-q", "--detach", path, "work"]);
    write(&linked, &[("b.ts", "import './c';\n")]);
    assert_eq!(json_of(&linked, &args)["status"], "regression");
    assert_eq!(json_of(&linked, &args)["files"], v["files"]);
}

#[test]
fn another_repository_inside_the_project_is_left_out() {
    let (dir, base) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    let inner = root.join("inner");
    fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "--template=", "-q"]);
    write(&inner, &[("x.ts", "import '../a';\n")]);
    write(root, &[("b.ts", LOOP)]);
    let v = json_of(root, &["diff", &base, "--worktree", "--json"]);
    assert_eq!(v["status"], "regression");
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
}

#[test]
fn impossible_requests_are_explained() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let empty = tempdir().unwrap();
    for (root, args, message) in [
        (
            dir.path(),
            &["diff", "HEAD", "HEAD", "--worktree"][..],
            "--worktree is the head",
        ),
        (
            dir.path(),
            &["pr", "4", "--worktree"],
            "supplies its own base and head",
        ),
        (dir.path(), &["pr", "--worktree"], "missing --base"),
        (
            dir.path(),
            &["diff", "nowhere", "--worktree"],
            "cannot resolve commit nowhere",
        ),
        (empty.path(), &["diff", "--worktree"], "commit HEAD"),
    ] {
        let output = run(root, args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(error.contains(message), "{args:?}: {error}");
    }
}

/// Ask as a coding agent does, through the server that `mcp-config` describes.
fn mcp(root: &Path, flags: &[&str], requests: &[(&str, Value)]) -> Vec<Value> {
    let dir = tempdir().unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .args(["mcp", "--stdio", "--root"])
        .arg(root)
        .arg("--state")
        .arg(dir.path().join("state"))
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    for (id, (method, params)) in requests.iter().enumerate() {
        let mut params = params.clone();
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}});
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = server.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let replies = text.lines().map(|l| serde_json::from_str(l).unwrap());
    let replies: Vec<Value> = replies.collect();
    assert_eq!(replies.len(), requests.len(), "{replies:?}");
    replies
}

#[track_caller]
fn ask_with(root: &Path, flags: &[&str], base: &str) -> Value {
    let call = json!({"name":"arch_diff","arguments":{"base":base}});
    let reply = mcp(root, flags, &[("tools/call", call)]).remove(0);
    let result = &reply["result"];
    let text = result["content"][0]["text"].as_str().expect("a text");
    let answer: Value = serde_json::from_str(text).unwrap();
    assert_eq!(answer, result["structuredContent"]);
    assert_eq!(result["isError"], answer["ok"] == false);
    answer
}

/// The answer to an agent, checked against the one to a person.
#[track_caller]
fn ask(root: &Path, base: &str) -> Value {
    let before = state(root);
    let mut answer = ask_with(root, &[], base);
    assert!(before == state(root), "the project was written");
    let data = answer["data"].take();
    let person = json_of(root, &["pr", "--base", base, "--worktree", "--json"]);
    assert_eq!(data["status"], person["status"], "{data}");
    assert_eq!(data["base"], person["base"]["commit"]);
    let files = person["files"].as_array().unwrap();
    assert_eq!(data["changed_files"]["count"], files.len());
    data
}

#[test]
fn an_agent_finds_its_loop_corrects_it_and_asks_again() {
    let (dir, base) = repo(&[("a.ts", A), ("b.ts", "import './c';\n"), ("c.ts", B)]);
    let root = dir.path();
    write(root, &[("c.ts", "export const c = 1;\nimport './a';\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "regression");
    let cycle = json!({"kind":"new","modules":3,"starts_with_new_link":true,"path":[
        {"file":"c.ts","line":2,"to":"a.ts"},
        {"file":"a.ts","line":1,"to":"b.ts"},
        {"file":"b.ts","line":1,"to":"c.ts"}]});
    assert_eq!(v["cycles"], json!([cycle]));
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.contains("c.ts:2 → a.ts"), "{summary}");
    write(root, &[("c.ts", "export const c = 2;\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "clear");
    assert_eq!(v["cycles"], json!([]));
    assert_eq!(v["doubts"], json!([]));
    assert_eq!(v["changed_files"], json!({"count":1,"in_map":1}));
    // Once committed, the last commit is no longer where the work started.
    commit(root);
    let v = ask(root, "HEAD");
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.starts_with("Nothing was compared"), "{summary}");
    let v = ask(root, &base);
    assert_eq!(v["changed_files"]["count"], 1);
}

#[test]
fn an_agent_is_told_why_there_is_a_doubt() {
    let open = "export const load = (name: string) => import(name);\n";
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B), ("c.ts", B)]);
    let root = dir.path();
    write(root, &[("c.ts", open)]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "indeterminate");
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.starts_with("Not an approval"), "{summary}");
    let doubt = &v["doubts"][0];
    assert_eq!(doubt["reason"], "open_import_changed");
    assert_eq!(
        (&doubt["file"], &doubt["line"]),
        (&json!("c.ts"), &json!(1))
    );
    let message = doubt["message"].as_str().unwrap();
    assert!(message.starts_with("c.ts:1 · "), "{message}");
    // More than an agent needs to read at once.
    let many: String = (0..14).map(|i| format!("import(name{i});\n")).collect();
    write(root, &[("c.ts", &many)]);
    let v = ask(root, "HEAD");
    assert_eq!(v["doubts"].as_array().unwrap().len(), 10);
    assert_eq!(v["omitted"], json!({"cycles":0,"doubts":4}));
    // Another language has no list of doubts, and still says why.
    let manifest = "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n";
    let (dir, _) = repo(&[
        ("Cargo.toml", manifest),
        ("src/lib.rs", "mod a;\n"),
        ("src/a.rs", ""),
    ]);
    write(dir.path(), &[("src/a.rs", "use crate::missing::X;\n")]);
    let v = ask(dir.path(), "HEAD");
    assert_eq!(v["status"], "indeterminate");
    let doubt = &v["doubts"][0];
    assert_eq!(doubt["reason"], "unresolved_reference");
    assert_eq!(
        (&doubt["file"], &doubt["line"]),
        (&json!("src/a.rs"), &json!(1))
    );
}

#[test]
fn an_agent_cannot_hide_a_loop_behind_new_settings() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    let output = run(root, &["init"]);
    assert!(output.status.success());
    commit(root);
    let policy = root.join(".archtuner/policy.json");
    let text = fs::read_to_string(&policy).unwrap();
    let mut changed: Value = serde_json::from_str(&text).unwrap();
    changed["exclude_paths"] = json!(["b.ts"]);
    fs::write(&policy, changed.to_string()).unwrap();
    write(root, &[("b.ts", LOOP)]);
    let project = ["--policy", policy.to_str().unwrap()];
    let v = &ask_with(root, &project, "HEAD")["data"];
    assert_eq!(v["status"], "indeterminate");
    let message = v["doubts"][0]["message"].as_str().unwrap();
    assert!(message.contains("different policies"), "{message}");
    // Settings that the host gives from elsewhere hold for both versions.
    let other = tempdir().unwrap();
    let given = other.path().join("policy.json");
    fs::write(&given, text).unwrap();
    let given = ["--policy", given.to_str().unwrap()];
    let v = &ask_with(root, &given, "HEAD")["data"];
    assert_eq!(v["status"], "regression");
}

#[test]
fn an_agent_gets_errors_that_it_can_act_on() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let v = ask_with(dir.path(), &[], "nowhere");
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "DIFF_FAILED");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("cannot resolve commit nowhere"),
        "{message}"
    );
    let v = ask_with(dir.path(), &[], "--output=x");
    assert_eq!(v["error"]["message"], "expected a single Git revision");
    let plain = tempdir().unwrap();
    write(plain.path(), &[("a.ts", A)]);
    let v = ask_with(plain.path(), &[], "HEAD");
    assert_eq!(v["error"]["code"], "DIFF_FAILED");
    // The other tools still answer, and this one is declared as read-only.
    let events = json!({"name":"arch_events","arguments":{"after":0,"limit":1}});
    let requests = [("tools/list", json!({})), ("tools/call", events)];
    let replies = mcp(dir.path(), &[], &requests);
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    let tool = tools.iter().find(|t| t["name"] == "arch_diff").unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(replies[1]["result"]["isError"], false);
}
