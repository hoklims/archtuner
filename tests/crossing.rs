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
    plan_step(raw, a, b, |_| ())
}
fn plan_step(raw: &Value, a: &str, b: &str, change: impl FnOnce(&mut Action)) -> Value {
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
    let mut action = Action {
        id: "cut".into(),
        kind: "introduce_port".into(),
        subject: to.clone(),
        targets: vec![from.clone(), to.clone()],
        files: vec![a.into(), b.into(), "port.ts".into()],
        create: [("port".to_owned(), "port.ts".to_owned())].into(),
        remove_edges: vec![pair(&from, &to)],
        add_edges: vec![pair(&from, "port"), pair(&to, "port")],
        ..Default::default()
    };
    change(&mut action);
    c.cat.actions.push(action);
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
            "export const e = () => 1;\n(e as any).Header = a;",
            vec![],
            "a.ts",
        ),
        ("export const e = () => 1;\ne!.Header = a;", vec![], "a.ts"),
        ("export class e {}\nextend(e, [a]);", vec![], "a.ts"),
        ("export function e() {}\ne = a;", vec![], "a.ts"),
        ("using h = a();\nexport const e = () => h;", vec![], "a.ts"),
        (
            "if (globalThis.x) { var h = () => a(); }\nexport const e = () => h();",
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
        ("export const e = (n) => n! / a() / 2;", vec![], "a.ts"),
        ("export const e = (i) => i++ / a() / 2;", vec![], "a.ts"),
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
            "const K = { x: 1 } as const\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export type Run = (x: string) => void\nfunction h() { return a() }\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => {}\nconst K = ['x'] as const\ne.Header = a",
            vec![],
            "a.ts",
        ),
        (
            "type P = Array<string>\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => {}\ntype P = Array<string>\ne.Header = a",
            vec![],
            "a.ts",
        ),
        ("export const e = () => void\n  a();", vec![], "a.ts"),
        (
            "const e = () => 1; export { e }\n(e as any).run = a;",
            vec![],
            "a.ts",
        ),
        (
            "import './c.css'\nexport const e = () => 1;\nimport './d.css'\n[e][0].run = a;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => 1;\ntype T = string\n(e as any).run = a;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => 1;\ndeclare const t: string\n(e as any).run = a;",
            vec![],
            "a.ts",
        ),
        ("export const e = (() => 1)\n(a);", vec![], "a.ts"),
        (
            "export function e(): {} extends X ? Y : Z { return a(); }",
            vec![],
            "a.ts",
        ),
        ("export const e = (x) => x.if(1) / a() / 3;", vec![], "a.ts"),
        (
            "const K = async\nimport { a as h } from './a'\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "import { a as h } from\n  './a'\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => 1; function f() {} e.run = a;",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => 1; export default class f<T = {}> {} (e as any).run = a;",
            vec![],
            "a.ts",
        ),
        (
            "export function e(): { x: 1 } {\n  return a();\n}",
            vec![],
            "a.ts",
        ),
        (
            "export function e(x) { if (x) /\"/.test('x'); a(); if (x) /\"/.test('x'); }",
            vec![],
            "a.ts",
        ),
        (
            "export function e(x) { while (x) /\"/.test('x'); a(); for (;;) /\"/.test('x'); }",
            vec![],
            "a.ts",
        ),
        (
            "export const e = () => {}\ndeclare const g: () => void\ndeclare function f(): void\ne.Header = a",
            vec![],
            "a.ts",
        ),
        (
            "let x: Array<string>\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export const e = await\n  a()\nexport const d = 1",
            vec![],
            "a.ts",
        ),
        (
            "const y = of\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
        (
            "export class e<X> implements\n  P<X>\n{\n  run() { return a(); }\n}",
            vec![],
            "a.ts",
        ),
        (
            "let\n  x = 1;\nconst h = () => a()\nexport const e = () => h()",
            vec![],
            "a.ts",
        ),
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
        // The name is a type and a value.
        (
            "export interface e {}\nexport const e = () => a();",
            vec![],
            "a.ts",
        ),
        // A statement can start with a number.
        (
            "var e = () => 1;\nfunction f() {}\n0 || (e.run = a);\nexport { e };",
            vec![],
            "a.ts",
        ),
        ("export const e = () => 1\n0 || (e.run = a)", vec![], "a.ts"),
        (
            "var h\nexport const set = () => { h = a }\nexport const e = () => h",
            vec![],
            "a.ts",
        ),
        // Set outside any declaration, or by its own.
        ("let h\nh = a\nexport const e = () => h", vec![], "a.ts"),
        (
            "let h = () => { h = a }\nexport const e = () => h",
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
        "import path from 'path';\nimport { readFile } from 'fs/promises';\nexport const e = () => readFile(path);",
        "import './b.css';\nimport icon from './icon.svg?raw';\nexport const e = icon;",
        "import type { T } from './a';\nexport const e = (x: T) => x;",
        "export const e = 1\nexport const f = () => a()",
        "export function e() {}\nexport class f { run = a }",
        "export const e = (n) => <a title={n}>it's a // a &amp; 'a' {n / 2} /* a() */</a>;",
        "export const e = (s) => /a/.test(s) ? 'a()' : `a() ${s}`;",
        "export class e { #a = 1; get() { return this.#a; } }",
        "const d = 1, f = a;\nexport const e = 2;",
        "export const e = (x) => x.if(1) / 2 / 3;\nmodule.exports.f = a;",
        "import type { T } from './gone';\nexport const e = (x: T) => x;",
        "import type { e } from './a';\nexport { e };",
        "export type { e } from './a';",
        "export { type e, a as f } from './a';",
        "export const e = () => 1;\ne.displayName = 'e';",
        "/* a() */ export const e = 'a'; // a()",
        "export type e = typeof a;",
        "export interface e { run: typeof a };",
        "export type e<T> =\n  | T\n  | typeof a",
        "export interface e<T = {}> extends F<typeof a> {\n  run: typeof a;\n}",
        "export interface e {}\n(x as e).run = a;",
        "export var e;\n(function (e) { e.x = 1; })(e || (e = {}));",
        "export const e = 1.5.a + 2..a + .5.a;",
        "import { a as e3 } from './a';\nexport const e = 1.e3 + 1_0.e3;",
        "export const e = 'x'\n  + 'y';\n(function () { a(); })();",
    ] {
        let text = format!("import {{ a }} from './a';\nexport const other = () => a();\n{b}\n");
        let settings = r#"{"compilerOptions":{"paths":{"*":["./types/*"]}}}"#;
        let others = [("package.json", manifest), ("tsconfig.json", settings)];
        let found = moved(&text, &others);
        assert_eq!(found, json!({"name":"e","status":"no_loop_found"}), "{b}");
    }
    // A statement on several lines is still one statement.
    for other in [
        "export function f()\n{\n  a(e);\n}",
        "export function f(): {}\n{\n  a(e);\n}",
        "export function f(): T | { x: { y: 1 } }\n{\n  a(e);\n}",
        "export class f\n  extends T\n  implements U\n{\n  run = a(e);\n}",
        "export class f implements\n  T\n{\n  run = a(e);\n}",
        "export const f\n  = a(e);",
        "export const f: Map<\n  T,\n  e\n> = a();",
        "export const f = 1\n  , g = a(e);",
        "export const f = (x)\n  => a(e);",
        "export const f = x\n  && a(e);",
        "export const f = x\n  || a(e);",
        "export const f = x\n  ? 1\n  : a(e);",
        "export const f = x\n  .run(a, e);",
        "export const f = x\n  * a(e);",
        "export const f = x\n  % a(e);",
        "export const f = x\n  ^ a(e);",
        "export const f = x\n  > a(e);",
        "export const f = 'x'\n  in a(e);",
        "export const f = x\n  instanceof a(e);",
    ] {
        let b = format!("import {{ a }} from './a';\nexport const e = 1;\n{other}\n");
        let found = moved(&b, &[]);
        assert_eq!(
            found,
            json!({"name":"e","status":"no_loop_found"}),
            "{other}"
        );
    }
    // A type of the file is listed, without the values that it mentions.
    let b = "import { a } from './a';\nexport default interface T { x: typeof a }\nexport { default as e };\n";
    let with = json!({"name":"e","status":"no_loop_found","with":["T","default"],"with_count":2});
    assert_eq!(moved(b, &[]), with);
}

