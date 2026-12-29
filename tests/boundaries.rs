//! `forbid_links`: a part of the project must not use another one.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const RULE: &str = "src/ui must not use src/data";
const REASON: &str = "Screens go through the services.";
const SETTINGS: &str = ".archtuner/policy.json";
/// A screen that uses a service, and a service that uses the data.
const LAYERS: [(&str, &str); 4] = [
    ("src/ui/a.ts", "import '../services/s';\n"),
    ("src/ui/b.ts", "export const b = 1;\n"),
    ("src/services/s.ts", "import '../data/db';\n"),
    ("src/data/db.ts", "export const db = 1;\n"),
];
/// The same screen, once it also reads the data.
const SHORTCUT: (&str, &str) = (
    "src/ui/a.ts",
    "import '../services/s';\nimport '../data/db';\n",
);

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

/// The default settings with these rules.
fn policy(rules: &[(&str, &str)]) -> String {
    let text = include_str!("../examples/default-policy.json");
    let mut policy: Value = serde_json::from_str(text).unwrap();
    let rule = |(from, to): &(&str, &str)| json!({"from":from,"to":to,"reason":REASON});
    policy["forbid_links"] = rules.iter().map(rule).collect();
    policy.to_string()
}

/// A repository whose screens must not use the data.
fn repo(files: &[(&str, &str)]) -> TempDir {
    repo_with(&[("src/ui", "src/data")], files)
}

fn repo_with(rules: &[(&str, &str)], files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    git(dir.path(), &["init", "--template=", "-q", "-b", "main"]);
    git(dir.path(), &["config", "core.autocrlf", "false"]);
    write(dir.path(), files);
    write(dir.path(), &[(SETTINGS, &policy(rules))]);
    commit(dir.path());
    dir
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[track_caller]
fn json_of(root: &Path, args: &[&str]) -> Value {
    let output = run(root, args);
    let error = String::from_utf8_lossy(&output.stderr);
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {error}"))
}

fn text_of(root: &Path, args: &[&str]) -> String {
    String::from_utf8(run(root, args).stdout).unwrap()
}

/// What this change does to the last commit, which then receives it.
#[track_caller]
fn change(root: &Path, files: &[(&str, &str)]) -> Value {
    write(root, files);
    let v = json_of(root, &["diff", "--worktree", "--json"]);
    commit(root);
    let mut later = json_of(root, &["diff", "HEAD~1", "HEAD", "--json"]);
    later["head"]["commit"] = Value::Null;
    later["head"]["worktree"] = json!(true);
    assert_eq!(v, later);
    v
}

/// The new forbidden links, as `file:line → target`.
fn added(v: &Value) -> Vec<String> {
    let links = v["forbidden_links"]["added"].as_array().unwrap();
    let text = |l: &Value| {
        assert_eq!(l["reason"], REASON);
        let [file, to] = ["file", "to"].map(|k| l[k].as_str().unwrap().to_owned());
        format!("{file}:{} → {to}", l["line"])
    };
    links.iter().map(text).collect()
}

fn doubts(v: &Value) -> Vec<&str> {
    let doubts = v["doubts"].as_array().unwrap().iter();
    doubts.map(|d| d["reason"].as_str().unwrap()).collect()
}

#[test]
fn a_new_forbidden_link_is_a_regression_with_its_place_and_its_reason() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    write(root, &[SHORTCUT]);
    let blocked = run(root, &["diff", "--worktree", "--fail-on-regression"]);
    assert!(!blocked.status.success());
    let text = String::from_utf8(blocked.stdout).unwrap();
    let markdown = text_of(root, &["diff", "--worktree", "--markdown"]);
    let v = change(root, &[]);
    assert_eq!(v["status"], "regression");
    assert_eq!(
        v["forbidden_links"],
        json!({"added":[{"from":"src/ui/a.ts","to":"src/data/db.ts","file":"src/ui/a.ts","line":2,
            "rule":RULE,"reason":REASON}],"newly_visible":[],"existing":0,"without_effect":[]})
    );
    assert_eq!(v["cycles"]["added"], json!([]));
    let line = format!("Forbidden link: src/ui/a.ts:2 → src/data/db.ts · {RULE}: {REASON}");
    assert!(text.contains(&line), "{text}");
    for part in ["src/ui/a.ts:2", "src/data/db.ts", RULE, REASON] {
        assert!(markdown.contains(part), "{part}: {markdown}");
    }
}

#[test]
fn a_change_that_follows_the_rules_is_clear() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    let v = change(
        root,
        &[
            ("src/ui/b.ts", "import '../services/s';\n"),
            ("src/services/t.ts", "import '../data/db';\n"),
            ("src/data/more.ts", "import './db';\n"),
        ],
    );
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
    assert_eq!(added(&v), [""; 0]);
}

#[test]
fn an_old_forbidden_link_is_not_blamed_on_a_new_change() {
    let mut files = LAYERS;
    files[0] = SHORTCUT;
    let dir = repo(&files);
    let root = dir.path();
    let old = |v: &Value| {
        assert_eq!((v["status"].as_str(), doubts(v)), (Some("clear"), vec![]));
        assert_eq!(v["forbidden_links"]["existing"], 1);
    };
    old(&change(root, &[("src/ui/b.ts", "export const b = 2;\n")]));
    // Its line moves, then its file does.
    let text = format!("// Moved.\n{}", SHORTCUT.1);
    old(&change(root, &[(SHORTCUT.0, &text)]));
    git(root, &["mv", "src/ui/a.ts", "src/ui/main.ts"]);
    old(&change(root, &[]));
    git(root, &["mv", "src/data/db.ts", "src/data/base.ts"]);
    let next = "import '../services/s';\nimport '../data/base';\n";
    old(&change(
        root,
        &[
            ("src/ui/main.ts", next),
            ("src/services/s.ts", "import '../data/base';\n"),
        ],
    ));
    let seen = text_of(root, &["diff", "HEAD~1", "HEAD"]);
    assert!(
        seen.contains("Forbidden links that were already there: 1"),
        "{seen}"
    );
    // It does not hide the next one.
    let v = change(root, &[("src/ui/b.ts", "import '../data/base';\n")]);
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["src/ui/b.ts:1 → src/data/base.ts"]);
    assert_eq!(v["forbidden_links"]["existing"], 1);
}

