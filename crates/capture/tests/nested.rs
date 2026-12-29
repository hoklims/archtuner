//! Cargo projects in the folders of a repository that has no manifest at its root.
use arch_capture::{capture, capture_with_excludes, portable, CaptureCache};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const MANIFEST: &str = "[package]\nname='engine'\nversion='1.0.0'\nedition='2021'\n";
const PAGE: (&str, &str) = ("web/page.ts", "import './part';\n");
const PART: (&str, &str) = ("web/part.ts", "export const part = 1;\n");
/// The portable profile does not see the link from `a` to `b`, a path without `use`.
const RUST: [(&str, &str); 4] = [
    ("Cargo.toml", MANIFEST),
    ("src/lib.rs", "pub mod a;\npub mod b;\n"),
    ("src/a.rs", "pub struct A;\npub fn run(_: crate::b::B) {}\n"),
    ("src/b.rs", "use crate::a::A;\npub struct B(pub A);\n"),
];

struct Tree(PathBuf);

impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = format!("arch-nested-test-{}-{n}", std::process::id());
        let tree = Self(std::env::temp_dir().join(name));
        fs::create_dir(&tree.0).unwrap();
        for (file, text) in files {
            tree.put(file, text);
        }
        tree
    }
    fn put(&self, file: &str, text: &str) {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    fn read(&self) -> Value {
        capture(&self.0).unwrap()
    }
    fn without(&self, excludes: &[&str]) -> Value {
        let excludes: Vec<_> = excludes.iter().map(|p| (*p).to_owned()).collect();
        capture_with_excludes(&self.0, &excludes).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// These files in a folder.
fn inside<'a>(folder: &str, files: &[(&str, &'a str)]) -> Vec<(String, &'a str)> {
    let files = files.iter();
    files
        .map(|(f, text)| (format!("{folder}/{f}"), *text))
        .collect()
}

fn mixed(folder: &str, rust: &[(&str, &str)]) -> Tree {
    let tree = Tree::new(&[PAGE, PART]);
    for (file, text) in inside(folder, rust) {
        tree.put(&file, text);
    }
    tree
}

fn files(v: &Value) -> Vec<&str> {
    let files = v["graph"]["fileModules"].as_object().unwrap();
    files.keys().map(String::as_str).collect()
}

/// Links by files, with what they are made of.
fn links(v: &Value) -> BTreeMap<(String, String), Value> {
    let list = v["graph"]["edges"].as_array().unwrap().iter();
    list.map(|e| {
        let site = &e["evidence"][0];
        let end = |key: &str| site[key].as_str().unwrap().to_owned();
        (
            (end("file"), end("to")),
            json!([e["kinds"], e["weight"], site["line"]]),
        )
    })
    .collect()
}

#[test]
fn rust_in_a_folder_has_the_links_of_a_project_at_the_root() {
    let alone = Tree::new(&RUST).read();
    let tree = mixed("engine", &RUST);
    let v = tree.read();
    assert_eq!(v["coverage"]["profile"], "portable-static-v1");
    assert_eq!(
        files(&v),
        [
            "engine/src/a.rs",
            "engine/src/b.rs",
            "engine/src/lib.rs",
            "web/page.ts",
            "web/part.ts"
        ]
    );
    let prefixed = |(a, b): (String, String)| (format!("engine/{a}"), format!("engine/{b}"));
    let mut expected: BTreeMap<_, _> = links(&alone)
        .into_iter()
        .map(|(ends, link)| (prefixed(ends), link))
        .collect();
    assert_eq!(expected.len(), 2);
    let page = ("web/page.ts".to_owned(), "web/part.ts".to_owned());
    expected.insert(page, json!([{"import":1}, 1, 1]));
    assert_eq!(links(&v), expected);
    let rust = &v["coverage"]["rust"];
    assert_eq!(rust["roots"], json!(["engine"]));
    assert_eq!(rust["modules"], 3);
    assert_eq!(rust["unread"], json!([]));
    assert_eq!(rust["imports_complete"], true);
    assert_eq!(
        v["coverage"]["files_by_language"],
        json!({"rust":3,"typescript":2})
    );
    assert_eq!(v["coverage"]["observed_import_edges"], 3);
    // One is a path, not an import.
    assert_eq!(v["coverage"]["observed_imports"], 2);
    // Asking for the portable profile keeps it for everything.
    let lexical = portable::capture(&tree.0).unwrap();
    assert!(lexical["coverage"]["rust"].is_null());
    let missed = ("engine/src/a.rs".to_owned(), "engine/src/b.rs".to_owned());
    assert!(!links(&lexical).contains_key(&missed));
    assert_eq!(files(&lexical), files(&v));
    assert_eq!(lexical["graph"]["fileModules"], v["graph"]["fileModules"]);
}