#[test]
fn a_line_that_may_start_a_statement_is_read_both_ways() {
    // The end of a line does not always tell whether the statement goes on.
    for before in [
        "const x = 1",
        "const x = 1.",
        "const x = async",
        "const x = () => {}",
        "const x = y as T",
        "const module = 1",
        "const module: T = 1",
        "const x = y as () => void",
        "const x = {} as Record<string, unknown>",
        "let n = 1, m: Set<string>",
        "let x: Array<string>",
        "declare const x: Array<string>",
        "type T = string",
        "type T = async",
        "interface T {}",
        "function f() {}",
        "class d {}",
        "@x class d {}",
        "import './c.css'",
        "export {}",
    ] {
        for line in [
            "e.run = a",
            "(e as any).run = a",
            "[e][0].run = a",
            "{ e.run = a }",
            "!function () { e.run = a }()",
            "-(e.run = a)",
            "~(e.run = a)",
            "0 || (e.run = a)",
            "`${e.run = a}`",
            "<any>(e.run = a)",
            "is(e.run = a)",
            "from(e.run = a)",
            "while (x) { e.run = a }",
        ] {
            let b = format!(
                "import {{ a }} from './a';\nexport const e = (x: T) => 1\n{before}\n{line}\n"
            );
            assert_eq!(moved(&b, &[])["status"], "may_loop", "{b}");
        }
    }
    // Here it does go on, and nothing is lost.
    for b in [
        "export const e: <A, B>\n  (x: A, y: B) => void = a",
        "export const e: T\n  | T\n  & T\n  extends string\n  ? 1\n  : 2\n  = a",
        "export const e: Map<\n  T\n  .U\n  , T\n> = a",
        "export const e: (x: T)\n  => 1\n  = a",
        "export const e = 1\n  + a()",
        "export const e = x\n  * 2\n  / 3\n  % 4\n  ^ a()",
        "export const e = 'x'\n  in a",
        "export const e = x\n  instanceof a",
        "export class e\n  extends a\n{}",
        "export class e\n  implements T\n{\n  run = a\n}",
        "export function e(x: unknown): asserts x\n  is string { a(); }",
        "export function e()\n{\n  a();\n}",
        "declare const enum K\n{ x = a }\nexport const e = () => K.x",
        "let type\ntype = 1\n  - a()\nexport const e = () => type",
        "const type = () => a();\nexport default type as T;\nexport { default as e };",
        "export const e = {}\ndo { e.run = 1 }\nwhile (a())",
        "export const e = {}\nif (x) do { e.run = 1 }\nwhile (a())",
        "export const e = {}\nconst x = y as Set<T>\ne.run = a\n  - 1",
        "export const e = {}\ntry { e.run = 1 }\ncatch { a() }\nfinally { a() }",
        "export const e = {}\nif (x) { e.run = 1 }\nelse a()",
        "let h = 0\nfor await (const x of a())\n  h = x\nexport const e = () => h",
        "const _1 = { run: a }\nexport const e = () => _1.run",
        "const e = {}\nconst x = 1_000.\ne.run = a\nexport { e }",
        "const e = {};\nconst x = y.do();\nwhile (y) { e.run = a }\nexport { e };",
        "const e = {};\ndo y(); while (z);\nconst x = 1;\nwhile (y) { e.run = a }\nexport { e };",
        "let h = 0\ndeclare function f(): Set<T>\nnew a\n  (h = 1)\nexport const e = () => h",
        "let h = 0\ndeclare function f(): Set<T>\na()\n  [h = 1]\nexport const e = () => h",
        "let h = 0;\nif (a()) x();\nelse h = 1;\nexport const e = () => h;",
        "let h = 0;\nif (x) h = 1;\nelse a();\nexport const e = () => h;",
        "let h = 0;\ndo h++; while (a());\nexport const e = () => h;",
        "let h = 0;\nif (x) do h++; while (a());\nexport const e = () => h;",
        "declare function f(): Set<T>\ntry { h.x = 1 }\ncatch { a() }\nvar h = {}\nexport const e = () => h",
        "declare function f(): Set<T>\ntry { h.x = 1 }\nfinally { a() }\nvar h = {}\nexport const e = () => h",
        "const type = 'x'\nexport const e = {}\ntype in e || (e[type] = a)",
        "const type = {}\ntype.x = a\nexport const e = () => type",
        "export const e = {}\ntype T = string\n/x/.test(e.run = a)",
        "let h = 1, k\nis(h)\nexport const set = () => { k = a }\nexport const e = () => k",
    ] {
        let found = moved(&format!("import {{ a }} from './a';\n{b}\n"), &[]);
        assert_eq!(found["status"], "may_loop", "{b}: {found}");
    }
}

