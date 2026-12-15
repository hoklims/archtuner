use super::capture;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Tree(PathBuf);
impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arch-portable-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let tree = Self(path);
        for &(name, text) in files {
            let item = tree.0.join(name);
            fs::create_dir_all(item.parent().unwrap()).unwrap();
            fs::write(item, text).unwrap();
        }
        tree
    }
    fn read(&self) -> Value {
        capture(&self.0).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("arch-portable-fixture-")
        {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
}

fn edge<'a>(v: &'a Value, a: &str, b: &str) -> &'a Value {
    let g = &v["graph"];
    g["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["from"] == g["fileModules"][a] && e["to"] == g["fileModules"][b])
        .unwrap_or_else(|| panic!("Missing inferred edge {a} -> {b}"))
}

#[test]
fn portable_ecma_syntax_and_projection() {
    let tree=Tree::new(&[
        ("src/main.ts","// import './ghost';\nimport type {X}\n from './data.js';\nexport {f} from './sub';\nimport './data';\nconst mod = require('./sub/index');\nimport('./data');"),
        ("src/data.ts","import main from './main';"),
        ("src/sub/index.js","export * from '../data';"),
        ("src/ghost.js",""),
        ("package.json","{}"),
    ]);
    let v = tree.read();
    assert_eq!(v, tree.read());
    let a = edge(&v, "src/main.ts", "src/data.ts");
    assert_eq!(a["weight"], 3);
    assert_eq!(a["kinds"]["import"], 3);
    assert_eq!(a["evidence"][0]["line"], 2);
    assert_eq!(a["evidence"][0]["typeOnly"], true);
    assert_eq!(a["evidence"][2]["deferred"], true);
    assert_eq!(edge(&v, "src/main.ts", "src/sub/index.js")["weight"], 2);
    edge(&v, "src/sub/index.js", "src/data.ts");
    edge(&v, "src/data.ts", "src/main.ts");
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 4);
    assert_eq!(v["graph"]["modules"].as_array().unwrap().len(), 4);
    let ghost = v["graph"]["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["path"] == "src/ghost.js")
        .unwrap();
    assert!(ghost["instability"].is_null());
    let main = v["graph"]["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["path"] == "src/main.ts")
        .unwrap();
    assert_eq!(main["fanIn"], 1);
    assert_eq!(main["fanOut"], 2);
    assert_eq!(main["instability"].as_f64().unwrap(), 2. / 3.);
    assert_eq!(v["files"]["package.json"].as_str().unwrap().len(), 64);
    for f in [
        "complete",
        "syntax_complete",
        "semantic_complete",
        "public_api_complete",
        "imports_complete",
    ] {
        assert_eq!(v["coverage"][f], false)
    }
}

#[test]
fn portable_python_relative_root_and_src() {
    let v=Tree::new(&[
        ("src/pkg/start.py","from . import sibling as sib\nfrom .nested import (foo, bar)\nimport pkg.other, helpers as lib\nfrom pkg.other import thing"),
        ("src/pkg/sibling.py","from .nested import foo"),
        ("src/pkg/nested/__init__.py",""),("src/pkg/nested/foo.py","from .. import other"),
        ("src/pkg/nested/bar.py",""),("src/pkg/other.py",""),("helpers.py","")
    ]).read();
    for target in [
        "src/pkg/sibling.py",
        "src/pkg/nested/foo.py",
        "src/pkg/nested/bar.py",
        "src/pkg/other.py",
        "helpers.py",
    ] {
        edge(&v, "src/pkg/start.py", target);
    }
    assert_eq!(
        edge(&v, "src/pkg/start.py", "src/pkg/other.py")["weight"],
        2
    );
    edge(&v, "src/pkg/nested/foo.py", "src/pkg/other.py");
    edge(&v, "src/pkg/sibling.py", "src/pkg/nested/foo.py");
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
}

#[test]
fn portable_comments_docs_and_strings_do_not_link() {
    let v=Tree::new(&[
        ("a.ts","/* import './b'; */\nconst s = \"import './b'\"; // require('./b')\nobj.require('./b'); const x = /require('./b')/;"),
        ("b.ts",""),
        ("a.py","'''text\nimport b\n'''\n# import b\ns = 'from b import *'"),("b.py","")
    ]).read();
    assert_eq!(v["coverage"]["observed_imports"], 0);
}

#[test]
fn portable_ambiguous_or_dynamic_inputs_remain_unknown() {
    let v=Tree::new(&[
        ("a.ts","import x from './b'; require(name); import('./dynamic' + ext); import 'unavailable'; import '../outside';"),
        ("b.ts",""),("b.js",""),("dynamic.ts",""),("src/a.py","import conflict"),("src/conflict.py",""),("conflict.py","")
    ]).read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
    assert_eq!(v["coverage"]["unresolved_imports"], 6);
    assert_eq!(v["graph"]["unresolved"]["counts"]["ambiguous_path"], 2);
    assert_eq!(
        v["graph"]["unresolved"]["counts"]["invalid_relative_path"],
        1
    );
    assert!(!v.to_string().contains("unavailable"));
}

#[test]
fn portable_exclusions_and_unknown_source() {
    let t = Tree::new(&[
        ("main.py", "import missing"),
        (".env", "do_not_emit"),
        ("keys/test.py", "do_not_emit"),
        ("src/secret.ts", "do_not_emit"),
        ("src/credentials.py", "do_not_emit"),
        ("node_modules/pkg/app.js", ""),
        ("dist/app.js", ""),
        ("target/app.rs", ""),
        ("src/test_main.py", ""),
        ("app.spec.ts", ""),
    ]);
    let v = t.read();
    assert_eq!(v["files"].as_object().unwrap().len(), 3);
    assert_eq!(v["graph"]["modules"].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"]["test_files"].as_array().unwrap().len(), 2);
    assert!(!v.to_string().contains("do_not_emit"));
    let empty = Tree::new(&[("README.md", "empty")]);
    assert!(capture(&empty.0).is_err());
}

#[test]
fn portable_more_local_forms() {
    let v = Tree::new(&[
        ("go.mod", "module example.local/team\n"),
        (
            "cmd/main.go",
            "package main\nimport (\n alias \"example.local/team/pkg\"\n)",
        ),
        ("pkg/lib.go", "package pkg"),
        ("java/A.java", "package x; import y.B;"),
        ("java/B.java", "package y; class B {}"),
        ("Demo.cs", "using Domain.Data;"),
        ("Data.cs", "namespace Domain.Data {}"),
        ("main.php", "<?php require_once __DIR__ . '/core.php';"),
        ("core.php", ""),
        ("main.rb", "require_relative 'core'"),
        ("core.rb", ""),
        ("sample.cpp", "#include \"data.h\""),
        ("data.h", ""),
        ("rust/src/lib.rs", "mod cart;"),
        ("rust/src/cart.rs", "use crate::pricing::cost;"),
        ("rust/src/pricing.rs", "pub fn cost() {}"),
    ])
    .read();
    for (a, b) in [
        ("cmd/main.go", "pkg/lib.go"),
        ("java/A.java", "java/B.java"),
        ("Demo.cs", "Data.cs"),
        ("main.php", "core.php"),
        ("main.rb", "core.rb"),
        ("sample.cpp", "data.h"),
        ("rust/src/lib.rs", "rust/src/cart.rs"),
        ("rust/src/cart.rs", "rust/src/pricing.rs"),
    ] {
        edge(&v, a, b);
    }
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
}

#[test]
fn portable_go_and_namespace_ambiguity() {
    let v = Tree::new(&[
        ("go.mod", "module example.local/team\n"),
        ("cmd/main.go", "import \"example.local/team/pkg\""),
        ("pkg/lib.go", "package pkg"),
        ("pkg/util.go", "package pkg"),
        ("Main.cs", "using Domain;"),
        ("First.cs", "namespace Domain {}"),
        ("Second.cs", "namespace Domain {}"),
    ])
    .read();
    assert_eq!(v["graph"]["unresolved"]["counts"]["ambiguous_package"], 2);
    assert_eq!(v["coverage"]["observed_imports"], 0)
}

#[test]
fn portable_bounded_evidence() {
    let text = "import './dep';\n".repeat(12);
    let v = Tree::new(&[("main.js", &text), ("dep.js", "")]).read();
    let e = edge(&v, "main.js", "dep.js");
    assert_eq!(e["weight"], 12);
    assert_eq!(e["evidence"].as_array().unwrap().len(), 5)
}

#[cfg(unix)]
#[test]
fn portable_links_are_skipped() {
    let tree = Tree::new(&[("main.py", "import linked")]);
    std::os::unix::fs::symlink(tree.0.join("main.py"), tree.0.join("linked.py")).unwrap();
    let v = tree.read();
    assert_eq!(v["coverage"]["skipped_entries"], 1);
    assert!(v["files"]["linked.py"].is_null());
}
