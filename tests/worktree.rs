//! Comparisons of files that are not committed yet, from the command line and from
//! a coding agent.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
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
    git(root, &["add", "-A", "--sparse"]);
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
    compare_with(root, base, true)
}

#[track_caller]
fn compare_with(root: &Path, base: &str, dates: bool) -> Value {
    let before = state(root);
    let v = json_of(root, &["diff", base, "--worktree", "--json"]);
    let after = state(root);
    let same = |path: &&PathBuf| match (before.get(*path), after.get(*path)) {
        (Some(old), Some(new)) if !dates => old.0 == new.0,
        (old, new) => old == new,
    };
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
    // The user can have the same commands for every project.
    let user = tempdir().unwrap();
    let config = user.path().join(".gitconfig");
    let hooks = root.join(".git/hooks").display().to_string();
    for (key, value) in [
        ("filter.spy.clean", mark.as_str()),
        ("filter.spy.required", "true"),
        ("core.fsmonitor", &monitor),
        ("core.hooksPath", &hooks.replace('\\', "/")),
    ] {
        let config = config.to_str().unwrap();
        git(root, &["config", "--file", config, key, value]);
    }
    let other = user.path().join("other-index");
    let home = [("HOME", user.path().to_str().unwrap())];
    // And a Git hook hands over what was asked for its own command.
    let caller = [
        ("GIT_INDEX_FILE", other.to_str().unwrap()),
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "filter.spy.clean"),
        ("GIT_CONFIG_VALUE_0", &mark),
        ("GIT_CONFIG_KEY_1", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_1", &monitor),
    ];
    let before = state(root);
    for variables in [&[][..], &home, &caller] {
        let output = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .args(["diff", &base, "--worktree", "--json", "--root"])
            .arg(root)
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(v["status"], "regression");
        let same = before == state(root);
        assert!(same, "a command ran or a file was written: {variables:?}");
    }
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
    commit(&inner);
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
    session(root, flags, requests, |_| ())
}

/// `between` runs before each request, with the number of answers so far.
fn session(
    root: &Path,
    flags: &[&str],
    requests: &[(&str, Value)],
    between: impl Fn(usize),
) -> Vec<Value> {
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
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut replies = Vec::new();
    for (id, (method, params)) in requests.iter().enumerate() {
        between(id);
        let mut params = params.clone();
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}});
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{request}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        replies.push(reply);
    }
    drop(input);
    assert!(server.wait().unwrap().success());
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