#[test]
fn a_variable_moves_with_the_code_that_sets_it() {
    // Each of these sets `h` from code that needs `a`.
    for set in [
        "h = x",
        "h += x",
        "h ??= x",
        "h **= x",
        "h >>>= x",
        "h <<= x",
        "h /= x",
        "h %= x",
        "h &= x",
        "h |= x",
        "h ^= x",
        "h++",
        "--h",
        "void ++h",
        "await --h",
        "h! = x",
        "h ! = x",
        "(h as any) = x",
        "((h)) -= x",
        "x = h = x",
        "[h] = x",
        "[x[0], ...h] = x",
        "({ h } = x)",
        "({ y: { z: h } } = x)",
        "[[x.y] = [], h] = x",
        "if (x) {}\n[h] = x",
        "if (x) {} [h] = x",
        "yield [h] = x",
        "let y: string\n[h] = x",
        "for (h of x) {}",
        "for (h in x) {}",
        "for ([h] of x) {}",
        "for await (h of x) {}",
        "for ((h as any) in x) {}",
        "for (h as any of x) {}",
        "for (h as any in x) {}",
        "for (<any>h in x) {}",
        "for (<any>h of x) {}",
        "for (<any>h as any in x) {}",
        "for ([x[0], h] of x) {}",
        "for await (h as any of x) {}",
        "for await (const y of x) [h] = y",
        "for (const y of [h] = x) {}",
        "x = 1.\nh = x",
    ] {
        let b = format!(
            "import {{ a }} from './a';\nlet h\nexport const e = () => h\nexport async function* set(x) {{ a()\n{set}\n}}\n"
        );
        let found = moved(&b, &[]);
        assert_eq!(found["status"], "may_loop", "{set}: {found}");
        assert_eq!(found["through"], json!(["a.ts"]), "{set}");
        // Here the same code needs nothing.
        let found = moved(&b.replace("a()", "0"), &[("c.ts", "import './a';\n")]);
        let expected =
            json!({"name":"e","status":"no_loop_found","with":["h","set"],"with_count":2});
        assert_eq!(found, expected, "{set}");
    }
    // These read `h`, or change what it holds.
    for read in [
        "x = h",
        "h.x = x",
        "h[0] = x",
        "x[h] = x",
        "x.h = x",
        "(h as any).x = x",
        "++h.x",
        "h == x",
        "h === x",
        "h != x",
        "h >= x",
        "h <= x",
        "x++\nh(x)",
        "x = h\n++x",
        "for (x of h) {}",
        "for (const y in h) {}",
        "for (; h in x; ) {}",
        "if (h in x) {}",
    ] {
        let b = format!(
            "import {{ a }} from './a';\nlet h\nexport const e = () => h\nexport function get(x) {{ a()\n{read}\n}}\n"
        );
        let expected = json!({"name":"e","status":"no_loop_found","with":["h"],"with_count":1});
        assert_eq!(moved(&b, &[]), expected, "{read}");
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
        "import { other as o } from './b';\nexport const e = () => o();",
        "export function e(x) { return import(x); }\nexport namespace e { export const y = 1; }",
        "export const e = (name) => import(name);",
        "export const e = () => import.meta.glob('./*.ts');",
        "export const e = () => require.context('./');",
        "const load = require;\nexport const e = () => load('./a');",
        "export const e = () => module.require('./a');",
        "const load = createRequire(import.meta.url);\nexport const e = () => load('./a');",
        "export const e = () => \\u{61}();",
        "if (globalThis.x) { var h = () => 1; }\nexport const e = () => h();",
        // Packages of this project that could not be linked.
        "import { x } from 'events/bus';\nexport const e = () => x();",
        "import { x } from 'aliased/x';\nexport const e = () => x();",
        "import { x } from 'folder';\nexport const e = () => x();",
        "import { x } from '@acme/copied';\nexport const e = () => x();",
        "import { x } from '@acme/kit';\nexport const e = () => x();",
        // The next module has such an import.
        "import { d } from './d';\nexport const e = () => d();",
        // Read as one statement with the line before.
        "const y = async\nconst h = () => 1\nexport const e = () => h()",
        "const y = async\nclass H { run = 1 }\nexport const e = () => new H()",
        // Code in a text can set any variable.
        "let h = 0;\nexport const set = (x) => eval(x);\nexport const e = () => h;",
        // Code read as one statement with a type or an import sets the variable.
        "let h\ninterface T {} { h = 1 }\nexport const e = () => h",
        "let h\nimport './c.css'\n-(h = 1)\nexport const e = () => h",
        // Declared somewhere else, or not found at all.
        "export * from './c';",
        "module.exports.e = a;",
        // Nothing certain can be said of these files.
        "export async function e() { await /\"/.test('x'); a(); await /\"/.test('x'); }",
        "export const e = (x) => x / \"/\".length + a() + \"/\".length;",
        "export const e = (x) => x of /[//]/.test(a());",
        "export function* e() { yield <p>it's {a()} it's</p>; }",
        "export const e = () => 1;\nconst x = it's a() it's;",
        "export const e = async (x) => { await /[/*]/.test(x); a(); // */ ]\n};",
        "export const e = (x) => x as Array<T> / a() / 2;",
        "export const e = () => 1;\nconst x = 'open;\n// '",
        "export const e = () => 1;\nconst x = (1;",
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
        "import { 'any text' as b } from './b';",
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
    // Exported again at once.
    let files = [
        (
            "a.ts",
            "export { type T, f } from './b';\nexport { type U } from './b';\n",
        ),
        ("b.ts", b),
        ("tsconfig.json", "{}"),
    ];
    let link = cut(&files, "a.ts", "b.ts");
    let expected = json!([
        {"name":"f","status":"no_loop_found"},
        {"name":"T","status":"type_only"},
        {"name":"U","status":"type_only"},
    ]);
    assert_eq!(
        (&link["elements"], &link["unnamed"]),
        (&expected, &json!(0))
    );
    // The same name taken twice, as a type and as a value.
    let files = [
        (
            "a.ts",
            "import { type f as F, f as g, f as h, type f as G } from './b';\n",
        ),
        ("b.ts", b),
    ];
    let link = cut(&files, "a.ts", "b.ts");
    assert_eq!(
        link["elements"],
        json!([{"name":"f","status":"no_loop_found"}])
    );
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

#[test]
fn the_new_place_decides() {
    let files = [
        (
            "a.ts",
            "import { e, f } from './b';\nexport const a = () => e(f);\n",
        ),
        (
            "b.ts",
            "import { a } from './a';\nimport { c } from './c';\nexport const e = () => a();\nexport const f = () => c();\n",
        ),
        (
            "c.ts",
            "import { a } from './a';\nexport const c = () => a();\n",
        ),
    ];
    let raw = arch_capture::capture(project(&files).path()).unwrap();
    let names = |change: fn(&mut Action)| {
        let report = plan_step(&raw, "a.ts", "b.ts", change);
        let link = &report["recommendations"]["options"][0]["steps"][0]["crossing"][0];
        let list = link["elements"].as_array().unwrap().clone();
        let show = |e: &Value| format!("{} {}", e["name"], e["status"]).replace('"', "");
        list.iter().map(show).collect::<Vec<_>>()
    };
    assert_eq!(names(|_| ()), ["e may_loop", "f may_loop"]);
    // Moved next to the code that uses them, `e` finds `a` there.
    let beside = |a: &mut Action| {
        a.kind = "move_symbol".into();
        a.create.clear();
        a.add_edges.clear();
    };
    assert_eq!(names(beside), ["f may_loop", "e no_loop_found"]);
    // Two new modules: nothing says which one receives a name.
    let two = |a: &mut Action| {
        a.files.push("other.ts".into());
        a.create.insert("other".into(), "other.ts".into());
    };
    assert_eq!(names(two), ["e unknown", "f unknown"]);
    // No new module, but another link: the place is not known either.
    let elsewhere = |a: &mut Action| {
        a.kind = "move_symbol".into();
        a.create.clear();
        a.add_edges = vec![(a.remove_edges[0].1.clone(), a.remove_edges[0].1.clone())];
    };
    assert_eq!(names(elsewhere), ["e unknown", "f unknown"]);
}

#[test]
fn long_lists_are_shortened_and_say_so() {
    let many = |n: usize, f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<String>();
    let hub = many(10, &|i| format!("export const n{i} = 1;\n"))
        + &many(15, &|i| format!("const h{i:02} = 1;\n"))
        + "export const e = () => ["
        + &many(15, &|i| format!("h{i:02},"))
        + "];\n"
        + &many(8, &|i| format!("import './c{i}';\n"));
    let names = many(10, &|i| format!("n{i}, "));
    let mut files = vec![("hub.ts".to_owned(), hub)];
    for i in 0..8 {
        let text = format!("import {{ {names} e }} from './hub';\n");
        files.push((format!("c{i}.ts"), text));
    }
    let list: Vec<_> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = project(&list);
    let raw = arch_capture::capture(dir.path()).unwrap();
    let id = |file: &str| {
        raw["graph"]["fileModules"][file]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let clients: Vec<_> = (0..8).map(|i| id(&format!("c{i}.ts"))).collect();
    let mut links: Vec<_> = clients.iter().map(|c| json!([c, "shared"])).collect();
    links.push(json!([id("hub.ts"), "shared"]));
    let mut touched: Vec<_> = files.iter().map(|(name, _)| name.clone()).collect();
    touched.push("shared.ts".into());
    let catalog = json!({"discover":false,"actions":[{
        "id":"cut","kind":"split_module","subject":id("hub.ts"),"targets":["shared"],
        "files":touched,"create":{"shared":"shared.ts"},
        "remove_edges":clients.iter().map(|c| json!([c, id("hub.ts")])).collect::<Vec<_>>(),
        "add_edges":links}]});
    let out = tempdir().unwrap();
    fs::write(out.path().join("catalog.json"), catalog.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(out.path())
        .args([
            "optimize",
            "--catalog",
            "catalog.json",
            "--state",
            "state",
            "--out",
            "report",
        ])
        .arg("--root")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let read = |name: &str| fs::read_to_string(out.path().join("report").join(name)).unwrap();
    let report: Value = serde_json::from_str(&read("decision.json")).unwrap();
    let found = &report["recommendations"]["options"][0]["steps"][0]["crossing"];
    assert!(found.is_array(), "{report}");
    let shown = |i: usize| found[i]["elements"].as_array().unwrap().len();
    assert_eq!([shown(0), shown(3), shown(4)], [11, 7, 0]);
    assert_eq!(found[4]["count"], 11);
    let e = &found[0]["elements"][0];
    assert_eq!((&e["name"], &e["with_count"]), (&json!("e"), &json!(15)));
    assert_eq!(e["with"].as_array().unwrap().len(), 12);
    let text = read("recommendations.md");
    for expected in [
        "`h11` et 3 autres déclarations du même fichier.",
        "Éléments de <code>hub.ts</code> non détaillés ici · 4.",
        "Éléments de <code>hub.ts</code> non détaillés ici · 11.",
        "Autres liens à couper · 2.",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
}

#[test]
fn unread_settings_leave_a_doubt_on_packages() {
    let status = |settings: &str| {
        let b = "import './a';\nimport { x } from 'kit';\nexport const e = () => x();\n";
        let manifest = r#"{"dependencies":{"kit":"1"}}"#;
        let others = [("package.json", manifest), ("tsconfig.json", settings)];
        moved(b, &others)["status"].clone()
    };
    assert_eq!(status("{}"), "no_loop_found");
    assert_eq!(status("{ not json"), "unknown");
}

#[test]
fn a_merge_before_the_cut_is_taken_into_account() {
    let files = [
        (
            "a.ts",
            "import { e, f } from './b';\nexport const a = () => e(f);\n",
        ),
        (
            "b.ts",
            "import { a } from './a';\nimport { c } from './c';\nimport { g } from './g';\nexport const z = a;\nexport const e = () => c;\nexport const f = () => g;\n",
        ),
        ("c.ts", "export const c = 1;\n"),
        (
            "d.ts",
            "import { a } from './a';\nimport { x } from '@/x';\nexport const d = () => a(x);\n",
        ),
        ("g.ts", "export const g = 1;\n"),
        ("main.ts", "import './a';\nimport './d';\n"),
    ];
    let raw = arch_capture::capture(project(&files).path()).unwrap();
    let id = |file: &str| {
        raw["graph"]["fileModules"][file]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let [a, b, c, d, g] = ["a.ts", "b.ts", "c.ts", "d.ts", "g.ts"].map(id);
    // Merge one module into another, then cut a -> b.
    let status = |merged: (&str, &str), extra: Vec<(String, String)>| {
        let (from, into) = merged;
        let mut config = Config::load(None, None, None).unwrap();
        config.cat.discover = false;
        let edges = raw["graph"]["edges"].as_array().unwrap();
        let pair = |e: &Value| {
            (
                e["from"].as_str().unwrap().to_owned(),
                e["to"].as_str().unwrap().to_owned(),
            )
        };
        config.cat.actions = vec![
            Action {
                id: "merge".into(),
                kind: "merge_modules".into(),
                subject: from.into(),
                targets: vec![into.into()],
                files: files.iter().map(|f| f.0.to_owned()).collect(),
                remove_edges: edges
                    .iter()
                    .map(pair)
                    .filter(|(x, y)| x == from || y == from)
                    .collect(),
                add_edges: extra,
                retire: vec![from.into()],
                ..Default::default()
            },
            Action {
                id: "cut".into(),
                kind: "introduce_port".into(),
                subject: b.clone(),
                targets: vec![a.clone(), b.clone()],
                files: vec!["a.ts".into(), "b.ts".into(), "port.ts".into()],
                create: [("port".to_owned(), "port.ts".to_owned())].into(),
                remove_edges: vec![(a.clone(), b.clone())],
                add_edges: vec![(a.clone(), "port".into()), (b.clone(), "port".into())],
                requires: vec!["merge".into()],
                ..Default::default()
            },
        ];
        let report = plan::compute(&config, &raw, 10, "maintenance", 50, true).unwrap();
        let options = report["recommendations"]["options"].as_array().unwrap();
        let both = options
            .iter()
            .find(|o| o["steps"].as_array().unwrap().len() == 2);
        both.unwrap_or_else(|| panic!("{report}"))["steps"][1]["crossing"][0].clone()
    };
    // What `e` needs is now in a module that leads back.
    let link = status((&c, &d), vec![(b.clone(), d.clone())]);
    assert_eq!(
        link["elements"],
        json!([
            {"name":"e","status":"may_loop","through":["d.ts"]},
            {"name":"f","status":"no_loop_found"},
        ])
    );
    // The names of the merged file are not those that the facts give.
    let link = status((&g, &b), vec![]);
    assert_eq!((&link["known"], &link["count"]), (&json!(false), &json!(0)));
}