#[test]
fn a_repository_without_a_cargo_project_reads_as_before() {
    let tree = Tree::new(&[PAGE, PART, ("tool.rs", "mod other;\n"), ("other.rs", "")]);
    assert_eq!(tree.read(), portable::capture(&tree.0).unwrap());
}

#[test]
fn projects_side_by_side_can_use_each_other() {
    let user = "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nengine={path='../engine'}\n";
    let tree = mixed("engine", &RUST);
    tree.put("app/Cargo.toml", user);
    tree.put(
        "app/src/main.rs",
        "use engine::a::A;\nfn main() { let _ = A; }\n",
    );
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["app", "engine"]));
    let link = ("app/src/main.rs".to_owned(), "engine/src/a.rs".to_owned());
    assert!(links(&v).contains_key(&link));
    assert_eq!(v["coverage"]["rust"]["imports_complete"], true);
}

#[test]
fn a_workspace_is_one_project() {
    let tree = mixed("engine/crates/core", &RUST);
    tree.put("engine/Cargo.toml", "[workspace]\nmembers=['crates/*']\n");
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["engine"]));
    assert_eq!(v["coverage"]["rust"]["modules"], 3);
    assert_eq!(v["coverage"]["rust"]["unread"], json!([]));
}

#[test]
fn excluded_rust_leaves_no_trace() {
    let tree = mixed("engine", &RUST);
    let v = tree.without(&["engine/src/b.rs"]);
    assert_eq!(
        files(&v),
        [
            "engine/src/a.rs",
            "engine/src/lib.rs",
            "web/page.ts",
            "web/part.ts"
        ]
    );
    assert_eq!(links(&v).len(), 1);
    assert_eq!(v["coverage"]["observed_imports"], 1);
    assert!(!v.to_string().contains("engine/src/b.rs"), "{v:#}");
    let v = tree.without(&["engine"]);
    assert_eq!(files(&v), ["web/page.ts", "web/part.ts"]);
    assert!(!v.to_string().contains("engine"), "{v:#}");
}

#[test]
fn a_project_that_cannot_be_read_keeps_the_portable_profile() {
    let mut rust = RUST;
    rust[0].1 = "[package\n";
    let tree = mixed("engine", &rust);
    let v = tree.read();
    let coverage = &v["coverage"];
    assert_eq!(coverage["rust"]["roots"], json!([]));
    assert_eq!(coverage["rust"]["unread"][0]["folder"], "engine");
    let why = coverage["rust"]["unread"][0]["reason"].as_str().unwrap();
    assert!(why.contains("engine/Cargo.toml"), "{why}");
    let limits = coverage["limitations"].as_array().unwrap();
    assert!(limits.contains(&json!("cargo_project_not_read")));
    let lexical = portable::capture(&tree.0).unwrap();
    assert_eq!(v["graph"], lexical["graph"]);
    // The other projects are still read.
    for (file, text) in inside("other", &RUST) {
        tree.put(&file, text);
    }
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["other"]));
    let seen = ("other/src/a.rs".to_owned(), "other/src/b.rs".to_owned());
    assert!(links(&v).contains_key(&seen));
}

#[test]
fn manifests_of_tests_are_not_projects() {
    let tree = mixed("engine", &RUST);
    // Neither one that is broken on purpose, nor one apart from any project.
    tree.put("engine/tests/fixtures/bad/Cargo.toml", "[package\n");
    for (file, text) in inside("tests/fixtures/app", &RUST) {
        tree.put(&file, text);
    }
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["engine"]));
    assert_eq!(v["coverage"]["rust"]["unread"], json!([]));
    assert_eq!(v["coverage"]["rust"]["modules"], 3);
}

#[test]
fn rust_that_no_project_uses_is_left_out_only_there() {
    let tree = mixed("engine", &RUST);
    tree.put("engine/src/old.rs", "use crate::a::A;\n");
    tree.put("scripts/main.rs", "mod part;\n");
    tree.put("scripts/part.rs", "pub fn part() {}\n");
    // Only the beginning of its name is that of the project.
    tree.put("engine-old/main.rs", "mod part;\n");
    tree.put("engine-old/part.rs", "pub fn part() {}\n");
    let before = tree.read();
    assert!(!files(&before).contains(&"engine/src/old.rs"));
    assert_eq!(before["coverage"]["skipped_entries"], 1);
    let link = ("scripts/main.rs".to_owned(), "scripts/part.rs".to_owned());
    assert!(links(&before).contains_key(&link));
    let old = (
        "engine-old/main.rs".to_owned(),
        "engine-old/part.rs".to_owned(),
    );
    assert!(links(&before).contains_key(&old));
    // Its content still counts as an input.
    tree.put("engine/src/old.rs", "");
    assert_ne!(tree.read()["files"], before["files"]);
}

