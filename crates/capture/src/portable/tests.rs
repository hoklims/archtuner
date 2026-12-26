use super::{capture, capture_with_excludes};
use serde_json::{json, Value};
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

#[test]
fn portable_ts_monorepo_workspaces_exports_paths_and_esm() {
    let v = Tree::new(&[
        (
            "package.json",
            r#"{"name":"acme-monorepo","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            "tsconfig.base.json",
            r#"{
              // JSONC comment and trailing comma
              "compilerOptions": {
                "paths": {
                  "@acme/shared/*": ["packages/core/src/shared/*"],
                },
              },
            }"#,
        ),
        (
            "packages/core/package.json",
            r##"{
              "name": "@acme/core",
              "exports": {
                ".": { "types": "./dist/index.d.ts", "import": "./src/index.ts" },
                "./*": "./src/*.ts",
                "./private/*": null
              },
              "imports": {
                "#internal/*": "./src/internal/*.ts"
              }
            }"##,
        ),
        (
            "packages/core/tsconfig.json",
            r#"{"extends":"../../tsconfig.base.json"}"#,
        ),
        (
            "packages/core/src/index.ts",
            "export { formatMoney } from './money.js';\nimport { secretUtil } from '#internal/util.js';\nexport const x = secretUtil;",
        ),
        (
            "packages/core/src/money.ts",
            "import { round } from '@acme/shared/math.js';\nexport const formatMoney = round;",
        ),
        (
            "packages/core/src/internal/util.ts",
            "import { ping } from '@acme/billing-api/health.js';\nexport const secretUtil = ping;",
        ),
        (
            "packages/core/src/shared/math.ts",
            "export const round = (n: number) => n;",
        ),
        (
            "packages/billing-api/package.json",
            r#"{
              "name": "@acme/billing-api",
              "exports": {
                ".": { "default": "./dist/index.js" },
                "./*": "./src/*"
              }
            }"#,
        ),
        (
            "packages/billing-api/tsconfig.json",
            r#"{"extends":"../../tsconfig.base.json","compilerOptions":{"outDir":"dist","rootDir":"src"}}"#,
        ),
        (
            "packages/billing-api/src/index.ts",
            "import { formatMoney } from '@acme/core';\nimport { Controller } from '@nestjs/common';\nimport { z } from 'zod';\nimport { blocked } from '@acme/core/private/hidden';\nexport const api = [formatMoney, Controller, z, blocked];",
        ),
        (
            "packages/billing-api/src/health.ts",
            "import { api } from '@acme/billing-api';\nexport const ping = () => api;",
        ),
    ])
    .read();

    // Cross-package, subpath export, subpath import, tsconfig extends+paths, ESM .js->.ts, and dist->src mapping:
    edge(
        &v,
        "packages/core/src/index.ts",
        "packages/core/src/money.ts",
    );
    edge(
        &v,
        "packages/core/src/index.ts",
        "packages/core/src/internal/util.ts",
    );
    edge(
        &v,
        "packages/core/src/money.ts",
        "packages/core/src/shared/math.ts",
    );
    edge(
        &v,
        "packages/core/src/internal/util.ts",
        "packages/billing-api/src/health.ts",
    );
    edge(
        &v,
        "packages/billing-api/src/index.ts",
        "packages/core/src/index.ts",
    );
    edge(
        &v,
        "packages/billing-api/src/health.ts",
        "packages/billing-api/src/index.ts",
    );

    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 6);
    // External packages (@nestjs/common, zod) + null-blocked export (@acme/core/private/hidden) stay unresolved.
    assert_eq!(v["coverage"]["unresolved_imports"], 3);
    assert_eq!(v["graph"]["unresolved"]["counts"]["package_or_alias"], 3);
}

#[test]
fn portable_single_package_self_imports_and_out_of_root_extends() {
    let v = Tree::new(&[
        (
            "package.json",
            r#"{
              "name": "@acme/billing-api",
              "exports": {
                ".": "./src/index.ts",
                "./*": "./src/*.ts"
              }
            }"#,
        ),
        (
            "tsconfig.json",
            r#"{
              "extends": "../../../tsconfig.base.json",
              "compilerOptions": {
                "baseUrl": ".",
                "paths": {
                  "@local/*": ["src/*"]
                }
              }
            }"#,
        ),
        (
            "src/index.ts",
            "export { run } from '@acme/billing-api/services/calc.js';\nimport { fmt } from '@local/utils/fmt.js';\nimport React from 'react';",
        ),
        (
            "src/services/calc.ts",
            "import { fmt } from '@acme/billing-api/utils/fmt.js';\nexport const run = fmt;",
        ),
        ("src/utils/fmt.ts", "export const fmt = (v: string) => v;"),
    ])
    .read();

    edge(&v, "src/index.ts", "src/services/calc.ts");
    edge(&v, "src/index.ts", "src/utils/fmt.ts");
    edge(&v, "src/services/calc.ts", "src/utils/fmt.ts");
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 3);
    // Only external `react` remains unresolved.
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["graph"]["unresolved"]["counts"]["package_or_alias"], 1);
}