#[test]
fn unusual_checkouts_give_the_answer_of_the_commit() {
    let files = [
        ("app/a.ts", A),
        ("app/b.ts", B),
        ("lib/c.ts", "import '../app/a';\n"),
        ("lib/deep/d.ts", B),
    ];
    // The last one is out of the folders of a sparse checkout.
    let change = [("app/b.ts", LOOP), ("more/new.ts", "import '../app/b';\n")];
    for setup in [
        &["config", "core.splitIndex", "true"][..],
        &["sparse-checkout", "set", "--cone", "app"],
        &["sparse-checkout", "set", "--cone", "--sparse-index", "app"],
        &["config", "core.untrackedCache", "true"],
    ] {
        let (dir, base) = repo(&files);
        let root = dir.path();
        git(root, setup);
        git(root, &["update-index", "--force-write-index"]);
        write(root, &change);
        // Git itself updates the date of objects when it reads a sparse index.
        let v = compare_with(root, &base, !setup.contains(&"--sparse-index"));
        assert_eq!(v["status"], "regression", "{setup:?}");
        assert_eq!(v["files"].as_array().unwrap().len(), 2, "{setup:?}");
    }
    // Files that only this checkout ignores, then another kind of object.
    let (dir, base) = repo(&files);
    write(dir.path(), &[(".git/info/exclude", "mine.ts\n")]);
    write(dir.path(), &[("mine.ts", "import './app/a';\n"), change[0]]);
    let v = compare(dir.path(), &base);
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
    let dir = tempdir().unwrap();
    let root = dir.path();
    let init = ["init", "--template=", "-q", "--object-format=sha256"];
    git(root, &init);
    git(root, &["config", "core.autocrlf", "false"]);
    write(root, &files);
    let base = commit(root);
    assert_eq!(base.len(), 64);
    write(root, &change);
    assert_eq!(compare(root, &base)["status"], "regression");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_folder_keeps_the_case_that_git_knows() {
    let (dir, base) = repo(&[("Src/a.ts", A), ("Src/b.ts", B)]);
    let root = dir.path();
    fs::rename(root.join("Src"), root.join("other")).unwrap();
    fs::rename(root.join("other"), root.join("src")).unwrap();
    write(root, &[("src/b.ts", LOOP), ("src/c.ts", "import './a';\n")]);
    let v = compare(root, &base);
    assert_eq!(v["status"], "regression");
    assert_eq!(v["files"][1]["path"], "Src/c.ts");
}

#[test]
fn a_file_that_prevents_the_answer_is_named() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    write(root, &[("big.js", &"x;".repeat(2_200_000))]);
    let output = run(root, &["diff", "--worktree"]);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("4 MiB") && error.contains("big.js"),
        "{error}"
    );
    fs::remove_file(root.join("big.js")).unwrap();
    // Each branch gives another name to the same file.
    for (branch, name) in [("one", "one.ts"), ("two", "two.ts")] {
        git(root, &["checkout", "-q", "-b", branch, "main"]);
        git(root, &["mv", "b.ts", name]);
        commit(root);
    }
    let merge = ["-c", "user.name=x", "-c", "user.email=x@example.invalid"];
    let merge = Command::new("git")
        .current_dir(root)
        .args(merge)
        .args(["merge", "-q", "one"])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let output = run(root, &["diff", "--worktree"]);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("merge conflict in b.ts"), "{error}");
    // Once it is resolved, the files count again.
    fs::remove_file(root.join("one.ts")).unwrap();
    git(root, &["add", "-A"]);
    let v = json_of(root, &["diff", "--worktree", "--json"]);
    assert_eq!(v["status"], "clear");
}

/// The default policy, with a link that is forbidden.
fn policy() -> String {
    let text = include_str!("../examples/default-policy.json");
    let mut policy: Value = serde_json::from_str(text).unwrap();
    policy["rules"] = json!([{"id":"layer","scope":"app","phase":"invariant",
        "kind":"forbid_edge","reason":"screens do not read data",
        "parameters":{"from":"FROM","to":"TO","edge_kind":"import"}}]);
    policy.to_string()
}

/// The identifiers of two files in the map.
fn with_ids(root: &Path, policy: &str, from: &str, to: &str) -> String {
    let out = tempdir().unwrap();
    let out = out.path().join("scan");
    let output = run(root, &["scan", "--out", out.to_str().unwrap()]);
    assert!(output.status.success());
    let graph = fs::read_to_string(out.join("module-graph.json")).unwrap();
    let graph: Value = serde_json::from_str(&graph).unwrap();
    let id = |path: &str| graph["fileModules"][path].as_str().unwrap().to_owned();
    policy.replace("FROM", &id(from)).replace("TO", &id(to))
}