#[test]
fn a_file_that_moves_follows_the_rules_of_its_new_place() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    // A service becomes a screen: its link to the data was allowed.
    git(root, &["mv", "src/services/s.ts", "src/ui/s.ts"]);
    let v = change(root, &[("src/ui/a.ts", "import './s';\n")]);
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["src/ui/s.ts:1 → src/data/db.ts"]);
    // What a screen used becomes data.
    git(root, &["mv", "src/ui/b.ts", "src/services/b.ts"]);
    change(root, &[("src/ui/a.ts", "import '../services/b';\n")]);
    git(root, &["mv", "src/services/b.ts", "src/data/b.ts"]);
    let v = change(root, &[("src/ui/a.ts", "import '../data/b';\n")]);
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["src/ui/a.ts:1 → src/data/b.ts"]);
}

#[test]
fn a_link_for_types_only_counts_and_each_rule_speaks_for_itself() {
    let rules = [("src/ui", "src/data"), ("src", "src/data/db.ts")];
    let dir = repo_with(&rules, &LAYERS);
    let root = dir.path();
    let text = "import '../services/s';\nimport type { db } from '../data/db';\n";
    let v = change(root, &[("src/ui/a.ts", text)]);
    assert_eq!(v["status"], "regression");
    let link = "src/ui/a.ts:2 → src/data/db.ts";
    assert_eq!(added(&v), [link, link]);
    // The service was already there.
    assert_eq!(v["forbidden_links"]["existing"], 1);
}

#[test]
fn a_rule_that_protects_nothing_is_reported() {
    let rules = [("src/ui", "src/dta")];
    let dir = repo(&LAYERS);
    let root = dir.path();
    // The one who writes it is told at once.
    let v = change(root, &[(SETTINGS, &policy(&rules)), SHORTCUT]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), ["rule_removed", "rule_without_effect"]);
    let useless =
        json!([{"rule":"src/ui must not use src/dta","reason":REASON,"empty":["src/dta"]}]);
    assert_eq!(v["forbidden_links"]["without_effect"], useless);
    let warning =
        "src/ui must not use src/dta · This rule protects nothing: src/dta matches no file";
    let text = text_of(root, &["diff", "HEAD~1", "HEAD"]);
    assert_eq!(text.matches(warning).count(), 1, "{text}");
    // Later changes are not blamed for it, and it stays visible.
    let v = change(root, &[("src/ui/b.ts", "export const b = 2;\n")]);
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
    assert_eq!(v["forbidden_links"]["without_effect"], useless);
    for format in ["--markdown", "--root=."] {
        let args = ["diff", "HEAD~1", "HEAD", format];
        let args = if format == "--markdown" {
            &args[..]
        } else {
            &args[..3]
        };
        let text = text_of(root, args)
            .replace("<code>", "")
            .replace("</code>", "");
        assert_eq!(text.matches(warning).count(), 1, "{text}");
    }
}

#[test]
fn a_change_that_empties_a_rule_is_not_clear() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    git(root, &["mv", "src/ui", "src/views"]);
    let v = change(root, &[("src/views/a.ts", SHORTCUT.1)]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), ["rule_without_effect"]);
}

#[test]
fn changing_the_rules_does_not_hide_a_link() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    // The rule goes away with the link that breaks it.
    let v = change(root, &[(SETTINGS, &policy(&[])), SHORTCUT]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), ["rule_removed"]);
    assert_eq!(
        (&v["doubts"][0]["rule"], &v["doubts"][0]["detail"]),
        (&json!(RULE), &json!(REASON))
    );
    assert_eq!(v["forbidden_links"], Value::Null);
    // A new rule finds an old link: a doubt about the settings, not a fault.
    let v = change(root, &[(SETTINGS, &policy(&[("src/ui", "src/data")]))]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), &v["forbidden_links"]["existing"]),
        (0, &json!(1))
    );
    // The link of the same change breaks the new rule.
    let more = [("src/ui", "src/data"), ("src/data", "src/services")];
    let v = change(
        root,
        &[
            (SETTINGS, &policy(&more)),
            ("src/services/pure.ts", "export const p = 1;\n"),
            ("src/data/db.ts", "import '../services/pure';\n"),
        ],
    );
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["src/data/db.ts:1 → src/services/pure.ts"]);
}

#[test]
fn a_link_that_was_there_unseen_is_a_doubt() {
    let mut files = LAYERS;
    files[1].1 = "const name = '../data/db';\nimport(name);\n";
    let dir = repo(&files);
    let root = dir.path();
    let v = change(root, &[("src/ui/b.ts", "import('../data/db');\n")]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), ["forbidden_link_newly_visible"]);
    assert_eq!(added(&v), [""; 0]);
    assert_eq!(v["doubts"][0]["file"], "src/ui/b.ts");
    assert_eq!(v["doubts"][0]["to"], "src/data/db.ts");
}

