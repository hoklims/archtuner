//! Advice names what passes through a link to cut, and what would loop again.
use arch_engine::{
    model::{Action, Config},
    plan,
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    for (path, text) in files {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    dir
}

/// Plan one written step that moves names from `b` to a new module.
fn plan_cut(raw: &Value, a: &str, b: &str) -> Value {
    let id = |file: &str| {
        raw["graph"]["fileModules"][file]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    let (from, to) = (id(a), id(b));
    let mut c = Config::load(None, None, None).unwrap();
    c.cat.discover = false;
    c.cat.actions.push(Action {
        id: "cut".into(),
        kind: "introduce_port".into(),
        subject: to.clone(),
        targets: vec![from.clone(), to.clone()],
        files: vec![a.into(), b.into(), "port.ts".into()],
        create: [("port".to_owned(), "port.ts".to_owned())].into(),
        remove_edges: vec![pair(&from, &to)],
        add_edges: vec![pair(&from, "port"), pair(&to, "port")],
        ..Default::default()
    });
    plan::compute(&c, raw, 10, "maintenance", 50, true).unwrap()
}
fn cut(files: &[(&str, &str)], a: &str, b: &str) -> Value {
    let raw = arch_capture::capture(project(files).path()).unwrap();
    let report = plan_cut(&raw, a, b);
    let links = &report["recommendations"]["options"][0]["steps"][0]["crossing"];
    assert_eq!(links.as_array().unwrap().len(), 1, "{report}");
    links[0].clone()
}

/// What the report says of `e`, that `a.ts` takes from this `b.ts`.
fn moved(b: &str, others: &[(&str, &str)]) -> Value {
    let name = if b.contains("</") || b.contains("/>") {
        "b.tsx"
    } else {
        "b.ts"
    };
    let mut files = vec![
        (
            "a.ts",
            "import { e } from './b';\nexport const a = () => e();\n",
        ),
        (name, b),
    ];
    files.extend(others);
    let link = cut(&files, "a.ts", name);
    assert_eq!(link["count"], 1, "{link}");
    assert_eq!(link["elements"][0]["name"], "e");
    link["elements"][0].clone()
}

const FRAME: [(&str, &str); 4] = [
    (
        "src/bounds.ts",
        "import { overlaps, containing, clippable } from './frame';
export const getBounds = (box) => clippable(box) && overlaps(box) && containing(box);
",
    ),
    (
        "src/frame.ts",
        "import { getBounds } from './bounds';
import { isFrame } from './checks';

const inner = (box) => getBounds(box);

export const containing = (box) => box.parent;
export function clippable(box) {
  return isFrame(box) && visible(box);
}
export const overlaps = (box) => inner(box);

function visible(box) {
  return box.opacity > 0;
}
",
    ),
    (
        "src/checks.ts",
        "export const isFrame = (box) => box.type === 'frame';\n",
    ),
    ("src/main.ts", "import './bounds';\n"),
];

#[test]
fn each_name_behind_the_link_says_whether_it_can_move() {
    let link = cut(&FRAME, "src/bounds.ts", "src/frame.ts");
    assert_eq!(link["file"], "src/frame.ts");
    assert_eq!(link["unnamed"], 0);
    assert_eq!(
        link["elements"],
        json!([
            {"name":"overlaps","status":"may_loop","through":["src/bounds.ts"]},
            {"name":"clippable","status":"no_loop_found","with":["visible"],"with_count":1},
            {"name":"containing","status":"no_loop_found"},
        ])
    );
}

#[test]
fn the_report_names_them_and_says_when_it_cannot() {
    let dir = project(&FRAME);
    // Long files leave no room for a merge.
    for file in ["src/bounds.ts", "src/frame.ts"] {
        let path = dir.path().join(file);
        let text = fs::read_to_string(&path).unwrap() + &"// line\n".repeat(500);
        fs::write(path, text).unwrap();
    }
    let read = |args: &[&str], cwd: &Path| {
        let out = tempdir().unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .current_dir(cwd)
            .args(args)
            .arg("--out")
            .arg(out.path().join("report"))
            .arg("--state")
            .arg(out.path().join("state"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{error}");
        fs::read_to_string(out.path().join("report/recommendations.md")).unwrap()
    };
    let text = read(&["optimize", "--root", "."], dir.path());
    for expected in [
        "Éléments de <code>src/frame.ts</code> qui passent par ce lien · `overlaps`, `clippable`, `containing`.",
        "**Risque de recréer une boucle** si `overlaps` est déplacé · il dépend de <code>src/bounds.ts</code>.",
        "Aucune boucle repérée en cas de déplacement · `containing`.",
        "Aucune boucle repérée si `clippable` est déplacé avec `visible`.",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    assert!(!text.contains("ne sont pas connus"), "{text}");

    // An imported graph has links but no names.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let graph = root.join("docs/self/before.json");
    let text = read(&["simulate", "--graph", graph.to_str().unwrap()], root);
    assert!(
        text.contains("Liens à couper dont les éléments ne sont pas connus"),
        "{text}"
    );
}

#[test]
fn a_dependency_that_leads_back_is_a_risk() {
    let back = "import { a } from './a';\n";
    let uses_a = "export const other = () => a();\n";
    let third = (
        "c.ts",
        "import { a } from './a';\nexport const c = () => a();\n",
    );
    for (b, others, through) in [
        ("export const e = () => a();", vec![], "a.ts"),
        // Through another module, a helper, a template or a deferred import.
        (
            "import { c } from './c';\nexport const e = () => c();",
            vec![third],
            "c.ts",
        ),
        (
            "const h = { run() { return a(); } };\nexport function e() { return h.run(); }",
            vec![],
            "a.ts",
        ),
        ("export const e = () => `<${a()}>`;", vec![], "a.ts"),
        ("export const e = () => import('./a');", vec![], "a.ts"),
        (
            "export async function e() { const { a } = require('./a'); }",
            vec![],
            "a.ts",
        ),
        // Other ways to export.
        ("const x = () => a();\nexport { x as e };", vec![], "a.ts"),
        ("export { c as e } from './c';", vec![third], "c.ts"),
        ("export * as e from './c';", vec![third], "c.ts"),
        ("export const { d, e } = { d: 1, e: a };", vec![], "a.ts"),
        ("export const d = 1,\n  e = a;", vec![], "a.ts"),
        ("export class e extends a {}", vec![], "a.ts"),
        ("@a()\nexport class e {}", vec![], "a.ts"),
        (
            "export function e(x: string): void;\nexport function e(x: any) { a(x); }",
            vec![],
            "a.ts",
        ),
        (
            "import * as all from './a';\nexport const e = () => all.a();",
            vec![],
            "a.ts",
        ),
        (
            "import e0 = require('./a');\nexport const e = () => e0.a();",
            vec![],
            "a.ts",
        ),
        // Completed after its declaration.
        (
            "export const e = () => 1;\ne.run = () => a();",
            vec![],
            "a.ts",
        ),
        (
            "export const e = {}; Object.assign(e, { a });",
            vec![],
            "a.ts",
        ),
        (
            "export const e = {}; (() => { e.run = a; })();",
            vec![],
            "a.ts",
        ),
        (
            "export const e = {}; (() => { e['run'] = a; })();",
            vec![],
            "a.ts",
        ),
        ("export @a()\nclass e {}", vec![], "a.ts"),
        ("export const e = (...x) => [...a, x];", vec![], "a.ts"),
        (
            "const x = 1, { h } = { h: a };\nexport const e = () => h;",
            vec![],
            "a.ts",
        ),
        ("export const e = `${import('./c')}`;", vec![third], "c.ts"),
        (
            "export const e = `${x ? `https://${a()}` : ''}`;",
            vec![],
            "a.ts",
        ),
        // Regular expressions and pages hold text that looks like code.
        (
            "export const e = (s) => !/^https?:\\/\\//.test(s) && a(s);",
            vec![],
            "a.ts",
        ),
        (
            "export const e = (s) => s && /[\"/]/.test(s) && a(s) && /[\"]/.test(s);",
            vec![],
            "a.ts",
        ),
        (
            "export const e = (i, n) => i++ / 2 + n! / a() / 2;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => <p>We couldn't sign in, <a.Link />, so let's retry</p>;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = (n) => <p>{n} type <a.X /> // <b>{\"'\"}</b> <a.Y>it's</a.Y></p>;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = <T,>(x: T) => <><i title='>' {...x} />{a(x)}</>;",
            vec![],
            "a.ts",
        ),
        // An invisible mark starts the file.
        (
            "import { d } from './d';\nexport const e = () => d();",
            vec![(
                "d.ts",
                "\u{feff}import { a } from './a';\nexport const d = () => a();\n",
            )],
            "d.ts",
        ),
        // Without semicolons.
        (
            "const root = find('x')!\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "const root = conf.default\nfunction h() { return a() }\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "const h = (x) => 1 >\n  a(x)\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => 1\nexport const d = 2\ne.run = a",
            vec![],
            "a.ts",
        ),
        (
            "export const d = 1\nexport const e = () => {\n  return a()\n}\nexport const f = 2",
            vec![],
            "a.ts",
        ),
    ] {
        let found = moved(&format!("{back}{uses_a}{b}\n"), &others);
        assert_eq!(found["status"], "may_loop", "{b}: {found}");
        assert_eq!(found["through"], json!([through]), "{b}");
    }
}

#[test]
fn neighbours_and_types_are_not_a_risk() {
    let manifest = r#"{"name":"app","dependencies":{"react":"18","@scope/kit":"1"}}"#;
    for b in [
        "export const e = 1;",
        "export const e = (o) => o.a + o?.a;",
        "export const e = { a: 1 };",
        "import { useState } from 'react';\nimport { kit } from '@scope/kit/sub';\nimport fs from 'node:fs';\nexport const e = () => kit(useState, fs);",
        "import './b.css';\nimport icon from './icon.svg?raw';\nexport const e = icon;",
        "import type { T } from './a';\nexport const e = (x: T) => x;",
        "export const e = 1\nexport const f = () => a()",
        "export function e() {}\nexport class f { run = a }",
        "export const e = (n) => <a title={n}>it's a // a &amp; 'a' {n / 2} /* a() */</a>;",
        "export const e = (s) => /a/.test(s) ? 'a()' : `a() ${s}`;",
        "export class e { #a = 1; get() { return this.#a; } }",
        "const d = 1, f = a;\nexport const e = 2;",
        "import type { T } from './gone';\nexport const e = (x: T) => x;",
        "import type { e } from './a';\nexport { e };",
        "export const e = () => 1;\ne.displayName = 'e';",
        "/* a() */ export const e = 'a'; // a()",
    ] {
        let text = format!("import {{ a }} from './a';\nexport const other = () => a();\n{b}\n");
        let found = moved(&text, &[("package.json", manifest)]);
        assert_eq!(found, json!({"name":"e","status":"no_loop_found"}), "{b}");
    }
}

#[test]
fn missing_facts_are_reported_and_never_assumed() {
    let back = "import { a } from './a';\nexport const other = () => a();\n";
    for b in [
        // An alias or a package that nothing declares, a file out of reach.
        "import { x } from '@/x';\nexport const e = () => x();",
        "import { x } from 'components/x';\nexport const e = () => x();",
        "import { x } from './gone';\nexport const e = () => x();",
        "export { e } from './gone';",
        "export const e = (name) => import(name);",
        "export const e = () => import.meta.glob('./*.ts');",
        "export const e = () => require.context('./');",
        "const load = createRequire(import.meta.url);\nexport const e = () => load('./a');",
        "export const e = () => \\u{61}();",
        "if (globalThis.x) { var h = () => a(); }\nexport const e = () => h();",
        "let x, h\nh = () => a()\nexport const e = () => h()",
        "export var e;\n(function (e) { e.x = 1; })(e || (e = {}));",
        // Packages of this project that could not be linked.
        "import { x } from 'events/bus';\nexport const e = () => x();",
        "import { x } from 'aliased/x';\nexport const e = () => x();",
        "import { x } from 'folder';\nexport const e = () => x();",
        "import { x } from '@acme/copied';\nexport const e = () => x();",
        "import { x } from '@acme/kit';\nexport const e = () => x();",
        // The next module has such an import.
        "import { d } from './d';\nexport const e = () => d();",
        // Another function sets the variable.
        "let run = () => 1;\nexport const set = () => { run = a; };\nexport const e = () => run();",
        // Declared somewhere else, or not found at all.
        "export * from './c';",
        "module.exports.e = a;",
        // Nothing certain can be said of these files.
        "export const e = () => 1;\nconst x = 'open;",
        "export const e = () => 1;\nconst x = (1];",
        "export const e = () => 1;\nconst x = () => <p>a > b</p>;",
        "export const e = () => 1;\nconst x = () => <p>open</p>; }",
    ] {
        let others = [
            ("c.ts", "export const e = 1;\n"),
            (
                "d.ts",
                "import { x } from '@/x';\nexport const d = () => x();\n",
            ),
            (
                "package.json",
                r#"{"dependencies":{"@acme/copied":"file:../copied","@acme/kit":"1.0.0","aliased":"1","folder":"./folder"}}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"aliased/*":["./lib/*"],"*":["./types/*"]}}}"#,
            ),
            ("kit/package.json", r#"{"name":"@acme/kit"}"#),
        ];
        let found = moved(&format!("{back}{b}\n"), &others);
        assert_eq!(found, json!({"name":"e","status":"unknown"}), "{b}");
    }
    // The import itself gives no name.
    for a in [
        "import * as b from './b';",
        "import './b';",
        "export * from './b';",
        "const b = require('./b');",
        "export const b = () => import('./b');",
        "import {} from './b';",
    ] {
        let files = [("a.ts", a), ("b.ts", "import './a';\n")];
        let link = cut(&files, "a.ts", "b.ts");
        assert_eq!(link["elements"], json!([]), "{a}");
        assert_eq!(
            (&link["unnamed"], &link["known"]),
            (&json!(1), &json!(true)),
            "{a}"
        );
    }
    // This profile gives no names for Python.
    let files = [("a.py", "from b import e\n"), ("b.py", "from a import x\n")];
    let link = cut(&files, "a.py", "b.py");
    assert_eq!((&link["count"], &link["known"]), (&json!(0), &json!(false)));
}

#[test]
fn names_that_are_only_types_are_set_apart() {
    let a = "import e, { type T, f as g } from './b';\nimport type { U } from './b';\n";
    let b = "import './a';\nexport type T = 1;\nexport type U = 1;\nexport const f = 1;\nexport default 1;\n";
    let names = |settings: &str| {
        let link = cut(
            &[("a.ts", a), ("b.ts", b), ("tsconfig.json", settings)],
            "a.ts",
            "b.ts",
        );
        let list = link["elements"].as_array().unwrap().clone();
        let show = |e: &Value| format!("{} {}", e["name"], e["status"]).replace('"', "");
        list.iter().map(show).collect::<Vec<_>>()
    };
    let expected = [
        "default no_loop_found",
        "f no_loop_found",
        "T type_only",
        "U type_only",
    ];
    assert_eq!(names("{}"), expected);
    // Here the import of `T` survives.
    let kept = names(r#"{"compilerOptions":{"verbatimModuleSyntax":true}}"#);
    let expected = [
        "T no_loop_found",
        "default no_loop_found",
        "f no_loop_found",
        "U type_only",
    ];
    assert_eq!(kept, expected);
}

#[test]
fn rust_names_are_given_without_ruling_a_loop_out() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname='sample'\nversion='0.1.0'\nedition='2021'\n",
        ),
        ("src/lib.rs", "mod a;\nmod b;\nmod c;\n"),
        (
            "src/a.rs",
            "use crate::b::{Plain, Tied};\npub struct A(Plain, Box<Tied>);\n",
        ),
        (
            "src/b.rs",
            "use crate::a::A;\nconst N: usize = 2;\npub struct Plain([u8; N]);\npub struct Tied(Option<A>);\n",
        ),
        ("src/c.rs", "use crate::b::Plain;\n"),
    ];
    let link = cut(&files, "src/a.rs", "src/b.rs");
    assert_eq!(
        link["elements"],
        json!([
            {"name":"Tied","status":"may_loop","through":["src/a.rs"]},
            {"name":"Plain","status":"unknown"},
        ])
    );
}

#[test]
fn names_never_change_the_advice() {
    let raw = arch_capture::capture(project(&FRAME).path()).unwrap();
    let mut bare = raw.clone();
    assert!(
        bare.as_object_mut()
            .unwrap()
            .remove("declarations")
            .is_some()
    );
    let c = Config::load(None, None, None).unwrap();
    let advice = |raw: &Value| {
        let mut report = plan::compute(&c, raw, 10, "maintenance", 500, true).unwrap();
        let mut found = 0;
        for option in report["recommendations"]["options"].as_array_mut().unwrap() {
            for step in option["steps"].as_array_mut().unwrap() {
                let links = step.as_object_mut().unwrap().remove("crossing");
                let links = links.unwrap_or_default();
                found += links
                    .as_array()
                    .map_or(0, |l| l.iter().filter(|l| l["known"] == true).count());
            }
        }
        (
            found,
            report["recommendations"].clone(),
            report["proof"]["pareto"].clone(),
        )
    };
    let ((named, a, x), (none, b, y)) = (advice(&raw), advice(&bare));
    assert!(named > 0 && none == 0);
    assert_eq!((a, x), (b, y));
}