#[test]
fn an_agent_is_told_which_link_breaks_a_rule() {
    let files = [("b.ts", B), ("c.ts", B), (".gitignore", "")];
    let (dir, _) = repo(&files);
    let root = dir.path();
    let text = with_ids(root, &policy(), "b.ts", "c.ts");
    write(root, &[(".archtuner/policy.json", &text)]);
    let breaks = [("b.ts", "export const b = 1;\nimport './c';\n")];
    let broken = json!([{"id":"layer","reason":"screens do not read data",
        "file":"b.ts","line":2,"to":"c.ts"}]);
    // The rule is committed, or Git ignores it.
    for ignored in [true, false] {
        let list = if ignored { ".archtuner/\n" } else { "" };
        write(root, &[(".gitignore", list), files[0]]);
        commit(root);
        write(root, &breaks);
        let v = ask(root, "HEAD");
        assert_eq!(v["status"], "regression", "ignored: {ignored}");
        assert_eq!(v["broken_rules"], broken);
        assert_eq!(v["cycles"], json!([]));
        let summary = v["summary"].as_str().unwrap();
        let start = "It breaks the hard rule layer (screens do not read data) with";
        assert!(
            summary.starts_with(start) && summary.contains("b.ts:2 → c.ts"),
            "{summary}"
        );
        assert_eq!(v["omitted"], json!({"cycles":0,"doubts":0}));
        // As `mcp-config` describes the server.
        let path = root.join(".archtuner/policy.json");
        let flags = ["--policy", path.to_str().unwrap()];
        let v = ask_with(root, &flags, "HEAD");
        assert_eq!(v["data"]["broken_rules"], broken);
    }
    // A cycle is also a pair of files, but its first link was there before.
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    let mut acyclic: Value = serde_json::from_str(&policy()).unwrap();
    acyclic["rules"][0]["kind"] = json!("acyclic");
    acyclic["rules"][0]["parameters"] = json!({"projection":"imports"});
    write(root, &[(".archtuner/policy.json", &acyclic.to_string())]);
    commit(root);
    write(root, &[("b.ts", LOOP)]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "regression");
    assert_eq!(v["broken_rules"][0]["id"], "layer");
    assert_ne!(v["broken_rules"][0]["file"], "a.ts");
}