#[test]
fn a_file_that_is_not_read_can_break_a_rule() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    let page = "<script>import '../data/db'</script>\n";
    let v = change(root, &[("src/ui/Page.vue", page)]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(doubts(&v), ["unread_file_in_rule"]);
    assert_eq!(v["doubts"][0]["file"], "src/ui/Page.vue");
    assert_eq!(v["doubts"][0]["rule"], RULE);
    // The rule says nothing of these.
    let v = change(
        root,
        &[
            ("src/services/Page.vue", page),
            ("src/ui/a.test.ts", "import '../data/db';\n"),
            ("src/ui/a.css", "a {}\n"),
            ("src/ui/__snapshots__/a.test.ts.snap", "exports[1] = 1;\n"),
            ("src/ui/notes.md", "Notes.\n"),
        ],
    );
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
    fs::remove_file(root.join("src/ui/Page.vue")).unwrap();
    assert_eq!(change(root, &[])["status"], "clear");
    // A target that is not read hides the link.
    let v = change(
        root,
        &[
            ("src/data/Store.vue", "<script></script>\n"),
            ("src/ui/b.ts", "import '../data/Store.vue';\n"),
        ],
    );
    assert_eq!(v["status"], "indeterminate");
}

#[test]
fn scan_and_check_show_every_forbidden_link() {
    let mut files = LAYERS;
    files[0] = SHORTCUT;
    let dir = repo(&files);
    let root = dir.path();
    let link =
        json!({"file":"src/ui/a.ts","line":2,"to":"src/data/db.ts","rule":RULE,"reason":REASON});
    let v = json_of(root, &["scan", "--json"]);
    assert_eq!(v["forbidden_links"]["total"], 1);
    assert_eq!(v["forbidden_links"]["links"], json!([link]));
    let rule = json!({"from":"src/ui","to":"src/data","reason":REASON,"files":[2,1],"links":1});
    assert_eq!(v["forbidden_links"]["rules"], json!([rule]));
    let text = text_of(root, &["scan"]);
    let line = format!("  src/ui/a.ts:2 → src/data/db.ts   {RULE}: {REASON}");
    assert!(
        text.contains("Forbidden links: 1") && text.contains(&line),
        "{text}"
    );
    let failed = run(root, &["check"]);
    let error = String::from_utf8_lossy(&failed.stderr);
    assert!(!failed.status.success());
    assert!(
        error.contains("check failed: a link that forbid_links"),
        "{error}"
    );

    write(root, &LAYERS);
    assert!(run(root, &["check"]).status.success());
    assert!(text_of(root, &["scan"]).contains("Forbidden links: 0"));
    // A wrong name never passes a check.
    write(root, &[(SETTINGS, &policy(&[("src/iu", "src/dta")]))]);
    let unsure = run(root, &["check"]);
    let error = String::from_utf8_lossy(&unsure.stderr);
    assert!(!unsure.status.success());
    assert!(
        error.contains("check indeterminate: a rule of forbid_links"),
        "{error}"
    );
    let text = text_of(root, &["scan"]);
    assert!(
        text.contains("Warning: src/iu must not use src/dta · This rule protects"),
        "{text}"
    );
}

#[test]
fn nothing_changes_without_a_rule() {
    let dir = repo_with(&[], &LAYERS);
    let root = dir.path();
    let v = json_of(root, &["scan", "--json"]);
    assert_eq!(v["forbidden_links"], Value::Null);
    let text = include_str!("../examples/default-policy.json");
    write(root, &[(SETTINGS, text)]);
    assert_eq!(v, json_of(root, &["scan", "--json"]));
    assert!(!text_of(root, &["scan"]).contains("Forbidden"));
    let v = change(root, &[SHORTCUT]);
    assert_eq!(v["status"], "clear");
    assert_eq!(v["forbidden_links"], Value::Null);
}

#[test]
fn a_wrong_rule_is_refused_with_its_place() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    let good = json!({"from":"src/ui","to":"src/data","reason":REASON});
    let refused = |rule: Value, why: &str| {
        let mut v: Value = serde_json::from_str(&policy(&[])).unwrap();
        v["forbid_links"] = json!([good, rule]);
        write(root, &[(SETTINGS, &v.to_string())]);
        let output = run(root, &["scan"]);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && error.contains(why), "{error}");
    };
    let rule = |from: &str, to: &str, reason: &str| json!({"from":from,"to":to,"reason":reason});
    refused(rule("src/ui", "../data", "x"), "rule 2: to must be a path");
    refused(
        rule("C:\\src", "src/data", "x"),
        "rule 2: from must be a path",
    );
    refused(
        rule("src/ui", "src/ui", "x"),
        "rule 2: from and to are the same",
    );
    refused(
        rule("src/ui", "src/data", " "),
        "rule 2: the reason is empty",
    );
    refused(
        rule("src/ui", "src/data", "a\nb"),
        "rule 2: the reason must be one line",
    );
    refused(good.clone(), "rule 2: it is there twice");
    refused(
        json!({"from":"src/ui","to":"src/data"}),
        "missing field `reason`",
    );
    refused(
        json!({"form":"src/ui","to":"src/data","reason":"x"}),
        "unknown field `form`",
    );
}

