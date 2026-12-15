use arch_capture::{capture, CaptureCache};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Repo(PathBuf);

impl Repo {
    fn new(rs: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arch-capture-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let r = Self(dir);
        r.put(
            "Cargo.toml",
            "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n",
        );
        r.put("src/lib.rs", rs);
        r
    }
    fn put(&self, file: &str, body: &str) {
        let f = self.0.join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, body).unwrap()
    }
    fn read(&self) -> Value {
        capture(&self.0).unwrap()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("arch-capture-test-")
        {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }
}

fn edge<'a>(v: &'a Value, a: &str, b: &str) -> &'a Value {
    v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["from"] == a && e["to"] == b)
        .unwrap()
}

fn degree_check(v: &Value) {
    let edges = v["graph"]["edges"].as_array().unwrap();
    for m in v["graph"]["modules"].as_array().unwrap() {
        let i = edges.iter().filter(|e| e["to"] == m["id"]).count();
        let o = edges.iter().filter(|e| e["from"] == m["id"]).count();
        assert_eq!(m["fanIn"], i);
        assert_eq!(m["fanOut"], o);
        if i + o == 0 {
            assert!(m["instability"].is_null())
        } else {
            assert!(
                (m["instability"].as_f64().unwrap() - (o as f64 / (i + o) as f64)).abs() < 1e-12
            )
        }
    }
}

#[test]
fn absolute_and_relative_imports() {
    let r = Repo::new("pub mod cart; pub mod discount; pub mod solo;");
    r.put(
        "src/cart.rs",
        "use crate::discount::{self as d, amount as f};\npub fn quote()->u32 { d::amount() + f() }",
    );
    r.put("src/discount.rs", "pub fn amount()->u32 { 3 }");
    r.put("src/solo.rs", "pub fn unrelated() {}");
    let v = r.read();
    assert_eq!(v["graph"]["fileModules"]["src/cart.rs"], "cart");
    assert_eq!(
        v["coverage"]["complete"], true,
        "{}",
        v["graph"]["unresolved"]
    );
    let e = edge(&v, "cart", "discount");
    assert_eq!(e["kinds"]["import"], 2);
    assert_eq!(e["kinds"]["path"], 1);
    assert_eq!(e["evidence"][0]["file"], "src/cart.rs");
    assert_eq!(e["evidence"][0]["line"], 1);
    assert_eq!(e["evidence"][0]["to"], "src/discount.rs");
    degree_check(&v)
}

#[test]
fn nested_modules_self_super_and_path() {
    let r = Repo::new("mod checkout; #[path=\"rates/sale.rs\"] mod discount;");
    r.put("src/checkout/mod.rs", "mod cart; use self::cart::price;");
    r.put(
        "src/checkout/cart.rs",
        "use super::super::discount::amount;\npub fn price()->u8 { amount() }",
    );
    r.put("src/rates/sale.rs", "pub fn amount()->u8 { 1 }");
    let v = r.read();
    edge(&v, "checkout__mod", "checkout__cart");
    edge(&v, "checkout__cart", "rates__sale");
    assert_eq!(v["coverage"]["imports_complete"], true)
}

#[test]
fn multi_crate_workspace_dependency_rename() {
    let r = Repo::new("use price::tax::compute;");
    r.put("Cargo.toml","[workspace]\nmembers=['crates/pricing']\n[workspace.dependencies]\nprice={package='pricing',path='crates/pricing'}\n[package]\nname='shop'\nversion='1.0.0'\n[dependencies]\nprice.workspace=true\n[dev-dependencies]\nonly_test='1'\n");
    r.put(
        "crates/pricing/Cargo.toml",
        "[package]\nname='pricing'\nversion='1.0.0'\n[lib]\nname='tax_lib'\n",
    );
    r.put("crates/pricing/src/lib.rs", "pub mod tax;");
    r.put("crates/pricing/src/tax.rs", "pub fn compute(){}");
    let v = r.read();
    edge(&v, "lib", "crates__pricing__tax");
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(
        v["coverage"]["packages"][0]["dev_dependencies"][0],
        "only_test"
    );
    assert_eq!(v["coverage"]["packages"].as_array().unwrap().len(), 2)
}