#[test]
fn a_file_too_large_to_read_leaves_the_imports_incomplete() {
    let tree = mixed("engine", &RUST);
    let large = format!("pub struct B;\n//{}\n", "x".repeat(4 * 1024 * 1024));
    tree.put("engine/src/b.rs", &large);
    let v = tree.read();
    let rust = &v["coverage"]["rust"];
    assert_eq!(rust["modules"], 2);
    assert_eq!(rust["imports_complete"], false);
    assert!(v["files"].get("engine/src/b.rs").is_none());
}

#[test]
fn a_folder_that_is_too_deep_does_not_prevent_a_report() {
    let tree = mixed("engine", &RUST);
    // The portable profile does not enter this folder.
    let deep = "d/".repeat(95);
    tree.put(&format!("engine/build/{deep}x.rs"), "");
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!([]));
    assert_eq!(v["coverage"]["rust"]["unread"][0]["folder"], "engine");
    assert_eq!(files(&v).len(), 5);
    let v = tree.without(&["engine/build"]);
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["engine"]));
}

#[test]
fn a_module_of_the_program_is_not_a_test_by_its_name() {
    let mut rust = RUST;
    rust[1].1 = "pub mod a;\npub mod b;\npub mod tests;\n";
    let tree = mixed("engine", &rust);
    tree.put("engine/src/tests.rs", "pub fn run() {}\n");
    tree.put("engine/tests/all.rs", "fn all() {}\n");
    let v = tree.read();
    assert!(files(&v).contains(&"engine/src/tests.rs"));
    assert_eq!(v["coverage"]["test_files"], json!(["engine/tests/all.rs"]));
    assert_eq!(v["graph"]["excluded"]["files"], 1);
}

#[test]
fn names_that_a_module_passes_on_lead_to_their_file() {
    let mut rust = RUST.to_vec();
    rust[1].1 =
        "pub mod a;\npub mod b;\npub use a::A as Short;\nuse b::B;\npub struct Own(pub B);\n";
    rust[2].1 = "use super::*;\npub struct A;\npub fn run(_: B, _: Own) {}\n";
    rust[3].1 =
        "\nuse crate::Short;\nuse crate::Own;\npub struct B(pub Short);\npub fn f(_: Own) {}\n";
    let tree = mixed("engine", &rust);
    let v = tree.read();
    assert_eq!(
        v["coverage"]["passed_names"],
        json!({
            "engine/src/a.rs":{"engine/src/b.rs":{"line":1,"through":"engine/src/lib.rs","sure":true}},
            "engine/src/b.rs":{"engine/src/a.rs":{"line":2,"through":"engine/src/lib.rs","sure":true}}
        })
    );
    let v = tree.without(&["engine/src/b.rs"]);
    assert_eq!(v["coverage"]["passed_names"], json!({}));
}

#[test]
fn unresolved_rust_is_all_listed_without_its_text() {
    let tree = mixed("engine", &RUST);
    let many: String = (0..1200)
        .map(|i| format!("use crate::a::Missing{i};\n"))
        .collect();
    // A call without a known target is only counted.
    tree.put(
        "engine/src/a.rs",
        "pub struct A;\npub fn run(x: &dyn std::fmt::Debug) { x.mystery() }\n",
    );
    tree.put(
        "engine/src/b.rs",
        &(many + "use crate::nowhere::*;\npub struct B;\n"),
    );
    let v = tree.read();
    let unresolved = &v["graph"]["unresolved"];
    assert_eq!(unresolved["truncated"], false);
    assert_eq!(v["coverage"]["rust"]["unresolved_truncated"], false);
    let items = unresolved["items"].as_array().unwrap();
    assert_eq!(items.len(), 1201);
    assert_eq!(v["coverage"]["unresolved_imports"], 1201);
    let wild: Vec<_> = items.iter().filter(|i| i["wildcard"] == true).collect();
    assert_eq!(wild.len(), 1);
    assert_eq!(wild[0]["line"], 1201);
    assert!(!v.to_string().contains("Missing7"));
    assert_eq!(v["coverage"]["rust"]["unresolved_method_calls"], 1);
    assert!(!v.to_string().contains("mystery"));
}