#[test]
fn the_rules_of_a_folder_speak_of_its_own_files() {
    let inside = LAYERS.map(|(path, text)| (format!("app/{path}"), text));
    let files: Vec<_> = inside.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    let mut settings: Value = serde_json::from_str(&policy(&[("src/ui/", "src/data")])).unwrap();
    settings["exclude_paths"] = json!(["src/old"]);
    let settings = settings.to_string();
    // Git records the settings of the folder, or ignores them.
    for ignored in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--template=", "-q", "-b", "main"]);
        git(root, &["config", "core.autocrlf", "false"]);
        write(root, &files);
        let list = if ignored { ".archtuner/\n" } else { "" };
        write(
            root,
            &[
                (".gitignore", list),
                ("app/.archtuner/policy.json", &settings),
            ],
        );
        commit(root);
        write(
            root,
            &[
                ("app/src/ui/a.ts", SHORTCUT.1),
                ("app/src/old/x.ts", "import './y';\n"),
                ("app/src/old/y.ts", "import './x';\n"),
            ],
        );
        let app = root.join("app");
        let v = json_of(&app, &["diff", "--worktree", "--json"]);
        assert_eq!(v["status"], "regression", "ignored: {ignored}");
        assert_eq!(added(&v), ["app/src/ui/a.ts:2 → app/src/data/db.ts"]);
        assert_eq!(v["cycles"]["added"], json!([]));
        let v = json_of(&app, &["scan", "--json"]);
        assert_eq!(v["forbidden_links"]["total"], 1);
    }
}

#[test]
fn saved_scans_and_an_explicit_policy_follow_the_rules() {
    let dir = repo_with(&[], &LAYERS);
    let root = dir.path();
    let rules = tempdir().unwrap();
    let rules = rules.path().join("policy.json");
    fs::write(&rules, policy(&[("src/ui", "src/data")])).unwrap();
    let given = ["--policy", rules.to_str().unwrap()];
    let out = tempdir().unwrap();
    let scan = |name: &str| {
        let path = out.path().join(name).to_str().unwrap().to_owned();
        assert!(
            run(root, &["scan", "--out", &path, given[0], given[1]])
                .status
                .success()
        );
        path
    };
    let before = scan("before");
    write(root, &[SHORTCUT]);
    let after = scan("after");
    let link = ["src/ui/a.ts:2 → src/data/db.ts"];
    let v = json_of(
        root,
        &["diff", "--before", &before, "--after", &after, "--json"],
    );
    assert_eq!(
        (v["status"].as_str(), added(&v)),
        (Some("regression"), link.map(String::from).to_vec())
    );
    let v = json_of(root, &["diff", "--worktree", "--json", given[0], given[1]]);
    assert_eq!(
        (v["status"].as_str(), added(&v)),
        (Some("regression"), link.map(String::from).to_vec())
    );
}

#[test]
fn a_rust_project_has_the_same_rules() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "pub mod data;\npub mod ui;\n"),
        ("src/ui.rs", "pub mod page;\n"),
        ("src/ui/page.rs", "pub fn page() {}\n"),
        ("src/data.rs", "pub fn read() {}\n"),
    ];
    let dir = repo_with(&[("src/ui", "src/data.rs")], &files);
    let root = dir.path();
    let v = change(
        root,
        &[(
            "src/ui/page.rs",
            "use crate::data::read;\npub fn page() {\n    read()\n}\n",
        )],
    );
    assert_eq!(
        v["head"]["profile"], "syn-rust-local-default-v1",
        "{}",
        v["head"]
    );
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["src/ui/page.rs:1 → src/data.rs"]);
}

#[test]
fn a_rust_project_in_a_folder_has_the_same_rules() {
    let manifest = "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    let files = [
        ("web/a.ts", "export const a = 1;\n"),
        ("core/Cargo.toml", manifest),
        ("core/src/lib.rs", "pub mod data;\npub mod ui;\n"),
        (
            "core/src/ui.rs",
            "use crate::data::lost;\npub fn page() { crate::data::gone() }\n",
        ),
        ("core/src/data.rs", "pub fn read() {}\n"),
    ];
    let dir = repo_with(&[("core/src/ui.rs", "core/src/data.rs")], &files);
    let root = dir.path();
    // The names that are missing could lead anywhere.
    let scan = json_of(root, &["scan", ".", "--json"]);
    // Only one of them is an import.
    assert_eq!(scan["import_issues"].as_array().unwrap().len(), 1);
    assert_eq!(
        scan["forbidden_links"]["unresolved"],
        json!({"count":2,"items":[
            {"file":"core/src/ui.rs","line":1},
            {"file":"core/src/ui.rs","line":2}
        ]})
    );
    // A path that only the Rust profile follows.
    let direct =
        "use crate::data::lost;\npub fn page() { crate::data::gone(); crate::data::read() }\n";
    let v = change(root, &[("core/src/ui.rs", direct)]);
    assert_eq!(v["status"], "regression");
    assert_eq!(added(&v), ["core/src/ui.rs:2 → core/src/data.rs"]);
}

#[test]
fn the_page_shows_the_forbidden_link() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    write(root, &[SHORTCUT]);
    let out = tempdir().unwrap();
    let out = out.path().join("review");
    assert!(
        run(
            root,
            &["diff", "--worktree", "--out", out.to_str().unwrap()]
        )
        .status
        .success()
    );
    let page = fs::read_to_string(out.join("architecture.html")).unwrap();
    // The script writes the link from the data of the page.
    assert!(page.contains("'Lien interdit · '+l.file+':'+l.line+' → '+l.to"));
    assert!(page.contains("for(const l of links.added") && page.contains(REASON));
}

