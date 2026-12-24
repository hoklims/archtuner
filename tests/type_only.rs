//! Type-only imports stay on the map but never close a cycle on their own.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn archtuner(root: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn scan(files: &[(&str, &str)]) -> Value {
    let dir = project(files);
    serde_json::from_slice(&archtuner(dir.path(), &["scan", ".", "--json"])).unwrap()
}

fn cycles(back: &str) -> Value {
    let v = scan(&[("a.ts", back), ("b.ts", "import { a } from './a';")]);
    assert_eq!(v["edges"], 2, "both links stay visible: {back}");
    v["cycle_modules"].clone()
}

#[test]
fn type_only_links_do_not_close_a_cycle() {
    for back in [
        "import type { B } from './b';",
        "import type B from './b';",
        "import type * as B from './b';",
        "import type from from './b';",
        "export type { B } from './b';",
        "export type * from './b';",
    ] {
        assert_eq!(cycles(back), 0, "{back}");
    }
}

#[test]
fn runtime_or_doubtful_links_still_close_a_cycle() {
    for back in [
        "import { b } from './b';",
        "import './b';",
        "export * from './b';",
        "const b = import('./b');",
        // A default import whose local name is `type`.
        "import type from './b';",
        "import type, { b } from './b';",
        // Without a tsconfig.json, nothing says that this statement disappears.
        "import { type B } from './b';",
        // One runtime import is enough.
        "import type { B } from './b';\nimport { b } from './b';",
    ] {
        assert_eq!(cycles(back), 2, "{back}");
    }
}

/// Modules in cycles when `a.ts` runs `back` and `b.ts` imports it for real.
fn cycles_in(back: &str, configs: &[(&str, &str)]) -> Value {
    let mut files = vec![("src/a.ts", back), ("src/b.ts", "import { a } from './a';")];
    files.extend_from_slice(configs);
    let v = scan(&files);
    assert_eq!(v["edges"], 2, "both links stay visible: {back} {configs:?}");
    v["cycle_modules"].clone()
}

const INLINE: &str = "import { type B } from './b';";
const KEEP: &str = r#"{"compilerOptions":{"verbatimModuleSyntax":true}}"#;

#[test]
fn inline_type_imports_disappear_when_the_settings_say_so() {
    let plain = [("tsconfig.json", "{}")];
    for back in [
        INLINE,
        "import { type B, type C as D, } from './b';",
        "import {\n  type B, // note\n  type C,\n} from './b';",
        // A type named `as`, then the same type renamed.
        "import { type as } from './b';",
        "import { type as as x } from './b';",
        r#"import { type "a-b" as x } from './b';"#,
    ] {
        assert_eq!(cycles_in(back, &plain), 0, "{back}");
    }
    for back in [
        "import { type B, c } from './b';",
        "import { c, type B } from './b';",
        "import d, { type B } from './b';",
        "import {} from './b';",
        // Values named `type` or `as`.
        "import { type } from './b';",
        "import { type, type B } from './b';",
        "import { type as x } from './b';",
        "import { type as as } from './b';",
        // Bundlers disagree on this one.
        "export { type B } from './b';",
        "import { type B } from './b';\nimport './b';",
    ] {
        assert_eq!(cycles_in(back, &plain), 2, "{back}");
    }
    // Plain JavaScript has no such syntax.
    let v = scan(&[
        ("tsconfig.json", "{}"),
        ("a.js", INLINE),
        ("b.js", "import './a';"),
    ]);
    assert_eq!(v["cycle_modules"], 2);
}