#[test]
fn portable_token_limit_is_non_fatal_and_exclude_paths_skips_it() {
    let huge = "a;".repeat(100_005); // > 200,000 tokens, ~200 KB (< 4 MiB)
    let tree = Tree::new(&[
        (
            "src/a.ts",
            "import { b } from './b.js';\nexport const a = b;",
        ),
        ("src/b.ts", "export const b = 1;"),
        ("docs/prototype-bundle.js", &huge),
    ]);

    let v = tree.read();
    edge(&v, "src/a.ts", "src/b.ts");
    assert_eq!(v["graph"]["modules"].as_array().unwrap().len(), 2);
    assert_eq!(v["coverage"]["skipped_entries"], 1);
    assert_eq!(
        v["graph"]["unresolved"]["counts"]["token_limit_exceeded"],
        1
    );
    assert!(v["coverage"]["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l == "token_limit_exceeded"));

    let excluded = capture_with_excludes(&tree.0, &["docs/".to_owned()]).unwrap();
    edge(&excluded, "src/a.ts", "src/b.ts");
    assert_eq!(excluded["coverage"]["unresolved_imports"], 0);
    assert!(!excluded["coverage"]["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l == "token_limit_exceeded"));
}

#[test]
fn portable_ts_child_baseurl_rebases_inherited_paths() {
    let v = Tree::new(&[
        (
            "tsconfig.base.json",
            r#"{
              "compilerOptions": {
                "baseUrl": ".",
                "paths": {
                  "@app/*": ["src/*"]
                }
              }
            }"#,
        ),
        (
            "packages/web/tsconfig.json",
            r#"{
              "extends": "../../tsconfig.base.json",
              "compilerOptions": {
                "baseUrl": "."
              }
            }"#,
        ),
        ("src/helper.ts", "export const rootHelper = 1;"),
        ("packages/web/src/helper.ts", "export const webHelper = 2;"),
        (
            "packages/web/src/main.ts",
            "import { webHelper } from '@app/helper.js';\nexport const out = webHelper;",
        ),
    ])
    .read();

    edge(&v, "packages/web/src/main.ts", "packages/web/src/helper.ts");
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
}

#[test]
fn portable_ts_baseurl_precedes_workspace_package() {
    let v = Tree::new(&[
        (
            "package.json",
            r#"{"name":"acme","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            "packages/utils/package.json",
            r#"{"name":"utils","exports":{".":"./src/index.ts"}}"#,
        ),
        ("packages/utils/src/index.ts", "export const ws = 1;"),
        (
            "packages/app/tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":"src"}}"#,
        ),
        ("packages/app/src/utils.ts", "export const local = 2;"),
        (
            "packages/app/src/main.ts",
            "import { local } from 'utils';\nexport const a = local;",
        ),
        (
            "packages/other/src/main.ts",
            "import { ws } from 'utils';\nexport const b = ws;",
        ),
    ])
    .read();

    edge(&v, "packages/app/src/main.ts", "packages/app/src/utils.ts");
    edge(
        &v,
        "packages/other/src/main.ts",
        "packages/utils/src/index.ts",
    );
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
}

#[test]
fn portable_ts_export_conditions_respect_import_kind() {
    let v = Tree::new(&[
        (
            "package.json",
            r#"{"name":"acme","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            "packages/dual/package.json",
            r#"{
              "name": "@acme/dual",
              "exports": {
                ".": {
                  "import": "./src/esm.ts",
                  "require": "./src/cjs.ts",
                  "default": "./src/fallback.ts"
                }
              }
            }"#,
        ),
        ("packages/dual/src/esm.ts", "export const mode = 'esm';"),
        ("packages/dual/src/cjs.ts", "export const mode = 'cjs';"),
        (
            "packages/dual/src/fallback.ts",
            "export const mode = 'fallback';",
        ),
        (
            "packages/cjs-fallback/package.json",
            r#"{
              "name": "@acme/cjs-fallback",
              "exports": {
                ".": {
                  "import": "./src/esm.ts",
                  "default": "./src/fallback.ts"
                }
              }
            }"#,
        ),
        (
            "packages/cjs-fallback/src/esm.ts",
            "export const kind = 'esm';",
        ),
        (
            "packages/cjs-fallback/src/fallback.ts",
            "export const kind = 'fallback';",
        ),
        (
            "packages/app/src/esm_consumer.ts",
            "import { mode } from '@acme/dual';\nexport const out = mode;",
        ),
        (
            "packages/app/src/cjs_consumer.js",
            "const a = require('@acme/dual');\nconst b = require('@acme/cjs-fallback');\nmodule.exports = [a, b];",
        ),
    ])
    .read();

    edge(
        &v,
        "packages/app/src/esm_consumer.ts",
        "packages/dual/src/esm.ts",
    );
    edge(
        &v,
        "packages/app/src/cjs_consumer.js",
        "packages/dual/src/cjs.ts",
    );
    edge(
        &v,
        "packages/app/src/cjs_consumer.js",
        "packages/cjs-fallback/src/fallback.ts",
    );
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 3);
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
}