#[test]
fn the_advice_never_proposes_a_forbidden_link() {
    let files = [
        (
            "src/ui/a.ts",
            "import { b } from '../data/b';\nexport interface Shape { x: number }\nexport const a = () => b;\n",
        ),
        (
            "src/data/b.ts",
            "import { a } from '../ui/a';\nexport const b = 1;\nexport const f = () => a();\n",
        ),
    ];
    let advice = |rules: &[(&str, &str)]| {
        let dir = repo_with(rules, &files);
        let state = tempdir().unwrap();
        let out = state.path().join("out");
        let paths = [state.path().join("state"), out.clone()];
        let [state, out_flag] = paths.each_ref().map(|p| p.to_str().unwrap());
        let args = [
            "optimize", "--root", ".", "--policy", SETTINGS, "--state", state,
        ];
        let output = run(dir.path(), &[&args[..], &["--out", out_flag]].concat());
        assert!(output.status.success());
        let v: Value =
            serde_json::from_slice(&fs::read(out.join("decision.json")).unwrap()).unwrap();
        let text = fs::read_to_string(out.join("recommendations.md")).unwrap();
        (v["recommendations"].clone(), text)
    };
    let kinds = |v: &Value| -> Vec<String> {
        let options = v["options"].as_array().unwrap().iter();
        let kinds = options.map(|o| o["actions"][0]["kind"].as_str().unwrap().to_owned());
        kinds.collect()
    };
    let (free, _) = advice(&[]);
    assert_eq!(
        kinds(&free),
        ["introduce_port", "merge_modules", "introduce_port"]
    );
    assert_eq!(free["excluded"], json!([]));
    // The contract can live next to the data, not next to the screen.
    let (v, text) = advice(&[("src/data", "src/ui")]);
    assert_eq!(kinds(&v), ["introduce_port"]);
    let created = v["options"][0]["actions"][0]["create"].as_object().unwrap();
    assert!(
        created
            .values()
            .all(|f| f.as_str().unwrap().starts_with("src/data/"))
    );
    let excluded = v["excluded"].as_array().unwrap();
    assert!(!excluded.is_empty() && excluded.iter().all(|e| e["reason"] == "forbidden_link"));
    assert!(text.contains("les liens que le projet interdit"), "{text}");
}

#[test]
fn a_change_of_language_support_does_not_accuse_anyone() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "pub mod data;\npub mod ui;\n"),
        ("src/ui.rs", "pub fn page() {}\n"),
        ("src/data.rs", "pub fn read() {}\n"),
    ];
    let dir = repo_with(&[("src/ui.rs", "src/data.rs")], &files);
    let root = dir.path();
    let out = tempdir().unwrap();
    let scan = |name: &str, more: &[&str]| {
        let path = out.path().join(name).to_str().unwrap().to_owned();
        assert!(
            run(root, &[&["scan", "--out", &path], more].concat())
                .status
                .success()
        );
        path
    };
    let before = scan("before", &["--portable"]);
    write(
        root,
        &[("src/ui.rs", "pub fn page() { crate::data::read() }\n")],
    );
    let after = scan("after", &[]);
    let v = json_of(
        root,
        &["diff", "--before", &before, "--after", &after, "--json"],
    );
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), doubts(&v)),
        (0, vec!["forbidden_link_newly_visible"])
    );
}

#[test]
fn a_file_with_two_doubts_is_named_once() {
    let mut files = LAYERS.to_vec();
    files.push(("src/ui/Page.vue", "<script></script>\n"));
    files.push(("src/main.ts", "import './ui/Page.vue';\n"));
    let dir = repo(&files);
    let page = "<script>import '../data/db'</script>\n";
    let v = change(dir.path(), &[("src/ui/Page.vue", page)]);
    assert_eq!(
        (v["status"].as_str(), doubts(&v)),
        (Some("indeterminate"), vec!["unread_file_changed"])
    );
}

/// The base of these tests: a screen that already uses the data.
fn old_link() -> TempDir {
    let mut files = LAYERS;
    files[0] = SHORTCUT;
    repo(&files)
}

#[test]
fn a_folder_that_moves_with_its_rule_brings_its_old_links() {
    let old = |v: &Value| {
        assert_eq!(v["status"], "indeterminate");
        assert_eq!(
            (added(v).len(), &v["forbidden_links"]["existing"]),
            (0, &json!(1))
        );
        assert_eq!(doubts(v), ["rule_removed"]);
    };
    let dir = old_link();
    let root = dir.path();
    git(root, &["mv", "src", "app"]);
    old(&change(
        root,
        &[(SETTINGS, &policy(&[("app/ui", "app/data")]))],
    ));
    // Only one end moves.
    let dir = old_link();
    let root = dir.path();
    git(root, &["mv", "src/data", "src/store"]);
    let moved = [
        (SETTINGS, policy(&[("src/ui", "src/store")])),
        ("src/ui/a.ts", SHORTCUT.1.replace("data", "store")),
        ("src/services/s.ts", LAYERS[2].1.replace("data", "store")),
    ];
    let moved: Vec<_> = moved.iter().map(|(p, t)| (*p, t.as_str())).collect();
    old(&change(root, &moved));
    // The settings move with the folder that they describe.
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"]);
    git(root, &["config", "core.autocrlf", "false"]);
    let policy = policy(&[("src/ui", "src/data")]);
    let files = [
        LAYERS[1],
        LAYERS[2],
        LAYERS[3],
        SHORTCUT,
        (SETTINGS, &policy),
    ];
    let files = files.map(|(path, text)| (format!("app/{path}"), text));
    let files: Vec<_> = files.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    write(root, &files);
    commit(root);
    git(root, &["mv", "app", "web"]);
    commit(root);
    let v = json_of(&root.join("web"), &["diff", "HEAD~1", "HEAD", "--json"]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), &v["forbidden_links"]["existing"]),
        (0, &json!(1))
    );
}