#[test]
fn unknown_features_wildcards_and_syntax_errors() {
    let r=Repo::new("mod dep; use crate::dep::*; #[cfg(platform_custom)] mod os; #[cfg(feature=\"other\")] mod hidden;");
    r.put("src/dep.rs", "pub ???");
    r.put("src/hidden.rs", "pub fn b(){}");
    let v = r.read();
    assert_eq!(v["coverage"]["syntax_complete"], false);
    assert_eq!(v["coverage"]["complete"], false);
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["coverage"]["inactive_regions"], 1);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
    assert!(v["graph"]["unresolved"]["items"].as_array().unwrap().len() >= 3)
}

#[test]
fn tests_are_hashed_and_excluded() {
    let r = Repo::new("mod model; #[cfg(test)] mod tests { use crate::model::Quote; }");
    r.put("src/model.rs", "pub struct Quote;");
    r.put("tests/integration.rs", "use app::model::Quote;");
    r.put(".env", "omitted");
    r.put("build.rs", "compile_error!(\"must never run\");");
    let v = r.read();
    assert_eq!(v["coverage"]["test_regions"].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"]["test_files"][0], "tests/integration.rs");
    assert!(v["files"]["tests/integration.rs"].is_string());
    assert!(v["files"][".env"].is_null());
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
    assert_eq!(v["graph"]["excluded"]["files"], 2);
    assert!(!v.to_string().contains("must never run"))
}

#[test]
fn cache_matches_full_and_public_signatures_track_contracts() {
    let r = Repo::new("pub mod api; use crate::api::sum;");
    r.put("src/api.rs", "pub fn sum(x:u8)->u8 { x }");
    let mut c = CaptureCache::default();
    let before = c.capture(&r.0).unwrap();
    assert_eq!(c.parsed_files, 2);
    assert_eq!(c.capture(&r.0).unwrap(), before);
    assert_eq!(c.reused_files, 2);
    r.put("src/api.rs", "pub fn sum(x:u8)->u8 { x+1 }");
    let after = c.capture(&r.0).unwrap();
    assert_eq!(c.reused_files, 1);
    assert_eq!(after, r.read());
    assert_eq!(before["public_api"], after["public_api"]);
    assert_ne!(before["files"], after["files"]);
    r.put("src/api.rs", "pub fn renamed(x:u16)->u16 {x}");
    let changed = c.capture(&r.0).unwrap();
    assert_ne!(changed["public_api"], before["public_api"]);
    assert_eq!(changed["coverage"]["imports_complete"], false);
    assert_eq!(changed, r.read());
    assert!(changed["graph"]["edges"].as_array().unwrap().is_empty())
}

#[test]
fn cache_invalidates_feature_changes() {
    let r = Repo::new("#[cfg(feature=\"sale\")] mod price;");
    r.put("src/price.rs", "pub struct Price;");
    let mut c = CaptureCache::default();
    assert_eq!(c.capture(&r.0).unwrap()["coverage"]["production_files"], 1);
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\n[features]\ndefault=['sale']\nsale=[]\n",
    );
    let changed = c.capture(&r.0).unwrap();
    assert_eq!(changed["coverage"]["production_files"], 2);
    assert_eq!(c.parsed_files, 2);
    assert_eq!(changed, r.read())
}

#[test]
fn samples_are_bounded_but_weights_are_exact() {
    let r=Repo::new("mod x; pub fn run() { crate::x::f(); crate::x::f(); crate::x::f(); crate::x::f(); crate::x::f(); crate::x::f(); }");
    r.put("src/x.rs", "pub fn f(){}");
    let v = r.read();
    let e = edge(&v, "lib", "x");
    assert_eq!(e["weight"], 6);
    assert_eq!(e["evidence"].as_array().unwrap().len(), 5)
}