#[test]
fn inline_type_imports_follow_the_effective_settings() {
    let off = r#"{"extends":"./base.json","compilerOptions":{"verbatimModuleSyntax":false}}"#;
    let folder = r#"{"files":[],"references":[{"path":"./config"}]}"#;
    let gone: &[&[(&str, &str)]] = &[
        &[(
            "tsconfig.json",
            r#"{"compilerOptions":{"isolatedModules":true}}"#,
        )],
        &[(
            "tsconfig.json",
            r#"{"compilerOptions":{"importsNotUsedAsValues":"remove"}}"#,
        )],
        &[
            ("tsconfig.json", r#"{"extends":"./base.json"}"#),
            ("base.json", "{}"),
        ],
        // The closest value wins.
        &[("tsconfig.json", off), ("base.json", KEEP)],
        &[("tsconfig.json", KEEP), ("src/tsconfig.json", "{}")],
        &[("tsconfig.json", folder), ("config/tsconfig.json", "{}")],
        // References can form a loop.
        &[
            (
                "src/tsconfig.json",
                r#"{"references":[{"path":"../other"}]}"#,
            ),
            (
                "other/tsconfig.json",
                r#"{"references":[{"path":"../src"}]}"#,
            ),
        ],
    ];
    for configs in gone {
        assert_eq!(cycles_in(INLINE, configs), 0, "{configs:?}");
    }
    let app = r#"{"files":[],"references":[{"path":"./tsconfig.app.json"}]}"#;
    let far = r#"{"files":[],"references":[{"path":"./config/app.json"}]}"#;
    let file = r#"{"files":[],"references":[{"path":"./config/tsconfig.json"}]}"#;
    let base = r#"{"extends":"./base"}"#;
    let large = format!("{{}}{}", " ".repeat(512 * 1024));
    let kept: &[&[(&str, &str)]] = &[
        &[("tsconfig.json", KEEP)],
        &[(
            "tsconfig.json",
            r#"{"compilerOptions":{"preserveValueImports":true}}"#,
        )],
        &[(
            "tsconfig.json",
            r#"{"compilerOptions":{"importsNotUsedAsValues":"error"}}"#,
        )],
        &[
            ("tsconfig.json", r#"{"extends":"./base.json"}"#),
            ("base.json", KEEP),
        ],
        // Settings that cannot be read leave a doubt.
        &[("tsconfig.json", r#"{"extends":"@acme/tsconfig"}"#)],
        &[("tsconfig.json", r#"{"extends":"./missing.json"}"#)],
        &[("tsconfig.json", "{}"), ("src/tsconfig.json", "{ broken")],
        &[("tsconfig.json", "{}"), ("src/tsconfig.json", &large)],
        &[("jsconfig.json", "{}")],
        // The application settings often live beside an empty tsconfig.json.
        &[("tsconfig.json", app), ("tsconfig.app.json", KEEP)],
        &[("tsconfig.json", "{}"), ("tsconfig.app.json", KEEP)],
        &[("tsconfig.json", "{}"), ("tsconfig.app.json", "{ broken")],
        &[("tsconfig.json", far)],
        // A reference can describe this code from another folder.
        &[("tsconfig.json", folder), ("config/tsconfig.json", KEEP)],
        &[("tsconfig.json", file), ("config/tsconfig.json", KEEP)],
        &[("tsconfig.json", folder)],
        &[
            ("tsconfig.json", folder),
            (
                "config/tsconfig.json",
                r#"{"references":[{"path":"./tsconfig.web.json"}]}"#,
            ),
            ("config/tsconfig.web.json", KEEP),
        ],
        &[("tsconfig.json", r#"{"references":[{"path":"../outside"}]}"#)],
        // The doubt comes from further up.
        &[
            ("tsconfig.json", base),
            ("base.json", r#"{"extends":"@acme/x"}"#),
        ],
        &[
            ("tsconfig.json", base),
            ("base.json", r#"{"extends":"./tsconfig.json"}"#),
        ],
        &[("tsconfig.json", base), ("base/tsconfig.json", "{}")],
        // The last entry wins.
        &[
            ("tsconfig.json", r#"{"extends":["./x.json","./y.json"]}"#),
            (
                "x.json",
                r#"{"compilerOptions":{"verbatimModuleSyntax":false}}"#,
            ),
            ("y.json", KEEP),
        ],
    ];
    for configs in kept {
        let names: Vec<_> = configs.iter().map(|c| c.0).collect();
        assert_eq!(cycles_in(INLINE, configs), 2, "{names:?}");
    }
}

#[test]
fn excluded_settings_leave_a_doubt() {
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/default-policy.json")).unwrap();
    for (excluded, settings) in [
        ("src/tsconfig.json", "src/tsconfig.json"),
        ("**/tsconfig.app.json", "tsconfig.app.json"),
    ] {
        policy["exclude_paths"] = json!([excluded]);
        let configs = [
            ("tsconfig.json", "{}"),
            (settings, KEEP),
            (".archtuner/policy.json", &policy.to_string()),
        ];
        assert_eq!(cycles_in(INLINE, &configs), 2, "{excluded}");
    }
}

#[cfg(unix)]
#[test]
fn linked_settings_leave_a_doubt() {
    let dir = project(&[
        ("tsconfig.json", "{}"),
        ("keep.json", KEEP),
        ("src/a.ts", INLINE),
        ("src/b.ts", "import './a';"),
    ]);
    std::os::unix::fs::symlink("../keep.json", dir.path().join("src/tsconfig.json")).unwrap();
    let out = archtuner(dir.path(), &["scan", ".", "--json"]);
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["cycle_modules"], 2);
}

#[test]
fn diff_reports_settings_that_bring_a_link_back() {
    let dir = project(&[
        ("tsconfig.json", "{}"),
        ("a.ts", INLINE),
        ("b.ts", "import './a';"),
    ]);
    let root = dir.path();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    write(root, "tsconfig.json", KEEP);
    git(root, &["commit", "-qam", "head"]);
    let out = archtuner(root, &["diff", "HEAD~1", "HEAD", "--json"]);
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], "regression");
    assert_eq!(v["cycles"]["added"], json!([["a.ts", "b.ts"]]));
}

#[test]
fn witness_follows_runtime_links_and_lines() {
    let types = "import type { B } from './b';\n".repeat(6);
    let v = scan(&[
        // The shortest closed path would go through this type-only link.
        ("a.ts", &format!("{types}import {{ b }} from './b';")),
        ("b.ts", "import type { A } from './a';\nimport './c';"),
        ("c.ts", "import './a';"),
    ]);
    assert_eq!(v["cycle_modules"], 3);
    let mut steps: Vec<_> = v["cycle_witness"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["file"].as_str().unwrap(), s["line"].as_u64().unwrap()))
        .collect();
    steps.sort();
    assert_eq!(steps, [("a.ts", 7), ("b.ts", 2), ("c.ts", 1)]);
}

#[test]
fn map_keeps_type_only_links_outside_cycles() {
    let dir = project(&[
        ("a.ts", "import type { B } from './b';"),
        ("b.ts", "import './a';"),
    ]);
    archtuner(dir.path(), &["scan", ".", "--out", "report"]);
    let html = fs::read_to_string(dir.path().join("report/architecture.html")).unwrap();
    let data = html
        .split_once(r#"<script id="facts" type="application/json">"#)
        .unwrap()
        .1;
    let page: Value = serde_json::from_str(data.split_once("</script>").unwrap().0).unwrap();
    let view = &page["views"][0];
    assert_eq!(view["links"].as_array().unwrap().len(), 2);
    // Opposite links keep separate tracks even when they form no cycle.
    let tracks = view["diagram"]["connections"].as_array().unwrap();
    assert_ne!(tracks[0]["via"], tracks[1]["via"]);
    for item in ["links", "nodes"] {
        for value in view[item].as_array().unwrap() {
            assert_eq!(value["cycle"], false, "{value}");
        }
    }
}

fn git(root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(ok.status.success(), "{args:?}");
}

fn diff(before: &str, after: &str) -> Value {
    diff_with(&[("b.ts", "import './a';")], before, after)
}

fn diff_with(others: &[(&str, &str)], before: &str, after: &str) -> Value {
    let dir = project(others);
    let root = dir.path();
    write(root, "a.ts", before);
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    write(root, "a.ts", after);
    git(root, &["commit", "-qam", "head"]);
    serde_json::from_slice(&archtuner(root, &["diff", "HEAD~1", "HEAD", "--json"])).unwrap()
}

#[test]
fn diff_reports_a_type_link_that_becomes_runtime() {
    let (types, runtime) = ("import type { B } from './b';", "import { B } from './b';");

    let v = diff(types, runtime);
    assert_eq!(v["status"], "regression");
    assert_eq!(v["cycles"]["added"], json!([["a.ts", "b.ts"]]));
    assert_eq!(v["cycles"]["witnesses"][0][0]["from"], "a.ts");
    assert_eq!(v["edges"]["added"], json!([]));

    let v = diff("", types);
    assert_ne!(v["status"], "regression");
    assert_eq!(v["cycles"]["added"], json!([]));
    assert_eq!(v["edges"]["added"].as_array().unwrap().len(), 1);
}

#[test]
fn diff_lists_only_links_that_appear_or_disappear() {
    let v = diff("import { B } from './b';", "import type { B } from './b';");
    assert_ne!(v["status"], "regression");
    for list in ["added", "removed", "uncertain"] {
        assert_eq!(v["edges"][list], json!([]), "{list}");
    }
    // The base shows its own closed path, starting at the link that changed.
    let path = &v["cycles"]["evidence"]["base"][0];
    assert_eq!(path["changed_edge"], true);
    assert_eq!(path["path"][0]["from"], "a.ts");
}

#[test]
fn diff_ignores_a_type_link_added_inside_a_cycle() {
    let ring = [("b.ts", "import './c';"), ("c.ts", "import './a';")];
    let v = diff_with(
        &ring,
        "import './b';",
        "import './b';\nimport type { C } from './c';",
    );
    assert_ne!(v["status"], "regression");
    assert_eq!(v["cycles"]["changed"], json!([]));
    assert_eq!(v["cycles"]["unchanged"], json!([["a.ts", "b.ts", "c.ts"]]));
    assert_eq!(v["cycles"]["witnesses"], json!([]));
    assert_eq!(v["edges"]["added"].as_array().unwrap().len(), 1);
}

#[test]
fn diff_never_calls_a_known_link_newly_observed() {
    // A package that stays unresolved cannot be the new runtime link.
    let v = diff(
        "import 'react';\nimport type { B } from './b';",
        "import 'react';\nimport { B } from './b';",
    );
    assert_eq!(v["status"], "regression");
    assert_eq!(v["cycles"]["added"], json!([["a.ts", "b.ts"]]));
    // An unresolved import that disappears can hide an earlier runtime link.
    let v = diff(
        "import '@/b';\nimport type { B } from './b';",
        "import { B } from './b';",
    );
    assert_eq!(v["cycles"]["newly_observed"], json!([["a.ts", "b.ts"]]));
    assert_eq!(v["edges"]["newly_observed"], json!([]));
}

#[test]
fn plans_target_only_runtime_cycles() {
    let dir = project(&[
        ("a.ts", "import type { B } from './b';"),
        ("b.ts", "import './a';\nimport './c';"),
        ("c.ts", "import './b';"),
    ]);
    let out = tempdir().unwrap();
    let state = out.path().join("state");
    let plan = out.path().join("plan");
    let (state, target) = (state.to_str().unwrap(), plan.to_str().unwrap());
    archtuner(
        dir.path(),
        &["optimize", "--root", ".", "--state", state, "--out", target],
    );
    let text = fs::read_to_string(plan.join("decision.json")).unwrap();
    let decision: Value = serde_json::from_str(&text).unwrap();
    let report = &decision["recommendations"];
    assert_eq!(report["keep"]["cycle_modules"], 2);
    let options = report["options"].as_array().unwrap();
    assert!(!options.is_empty());
    for action in options
        .iter()
        .flat_map(|o| o["actions"].as_array().unwrap())
    {
        if action["kind"] == "introduce_port" {
            let files = action["files"].as_array().unwrap();
            assert!(!files.contains(&json!("a.ts")), "{action}");
        }
    }
}

#[test]
fn merged_links_keep_their_nature() {
    use arch_engine::model::{Action, Graph};
    // `old` is folded into `new`. Each link is (from, to, type-only).
    let links = [
        ("new", "old", false),
        ("old", "x", true),
        ("old", "y", false),
        ("new", "y", true),
        ("x", "new", false),
        ("y", "new", false),
    ];
    let edges: Vec<_> = links
        .iter()
        .map(|(from, to, types)| {
            let mut kinds = json!({"import": 1});
            if *types {
                kinds["typeOnly"] = json!(1);
            }
            json!({"from":from,"to":to,"weight":1,"kinds":kinds,
                "evidence":[{"file":from,"line":1,"to":to}]})
        })
        .collect();
    let modules = ["new", "old", "x", "y"].map(|id| json!({"id": id}));
    let raw = json!({"graph":{"modules":modules,"edges":edges},"coverage":{}});
    let base = Graph::from_snapshot(&raw).unwrap();
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    let merged = base
        .apply(&Action {
            id: "merge".into(),
            kind: "merge_modules".into(),
            subject: "old".into(),
            targets: vec!["new".into()],
            retire: vec!["old".into()],
            remove_edges: vec![pair("new", "old"), pair("old", "x"), pair("old", "y")],
            add_edges: vec![pair("new", "x")],
            ..Action::default()
        })
        .unwrap();
    // new → x only carried types. new → y now carries a runtime import too.
    assert_eq!(merged.type_only, [pair("new", "x")].into());
    let cyclic: Vec<_> = merged
        .stats()
        .into_iter()
        .filter(|s| s.cycle)
        .map(|s| s.id)
        .collect();
    assert_eq!(cyclic, ["new", "y"]);
    let exported = Graph::from_snapshot(&json!({
        "graph": merged.export(&raw["graph"]), "coverage": {}
    }))
    .unwrap();
    assert_eq!(exported.type_only, merged.type_only);
    assert_eq!(exported.edges, merged.edges);
}