#[test]
fn an_import_of_types_that_is_not_resolved_is_a_doubt() {
    let mut files = LAYERS.to_vec();
    files.push((
        "src/data/shape.d.ts",
        "export interface Shape { x: number }\n",
    ));
    files.push((
        "package.json",
        "{\"dependencies\":{\"react\":\"19.0.0\"}}\n",
    ));
    let dir = repo(&files);
    let root = dir.path();
    let clear = |v: &Value| assert_eq!((v["status"].as_str(), doubts(v)), (Some("clear"), vec![]));
    for target in ["../data/shape", "@data/db", "../data/Store.vue"] {
        let text = format!("import type {{ Shape }} from '{target}';\n");
        let v = change(root, &[("src/ui/b.ts", &text)]);
        assert_eq!(v["status"], "indeterminate", "{target}");
        assert_eq!(doubts(&v), ["type_import_in_rule"], "{target}");
        assert_eq!(
            (&v["doubts"][0]["file"], &v["doubts"][0]["line"]),
            (&json!("src/ui/b.ts"), &json!(1))
        );
        // Afterwards it is no longer the work of the change.
        clear(&change(
            root,
            &[("src/ui/b.ts", &format!("// Moved.\n{text}"))],
        ));
        change(root, &[("src/ui/b.ts", LAYERS[1].1)]);
    }
    // Neither a declared package nor a part that no rule watches.
    clear(&change(
        root,
        &[
            ("src/ui/b.ts", "import type { FC } from 'react';\n"),
            (
                "src/services/s.ts",
                "import '../data/db';\nimport type { X } from '@data/db';\n",
            ),
        ],
    ));
}

#[test]
fn a_link_for_types_that_becomes_visible_is_a_doubt() {
    let mut files = LAYERS;
    files[1].1 = "import type { Db } from '@data/db';\n";
    let dir = repo(&files);
    let root = dir.path();
    let alias = r#"{"compilerOptions":{"paths":{"@data/*":["./src/data/*"]}}}"#;
    let v = change(root, &[("tsconfig.json", alias)]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), doubts(&v)),
        (0, vec!["forbidden_link_newly_visible"])
    );
    // A real import in the place of the old one is new.
    let dir = repo(&files);
    let v = change(dir.path(), &[("src/ui/b.ts", "import '../data/db';\n")]);
    assert_eq!(
        (v["status"].as_str(), added(&v).len()),
        (Some("regression"), 1)
    );
}

#[test]
fn a_file_that_was_not_read_before_is_not_accused() {
    let mut files = LAYERS.to_vec();
    let text = "import '../data/db';\nexport const one = 1;\nexport const two = 2;\n";
    files.push(("src/ui/password.ts", text));
    let dir = repo(&files);
    let root = dir.path();
    git(root, &["mv", "src/ui/password.ts", "src/ui/form.ts"]);
    let v = change(root, &[]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), doubts(&v)),
        (0, vec!["forbidden_link_newly_visible"])
    );
}

#[test]
fn a_file_in_a_language_that_is_not_read_is_a_doubt() {
    let mut files = LAYERS.to_vec();
    files.push(("src/ui/build/gen.py", "x = 1\n"));
    let dir = repo(&files);
    let root = dir.path();
    for path in ["src/ui/Page.kt", "src/ui/page.dart", "src/ui/build/gen.py"] {
        let v = change(root, &[(path, "import data.db\n")]);
        assert_eq!(
            (v["status"].as_str(), doubts(&v)),
            (Some("indeterminate"), vec!["unread_file_in_rule"]),
            "{path}"
        );
    }
    // In a Rust project too.
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "pub mod data;\npub mod ui;\n"),
        ("src/ui.rs", "pub mod page;\n"),
        ("src/ui/page.rs", "pub fn page() {}\n"),
        ("src/data.rs", "pub fn read() {}\n"),
    ];
    let dir = repo_with(&[("src/ui", "src/data.rs")], &files);
    let root = dir.path();
    let v = change(root, &[("src/ui/view.ts", "import '../data/db';\n")]);
    assert_eq!(
        (v["status"].as_str(), doubts(&v)),
        (Some("indeterminate"), vec!["unread_file_in_rule"])
    );
    let v = change(root, &[("src/ui/tests.rs", "fn page() {}\n")]);
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
}

#[test]
fn a_scan_counts_the_imports_that_could_break_a_rule_unseen() {
    let mut files = LAYERS.to_vec();
    files[1].1 = "import '@data/db';\nimport type { X } from '@data/x';\nimport './a.css';\n";
    files.push(("src/services/t.ts", "import '@data/db';\n"));
    let dir = repo(&files);
    let root = dir.path();
    let v = json_of(root, &["scan", "--json"]);
    let places = json!([{"file":"src/ui/b.ts","line":1},{"file":"src/ui/b.ts","line":2}]);
    assert_eq!(
        v["forbidden_links"]["unresolved"],
        json!({"count":2,"items":places})
    );
    let text = text_of(root, &["scan"]);
    assert!(
        text.contains("that could break a rule: 2, such as src/ui/b.ts:1"),
        "{text}"
    );
    // A package of several files, in Go.
    let files = [
        ("go.mod", "module ex.com/m\n"),
        (
            "ui/a.go",
            "package ui\nimport \"ex.com/m/data\"\nimport \"fmt\"\n",
        ),
        ("data/a.go", "package data\n"),
        ("data/b.go", "package data\n"),
    ];
    let dir = repo_with(&[("ui", "data")], &files);
    let v = json_of(dir.path(), &["scan", "--json"]);
    assert_eq!(
        v["forbidden_links"]["unresolved"],
        json!({"count":1,"items":[{"file":"ui/a.go","line":2}]})
    );
}