#[test]
fn reexports_reach_a_fixed_point_in_both_file_orders() {
    for (first, last) in [("after", "zulu"), ("zulu", "after")] {
        let r = Repo::new(&format!(
            "mod {first}; mod {last}; mod origin;\npub use crate::{first}::Facade;"
        ));
        r.put(
            &format!("src/{first}.rs"),
            &format!("pub use crate::{last}::Alias as Facade;"),
        );
        r.put(
            &format!("src/{last}.rs"),
            "pub use crate::origin::Item as Alias;",
        );
        r.put("src/origin.rs", "pub struct Item;");
        let v = r.read();
        assert_eq!(
            v["coverage"]["imports_complete"], true,
            "{}",
            v["graph"]["unresolved"]
        );
        assert_eq!(v["coverage"]["confirmed_imports"], 3);
        assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 3);
        assert_eq!(edge(&v, "lib", first)["evidence"][0]["line"], 2);
        assert_eq!(edge(&v, first, last)["weight"], 1);
        assert_eq!(edge(&v, last, "origin")["weight"], 1);
    }
}

#[test]
fn missing_and_circular_reexports_never_create_evidence() {
    for body in [
        "pub use crate::a::Missing;",
        "pub use crate::origin::Missing;",
        "pub use crate::b::Missing;",
    ] {
        let r = Repo::new("mod a; mod b; mod origin; pub use crate::a::Missing;");
        r.put("src/a.rs", "pub use crate::b::Missing;");
        r.put("src/b.rs", body);
        r.put("src/origin.rs", "pub struct Other;");
        let v = r.read();
        assert_eq!(v["coverage"]["imports_complete"], false);
        assert_eq!(v["coverage"]["unresolved_imports"], 3);
        assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
    }
}

#[test]
fn private_alias_cannot_be_reexported_from_a_sibling() {
    let r = Repo::new("mod a; mod b; mod origin;");
    r.put("src/a.rs", "pub use crate::b::Hidden;");
    r.put("src/b.rs", "use crate::origin::Hidden;");
    r.put("src/origin.rs", "pub struct Hidden;");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    edge(&v, "b", "origin");
}

#[test]
#[ignore = "Set ARCH_CAPTURE_SEMVER to a local semver-1.0.28 checkout"]
fn semver_real_import_cycle() {
    let root = std::env::var("ARCH_CAPTURE_SEMVER").unwrap();
    let v = capture(Path::new(&root)).unwrap();
    for (a, b) in [("parse", "error"), ("error", "parse")] {
        let e = edge(&v, a, b);
        assert_eq!(e["evidence"][0]["line"], 1);
        assert_eq!(e["evidence"][0]["to"], format!("src/{b}.rs"));
        println!("{} -> {}, {}", a, b, e["kinds"]);
    }
    degree_check(&v);
    println!(
        "modules={} edges={} coverage={} ",
        v["graph"]["modules"].as_array().unwrap().len(),
        v["graph"]["edges"].as_array().unwrap().len(),
        v["coverage"]
    );
    assert_eq!(v["coverage"]["syntax_complete"], true);
    assert_eq!(v["coverage"]["semantic_complete"], false);
    assert_eq!(v["coverage"]["imports_complete"], true);
    if let Ok(path) = std::env::var("ARCH_CAPTURE_CANDIDATE") {
        let c = capture(Path::new(&path)).unwrap();
        degree_check(&c);
        println!(
            "candidate edges={} coverage={}",
            c["graph"]["edges"].as_array().unwrap().len(),
            c["coverage"]
        );
        assert_eq!(c["coverage"]["imports_complete"], true);
        assert_eq!(edge(&c, "lib", "parse")["evidence"][0]["line"], 106);
        assert_eq!(edge(&c, "parse", "error")["kinds"]["import"], 3);
        assert_eq!(
            v["coverage"]["confirmed_import_edges"].as_u64().unwrap(),
            c["coverage"]["confirmed_import_edges"].as_u64().unwrap() + 1
        );
    }
}