#[test]
fn portable_ts_package_imports_resolve_bare_targets_as_packages() {
    let v = Tree::new(&[
        (
            "package.json",
            r#"{"name":"acme","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            "packages/core/package.json",
            r#"{
              "name": "@acme/core",
              "exports": {
                ".": "./src/index.ts",
                "./*": "./src/*.ts"
              }
            }"#,
        ),
        ("packages/core/src/index.ts", "export const core = 1;"),
        ("packages/core/src/math.ts", "export const add = 2;"),
        (
            "packages/app/package.json",
            r##"{
              "name": "@acme/app",
              "imports": {
                "#local/*": "./src/local/*.ts",
                "#core": "@acme/core",
                "#core/*": "@acme/core/*",
                "#dep": "external-dep"
              }
            }"##,
        ),
        (
            "packages/app/external-dep.ts",
            "export const shouldNotMatch = 99;",
        ),
        ("packages/app/src/local/fmt.ts", "export const fmt = 3;"),
        (
            "packages/app/src/main.ts",
            "import { fmt } from '#local/fmt.js';\nimport { core } from '#core';\nimport { add } from '#core/math.js';\nimport ext from '#dep';\nexport const out = [fmt, core, add, ext];",
        ),
    ])
    .read();

    edge(
        &v,
        "packages/app/src/main.ts",
        "packages/app/src/local/fmt.ts",
    );
    edge(&v, "packages/app/src/main.ts", "packages/core/src/index.ts");
    edge(&v, "packages/app/src/main.ts", "packages/core/src/math.ts");
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 3);
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["graph"]["unresolved"]["counts"]["package_or_alias"], 1);
}