#[test]
fn an_explicit_policy_starts_at_the_top_of_the_repository() {
    let inside = LAYERS.map(|(path, text)| (format!("app/{path}"), text));
    let files: Vec<_> = inside.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    let dir = repo_with(&[], &files);
    let root = dir.path();
    let given = tempdir().unwrap();
    let given = given.path().join("policy.json");
    fs::write(&given, policy(&[("app/src/ui", "app/src/data")])).unwrap();
    write(root, &[("app/src/ui/a.ts", SHORTCUT.1)]);
    let args = [
        "diff",
        "--worktree",
        "--json",
        "--policy",
        given.to_str().unwrap(),
    ];
    let v = json_of(&root.join("app"), &args);
    assert_eq!(added(&v), ["app/src/ui/a.ts:2 → app/src/data/db.ts"]);
}

#[test]
fn advice_that_ignores_the_rules_of_the_project_says_so() {
    let dir = repo(&LAYERS);
    let root = dir.path();
    let state = tempdir().unwrap();
    let state = state.path().join("s");
    let note = |command: &str, more: &[&str]| {
        let args = [command, "--root", ".", "--state", state.to_str().unwrap()];
        let output = run(root, &[&args, more].concat());
        String::from_utf8(output.stderr).unwrap()
    };
    let text = note("optimize", &[]);
    assert!(
        text.contains("the advice does not follow forbid_links"),
        "{text}"
    );
    assert!(text.contains("--policy ./.archtuner/policy.json"), "{text}");
    assert!(!note("optimize", &["--policy", SETTINGS]).contains("forbid_links"));
    assert!(!note("analyze", &[]).contains("forbid_links"));
}

#[test]
fn too_many_unresolved_imports_of_types_are_a_doubt() {
    let mut files = LAYERS.to_vec();
    let many: String = (0..1001)
        .map(|i| format!("import type {{ T{i} }} from '@gen/t{i}';\n"))
        .collect();
    files.push(("src/types.ts", &many));
    let quiet = [(
        "src/services/s.ts",
        "import '../data/db';\nexport const s = 2;\n",
    )];
    for (rules, status) in [
        (&[("src/ui", "src/data")][..], "indeterminate"),
        (&[], "clear"),
    ] {
        let dir = repo_with(rules, &files);
        let v = change(dir.path(), &quiet);
        assert_eq!(v["status"], status);
        let expected = if rules.is_empty() {
            vec![]
        } else {
            vec!["open_imports_not_listed"]
        };
        assert_eq!(doubts(&v), expected);
    }
}