#[test]
fn a_list_of_unresolved_rust_has_a_limit() {
    let tree = mixed("engine", &RUST);
    let many: String = (0..20_010)
        .map(|i| format!("use crate::a::Missing{i};\n"))
        .collect();
    tree.put("engine/src/b.rs", &many);
    let v = tree.read();
    let unresolved = &v["graph"]["unresolved"];
    assert_eq!(unresolved["truncated"], true);
    assert_eq!(v["coverage"]["rust"]["unresolved_truncated"], true);
    assert_eq!(unresolved["items"].as_array().unwrap().len(), 20_000);
    // They are all counted: these, and the use of `B` by the other file.
    let paths = v["coverage"]["rust"]["unresolved_paths"].as_u64().unwrap();
    assert_eq!(v["coverage"]["rust"]["unresolved_imports"], 20_010);
    assert_eq!(v["coverage"]["unresolved_imports"], 20_010);
    assert_eq!(paths, 1);
}

#[test]
fn each_module_names_the_file_that_holds_it() {
    let tree = mixed(
        "engine",
        &[
            ("Cargo.toml", MANIFEST),
            ("src/lib.rs", "pub mod a;\nmod inline { pub mod deep; }\n"),
            (
                "src/a/mod.rs",
                "mod part;\n#[path = \"../aside.rs\"]\nmod other;\n",
            ),
            ("src/a/part.rs", "mod leaf;\n"),
            ("src/a/part/leaf.rs", ""),
            ("src/aside.rs", ""),
            ("src/inline/deep.rs", ""),
        ],
    );
    let holders = |v: &Value| v["coverage"]["module_holders"].clone();
    assert_eq!(
        holders(&tree.read()),
        json!({
            "engine/src/a/mod.rs":"engine/src/lib.rs",
            "engine/src/a/part.rs":"engine/src/a/mod.rs",
            "engine/src/a/part/leaf.rs":"engine/src/a/part.rs",
            "engine/src/aside.rs":"engine/src/a/mod.rs",
            "engine/src/inline/deep.rs":"engine/src/lib.rs"
        })
    );
    // One that is excluded gives way to the one above.
    let v = tree.without(&["engine/src/a/part.rs"]);
    let leaf = &holders(&v)["engine/src/a/part/leaf.rs"];
    assert_eq!(leaf, "engine/src/a/mod.rs");
}

#[test]
fn generated_rust_is_known_as_such() {
    let mut rust = RUST;
    rust[3].1 = "// @generated by a tool\npub struct B;\n";
    let v = mixed("engine", &rust).read();
    assert_eq!(v["coverage"]["generated_files"], json!(["engine/src/b.rs"]));
}

#[test]
fn the_manifests_count_only_for_what_they_say_of_the_links() {
    let tree = mixed("engine", &RUST);
    let known = |tree: &Tree| tree.read()["coverage"]["rust"]["manifests"].clone();
    let before = known(&tree);
    tree.put("engine/Cargo.toml", &MANIFEST.replace("1.0.0", "2.0.0"));
    assert_eq!(known(&tree), before);
    tree.put(
        "engine/Cargo.toml",
        &format!("{MANIFEST}[dependencies]\nserde='1'\n"),
    );
    assert_ne!(known(&tree), before);
}

#[test]
fn a_cache_gives_the_same_report_as_a_first_reading() {
    let tree = mixed("engine", &RUST);
    let mut cache = CaptureCache::default();
    let first = cache.capture(&tree.0).unwrap();
    assert_eq!((cache.parsed_files, cache.reused_files), (3, 0));
    assert_eq!(first, tree.read());
    tree.put("engine/src/a.rs", "pub struct A;\n");
    let second = cache.capture(&tree.0).unwrap();
    assert_eq!((cache.parsed_files, cache.reused_files), (1, 2));
    assert_eq!(second, tree.read());
    assert_eq!(links(&second).len(), 2);
}

#[test]
#[cfg(unix)]
fn links_inside_a_project_are_skipped() {
    let tree = mixed("engine", &RUST);
    std::os::unix::fs::symlink("b.rs", tree.0.join("engine/src/c.rs")).unwrap();
    let v = tree.read();
    assert_eq!(v["coverage"]["rust"]["roots"], json!(["engine"]));
    assert_eq!(v["coverage"]["rust"]["modules"], 3);
}