#[test]
fn portable_ts_extends_arbitrary_named_json_configs() {
    let v = Tree::new(&[
        ("tsconfig.json", r#"{"extends":"./config/ts-base.json"}"#),
        ("config/ts-base.json", r#"{"extends":"./shared/defaults"}"#),
        (
            "config/shared/defaults.json",
            r#"{
              // Arbitrary filename in a nested folder
              "compilerOptions": {
                "paths": {
                  "@cfg/*": ["../../src/cfg/*"]
                }
              }
            }"#,
        ),
        ("src/cfg/settings.ts", "export const port = 8080;"),
        (
            "src/main.ts",
            "import { port } from '@cfg/settings.js';\nexport const p = port;",
        ),
    ])
    .read();

    edge(&v, "src/main.ts", "src/cfg/settings.ts");
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
    assert!(v["files"]["config/ts-base.json"].is_string());
    assert!(v["files"]["config/shared/defaults.json"].is_string());
}

#[test]
fn portable_excluded_directory_glob_also_hides_referenced_configs() {
    let tree = Tree::new(&[
        ("tsconfig.json", r#"{"extends":"./config/base.json"}"#),
        (
            "config/base.json",
            r#"{"compilerOptions":{"paths":{"@lib/*":["../src/lib/*"]}}}"#,
        ),
        ("src/lib/a.ts", "export const a = 1;"),
        (
            "src/main.ts",
            "import { a } from '@lib/a';\nexport const b = a;",
        ),
    ]);
    edge(&tree.read(), "src/main.ts", "src/lib/a.ts");

    // The literal form and both globs name the directory, never the file itself.
    for pattern in ["config", "**/config", "conf*"] {
        let v = capture_with_excludes(&tree.0, &[pattern.into()]).unwrap();
        assert!(v["files"]["config/base.json"].is_null(), "{pattern}");
        assert_eq!(v["graph"]["edges"], serde_json::json!([]), "{pattern}");
        assert_eq!(v["coverage"]["unresolved_imports"], 1, "{pattern}");
    }
}

/// Links from a consumer to one internal package, and the reasons for the rest.
fn internal(manifest: &str, files: &[&str], import: &str) -> (Vec<String>, Value) {
    let consumer = format!("import {{ a }} from '{import}';\nexport const b = a;");
    let mut all = vec![
        ("packages/lib/package.json", manifest),
        ("packages/app/package.json", r#"{"name":"@acme/app"}"#),
        ("packages/app/src/main.ts", consumer.as_str()),
    ];
    all.extend(files.iter().map(|file| {
        let text = if file.ends_with(".json") {
            r#"{"compilerOptions":{"outDir":"dist","rootDir":"."}}"#
        } else {
            "export const a = 1;"
        };
        (*file, text)
    }));
    let v = Tree::new(&all).read();
    let modules = v["graph"]["fileModules"].as_object().unwrap();
    let to = v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| modules.iter().find(|(_, id)| **id == e["to"]).unwrap().0)
        .cloned()
        .collect();
    (to, v["graph"]["unresolved"]["counts"].clone())
}

#[test]
fn portable_links_published_forms_to_their_source() {
    let dual = r#"{"name":"@acme/lib","exports":{
        ".":{"import":{"types":"./dist/index.d.mts","default":"./dist/index.mjs"},
             "require":{"types":"./dist/index.d.cts","default":"./dist/index.cjs"}},
        "./feature":{"import":"./dist/feature/index.mjs"},
        "./old":{"require":"./dist/old.cjs"},
        "./index.server":{"import":"./dist/index.server.mjs"},
        "./types":{"types":"./dist/types.d.cts"}}}"#;
    let main =
        |field: &str, target: &str| format!(r#"{{"name":"@acme/lib","{field}":"{target}"}}"#);
    let cases = [
        (dual.to_owned(), "src/index.ts", ""),
        (dual.to_owned(), "src/index.tsx", ""),
        (dual.to_owned(), "src/index.js", ""),
        (dual.to_owned(), "src/feature/index.ts", "/feature"),
        (dual.to_owned(), "src/old/index.ts", "/old"),
        (dual.to_owned(), "src/index.server.ts", "/index.server"),
        (dual.to_owned(), "src/types.ts", "/types"),
        (main("main", "./dist/entry.cjs"), "src/entry.ts", ""),
        (main("module", "dist/esm/entry.js"), "src/entry.ts", ""),
        (main("main", "./dist/cjs/entry.cjs"), "src/entry.ts", ""),
        (main("main", "./lib/entry.js"), "src/entry.ts", ""),
        (main("main", "./build/entry.mjs"), "src/entry.ts", ""),
        (main("main", "./out/entry.mjs"), "src/entry.ts", ""),
        (main("main", "./esm/entry.js"), "src/entry.ts", ""),
        (main("main", "./dist/es/entry.js"), "src/entry.ts", ""),
        (main("main", "./dist/commonjs/entry.js"), "src/entry.ts", ""),
        (main("main", "./dist/src/entry.js"), "src/entry.ts", ""),
        (main("main", "./dist/entry.esm.js"), "src/entry.ts", ""),
        (main("types", "./dist/types/entry.d.ts"), "src/entry.ts", ""),
    ];
    for (manifest, file, subpath) in cases {
        let file = format!("packages/lib/{file}");
        let spec = format!("@acme/lib{subpath}");
        let (to, rest) = internal(&manifest, &[&file], &spec);
        assert_eq!(to, [file], "{manifest} {spec} {rest}");
    }
    // `rootDir` often covers the whole package while a bundler builds `src`.
    let files = ["packages/lib/src/entry.ts", "packages/lib/tsconfig.json"];
    let (to, rest) = internal(&main("main", "./dist/entry.mjs"), &files, "@acme/lib");
    assert_eq!(to, ["packages/lib/src/entry.ts"], "{rest}");
}

#[test]
fn portable_never_guesses_between_sources_or_links_outside_packages() {
    let lib = r#"{"name":"@acme/lib","exports":{".":"./dist/index.mjs","./x":"./dist/x.mjs"}}"#;
    let both = ["packages/lib/src/index.ts", "packages/lib/src/index.tsx"];
    let (to, rest) = internal(lib, &both, "@acme/lib");
    assert_eq!(
        (to.len(), &rest["ambiguous_path"]),
        (0, &json!(1)),
        "{rest}"
    );
    // The compiler writes `.mjs` from `.mts`, and a file comes before a folder.
    let exact = ["packages/lib/src/index.mts", "packages/lib/src/index.ts"];
    assert_eq!(internal(lib, &exact, "@acme/lib").0, [exact[0]]);
    let folder = ["packages/lib/src/x.ts", "packages/lib/src/x/index.ts"];
    assert_eq!(internal(lib, &folder, "@acme/lib/x").0, [folder[0]]);
    // An undeclared subpath, a missing source and an external package.
    let one = ["packages/lib/src/index.ts"];
    for spec in ["@acme/lib/hidden", "@acme/lib/x", "lib", "@other/lib"] {
        let (to, rest) = internal(lib, &one, spec);
        assert_eq!(
            (to.len(), &rest["package_or_alias"]),
            (0, &json!(1)),
            "{spec}"
        );
    }
}

#[test]
fn portable_reports_two_packages_with_the_same_name() {
    let lib = r#"{"name":"@acme/lib","main":"./dist/index.mjs"}"#;
    let v = Tree::new(&[
        ("a/package.json", lib),
        ("a/src/index.ts", "export const a = 1;"),
        ("b/package.json", lib),
        ("b/src/index.ts", "export const a = 1;"),
        ("app/main.ts", "import { a } from '@acme/lib';"),
    ])
    .read();
    assert_eq!(v["graph"]["edges"], json!([]));
    assert_eq!(v["graph"]["unresolved"]["counts"]["ambiguous_path"], 1);
}

#[test]
fn portable_published_forms_never_displace_a_better_source() {
    // Manifest, files, import, and the only acceptable link, if any.
    let cases: &[(&str, &[&str], &str, Option<&str>)] = &[
        // A file at the package root next to the bundled `src`.
        (
            r#""module":"./dist/index.mjs","main":"./dist/index.cjs""#,
            &["tsconfig.json", "index.js", "src/index.ts"],
            "",
            Some("src/index.ts"),
        ),
        (
            r#""exports":"./dist/index.mjs""#,
            &["tsconfig.json", "index.js", "src/index.ts"],
            "",
            Some("src/index.ts"),
        ),
        (
            r#""exports":"./dist/index.mjs""#,
            &["tsconfig.json", "index.js", "src/main.ts"],
            "",
            None,
        ),
        (
            r#""exports":"./dist/index.mjs""#,
            &["tsconfig.json", "index.ts", "src/index.ts"],
            "",
            None,
        ),
        (
            r#""exports":"./dist/index.mjs""#,
            &["tsconfig.json", "index.ts"],
            "",
            Some("index.ts"),
        ),
        (
            r#""exports":{"./testing":"./dist/testing.mjs"}"#,
            &["tsconfig.json", "testing.ts", "src/testing/index.ts"],
            "/testing",
            None,
        ),
        (
            r#""exports":{"./testing":"./dist/testing.mjs"}"#,
            &["tsconfig.json", "testing.js", "src/testing.ts"],
            "/testing",
            Some("src/testing.ts"),
        ),
        // `types` and `es` can be real folders.
        (
            r#""exports":{"./types":{"types":"./dist/types/index.d.ts","default":"./dist/types/index.js"}}"#,
            &["src/index.ts", "src/types/index.d.ts"],
            "/types",
            Some("src/types/index.d.ts"),
        ),
        (
            r#""exports":{"./types":"./dist/types/index.d.ts"}"#,
            &["src/index.ts"],
            "/types",
            None,
        ),
        (
            r#""exports":{"./*":"./dist/*.js"}"#,
            &["src/messages.ts"],
            "/es/messages",
            None,
        ),
        (
            r#""exports":{"./*":"./dist/*.js"}"#,
            &["src/messages.ts"],
            "/messages.es",
            None,
        ),
        (
            r#""exports":{"./user":"./dist/types/user.js"}"#,
            &["src/user.ts", "src/types/user.d.ts"],
            "/user",
            None,
        ),
        (
            r#""types":"./dist/types/entry.d.mts""#,
            &["src/entry.ts", "src/types/entry.ts"],
            "",
            None,
        ),
        // A declaration file, then a condition with one clear source.
        (
            r#""exports":{"./api":{"types":"./dist/api.d.ts"}}"#,
            &["src/api.d.ts", "src/api/index.ts"],
            "/api",
            Some("src/api.d.ts"),
        ),
        (
            r#""exports":{"import":"./dist/index.mjs","require":"./dist/index.js"}"#,
            &["src/index.ts", "src/index.cjs"],
            "",
            Some("src/index.ts"),
        ),
        // The usual entry settles sources it belongs to.
        (
            r#""main":"./dist/index.cjs""#,
            &["tsconfig.json", "index.ts", "src/index.ts"],
            "",
            Some("src/index.ts"),
        ),
        // A bundle can be named after its source or after the package.
        (
            r#""main":"./dist/entry.cjs""#,
            &["src/entry.ts", "src/index.ts"],
            "",
            None,
        ),
        // Declarations in `dist/types` do not come from `src/types`.
        (
            r#""exports":{"types":"./dist/types/index.d.ts","import":"./dist/esm/index.mjs"}"#,
            &["src/index.ts", "src/types/index.ts"],
            "",
            Some("src/index.ts"),
        ),
        (
            r#""exports":{"./types":{"types":"./dist/types/index.d.ts"}}"#,
            &["src/index.ts", "src/types/index.ts"],
            "/types",
            Some("src/types/index.ts"),
        ),
        (
            r#""exports":{"./interfaces":"./dist/types/index.js"}"#,
            &["src/index.ts", "src/types/index.ts"],
            "/interfaces",
            Some("src/types/index.ts"),
        ),
        // `es` can be a language.
        (
            r#""exports":{"./*":"./*.js"}"#,
            &["src/messages.ts"],
            "/es/messages",
            None,
        ),
        (
            r#""exports":{"./locales/*":"./dist/*/index.js"}"#,
            &["src/index.ts"],
            "/locales/es",
            None,
        ),
        (
            r#""exports":{"./locales/*":"./dist/*/index.mjs"}"#,
            &["src/index.ts", "src/es/index.ts"],
            "/locales/es",
            Some("src/es/index.ts"),
        ),
        (
            r#""exports":{"./i18n/es":"./dist/messages.es.js"}"#,
            &["src/messages.ts"],
            "/i18n/es",
            None,
        ),
        // One source for each platform.
        (
            r#""exports":{"browser":"./dist/browser.mjs","node":"./dist/node.mjs"}"#,
            &["src/browser.ts", "src/node.ts"],
            "",
            None,
        ),
        (
            r#""exports":{"browser":"./dist/entry.mjs","node":"./dist/entry.cjs"}"#,
            &["src/entry.ts"],
            "",
            Some("src/entry.ts"),
        ),
        (
            r#""main":"./dist/entry.cjs""#,
            &["src/entry.ts", "src/entry.tsx", "src/index.ts"],
            "",
            None,
        ),
    ];
    let mut wrong = Vec::new();
    for (fields, files, subpath, expected) in cases {
        let manifest = format!(r#"{{"name":"@acme/lib",{fields}}}"#);
        let files: Vec<_> = files.iter().map(|f| format!("packages/lib/{f}")).collect();
        let files: Vec<_> = files.iter().map(String::as_str).collect();
        let (to, rest) = internal(&manifest, &files, &format!("@acme/lib{subpath}"));
        let expected: Vec<_> = expected
            .iter()
            .map(|f| format!("packages/lib/{f}"))
            .collect();
        if to != expected {
            wrong.push(format!("{fields} {files:?} {to:?} {rest}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A `rootDir` above the package does not make the repository its source.
    let v = Tree::new(&[
        ("index.js", ""),
        (
            "packages/lib/package.json",
            r#"{"name":"@acme/lib","exports":"./dist/index.mjs"}"#,
        ),
        (
            "packages/lib/tsconfig.json",
            r#"{"compilerOptions":{"outDir":"dist","rootDir":"../.."}}"#,
        ),
        ("packages/lib/src/index.ts", "export const a = 1;"),
        ("app/main.ts", "import { a } from '@acme/lib';"),
    ])
    .read();
    edge(&v, "app/main.ts", "packages/lib/src/index.ts");
}

#[test]
fn portable_alias_to_an_external_package_is_not_linked_to_a_built_shim() {
    let unresolved = |target: &str| {
        let manifest = format!(r##"{{"name":"app","imports":{{"#dep":{target}}}}}"##);
        let v = Tree::new(&[
            ("package.json", manifest.as_str()),
            ("src/shim.ts", "export const a = 1;"),
            ("src/main.ts", "import { a } from '#dep';"),
        ])
        .read();
        v["graph"]["unresolved"]["counts"]["package_or_alias"] == 1
    };
    assert!(!unresolved(r#""./dist/shim.mjs""#));
    assert!(unresolved(
        r#"{"node":"undici","default":"./dist/shim.mjs"}"#
    ));
    assert!(unresolved(
        r#"{"node":{"import":"undici"},"default":["./dist/shim.mjs"]}"#
    ));
}

#[test]
fn portable_tsconfig_paths_come_before_published_forms() {
    let v = Tree::new(&[
        (
            "package.json",
            r##"{"name":"app","imports":{"#*":"./dist/*.mjs"}}"##,
        ),
        (
            "tsconfig.json",
            r##"{"compilerOptions":{"paths":{"#*":["./src/shared/*"]}}}"##,
        ),
        ("src/shared/utils.ts", "export const a = 1;"),
        ("src/utils.ts", "export const a = 2;"),
        ("src/main.ts", "import { a } from '#utils';"),
    ])
    .read();
    edge(&v, "src/main.ts", "src/shared/utils.ts");
}

#[test]
fn portable_compiler_folders_settle_a_declaration_target() {
    let link = |options: &str, fields: &str, app: &str, import: &str| {
        let config = format!(r#"{{"compilerOptions":{{{options}}}}}"#);
        let manifest = format!(r##"{{"name":"@acme/lib",{fields}}}"##);
        let v = Tree::new(&[
            ("lib/package.json", manifest.as_str()),
            ("lib/tsconfig.json", config.as_str()),
            ("lib/src/index.ts", "export const a = 1;"),
            ("lib/src/types/index.ts", "export const a = 1;"),
            ("lib/src/override.ts", "export const a = 1;"),
            ("app/package.json", app),
            (
                "app/tsconfig.json",
                r##"{"compilerOptions":{"paths":{"#dep":["./override.ts"]}}}"##,
            ),
            ("app/override.ts", "export const a = 1;"),
            import.split_once('|').unwrap(),
        ])
        .read();
        let modules = v["graph"]["fileModules"].as_object().unwrap();
        let edges = v["graph"]["edges"].as_array().unwrap();
        let to = edges.iter().map(|e| {
            let found = modules.iter().find(|(_, id)| **id == e["to"]);
            found.unwrap().0.clone()
        });
        to.collect::<Vec<_>>()
    };
    let app = r##"{"name":"app","imports":{"#dep":"@acme/lib"}}"##;
    let import = "app/main.ts|import { a } from '@acme/lib';";
    let alias = "app/main.ts|import { a } from '#dep';";
    let types = r#""exports":"./dist/types/index.d.ts""#;
    let set = r#""outDir":"dist","rootDir":"src""#;
    let (nested, index) = (["lib/src/types/index.ts"], ["lib/src/index.ts"]);
    // The compiler itself would write this file from `src/types`.
    assert_eq!(link(set, types, app, import), nested);
    let field = r#""types":"./dist/types/index.d.ts""#;
    assert_eq!(link(set, field, app, import), nested);
    // That is no guess, so `paths` do not come first.
    assert_eq!(link(set, types, app, alias), nested);
    let own = r##""imports":{"#dep":"./dist/types/index.d.ts"}"##;
    let paths = format!(r##"{set},"paths":{{"#dep":["./src/override.ts"]}}"##);
    let inside = "lib/src/main.ts|import { a } from '#dep';";
    assert_eq!(link(&paths, own, app, inside), nested);
    // `declarationDir` replaces `outDir` for these files.
    let same = format!(r#"{set},"declarationDir":"dist""#);
    assert_eq!(link(&same, types, app, import), nested);
    let apart = format!(r#"{set},"declarationDir":"dist/types""#);
    assert_eq!(link(&apart, types, app, import), index);
    // Without `rootDir`, both sources remain possible.
    let none: [&str; 0] = [];
    assert_eq!(link(r#""outDir":"dist""#, types, app, import), none);
    // Code built by a bundler says more than its declarations.
    let both = r#""exports":{"types":"./dist/types/index.d.ts","import":"./dist/esm/index.mjs"}"#;
    assert_eq!(link(set, both, app, import), index);
    let both = r#""types":"./dist/types/index.d.ts","main":"./dist/esm/index.mjs""#;
    assert_eq!(link(set, both, app, import), index);
}

#[test]
fn portable_only_code_competes_with_declarations() {
    let cases = [
        (
            r#""main":"","types":"./dist/types/index.d.ts""#,
            "types/index",
        ),
        (
            r#""main":"./dist/types/index.d.ts","types":"./dist/types/index.d.ts""#,
            "types/index",
        ),
        (
            r#""exports":{"types":"./dist/types/index.d.ts","style":"./dist/style.css"}"#,
            "types/index",
        ),
        (
            r#""main":"./dist/esm/index","types":"./dist/types/index.d.ts""#,
            "index",
        ),
    ];
    for (fields, expected) in cases {
        let manifest = format!(r#"{{"name":"@acme/lib",{fields}}}"#);
        let v = Tree::new(&[
            ("lib/package.json", manifest.as_str()),
            (
                "lib/tsconfig.json",
                r#"{"compilerOptions":{"outDir":"dist","rootDir":"src"}}"#,
            ),
            ("lib/src/index.ts", "export const a = 1;"),
            ("lib/src/types/index.ts", "export const a = 1;"),
            ("app/main.ts", "import { a } from '@acme/lib';"),
        ])
        .read();
        edge(&v, "app/main.ts", &format!("lib/src/{expected}.ts"));
    }
}

#[test]
fn portable_shared_root_dir_does_not_leave_the_package() {
    for folder in ["types", "dist/types"] {
        let manifest = format!(r#"{{"name":"@acme/lib","types":"./{folder}/index.d.ts"}}"#);
        let config = format!(
            r#"{{"extends":"../tsconfig.base.json","compilerOptions":{{"outDir":"dist","declarationDir":"{folder}"}}}}"#
        );
        let v = Tree::new(&[
            (
                "tsconfig.base.json",
                r#"{"compilerOptions":{"rootDir":"."}}"#,
            ),
            ("index.ts", "export const a = 1;"),
            ("lib/package.json", manifest.as_str()),
            ("lib/tsconfig.json", config.as_str()),
            ("lib/src/index.ts", "export const a = 1;"),
            ("app/main.ts", "import { a } from '@acme/lib';"),
        ])
        .read();
        edge(&v, "app/main.ts", "lib/src/index.ts");
    }
}

#[test]
fn portable_declaration_folder_holds_no_code() {
    let v = Tree::new(&[
        ("lib/package.json", r#"{"name":"@acme/lib"}"#),
        (
            "lib/tsconfig.json",
            r#"{"compilerOptions":{"declarationDir":"types","rootDir":"src"}}"#,
        ),
        ("lib/src/index.ts", "export const a = 1;"),
        (
            "app/main.ts",
            "import { a } from '@acme/lib/types/index.js';",
        ),
    ])
    .read();
    assert_eq!(v["graph"]["edges"], json!([]));
}

#[test]
fn portable_declaration_folder_is_inherited() {
    let v = Tree::new(&[
        (
            "lib/package.json",
            r#"{"name":"@acme/lib","types":"./dist/types/index.d.ts"}"#,
        ),
        (
            "lib/tsconfig.json",
            r#"{"extends":"./base.json","compilerOptions":{"outDir":"dist","rootDir":"src"}}"#,
        ),
        (
            "lib/base.json",
            r#"{"compilerOptions":{"declarationDir":"dist/types"}}"#,
        ),
        ("lib/src/index.ts", "export const a = 1;"),
        ("lib/src/types/index.ts", "export const a = 1;"),
        ("app/main.ts", "import { a } from '@acme/lib';"),
    ])
    .read();
    edge(&v, "app/main.ts", "lib/src/index.ts");
}

#[test]
fn portable_alias_to_a_local_package_keeps_guesses_last() {
    let link = |exports: &str, target: &str, paths: &str, lib: &str, to: &str| {
        let app = format!(r##"{{"name":"app","imports":{{"#dep":{target}}}}}"##);
        let config = format!(r#"{{"compilerOptions":{{"paths":{paths}}}}}"#);
        let manifest = format!(r#"{{"name":"@acme/lib","exports":"{exports}"}}"#);
        let v = Tree::new(&[
            ("app/package.json", app.as_str()),
            ("app/tsconfig.json", config.as_str()),
            ("app/src/override.ts", "export const a = 1;"),
            ("app/src/main.ts", "import { a } from '#dep';"),
            ("lib/package.json", manifest.as_str()),
            (lib, "export const a = 1;"),
        ])
        .read();
        edge(&v, "app/src/main.ts", to);
    };
    let dep = r#""@acme/lib""#;
    let paths = r##"{"#dep":["./src/override.ts"]}"##;
    let (built, source) = ("./dist/index.mjs", "lib/src/index.ts");
    link(built, dep, paths, source, "app/src/override.ts");
    // An exact source still comes before `paths`, and a guess still counts
    // without them, even next to a fallback for other conditions.
    link("./src/index.ts", dep, paths, source, source);
    link(built, dep, "{}", source, source);
    let shim = r#"{"import":"@acme/lib","default":"./src/override.ts"}"#;
    link(built, shim, "{}", source, source);
}

#[test]
fn portable_describes_only_files_of_a_runtime_cycle() {
    let tree = Tree::new(&[
        (
            "a.ts",
            "import { b } from './b';\nimport { t } from './tail';\nexport const a = 1;",
        ),
        (
            "b.ts",
            "import { a } from './a';\nexport const b = () => a;",
        ),
        ("tail.ts", "export const t = 1;"),
        ("head.ts", "import { a } from './a';"),
        ("x.ts", "import type { Y } from './y';\nexport type X = 1;"),
        ("y.ts", "import { X } from './x';\nexport type Y = X;"),
    ]);
    let v = tree.read();
    let id = |file: &str| v["graph"]["fileModules"][file].as_str().unwrap().to_owned();
    let modules = &v["declarations"]["modules"];
    let described: Vec<_> = modules.as_object().unwrap().keys().collect();
    assert_eq!(described, [&id("a.ts"), &id("b.ts")]);
    assert_eq!(
        modules[id("b.ts")],
        json!({
            "imports":[{"to":id("a.ts"),"symbol":"a","local":"a"}],
            "items":{"b":{"uses":["a"],"paths":{},"opaque":false}},
            "unknown":[],"unnamed":{}
        })
    );
    let tree = Tree::new(&[("a.ts", "import './b';"), ("b.ts", "")]);
    assert!(tree.read().get("declarations").is_none());
}

#[test]
fn portable_declarations_accept_any_text() {
    use super::declarations::declarations;
    let words = [
        "@", "a", "(", ")", "{", "}", "[", "]", "const", "class", "export", "import", "default",
        "*", "as", "from", "'x'", ",", ";", "\n", "type", "=", ".", "function", "require", "`",
        "'", "/", "enum", "async", "<", ">", "</a>", "/>", "${", "var", "!", "++", "\\", "Object",
    ];
    // A fixed sequence, so that a failure can be replayed.
    let mut seed = 7u64;
    let mut read = 0;
    for _ in 0..60_000 {
        let mut text = String::new();
        for _ in 0..12 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            text.push_str(words[(seed >> 33) as usize % words.len()]);
            text.push(' ');
        }
        for jsx in [false, true] {
            read += usize::from(declarations(&text, jsx).is_some());
        }
    }
    assert!(read > 1_000, "{read}");
    // The statement ends inside its decorator.
    let found = declarations("@a(class {})\nconst { x } = 1", false).unwrap();
    assert!(found.items.contains_key("x"));
    // Nothing comes before the first bracket.
    let found = declarations("[a] = b;\nvar a;", false).unwrap();
    assert!(!found.items["a"].opaque);
}

#[test]
fn portable_declarations_stay_small() {
    use super::declarations::declarations;
    let names: Vec<_> = (0..30_000).map(|i| format!("n{i}")).collect();
    let list = names.join(",");
    let one = format!("export const {{{list}}} = {{{list}}};");
    let found = declarations(&one, false).unwrap();
    let uses: usize = found.items.values().map(|i| i.uses.len()).sum();
    assert_eq!(found.items.len(), names.len());
    assert!(uses < 3 * names.len(), "{uses}");
    // One long name would be copied for each of the others.
    let long = format!("export const {{ {}, {list} }} = 1;", "x".repeat(300));
    assert!(declarations(&long, false).is_none());
    let long = format!("const {{ {}, {list} }} = <{}/>;", "n", "X".repeat(300));
    assert!(declarations(&long, true).is_none());
    let nested = format!("f({}{})", "var{".repeat(40_000), "}".repeat(40_000));
    declarations(&nested, false).unwrap();
    for word in [
        "using,",
        "let ",
        "let,",
        "var a,",
        "const as ",
        "@a class ",
        "async\n",
        "a/",
        "a[/",
        "import ",
    ] {
        // Some of them cannot be read. None may take long.
        let _ = declarations(&word.repeat(60_000), false);
    }
    // The same names must not be listed for each `import`.
    let imports = format!(
        "{}{{ from 'x', {} }}",
        "import ".repeat(4_000),
        "a,".repeat(90_000)
    );
    let found = declarations(&imports, false).unwrap();
    assert!(found.bindings.len() < 200_000, "{}", found.bindings.len());
    let modifiers = "export ".repeat(60_000) + &"{}".repeat(40_000);
    declarations(&modifiers, false).unwrap();
    let decorated = format!("@a\n{}", "type\n".repeat(150_000));
    declarations(&decorated, false).unwrap();

    // Projects with too many names keep their links.
    let back = format!("import {{ a }} from './a';\nexport const e = 1;\n{one}\n");
    let many: Vec<_> = (0..5).map(|i| (format!("m{i}.ts"), back.clone())).collect();
    let hub: String = (0..5)
        .map(|i| format!("import {{ e as e{i} }} from './m{i}';\n"))
        .collect();
    let mut files = vec![("a.ts", hub.as_str())];
    files.extend(
        many.iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
    );
    let v = Tree::new(&files).read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 10);
    let described = v["declarations"]["modules"].as_object().unwrap().len();
    assert!((2..6).contains(&described), "{described}");
}