#[test]
fn ordinary_imports_of_types_give_no_doubt() {
    let mut files = LAYERS.to_vec();
    files.push((
        "package.json",
        r#"{"dependencies":{"react":"19.0.0"},"devDependencies":{"@types/geojson":"1.0.0","@types/babel__core":"7.0.0"}}"#,
    ));
    files.push(("src/ui/types.d.ts", "export interface P { x: number }\n"));
    let dir = repo(&files);
    let root = dir.path();
    let from = [
        "react",
        "geojson",
        "@babel/core",
        "node:fs",
        "virtual:icons",
        "astro:content",
        "./types",
        "./$types",
        "./Button.vue",
        "./q.graphql",
        "../services/unknown",
    ];
    let line = |name: &&str| format!("import type {{ T }} from '{name}';\n");
    let text: String = from.iter().map(line).collect();
    let v = change(root, &[("src/ui/b.ts", &text)]);
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
    let scan = json_of(root, &["scan", "--json"]);
    assert_eq!(scan["forbidden_links"]["unresolved"]["count"], 0);
    // Those that can lead to the data, in every form.
    let from = [
        "geojson-2",
        "@data/db",
        "../data/none",
        "../data/none.js",
        "../data",
        "~/data/db",
    ];
    let text: String = from.iter().map(line).collect();
    let v = change(root, &[("src/ui/b.ts", &text)]);
    let lines = v["doubts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["line"].as_u64().unwrap());
    assert_eq!(lines.collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert!(doubts(&v).iter().all(|r| *r == "type_import_in_rule"));
}

#[test]
fn a_link_that_was_forbidden_before_stays_an_old_one() {
    let rules = [("src/ui", "src/data"), ("src/screens", "src/data")];
    let mut files = LAYERS.to_vec();
    files[0] = SHORTCUT;
    files.push(("src/screens/z.ts", "export const z = 1;\n"));
    let dir = repo_with(&rules, &files);
    let root = dir.path();
    git(root, &["mv", "src/ui/a.ts", "src/screens/a.ts"]);
    let v = change(root, &[]);
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
    assert_eq!(v["forbidden_links"]["existing"], 1);
}

#[test]
fn a_rule_written_differently_does_not_excuse_a_new_link() {
    // A service becomes a screen while the rule is edited.
    for (from, reasons) in [("src/ui/", &[][..]), ("src/ui*", &["rule_removed"])] {
        let dir = repo(&LAYERS);
        let root = dir.path();
        git(root, &["mv", "src/services/s.ts", "src/ui/s.ts"]);
        let settings = policy(&[(from, "src/data")]);
        let v = change(
            root,
            &[(SETTINGS, &settings), ("src/ui/a.ts", "import './s';\n")],
        );
        assert_eq!(v["status"], "regression", "{from}");
        assert_eq!(added(&v), ["src/ui/s.ts:1 → src/data/db.ts"]);
        assert_eq!(
            (&v["forbidden_links"]["existing"], doubts(&v)),
            (&json!(0), reasons.to_vec())
        );
    }
}

#[test]
fn a_known_link_that_becomes_forbidden_is_certain() {
    // Its target moves to the data, while another import of types disappears.
    let mut files = LAYERS.to_vec();
    files[1].1 = "import type { S } from '../services/shape';\nimport type { X } from '@gen/x';\n";
    files.push((
        "src/services/shape.ts",
        "export interface S { x: number }\n",
    ));
    let dir = repo(&files);
    let root = dir.path();
    git(root, &["mv", "src/services/shape.ts", "src/data/shape.ts"]);
    let v = change(
        root,
        &[("src/ui/b.ts", "import type { S } from '../data/shape';\n")],
    );
    assert_eq!(v["status"], "regression", "{}", v["files"]);
    assert_eq!(added(&v), ["src/ui/b.ts:1 → src/data/shape.ts"]);
}

#[test]
fn a_renamed_file_keeps_the_doubt_of_its_import_of_types() {
    let mut files = LAYERS;
    let text =
        "import type { Db } from '@data/db';\nexport const one = 1;\nexport const two = 2;\n";
    files[1].1 = text;
    let dir = repo(&files);
    let root = dir.path();
    git(root, &["mv", "src/ui/b.ts", "src/ui/c.ts"]);
    let alias = r#"{"compilerOptions":{"paths":{"@data/*":["./src/data/*"]}}}"#;
    let v = change(root, &[("tsconfig.json", alias)]);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        (added(&v).len(), doubts(&v)),
        (0, vec!["forbidden_link_newly_visible"])
    );
}

#[test]
fn a_test_in_a_language_that_is_not_read_gives_no_doubt() {
    let dir = repo(&LAYERS);
    let quiet = [
        "src/ui/__tests__/Page.vue",
        "src/ui/Page.spec.vue",
        "src/ui/PageTest.kt",
        "src/ui/sky.fs",
    ];
    let quiet = quiet.map(|path| (path, "import '../data/db'\n"));
    let v = change(dir.path(), &quiet);
    assert_eq!((v["status"].as_str(), doubts(&v)), (Some("clear"), vec![]));
}

#[test]
fn an_import_of_types_with_another_target_is_a_doubt() {
    // The bundler can read the data in the place of the service.
    let browser = |to: &str| format!(r#"{{"browser":{{"./src/services/s.ts":"./src/{to}.ts"}}}}"#);
    for (to, status) in [("data/db", "indeterminate"), ("services/t", "clear")] {
        let manifest = browser(to);
        let mut files = LAYERS.to_vec();
        files.push(("package.json", &manifest));
        files.push(("src/services/t.ts", "export const t = 1;\n"));
        let dir = repo(&files);
        let v = change(
            dir.path(),
            &[("src/ui/b.ts", "import type { S } from '../services/s';\n")],
        );
        assert_eq!(v["status"], status, "{to}: {}", v["doubts"]);
    }
}

#[test]
fn an_alias_with_a_colon_is_not_a_tool() {
    let mut files = LAYERS.to_vec();
    let alias = r#"{"compilerOptions":{"paths":{"app:*":["./src/data/*"]}}}"#;
    files.push(("tsconfig.json", alias));
    let dir = repo(&files);
    let v = change(
        dir.path(),
        &[("src/ui/b.ts", "import type { S } from 'app:Store.vue';\n")],
    );
    assert_eq!(
        (v["status"].as_str(), doubts(&v)),
        (Some("indeterminate"), vec!["type_import_in_rule"])
    );
}

#[test]
fn a_list_of_types_that_was_cut_accuses_no_one() {
    let mut files = LAYERS.to_vec();
    let many: String = (0..1000)
        .map(|i| format!("import type {{ T{i} }} from '@gen/t{i}';\n"))
        .collect();
    files.push(("src/aaa.ts", &many));
    files[1].1 = "import type { Db } from '@data/db';\n";
    let dir = repo(&files);
    let alias = r#"{"compilerOptions":{"paths":{"@data/*":["./src/data/*"]}}}"#;
    let next = [
        ("src/aaa.ts", "export const a = 1;\n"),
        ("tsconfig.json", alias),
        ("src/ui/new.ts", "import type { Db } from '../data/db';\n"),
    ];
    let v = change(dir.path(), &next);
    // Only the file that is new is certain.
    assert_eq!(added(&v), ["src/ui/new.ts:1 → src/data/db.ts"]);
    assert_eq!(
        v["forbidden_links"]["newly_visible"][0]["file"],
        "src/ui/b.ts"
    );
}

#[test]
fn a_rule_about_one_file_knows_the_ways_to_import_it() {
    let mut files = LAYERS.to_vec();
    files.push(("src/data/shape.d.ts", "export interface S { x: number }\n"));
    files.push(("src/data/index.mjs", "export const i = 1;\n"));
    files.push(("src/data/index.cjs", "exports.i = 1;\n"));
    for (to, name, status) in [
        ("src/data/shape.d.ts", "../data/shape.js", "indeterminate"),
        ("src/data/shape.d.ts", "../data/shape", "indeterminate"),
        ("src/data/index.mjs", "../data", "indeterminate"),
        ("src/data/db.ts", "../data/shape", "clear"),
    ] {
        let dir = repo_with(&[("src/ui", to)], &files);
        let text = format!("import type {{ S }} from '{name}';\n");
        let v = change(dir.path(), &[("src/ui/b.ts", &text)]);
        assert_eq!(v["status"], status, "{to} {name}");
    }
}

#[test]
fn an_old_link_stays_old_when_its_rule_goes_away() {
    let mut files = LAYERS.to_vec();
    files[0] = SHORTCUT;
    files.push(("src/screens/z.ts", "export const z = 1;\n"));
    let both = [("src/ui", "src/data"), ("src/screens", "src/data")];
    let dir = repo_with(&both, &files);
    let root = dir.path();
    git(root, &["mv", "src/ui/a.ts", "src/screens/a.ts"]);
    let v = change(root, &[(SETTINGS, &policy(&both[1..]))]);
    assert_eq!(
        (v["status"].as_str(), doubts(&v)),
        (Some("indeterminate"), vec!["rule_removed"])
    );
    assert_eq!(v["forbidden_links"]["existing"], 1);
}