#[test]
fn an_agent_is_told_which_link_the_project_forbids() {
    let policy = |to: &str| {
        let text = include_str!("../examples/default-policy.json");
        let mut policy: Value = serde_json::from_str(text).unwrap();
        policy["forbid_links"] =
            json!([{"from":"ui","to":to,"reason":"Screens go through the services."}]);
        policy.to_string()
    };
    let own = ".archtuner/policy.json";
    let files = [("ui/a.ts", B), ("data/b.ts", B), ("services/c.ts", B)];
    let (dir, _) = repo(&files);
    let root = dir.path();
    write(root, &[(own, &policy("data"))]);
    commit(root);
    write(
        root,
        &[("ui/a.ts", "export const b = 1;\nimport '../data/b';\n")],
    );
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "regression");
    let broken = json!({"id":"ui must not use data","reason":"Screens go through the services.",
        "file":"ui/a.ts","line":2,"to":"data/b.ts"});
    assert_eq!(v["broken_rules"], json!([broken]));
    assert_eq!(
        v["summary"],
        "It breaks the rule “ui must not use data” (Screens go through the services.) with the link \
         ui/a.ts:2 → data/b.ts. Correct it, then ask again."
    );
    // The agent goes through the service.
    write(root, &[("ui/a.ts", "import '../services/c';\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "clear");
    let summary = v["summary"].as_str().unwrap();
    assert!(
        summary.starts_with("No new dependency cycle or forbidden link"),
        "{summary}"
    );
    // Many links: the first ones, and how many are left out.
    for i in 0..12 {
        write(root, &[(&format!("ui/n{i}.ts"), "import '../data/b';\n")]);
    }
    let v = ask(root, "HEAD");
    assert_eq!(v["broken_rules"].as_array().unwrap().len(), 10);
    assert_eq!(
        v["omitted"],
        json!({"cycles":0,"broken_rules":2,"doubts":0})
    );
    let summary = v["summary"].as_str().unwrap();
    assert!(
        summary.contains("See broken_rules for 11 more."),
        "{summary}"
    );
    commit(root);
    // The agent changes the rule: it is told why this is not an approval.
    write(root, &[(own, &policy("dta"))]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "indeterminate");
    let messages = v["doubts"].as_array().unwrap().iter();
    let messages: Vec<_> = messages.map(|d| d["message"].as_str().unwrap()).collect();
    let told = [
        "ui must not use data · This change removes or edits this rule",
        "ui must not use dta · This rule protects nothing",
        "different policies",
    ];
    assert_eq!(messages.len(), 3, "{messages:?}");
    let mut pairs = messages.iter().zip(told);
    assert!(pairs.all(|(m, part)| m.contains(part)), "{messages:?}");
    // Afterwards, a clear answer still warns about it.
    commit(root);
    write(root, &[("services/c.ts", "export const c = 2;\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(
        (v["status"].as_str(), &v["doubts"]),
        (Some("clear"), &json!([]))
    );
    let summary = v["summary"].as_str().unwrap();
    assert!(
        summary.ends_with("dta matches no file that ArchTuner reads."),
        "{summary}"
    );
    // Other settings are a doubt, and say nothing more once there is a fault.
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let default = include_str!("../examples/default-policy.json");
    write(
        dir.path(),
        &[(own, &default.replace("720", "721")), ("b.ts", LOOP)],
    );
    let v = ask(dir.path(), "HEAD");
    assert_eq!(
        (v["status"].as_str(), &v["doubts"]),
        (Some("regression"), &json!([]))
    );
}

/// The same question about a folder of the repository, before then after a commit.
#[track_caller]
fn ask_in_folder(root: &Path, folder: &str) -> Value {
    let base = git(root, &["rev-parse", "HEAD"]);
    let folder = root.join(folder);
    let project = folder.join(".archtuner/policy.json");
    let flags = ["--policy", project.to_str().unwrap()];
    let v = ask_with(&folder, &flags, "HEAD")["data"].take();
    let head = commit(root);
    let later = json_of(&folder, &["diff", &base, &head, "--json"]);
    assert_eq!(v["status"], later["status"], "{v}");
    v
}

#[test]
fn a_folder_with_its_own_settings_cannot_hide_a_change() {
    let files = [("pkg/a.ts", A), ("pkg/b.ts", B), ("pkg/c.ts", B)];
    let default = include_str!("../examples/default-policy.json");
    let own = "pkg/.archtuner/policy.json";
    let looped = ("pkg/b.ts", LOOP);
    // Its settings count when there are none at the top.
    let (dir, _) = repo(&files);
    let root = dir.path();
    write(root, &[(own, default)]);
    commit(root);
    write(root, &[looped]);
    assert_eq!(ask_in_folder(root, "pkg")["status"], "regression");
    // The agent changes them to leave the file out.
    write(root, &[files[1]]);
    commit(root);
    let mut policy_text: Value = serde_json::from_str(default).unwrap();
    policy_text["exclude_paths"] = json!(["b.ts"]);
    write(root, &[looped, (own, &policy_text.to_string())]);
    let v = ask_in_folder(root, "pkg");
    assert_eq!(v["status"], "indeterminate");
    let message = v["doubts"][0]["message"].as_str().unwrap();
    assert!(message.contains("different policies"), "{message}");
    // Those at the top of the repository come first, and the agent is told.
    let (dir, _) = repo(&files);
    let root = dir.path();
    let top = with_ids(root, &policy(), "pkg/b.ts", "pkg/c.ts");
    write(root, &[(own, default), (".archtuner/policy.json", &top)]);
    commit(root);
    let breaks = "import './c';\n";
    write(root, &[("pkg/b.ts", breaks)]);
    let v = ask_in_folder(root, "pkg");
    assert_eq!(v["status"], "regression");
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.contains("pkg/.archtuner is not used"), "{summary}");
    // Emptied, removed from Git and ignored, they still differ from the base.
    write(root, &[files[1]]);
    commit(root);
    git(root, &["rm", "-q", "--cached", ".archtuner/policy.json"]);
    let ignore = (".gitignore", "/.archtuner/\n");
    write(
        root,
        &[
            ("pkg/b.ts", breaks),
            (".archtuner/policy.json", default),
            ignore,
        ],
    );
    let v = &ask_with(root, &[], "HEAD")["data"];
    assert_eq!(v["status"], "indeterminate");
    // They still come first when Git never recorded them.
    let (dir, _) = repo(&files);
    let root = dir.path();
    write(root, &[(own, default), ignore]);
    commit(root);
    write(
        root,
        &[(".archtuner/policy.json", &top), ("pkg/b.ts", breaks)],
    );
    for folder in [root.to_owned(), root.join("pkg")] {
        let v = &ask_with(&folder, &[], "HEAD")["data"];
        assert_eq!(v["status"], "regression", "{folder:?}");
    }
}

/// An agent that leaves a file out in the settings of this folder.
#[track_caller]
fn excluded_in(recorded: &str, on_disk: &str) {
    let default = include_str!("../examples/default-policy.json");
    let in_folder = |name: &str| format!("{recorded}/{name}");
    let paths = ["a.ts", "b.ts", ".archtuner/policy.json"].map(in_folder);
    let (dir, _) = repo(&[(&paths[0], A), (&paths[1], B), (&paths[2], default)]);
    let root = dir.path();
    if recorded != on_disk {
        fs::rename(root.join(recorded), root.join("other")).unwrap();
        fs::rename(root.join("other"), root.join(on_disk)).unwrap();
    }
    let mut policy: Value = serde_json::from_str(default).unwrap();
    policy["exclude_paths"] = json!(["b.ts"]);
    write(root, &[(&paths[1], LOOP), (&paths[2], &policy.to_string())]);
    let v = &ask_with(&root.join(on_disk), &[], "HEAD")["data"];
    assert_eq!(v["status"], "indeterminate", "{v}");
}

#[test]
fn an_agent_cannot_change_settings_that_git_ignores() {
    let default = include_str!("../examples/default-policy.json");
    let mut excluding: Value = serde_json::from_str(default).unwrap();
    excluding["exclude_paths"] = json!(["b.ts"]);
    let excluding = excluding.to_string();
    // Created, changed or removed while the server runs.
    for (before, after) in [
        (None, Some(excluding.as_str())),
        (Some(default), Some(excluding.as_str())),
        (Some(default), None),
        (Some(default), Some(default)),
    ] {
        let files = [("a.ts", A), ("b.ts", B), (".gitignore", ".archtuner/\n")];
        let (dir, _) = repo(&files);
        let root = dir.path();
        let path = root.join(".archtuner/policy.json");
        if let Some(text) = before {
            write(root, &[(".archtuner/policy.json", text)]);
        }
        let ready = json!({"name":"arch_events","arguments":{"after":0,"limit":1}});
        let ask = json!({"name":"arch_diff","arguments":{"base":"HEAD"}});
        let requests = [("tools/call", ready), ("tools/call", ask)];
        let replies = session(root, &[], &requests, |answered| {
            if answered == 1 {
                match after {
                    Some(text) => write(root, &[(".archtuner/policy.json", text)]),
                    None => fs::remove_file(&path).unwrap(),
                }
                write(root, &[("b.ts", LOOP)]);
            }
        });
        let answer = &replies[1]["result"]["structuredContent"];
        if before == after {
            assert_eq!(answer["data"]["status"], "regression");
        } else {
            let message = answer["error"]["message"].as_str().expect("an error");
            assert!(message.starts_with("SETTINGS_CHANGED"), "{message}");
            assert!(message.contains("restart the server"), "{message}");
        }
    }
}

#[test]
fn an_agent_cannot_change_the_settings_that_the_host_gives() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let other = tempdir().unwrap();
    let default = include_str!("../examples/default-policy.json");
    write(other.path(), &[("host.json", default)]);
    let given = other.path().join("host.json");
    let flags = ["--policy", given.to_str().unwrap()];
    let ask = json!({"name":"arch_diff","arguments":{"base":"HEAD"}});
    let requests = [("tools/call", ask.clone()), ("tools/call", ask)];
    let replies = session(dir.path(), &flags, &requests, |answered| {
        write(dir.path(), &[("b.ts", LOOP)]);
        if answered == 1 {
            let text = default.replace(
                "\"rules\": []",
                "\"exclude_paths\": [\"b.ts\"], \"rules\": []",
            );
            assert_ne!(text, default);
            write(other.path(), &[("host.json", &text)]);
        }
    });
    let answers = replies.iter().map(|r| &r["result"]["structuredContent"]);
    let answers: Vec<_> = answers.collect();
    assert_eq!(answers[0]["data"]["status"], "regression");
    let message = answers[1]["error"]["message"].as_str().expect("an error");
    assert!(message.starts_with("SETTINGS_CHANGED"), "{message}");
}

#[test]
fn the_name_of_a_folder_does_not_hide_its_settings() {
    excluded_in("pkg", "pkg");
    excluded_in("p[k]g", "p[k]g");
    #[cfg(any(windows, target_os = "macos"))]
    excluded_in("Pkg", "pkg");
    // Nor can a link, which is refused like those at the top.
    let (dir, base) = repo(&[("pkg/a.ts", A), ("pkg/b.ts", B), ("other.json", "{}\n")]);
    let root = dir.path();
    let link = git(root, &["hash-object", "-w", "other.json"]);
    for path in ["pkg/.archtuner", "pkg/.archtuner/policy.json"] {
        let entry = format!("120000,{link},{path}");
        git(root, &["reset", "-q", "--mixed", &base]);
        git(root, &["update-index", "--add", "--cacheinfo", &entry]);
        git(root, &["commit", "-qm", "link"]);
        let output = run(&root.join("pkg"), &["diff", &base, "HEAD"]);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("symlink not supported"), "{path}: {error}");
    }
}

#[test]
fn many_changes_and_empty_settings_are_read() {
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", B)]);
    let root = dir.path();
    // Git warns about each of these files, more than a pipe can hold.
    git(root, &["config", "core.autocrlf", "true"]);
    for i in 0..1200 {
        let name = format!("many/a-rather-long-name-for-a-file-{i:0>60}.md");
        write(root, &[(&name, "x\n")]);
    }
    // The user ignores a file everywhere, except in this project.
    let user = tempdir().unwrap();
    write(user.path(), &[(".config/git/ignore", "new.ts\n")]);
    write(
        root,
        &[("new.ts", "import './a';\n"), ("b.ts", "import './new';\n")],
    );
    // Without the ignored file, the loop is behind an import that leads nowhere.
    for status in ["indeterminate", "regression"] {
        let output = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .args(["diff", "--worktree", "--json", "--root"])
            .arg(root)
            .env("HOME", user.path())
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(v["status"], status);
        assert!(v["files"].as_array().unwrap().len() > 1200);
        git(root, &["config", "core.excludesFile", ""]);
    }
}

#[test]
fn an_agent_sees_every_kind_of_cycle() {
    // One more file joins a loop that was there.
    let (dir, _) = repo(&[("a.ts", A), ("b.ts", LOOP), ("c.ts", "import './a';\n")]);
    let root = dir.path();
    write(root, &[("a.ts", "import './b';\nimport './c';\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "regression");
    let cycle = &v["cycles"][0];
    assert_eq!(
        (&cycle["kind"], &cycle["modules"]),
        (&json!("expanded"), &json!(3))
    );
    assert_eq!(
        cycle["path"][0],
        json!({"file":"a.ts","line":2,"to":"c.ts"})
    );
    // An import that could not be read now closes a loop, and another one does not.
    let hidden = "import '@/q';\nimport '@/r';\n";
    let (dir, _) = repo(&[("a.ts", hidden), ("b.ts", "import './a';\n"), ("c.ts", B)]);
    let root = dir.path();
    write(root, &[("a.ts", "import './b';\nimport './c';\n")]);
    let v = ask(root, "HEAD");
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["cycles"][0]["kind"], "newly_visible");
    let doubt = &v["doubts"][0];
    assert_eq!(v["doubts"].as_array().unwrap().len(), 1);
    assert_eq!(doubt["reason"], "newly_visible_link");
    assert_eq!(
        (&doubt["file"], &doubt["line"]),
        (&json!("a.ts"), &json!(1))
    );
}
