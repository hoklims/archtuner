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
        // Whether this statement survives compilation depends on the settings.
        "import { type B } from './b';",
        // One runtime import is enough.
        "import type { B } from './b';\nimport { b } from './b';",
    ] {
        assert_eq!(cycles(back), 2, "{back}");
    }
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
    let dir = project(&[("a.ts", before), ("b.ts", "import './a';")]);
    let root = dir.path();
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
