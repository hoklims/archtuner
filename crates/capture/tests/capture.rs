use arch_capture::{capture, CaptureCache};
use serde_json::{json, Value};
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
fn generic_impl_must_be_uniform_before_it_can_resolve_a_concrete_receiver() {
    let r = Repo::new(
        "struct Boxed<T>(T); impl<T> Boxed<T> {fn read(&self){}}
        fn f(x:&Boxed<u8>){x.read();}",
    );
    assert_eq!(r.read()["coverage"]["resolved_method_calls"], 1);
    for selector in [
        "impl<T:Send> Boxed<T>",
        "impl<T> Boxed<T> where T:Send",
        "impl<T> Boxed<Vec<T>>",
        "impl Boxed<String>",
    ] {
        r.put("src/lib.rs",&format!("struct Boxed<T>(T); {selector} {{fn read(&self){{}}}} fn f(x:&Boxed<u8>){{x.read();}}"));
        assert_eq!(
            r.read()["coverage"]["unresolved_method_calls"],
            1,
            "{selector}"
        );
    }
}

#[test]
fn factory_and_method_can_live_in_distinct_files_after_extraction() {
    let r = Repo::new("mod model; mod factory; mod methods; mod client;");
    r.put("src/model.rs", "pub struct Token;");
    r.put(
        "src/factory.rs",
        "use crate::model::Token; impl Token {pub fn make()->Self{Token}}",
    );
    r.put(
        "src/methods.rs",
        "impl crate::model::Token {pub fn read(&self){}}",
    );
    r.put(
        "src/client.rs",
        "use crate::model::Token as T;\nfn f(){let value=T::make();\nvalue.read();}",
    );
    let mut cache = CaptureCache::default();
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "factory")["kinds"]["factory"], 1);
    assert_eq!(edge(&v, "client", "factory")["evidence"][0]["line"], 2);
    assert_eq!(edge(&v, "client", "methods")["evidence"][0]["line"], 3);
    for bad in [
        "fn make()->Self{Token}",
        "pub fn make(_:u8)->Self{Token}",
        "pub fn make()->u8{0}",
        "pub async fn make()->Self{Token}",
    ] {
        r.put(
            "src/factory.rs",
            &format!("use crate::model::Token; impl Token {{{bad}}}"),
        );
        let changed = cache.capture(&r.0).unwrap();
        assert_eq!(changed, r.read());
        assert_eq!(changed["coverage"]["unresolved_method_calls"], 1, "{bad}");
        assert!(!changed["graph"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["from"] == "client" && e["to"] == "methods"));
    }
}

#[test]
fn explicit_method_returns_propagate_across_chains_and_local_bindings() {
    let r = Repo::new("mod domain; mod source; mod consumer; mod client;");
    r.put(
        "src/domain.rs",
        "pub struct Rack(pub Gauge); pub struct Gauge;",
    );
    r.put(
        "src/source.rs",
        "use crate::domain::{Gauge as Meter,Rack}; impl Rack {
        pub fn first(&self)->&Meter{&self.0} pub fn again(&self)->&Self{self} }",
    );
    r.put(
        "src/consumer.rs",
        "impl crate::domain::Gauge {pub fn read(&self){}}",
    );
    r.put(
        "src/client.rs",
        "fn f(r:&crate::domain::Rack){\nlet x=r.again().first();\nx.read();\nr.first().read();}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 5);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 0);
    assert_eq!(edge(&v, "client", "source")["kinds"]["method"], 3);
    assert_eq!(edge(&v, "client", "consumer")["kinds"]["method"], 2);
    for ret in [
        "pub fn first(&self)->impl Future{todo!()}",
        "pub async fn first(&self)->Meter{todo!()}",
        "pub fn first<T>(&self)->T{todo!()}",
    ] {
        r.put(
            "src/source.rs",
            &format!("use crate::domain::{{Gauge as Meter,Rack}}; impl Rack {{{ret}}}"),
        );
        r.put(
            "src/client.rs",
            "fn f(r:&crate::domain::Rack){ r.first().read(); }",
        );
        let v = r.read();
        assert_eq!(v["coverage"]["unresolved_method_calls"], 1, "{ret}");
        assert!(!v["graph"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["from"] == "client" && e["to"] == "consumer"));
    }
}

#[test]
fn unique_from_str_specialization_requires_an_inferred_type_and_string_source() {
    let r = Repo::new("mod types; mod codec; mod provider; mod client;");
    r.put(
        "src/types.rs",
        "pub struct Boxed<T>(pub T); pub struct A; pub struct B;",
    );
    let codec = "use std::str::FromStr; use crate::types::{Boxed,A}; type Concrete=Boxed<A>;
        impl FromStr for Concrete{type Err=();fn from_str(_:&str)->Result<Self,()>{Ok(Boxed(A))}}";
    r.put("src/codec.rs", codec);
    r.put(
        "src/provider.rs",
        "use crate::types::{Boxed,A}; type Item=Boxed<A>; impl Item{pub fn score(&self){}}",
    );
    let src = "use crate::types::Boxed; const DATA:&str=\"yes\";
        fn f()->Result<(),()> {let item:Boxed<_>=DATA.parse()?;\nitem.score();Ok(())}";
    r.put("src/client.rs", src);
    let mut cache = CaptureCache::default();
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "provider")["evidence"][0]["line"], 3);
    for bad in [
        src.replace("DATA.parse()?", "unknown()?"),
        src.replace("DATA.parse()?", "other.parse()?"),
        src.replace("Boxed<_>", "Boxed<Unknown>"),
        src.replace("Boxed<_>", "Boxed<crate::types::B>"),
        src.replace("let item:", "let DATA=Fake; let item:"),
    ] {
        r.put("src/client.rs", &bad);
        assert_eq!(r.read()["coverage"]["resolved_method_calls"], 0, "{bad}");
    }
    r.put("src/client.rs", src);
    for bad in [codec.replace("use std::str::FromStr;","trait FromStr {}"),
        format!("{codec} impl FromStr for Boxed<crate::types::B>{{type Err=();fn from_str(_:&str)->Result<Self,()>{{todo!()}}}}"),
        codec.replace("impl FromStr", "#[cfg(unix)] impl FromStr")] {
        r.put("src/codec.rs",&bad);
        let v=cache.capture(&r.0).unwrap();
        assert_eq!(v,r.read());
        assert_eq!(v["coverage"]["resolved_method_calls"],0,"{bad}");
    }
}

#[test]
fn factory_calls_require_a_proven_self_return_and_arity() {
    let r = Repo::new("mod model; mod client;");
    r.put("src/model.rs","pub struct X; impl X { pub fn from_id(_:u8)->Self{X} pub fn read(&self){} pub fn new()->String{String::new()} }");
    r.put(
        "src/client.rs",
        "use crate::model::X as Item; fn main(){
        let x=Item::from_id(1); x.read();
        Item::from_id(2).read();
        Item::new().read();
        Item::from_id().read();
    }",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(edge(&v, "client", "model")["kinds"]["method"], 2);
}

#[test]
fn concrete_type_aliases_require_identical_resolved_parameters() {
    let r = Repo::new("mod domain; mod provider; mod client;");
    r.put(
        "src/domain.rs",
        "pub struct Wrap<T>(pub T); pub struct Item; pub struct Other;",
    );
    r.put("src/provider.rs","use crate::domain::{Wrap, Item}; type Chosen=Wrap<Item>; impl Chosen {pub fn read(&self){}}");
    r.put(
        "src/client.rs",
        "use crate::domain::{Wrap as W, Item as I, Other}; type Client=W<I>;
        fn f(x:&Client, y:&W<Other>){x.read();y.read();}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "provider")["weight"], 1);
    r.put("src/client.rs", "type A=B; type B=A; fn f(x:&A){x.read();}");
    assert_eq!(r.read()["coverage"]["resolved_method_calls"], 0);
}

#[test]
fn conditional_locals_remain_uncertain_without_hiding_imports() {
    let r = Repo::new(
        r#"fn f(x:&str) {
        #[cfg(target_endian="little")] let n=x.len();
        #[cfg(test)] let unused=crate::missing::value();
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["coverage"]["complete"], false);
    assert_eq!(v["coverage"]["unresolved_paths"], 0);
    assert!(v["coverage"]["limitations"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("nested_cfg")));
}

#[test]
fn inactive_methods_do_not_expose_calls_and_initializers_see_the_old_binding() {
    let r = Repo::new(
        "mod helper; struct X; impl X {
        #[cfg(test)]fn check(&self){assert!(crate::helper::check());}
        fn check(&self)->u8{1} }
        fn f(x:&X){let x=x.check();}",
    );
    r.put("src/helper.rs", "pub fn check()->bool{true}");
    let v = r.read();
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["macro_calls"], 0);
    assert_eq!(v["coverage"]["complete"], true);
}

#[test]
fn fields_keep_visibility_and_active_tuple_positions() {
    let r = Repo::new("mod domain; mod first; mod second; mod client;");
    r.put(
        "src/domain.rs",
        "pub struct A; pub struct B; pub struct C;
        pub struct Pack(#[cfg(test)]pub A, pub B, pub C); pub struct Hidden{inner:B}",
    );
    r.put(
        "src/first.rs",
        "impl crate::domain::B {pub fn read(&self){}}",
    );
    r.put(
        "src/second.rs",
        "impl crate::domain::C {pub fn read(&self){}}",
    );
    r.put(
        "src/client.rs",
        "use crate::domain::{Pack,Hidden}; fn run(p:&Pack,h:&Hidden){p.1.read();h.inner.read();}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "second")["kinds"]["method"], 1);
    assert!(!v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["from"] == "client" && e["to"] == "first"));
}

#[test]
fn mutable_dispatch_needs_compatible_receiver_evidence() {
    let r = Repo::new(
        "struct S; impl S { fn change(&mut self){} }
        fn f(a:&S,b:&mut S){ a.change(); b.change(); }",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    r.put(
        "src/lib.rs",
        "#[derive(Clone)] struct S; impl S {fn clone(&mut self)->u8{1}}
        fn f(s:S)->S {s.clone()}",
    );
    assert_eq!(r.read()["coverage"]["resolved_method_calls"], 0);
}

#[test]
fn shadowed_standard_names_do_not_trust_external_aliases() {
    let r = Repo::new(
        "extern crate custom as core; mod tools; fn f(){::core::assert!(crate::tools::read());}",
    );
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\ncustom='1'\n",
    );
    r.put("src/tools.rs", "pub fn read()->bool{true}");
    let v = r.read();
    assert_eq!(v["coverage"]["opaque_macro_calls"], 1);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
    r.put(
        "src/lib.rs",
        "mod tools; fn f(){::std::assert!(crate::tools::read());}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 1);
    assert_eq!(edge(&v, "lib", "tools")["weight"], 1);
    r.put("Cargo.toml","[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nstd={package='other',version='1'}\n");
    let v = r.read();
    assert_eq!(v["coverage"]["opaque_macro_calls"], 1);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
}

#[test]
fn inherent_methods_follow_the_impl_file_and_rebind_after_an_edit() {
    let r = Repo::new("mod domain; mod provider; mod client;");
    r.put("src/domain.rs", "pub struct Gauge;");
    r.put(
        "src/provider.rs",
        "use crate::domain::Gauge; impl Gauge{pub fn read(&self)->u8{1}}",
    );
    r.put(
        "src/client.rs",
        "use crate::domain::Gauge as Meter;\nfn f(x:&Meter){x.read(); x.read();}",
    );
    let mut cache = CaptureCache::default();
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(v["coverage"]["method_calls"], 2);
    assert_eq!(v["coverage"]["resolved_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 0);
    let e = edge(&v, "client", "provider");
    assert_eq!(e["kinds"]["method"], 2);
    assert_eq!(e["evidence"][0]["line"], 2);
    assert_eq!(e["evidence"][0]["contexts"], serde_json::json!(["method"]));
    r.put(
        "src/provider.rs",
        "use crate::domain::Gauge; impl Gauge{fn read(&self)->u8{1}}",
    );
    let changed = cache.capture(&r.0).unwrap();
    assert_eq!(changed, r.read());
    assert_eq!(changed["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(changed["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(
        changed["uncertainty"]["keys"][0].as_array().unwrap().len(),
        2
    );
}

#[test]
fn self_fields_constructors_and_shadowing_keep_occurrences_separate() {
    let r = Repo::new(
        "struct Inner(u8); impl Inner {fn read(&self)->u8{self.0}}
        struct Outer { item:Inner } impl Outer {
            fn take(&self)->u8 {self.item.read()} fn sum(&self)->u8{self.take()+self.take()}
        }
        fn run(other:&dyn Unknown) {let x=Inner(1); x.read(); {let x=other; x.read();} x.read();}
        trait Unknown{fn other(&self);}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["method_calls"], 6);
    assert_eq!(v["coverage"]["resolved_method_calls"], 5);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(
        v["graph"]["unresolved"]["items"][0]["reason"],
        "method_dispatch"
    );
    assert_eq!(v["uncertainty"]["keys"][0].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"]["complete"], false);
}

#[test]
fn method_names_alone_never_prove_dispatch() {
    for (definition,call) in [
        ("fn read(&self){}","fn f<T>(x:T){x.read();}"),
        ("fn read(&self){}","fn f(x:&dyn Other){x.read();}"),
        ("fn read(&self){}","fn f(x:&Outside){x.read();}"),
        ("fn read(){}","fn f(x:&X){x.read();}"),
        ("fn read(&self, n:u8){}","fn f(x:&X){x.read();}"),
        ("#[cfg(test)] fn read(&self){}","fn f(x:&X){x.read();}"),
        ("#[cfg(unix)] fn read(&self){}","fn f(x:&X){x.read();}"),
        ("fn read(&self){} fn read(&self){}","fn f(x:&X){x.read();}"),
        ("fn read(&mut self){}","trait Read{fn read(&self);} impl Read for X{fn read(&self){}} fn f(mut x:X){x.read();}"),
        ("fn read(&self){}","fn f(x:X){let _=|x: &dyn Read| x.read();}"),
    ] {
        let r=Repo::new(&format!("struct X; impl X{{{definition}}} {call}"));
        let v=r.read();
        assert_eq!(v["coverage"]["unresolved_method_calls"],1,"{definition} {call}");
        assert_eq!(v["coverage"]["complete"],false);
    }
}

#[test]
fn macro_arguments_expose_real_dependencies_without_inventing_a_complete_capture() {
    let r = Repo::new(
        "mod helper; fn f(x:&str){
        #[cfg(test)] assert!(crate::helper::check());
        assert!(x.is_empty()); unknown!(crate::helper::check());
    }",
    );
    r.put("src/helper.rs", "pub fn check()->bool{true}");
    let v = r.read();
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 1);
    assert_eq!(v["coverage"]["opaque_macro_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
    assert_eq!(v["coverage"]["complete"], false);
}

#[test]
fn standard_macros_visit_arguments_with_original_locations_and_multiplicity() {
    let r = Repo::new("mod client; mod tools;");
    r.put("src/tools.rs", "pub fn read()->u8{1}");
    r.put(
        "src/client.rs",
        r#"fn f(){
        let _=format!("crate::tools::ignored() {:?}",vec![
            crate::tools::read(); 3]);
        assert_eq!(crate::tools::read(),1);
        assert!(matches!(crate::tools::read(), 1 | 2));
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(v["coverage"]["macro_calls"], 5);
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 5);
    assert_eq!(v["coverage"]["opaque_macro_calls"], 0);
    assert_eq!(v["coverage"]["qualified_paths"], 3);
    let e = edge(&v, "client", "tools");
    assert_eq!(e["weight"], 3);
    assert_eq!(e["evidence"][0]["line"], 3);
    r.put("src/client.rs", "fn f(){assert!(crate::tools::missing());}");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_paths"], 1);
    assert_eq!(v["coverage"]["complete"], false);
}

#[test]
fn hidden_macro_inputs_stay_opaque_and_never_supply_false_edges() {
    let r = Repo::new("mod client; mod tools;");
    r.put("src/tools.rs", "pub fn read()->bool{true}");
    for body in [
        "macro_rules! assert {($e:expr)=>{()}} fn f(){assert!(crate::tools::read());}",
        "use another::thing as assert; fn f(){assert!(crate::tools::read());}",
        "fn f(){custom::assert!(crate::tools::read());}",
        "fn f(){use other::thing as vec; let _=vec![crate::tools::read()];}",
        "fn f(){let _=vec![crate::tools::read() => 5];}",
        "fn f(){debug_custom!(crate::tools::read());}",
    ] {
        r.put("src/client.rs", body);
        let v = r.read();
        assert_eq!(v["coverage"]["opaque_macro_calls"], 1, "{body}");
        assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0, "{body}");
    }
    r.put("src/client.rs", r#"fn f(){assert!(include!("other.rs"));}"#);
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], false);
    assert!(v["coverage"]["limitations"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("source_include")));
}

#[test]
fn a_parent_macro_change_invalidates_cached_argument_analysis() {
    let r = Repo::new("mod client; mod tools;");
    r.put("src/tools.rs", "pub fn read()->bool{true}");
    r.put("src/client.rs", "fn f(){assert!(crate::tools::read());}");
    let mut cache = CaptureCache::default();
    let first = cache.capture(&r.0).unwrap();
    assert_eq!(first["coverage"]["analyzed_macro_calls"], 1);
    for parent in [
        "macro_rules! assert {($e:expr)=>{()}}",
        "#![no_implicit_prelude]",
        "#[macro_use] extern crate helper;",
    ] {
        r.put("src/lib.rs", &format!("{parent}\nmod client; mod tools;"));
        let v = cache.capture(&r.0).unwrap();
        assert_eq!(v, r.read());
        assert_eq!(v["coverage"]["opaque_macro_calls"], 1, "{parent}");
        assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
    }
    r.put("src/lib.rs", "mod client; mod tools;");
    assert_eq!(cache.capture(&r.0).unwrap(), first);
}

#[test]
fn a_block_alias_cannot_prove_an_unrelated_module_glob() {
    let r = Repo::new("mod left; mod right; mod client;");
    r.put("src/left.rs", "pub enum Light { Wrong }");
    r.put("src/right.rs", "pub enum Light { On }");
    r.put(
        "src/client.rs",
        "use crate::left::*; fn f(){use Light::*; use crate::right::Light; let _=On;}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["coverage"]["unresolved_block_imports"], 0);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(edge(&v, "client", "right")["kinds"]["import"], 2);
}

#[test]
fn nested_glob_reexports_keep_the_outer_owner_and_reject_competing_sources() {
    let r = Repo::new("mod facade; mod inner; mod types; mod other; mod client;");
    r.put("src/types.rs", "pub enum Light{Off, On}");
    r.put("src/other.rs", "pub enum Light{Off, On}");
    r.put("src/inner.rs", "pub use crate::types::*;");
    r.put(
        "src/facade.rs",
        "pub use crate::inner::*; pub struct Marker;",
    );
    r.put("src/client.rs","use crate::facade::*; fn f(x:Light,_:Marker){use self::Light::*; match x { On|Off => () }}");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_block_imports"], 0);
    assert_eq!(edge(&v, "client", "facade")["kinds"]["import"], 2);
    r.put("src/client.rs","use crate::facade::*; pub struct Client; fn f(x:Light,_:Marker){use self::Light::*; match x { On|Off => () }}");
    r.put("src/other.rs", "use crate::types::Light; pub struct Other;");
    r.put("src/facade.rs","pub use crate::inner::*; pub use crate::client::*; pub use crate::other::*; pub struct Marker;");
    assert_eq!(r.read()["coverage"]["unresolved_block_imports"], 0);
    r.put("src/other.rs", "pub enum Light{Off, On}");
    r.put(
        "src/facade.rs",
        "pub use crate::inner::*; pub use crate::other::*; pub struct Marker;",
    );
    assert_eq!(r.read()["coverage"]["unresolved_block_imports"], 1);
}

#[test]
fn disjoint_enum_globs_support_nested_patterns_but_overlaps_stay_unknown() {
    let r = Repo::new(
        "enum Outer{ Wrap(Inner) } enum Inner{ A, B }
        fn f(v:Outer){use Outer::*; use Inner::*; match v { Wrap(A) | Wrap(B) => () }}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["confirmed_imports"], 2);
    assert_eq!(v["coverage"]["block_imports"], 2);
    assert_eq!(v["coverage"]["unresolved_block_imports"], 0);
    r.put(
        "src/lib.rs",
        "enum Outer{ Wrap(Inner), A } enum Inner{ A, B }
        fn f(v:Outer){use Outer::*; use Inner::*; match v { Wrap(A) | Wrap(B) => () }}",
    );
    assert_eq!(r.read()["coverage"]["unresolved_block_imports"], 2);
}

#[test]
fn block_globs_bind_module_prefixes_and_ignore_match_bindings() {
    let r = Repo::new("mod tools; mod client;");
    r.put("src/tools.rs", "pub mod api; pub fn read(){}");
    r.put("src/tools/api.rs", "pub fn read(){}");
    r.put("src/client.rs", "fn f(){use crate::tools::*; api::read();}");
    let v = r.read();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(edge(&v, "client", "tools__api")["kinds"]["path"], 1);
    r.put(
        "src/client.rs",
        "fn f(x:u8)->u8 {use crate::tools::*; match x { read => read }}",
    );
    assert_eq!(r.read()["coverage"]["confirmed_imports"], 0);
    r.put("src/tools.rs", "#[path=\"tools/api.rs\"] pub mod Vec;");
    r.put("src/client.rs", "fn f(){use crate::tools::*; Vec::read();}");
    let v = r.read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
}

#[test]
fn prelude_opt_out_stays_with_its_module() {
    let r =
        Repo::new("#[no_implicit_prelude] mod isolated {fn f(){Vec::new();}}\nfn g(){Vec::new();}");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_paths"], 1);
    assert_eq!(v["graph"]["unresolved"]["items"][0]["line"], 1);
    r.put("src/lib.rs", "mod isolated;\nfn g(){Vec::new();}");
    r.put(
        "src/isolated.rs",
        "#![no_implicit_prelude]\nfn f(){Vec::new();}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_paths"], 1);
    assert_eq!(
        v["graph"]["unresolved"]["items"][0]["file"],
        "src/isolated.rs"
    );
}

#[test]
fn block_type_aliases_do_not_duplicate_edges_or_bind_themselves() {
    let r = Repo::new("mod client; mod types;");
    r.put(
        "src/types.rs",
        "pub struct Token; impl Token { pub fn make(){} }",
    );
    r.put(
        "src/client.rs",
        "fn read(){use crate::types::Token as T; T::make(); use std; let _:std::io::Result<()>;}",
    );
    let v = r.read();
    assert_eq!(edge(&v, "client", "types")["weight"], 1);
    assert_eq!(v["coverage"]["complete"], true);
}

#[test]
fn block_aliases_follow_lexical_scopes_even_before_the_use() {
    let r = Repo::new("mod left; mod right; mod client;");
    r.put("src/left.rs", "pub fn f(){}");
    r.put("src/right.rs", "pub fn f(){}");
    r.put(
        "src/client.rs",
        "mod api; fn run() {
        api::f();
        use crate::left as api;
        { use crate::right as api; api::f(); }
        { api::f(); }
    }",
    );
    r.put("src/client/api.rs", "pub fn f(){}");
    let v = r.read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(edge(&v, "client", "left")["kinds"]["path"], 2);
    assert_eq!(edge(&v, "client", "right")["kinds"]["path"], 1);
    assert_eq!(v["coverage"]["complete"], true);
    r.put(
        "src/client.rs",
        "fn run(){ {use crate::left as api;} api::f(); } fn other(){api::f();}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["coverage"]["unresolved_paths"], 2);
    assert_eq!(edge(&v, "client", "left")["weight"], 1);
}

#[test]
fn block_import_chains_keep_private_missing_and_circular_names_unknown() {
    let r = Repo::new("mod tools; mod client;");
    r.put("src/tools.rs", "pub fn read(){} fn secret(){}");
    r.put(
        "src/client.rs",
        "fn f(){ use api::read as fetch; use crate::tools as api;
        use std::collections::{BTreeMap as Map, BTreeSet}; fetch(); Map::new(); }",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["confirmed_imports"], 2);
    assert_eq!(v["coverage"]["external_imports"], 2);
    assert_eq!(v["coverage"]["complete"], true);
    for bad in [
        "use crate::tools::secret;",
        "use a as b; use b as a;",
        "use crate::tools as a; use crate::tools as a;",
        "use crate::missing as api; api::read();",
    ] {
        r.put("src/client.rs", &format!("fn f(){{{bad}}}"));
        let v = r.read();
        assert_eq!(v["coverage"]["imports_complete"], false, "{bad}");
        assert_eq!(v["coverage"]["confirmed_imports"], 0, "{bad}");
    }
}

#[test]
fn imported_enum_globs_follow_the_facade_and_only_active_variants() {
    let r = Repo::new("mod types; mod api; mod client;");
    r.put(
        "src/types.rs",
        "pub enum Light { Off, On, #[cfg(test)] Hidden }",
    );
    r.put("src/api.rs", "pub use crate::types::Light as Signal;");
    r.put(
        "src/client.rs",
        "use crate::api::Signal as Lamp;
        fn f(x:Lamp){ use Lamp::*; match x { Off | On => () } }",
    );
    let mut cache = CaptureCache::default();
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(edge(&v, "client", "api")["kinds"]["import"], 2);
    r.put(
        "src/types.rs",
        "pub enum Light { #[cfg(test)] Off, #[cfg(test)] On }",
    );
    let changed = cache.capture(&r.0).unwrap();
    assert_eq!(changed, r.read());
    assert_eq!(changed["coverage"]["unresolved_imports"], 1);
    r.put("src/types.rs", "pub enum Light { On, Off }");
    r.put(
        "src/client.rs",
        "fn f(){use crate::types::Light as L; use L::*; let x=L::On; match x {On|Off=>()} }",
    );
    assert_eq!(r.read()["coverage"]["complete"], true);
}

#[test]
fn block_globs_require_a_unique_active_unshadowed_use() {
    let r = Repo::new("mod tools; mod client;");
    r.put("src/tools.rs", "pub fn run(){} pub enum Mode { A, B(u8) }");
    r.put("src/client.rs", "fn f(){ use crate::tools::*; run(); }");
    assert_eq!(r.read()["coverage"]["confirmed_imports"], 1);
    for body in [
        "use crate::tools::*; let run=0; run;",
        "use crate::tools::*; { let run=0; run; }",
        "use crate::tools::Mode::*; #[cfg(any())] A;",
        "use crate::tools::Mode::*; match x { B => () }",
        "use crate::tools::*; crate::tools::run();",
        "{use crate::tools::*;} run();",
        "use crate::tools::Mode::*; use other::*; A;",
    ] {
        r.put("src/client.rs", &format!("fn f(){{{body}}}"));
        assert_eq!(r.read()["coverage"]["confirmed_imports"], 0, "{body}");
    }
}

#[test]
fn qualified_paths_distinguish_lexical_types_prelude_and_unknown_roots() {
    let r =
        Repo::new("struct S; impl S { fn f<T>() { Self::N; T::N; Vec::new(); i128::from(1u8); } }");
    let v = r.read();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(v["coverage"]["qualified_paths"], 4);
    assert_eq!(v["coverage"]["unresolved_paths"], 0);
    for src in [
        "fn f(){Self::N;}",
        "fn f(){T::N;}",
        "fn f(){::Vec::new();}",
        "#![no_implicit_prelude] fn f(){Vec::new();}",
        "#![no_std] fn f(){String::new();}",
        "fn f(){use crate::missing as Vec; Vec::new();}",
        "fn f(){Mystery::run();}",
    ] {
        r.put("src/lib.rs", src);
        assert_eq!(r.read()["coverage"]["unresolved_paths"], 1, "{src}");
    }
    r.put("src/lib.rs", "mod Vec; fn f(){Vec::new();}");
    r.put("src/Vec.rs", "pub fn new(){}");
    assert_eq!(r.read()["graph"]["edges"].as_array().unwrap().len(), 1);
}

#[test]
fn qualified_types_add_direct_edges_without_counting_imported_members_twice() {
    let r = Repo::new("mod types; mod client;");
    r.put(
        "src/types.rs",
        "pub struct Token; pub enum E { A } impl Token { pub fn make(){} }",
    );
    r.put(
        "src/client.rs",
        "use crate::types::Token as T; fn f(){ T::make(); }",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["complete"], true);
    assert_eq!(edge(&v, "client", "types")["weight"], 1);
    r.put("src/client.rs", "fn f(){crate::types::Token::make();}");
    let v = r.read();
    assert_eq!(edge(&v, "client", "types")["kinds"]["path"], 1);
    assert_eq!(v["coverage"]["complete"], true);
    r.put(
        "src/client.rs",
        "use crate::types::E::A; use crate::types::E::Missing; use crate::types::Token::make;",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["confirmed_imports"], 1);
    assert_eq!(v["coverage"]["unresolved_imports"], 2);
}

#[test]
fn included_data_and_private_externs_do_not_invent_import_edges() {
    let r = Repo::new("mod left; mod right; const D:&str = include_str!(\"note.txt\");");
    r.put("src/left.rs", "extern crate std as runtime;");
    r.put("src/right.rs", "use crate::left::runtime::fmt;");
    assert_eq!(r.read()["coverage"]["unresolved_imports"], 1);
    r.put("src/left.rs", "pub extern crate std as runtime;");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["coverage"]["external_imports"], 1);
    assert_eq!(v["coverage"]["public_signatures"], 1);
}

#[test]
fn root_symbols_and_macro_aliases_keep_their_real_owners() {
    let r = Repo::new("pub struct Token; mod consumer; mod logger;");
    r.put("Cargo.toml", "[package]\nname='app'\nversion='1.0.0'\n");
    r.put(
        "src/logger.rs",
        "#[macro_export] macro_rules! info {() => {1}}",
    );
    r.put("src/consumer.rs", "use Token;");
    let v = r.read();
    assert_eq!(v["graph"]["edges"][0]["to"], "lib");
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n",
    );
    r.put(
        "src/consumer.rs",
        "use crate::info as say; use say as renamed;",
    );
    let v = r.read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(v["graph"]["edges"][0]["to"], "logger");
    assert_eq!(v["graph"]["edges"][0]["weight"], 2);
}

#[test]
fn enum_unit_match_arms_require_an_active_unshadowed_variant() {
    let r = Repo::new(
        "enum Size { U8, U16 } fn bits(s:Size)->u8 { use Size::*; match s { U8 => 8, U16 => 16 } }",
    );
    assert_eq!(r.read()["coverage"]["confirmed_imports"], 1);
    for arm in [
        "Other",
        "mut U8",
        "Hidden",
        "Pair",
        "ref U8",
        "x @ U8",
        "#[cfg(any())] U8",
    ] {
        r.put("src/lib.rs", &format!("enum Size {{ U8, Pair(u8), #[cfg(test)] Hidden }} fn bits(s:Size) {{ use Size::*; match s {{ {arm} => (), _ => () }} }}"));
        assert_eq!(r.read()["coverage"]["confirmed_imports"], 0, "{arm}");
    }
}

#[test]
fn exported_macros_use_the_defining_file_in_their_own_target() {
    let r = Repo::new("mod logger; mod client;");
    r.put(
        "src/logger.rs",
        "#[macro_export] macro_rules! info {() => {1}}",
    );
    r.put(
        "src/client.rs",
        "\nuse crate::info as say; pub fn run()->u8{say!()}",
    );
    r.put("src/main.rs", "use crate::info; fn main(){}");
    let v = r.read();
    assert_eq!(v["coverage"]["confirmed_imports"], 1);
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(edge(&v, "client", "logger")["evidence"][0]["line"], 2);
    assert_eq!(v["coverage"]["complete"], false);
    r.put("src/lib.rs", "mod logger; mod client; mod duplicate;");
    r.put(
        "src/duplicate.rs",
        "#[macro_export] macro_rules! info {() => {2}}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["confirmed_imports"], 0);
    assert_eq!(v["coverage"]["unresolved_imports"], 2);
    r.put(
        "src/logger.rs",
        "#[cfg(test)] #[macro_export] macro_rules! info {() => {1}}",
    );
    r.put("src/duplicate.rs", "macro_rules! info {() => {2}}");
    assert_eq!(r.read()["coverage"]["unresolved_imports"], 2);
}

#[test]
fn modern_child_takes_precedence_and_absolute_external_stays_external() {
    let r = Repo::new("pub mod scanner; pub use scanner::Named;");
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\nedition='2024'\n[dependencies]\nresolver='1'\n",
    );
    r.put(
        "src/scanner.rs",
        "pub mod resolver;\npub use resolver::Named;\nuse ::resolver::External;",
    );
    r.put("src/scanner/resolver.rs", "pub struct Named;");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_imports"], 0);
    assert_eq!(v["coverage"]["external_imports"], 1);
    assert_eq!(
        edge(&v, "scanner", "scanner__resolver")["evidence"][0]["line"],
        2
    );
    assert_eq!(edge(&v, "lib", "scanner")["weight"], 1);
    for src in ["struct Named;", "pub struct Different;"] {
        r.put("src/scanner/resolver.rs", src);
        let v = r.read();
        assert_eq!(v["coverage"]["external_imports"], 1);
        assert_eq!(v["coverage"]["unresolved_imports"], 2);
    }
}

#[test]
fn classic_use_starts_at_target_root_and_respects_workspace_edition() {
    let r = Repo::new("pub mod api; mod consumer;");
    r.put("src/api.rs", "pub struct Entry;");
    r.put(
        "src/consumer.rs",
        "use api::Entry; use ::api::Entry as Again;",
    );
    for edition in [
        "",
        "edition='2015'",
        "edition.workspace=true\n[workspace.package]\nedition='2015'",
    ] {
        r.put(
            "Cargo.toml",
            &format!("[package]\nname='app'\nversion='1.0.0'\n{edition}\n"),
        );
        let v = r.read();
        assert_eq!(v["coverage"]["unresolved_imports"], 0);
        assert_eq!(edge(&v, "consumer", "api")["weight"], 2);
    }
    r.put("Cargo.toml","[package]\nname='app'\nversion='1.0.0'\nedition.workspace=true\n[workspace.package]\nedition='2021'\n");
    assert_eq!(r.read()["coverage"]["unresolved_imports"], 2);
}

#[test]
fn edition_changes_rebind_cached_sources_and_reject_cross_scope_enum_globs() {
    let r = Repo::new("pub mod api; mod consumer;");
    r.put("src/api.rs", "pub struct Entry;");
    r.put(
        "src/consumer.rs",
        "use api::Entry; enum Mode { Short } fn f()->Mode { use Mode::*; Short }",
    );
    let mut cache = CaptureCache::default();
    let modern = cache.capture(&r.0).unwrap();
    assert_eq!(modern["coverage"]["unresolved_imports"], 1);
    assert_eq!(modern["graph"]["edges"], serde_json::json!([]));
    r.put("Cargo.toml", "[package]\nname='app'\nversion='1.0.0'\n");
    let classic = cache.capture(&r.0).unwrap();
    assert_eq!(classic, r.read());
    assert_eq!(classic["coverage"]["unresolved_imports"], 1);
    assert_eq!(edge(&classic, "consumer", "api")["weight"], 1);
    r.put(
        "src/consumer.rs",
        "use api::Entry; enum Mode { Short } fn f()->Mode { use self::Mode::*; Short }",
    );
    assert_eq!(
        cache.capture(&r.0).unwrap()["coverage"]["unresolved_imports"],
        0
    );
}

#[test]
fn declared_external_alias_is_distinct_from_missing_dependencies() {
    let r = Repo::new("extern crate thing as helper; mod consumer;");
    r.put("src/consumer.rs", "use crate::helper::Token;");
    r.put(
        "Cargo.toml",
        "[package]\nname='p'\nversion='1.0.0'\nedition='2018'\n[dependencies]\nthing='1'\n",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["external_imports"], 1);
    assert_eq!(v["coverage"]["imports_complete"], true);
    r.put("src/lib.rs", "extern crate absent as helper; mod consumer;");
    assert_eq!(r.read()["coverage"]["imports_complete"], false);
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
fn glob_used_once_per_import_restores_the_cycle() {
    let r = Repo::new("pub mod a; pub mod b;");
    r.put(
        "src/a.rs",
        "\nuse crate::b::*; pub fn from_a()->u8 {1} pub fn read()->u8 {from_b()+from_b()}",
    );
    r.put(
        "src/b.rs",
        "use crate::a::from_a; pub fn from_b()->u8 {2} pub fn read()->u8 {from_a()}",
    );
    let v = r.read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["coverage"]["confirmed_imports"], 2);
    assert_eq!(edge(&v, "a", "b")["weight"], 1);
    assert_eq!(edge(&v, "a", "b")["evidence"][0]["line"], 2);
    assert_eq!(edge(&v, "b", "a")["weight"], 1);
    degree_check(&v);
}

#[test]
fn glob_without_a_visible_unshadowed_use_never_confirms_an_edge() {
    for (consumer, provider) in [
        ("fn run() {}", "pub fn f(){}"),
        ("fn run() {f()}", "fn f(){}"),
        ("fn f(){} fn run(){f()}", "pub fn f(){}"),
        ("fn run(f: fn()) { f() }", "pub fn f(){}"),
        ("fn run() {let f = || {}; f()}", "pub fn f(){}"),
        ("fn run() {f()}", "#[cfg(feature=\"off\")] pub fn f(){}"),
        ("#[cfg(test)] fn run() {f()}", "pub fn f(){}"),
        ("mod x { fn run() {f()} }", "pub fn f(){}"),
        (
            "fn run() {use crate::b::*; } fn other(){ f() }",
            "pub fn f(){}",
        ),
    ] {
        let r = Repo::new("mod a; mod b;");
        let prefix = if consumer.contains("use ") {
            ""
        } else {
            "use crate::b::*;"
        };
        r.put("src/a.rs", &format!("{prefix} {consumer}"));
        r.put("src/b.rs", provider);
        let v = r.read();
        assert!(
            v["graph"]["edges"].as_array().unwrap().is_empty(),
            "{consumer}"
        );
        assert_eq!(v["coverage"]["imports_complete"], false, "{consumer}");
    }
}

#[test]
fn glob_competing_names_and_explicit_precedence() {
    let r = Repo::new("mod a; mod b; mod c;");
    for file in ["src/b.rs", "src/c.rs"] {
        r.put(file, "pub fn f(){}");
    }
    let imports = "use crate::b::*;\nuse crate::c::*;";
    r.put("src/a.rs", &format!("{imports}\nfn run(){{f()}}"));
    let v = r.read();
    assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
    assert_eq!(v["coverage"]["unresolved_imports"], 2);
    assert!(v["graph"]["unresolved"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["reason"] == "ambiguous_glob"));
    r.put(
        "src/a.rs",
        &format!("{imports}\nuse crate::c::f; fn run(){{f()}}"),
    );
    let v = r.read();
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(edge(&v, "a", "c")["weight"], 1);
}

#[test]
fn glob_alias_and_named_reexport_preserve_the_facade() {
    let r = Repo::new("mod a; mod facade; mod origin;");
    r.put(
        "src/a.rs",
        "use crate::facade as api; use api::*; fn run(_: Alias){}",
    );
    r.put("src/facade.rs", "pub use crate::origin::Item as Alias;");
    r.put("src/origin.rs", "pub struct Item;");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(edge(&v, "a", "facade")["kinds"]["import"], 2);
    assert_eq!(edge(&v, "facade", "origin")["weight"], 1);
}

#[test]
fn glob_parent_module_and_private_parent_alias() {
    let r = Repo::new("mod a; mod b; use crate::b::Thing as Alias;");
    r.put(
        "src/a.rs",
        "use super::*; use b::call; use super::Alias; fn run(_: Alias){call()}",
    );
    r.put("src/b.rs", "pub(crate) fn call(){} pub struct Thing;");
    let v = r.read();
    assert_eq!(
        v["coverage"]["unresolved_imports"], 0,
        "{}",
        v["graph"]["unresolved"]
    );
    assert_eq!(edge(&v, "a", "lib")["kinds"]["import"], 2);
    assert_eq!(edge(&v, "a", "b")["weight"], 1);
}

#[test]
fn glob_nested_cfg_uses_the_active_profile() {
    let r = Repo::new("mod a; mod b;");
    r.put(
        "src/a.rs",
        "use crate::b::*; fn run(){ #[cfg(feature=\"on\")] f(); }",
    );
    r.put("src/b.rs", "pub fn f(){}");
    let mut cache = CaptureCache::default();
    let disabled = cache.capture(&r.0).unwrap();
    assert!(disabled["graph"]["edges"].as_array().unwrap().is_empty());
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\n[features]\ndefault=['on']\non=[]\n",
    );
    let enabled = cache.capture(&r.0).unwrap();
    assert_eq!(edge(&enabled, "a", "b")["weight"], 1);
    assert_eq!(enabled, r.read());
}

#[test]
fn glob_does_not_confuse_value_and_type_names() {
    let r = Repo::new("mod a; mod b;");
    r.put("src/b.rs", "pub mod drop {} pub fn String() {}");
    r.put("src/a.rs", "use crate::b::*; fn run(x: String) {drop(x)}");
    let v = r.read();
    assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
    assert_eq!(v["coverage"]["imports_complete"], false);
}

#[test]
fn glob_reexports_respect_the_declared_scope() {
    for visibility in ["pub", "pub(crate)", "pub(super)"] {
        let r = Repo::new("mod facade; mod a; mod b;");
        r.put("src/b.rs", "pub fn f(){}");
        r.put("src/facade.rs", &format!("{visibility} use crate::b::*;"));
        r.put("src/a.rs", "use crate::facade::f; fn run(){f()}");
        let v = r.read();
        assert_eq!(v["coverage"]["imports_complete"], true, "{visibility}");
        assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
        assert_eq!(edge(&v, "a", "facade")["weight"], 1);
        assert_eq!(edge(&v, "facade", "b")["weight"], 1);
    }
    let r =
        Repo::new("mod nested { pub mod facade { pub(super) use crate::b::*; } } mod a; mod b;");
    r.put("src/b.rs", "pub fn f(){}");
    r.put("src/a.rs", "use crate::nested::facade::f;");
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(edge(&v, "lib", "b")["weight"], 1);
}

#[test]
fn glob_can_consume_a_reexport_without_shortcutting_the_facade() {
    let r = Repo::new("mod facade; mod a; mod b;");
    r.put("src/b.rs", "pub fn f(){}");
    r.put("src/facade.rs", "pub use crate::b::*;");
    r.put("src/a.rs", "use crate::facade::*; fn run(){f()}");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(edge(&v, "a", "facade")["weight"], 1);
    assert_eq!(edge(&v, "facade", "b")["weight"], 1);
}

#[test]
fn glob_cannot_use_an_inaccessible_nested_module() {
    let r = Repo::new("mod container { mod inner { pub fn f(){} } } mod a;");
    r.put("src/a.rs", "use crate::container::inner::*; fn run(){f()}");
    let v = r.read();
    assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
    assert_eq!(v["coverage"]["imports_complete"], false);
}

#[test]
fn glob_does_not_promote_qualified_associated_functions() {
    let r = Repo::new("mod a; mod b;");
    r.put("src/b.rs", "pub fn f(){}");
    r.put(
        "src/a.rs",
        "use crate::b::*; struct S; impl S { fn f() {} } fn run(){ <S>::f(); }",
    );
    let v = r.read();
    assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
    assert_eq!(v["coverage"]["imports_complete"], false);
}

#[test]
fn glob_local_enum_is_not_an_external_import() {
    let r = Repo::new("enum Side { Left } use Side::*;");
    let v = r.read();
    assert_eq!(v["coverage"]["external_imports"], 0);
    assert_eq!(v["coverage"]["unresolved_imports"], 1);
    assert_eq!(v["coverage"]["imports_complete"], false);
}

#[test]
fn local_enum_globs_need_a_variant_in_the_import_scope() {
    for body in [
        "fn f() -> Side { use Side::*; if true { Left } else { Right } }",
        "fn f(s:Side) { use self::Side::*; match s { Pair(_) => (), _ => () } }",
        "use self::Side::*; fn f(s:Side) { if let Named { x } = s {} }",
    ] {
        let r = Repo::new(&format!(
            "enum Side {{ Left, Right, Pair(u8), Named {{ x:u8 }} }} {body}"
        ));
        let v = r.read();
        assert_eq!(v["coverage"]["confirmed_imports"], 1, "{body}");
        assert_eq!(v["coverage"]["external_imports"], 0);
        assert_eq!(v["coverage"]["imports_complete"], true);
        assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
    }
    let r = Repo::new(
        "enum Side { Left, Right } struct S; impl S {
        fn a() -> Side { use Side::*; Left }
        fn b() -> Side { use Side::*; Right }
    }",
    );
    assert_eq!(r.read()["coverage"]["confirmed_imports"], 2);
}

#[test]
fn ambiguous_shadowed_and_inactive_variants_remain_unknown() {
    for body in [
        "fn f(){ use Side::*; } fn g() { Left; }",
        "fn f(){ {use Side::*;} Left; }",
        "fn f(Left:u8){ use Side::*; Left; }",
        "fn f<Side>(){ use Side::*; Left; }",
        "fn f(){ use Side::*; let Left = 1; Left; }",
        "fn f(){ use Side::*; #[cfg(feature=\"off\")] Left; }",
        "fn f(){ use Side::*; #[cfg_attr(all(), cfg(any()))] Left; }",
        "fn f(){ use Side::*; Hidden; }",
        "fn f(){ use Side::*; use Other::*; Left; }",
        "const Left:u8 = 0; fn f(){ use Side::*; Left; }",
        "fn f(){ use Side::*; Side::Left; }",
    ] {
        let r = Repo::new(&format!(
            "enum Side {{ Left, #[cfg(feature=\"off\")] Hidden }} enum Other {{ Left }} {body}"
        ));
        let v = r.read();
        assert_eq!(v["coverage"]["imports_complete"], false, "{body}");
        assert_eq!(v["coverage"]["confirmed_imports"], 0, "{body}");
    }
}

#[test]
fn external_aliases_preserve_the_local_facade() {
    let r = Repo::new("mod io; use crate::io::Write;");
    r.put(
        "src/io.rs",
        "use std::io as imp; pub use self::imp::{Write, Read};",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["external_imports"], 3);
    assert_eq!(v["coverage"]["confirmed_imports"], 1);
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(edge(&v, "lib", "io")["weight"], 1);
    r.put("src/io.rs", "struct Imp; pub use self::Imp::Write;");
    let bad = r.read();
    assert_eq!(bad["coverage"]["external_imports"], 0);
    assert_eq!(bad["coverage"]["unresolved_imports"], 2);
    let r = Repo::new("mod facade; use crate::facade::io as disk; use disk::Write;");
    r.put("src/facade.rs", "pub use std::io;");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(edge(&v, "lib", "facade")["kinds"]["import"], 2);
}

#[test]
fn extern_crate_is_not_a_local_facade() {
    let r = Repo::new("extern crate alloc; mod a;");
    r.put("src/a.rs", "use crate::alloc::alloc::{alloc, Layout};");
    let v = r.read();
    assert_eq!(v["coverage"]["external_imports"], 2);
    assert!(v["graph"]["edges"].as_array().unwrap().is_empty());
}

#[test]
fn named_symbol_reexport_follows_the_original_owner() {
    let r = Repo::new("mod a; pub use a::Item; pub use Item as Alias;");
    r.put("src/a.rs", "pub struct Item;");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["coverage"]["confirmed_imports"], 2);
    assert_eq!(edge(&v, "lib", "a")["kinds"]["import"], 2);
}

#[test]
fn glob_via_a_module_alias_keeps_the_facade_as_owner() {
    let r = Repo::new("pub mod origin; mod facade; mod a;");
    r.put("src/origin.rs", "pub fn f(){}");
    r.put("src/facade.rs", "pub use crate::origin as api;");
    r.put("src/a.rs", "use crate::facade::api::*; fn run(){ f() }");
    let v = r.read();
    assert_eq!(v["coverage"]["imports_complete"], true);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(edge(&v, "a", "facade")["weight"], 1);
    assert_eq!(edge(&v, "facade", "origin")["weight"], 1);
}

#[test]
fn glob_rebinds_after_a_provider_change() {
    let r = Repo::new("mod a; mod b; mod c;");
    r.put(
        "src/a.rs",
        "use crate::b::*; use crate::c::*; fn run() { f() }",
    );
    r.put("src/b.rs", "pub(crate) fn f(){}");
    r.put("src/c.rs", "pub fn other(){}");
    let mut cache = CaptureCache::default();
    let before = cache.capture(&r.0).unwrap();
    assert_eq!(before["graph"]["edges"].as_array().unwrap().len(), 1);
    assert_eq!(edge(&before, "a", "b")["weight"], 1);
    r.put("src/c.rs", "pub fn f(){}");
    let after = cache.capture(&r.0).unwrap();
    assert_eq!(after, r.read());
    assert!(after["graph"]["edges"].as_array().unwrap().is_empty());
    assert_eq!(after["coverage"]["imports_complete"], false);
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
fn a_package_inside_another_has_its_own_features() {
    let r = Repo::new("#[cfg(feature=\"sale\")] mod price;");
    r.put("src/price.rs", "");
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\n[features]\ndefault=['sale']\nsale=[]\n",
    );
    r.put(
        "inner/Cargo.toml",
        "[package]\nname='inner'\nversion='1.0.0'\n",
    );
    r.put("inner/src/lib.rs", "#[cfg(feature=\"sale\")] mod price;");
    r.put("inner/src/price.rs", "");
    let v = r.read();
    let files = v["graph"]["fileModules"].as_object().unwrap();
    let files: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(files, ["inner/src/lib.rs", "src/lib.rs", "src/price.rs"]);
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

#[test]
fn free_results_and_success_patterns_preserve_the_defining_scope() {
    let r = Repo::new("mod domain; mod maker; mod provider; mod client;");
    r.put("src/domain.rs", "pub struct Gauge;");
    r.put(
        "src/provider.rs",
        "impl crate::domain::Gauge {pub fn read(&self){}}",
    );
    r.put("src/maker.rs", "use crate::domain::Gauge as Probe; pub fn make()->Probe{Probe} pub fn load()->Result<Probe,()>{Ok(Probe)}");
    r.put(
        "src/client.rs",
        r#"
use crate::{domain::Gauge, maker::make as pick};
fn f(x:&Gauge, y:Option<Gauge>) -> Result<(),()> {
    pick().read();
    (*x).read();
    if let Some(item)=y {item.read();}
    crate::maker::load()?.read();
    match crate::maker::load() {Ok(item)=>item.read(), _=>{}}
    Ok(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 5);
    assert_eq!(edge(&v, "client", "provider")["kinds"]["method"], 5);
    assert_eq!(v["coverage"]["local_method_calls"], 5);
}

#[test]
fn methods_on_mutable_bindings_and_trait_self_need_a_unique_impl() {
    let r = Repo::new(
        r#"
struct Count;
impl Count { fn new()->Self{Count} fn bump(&mut self){} fn total(&self){} }
trait T { fn go(&mut self); }
impl T for Count { fn go(&mut self){ self.total(); self.bump(); } }
fn f(a:&Count) {
    let mut counter=Count::new();
    counter.bump();
    let frozen=counter;
    frozen.bump();
    a.bump();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 3);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn standard_sync_calls_are_counted_without_inventing_local_edges() {
    let r = Repo::new(
        r#"
use std::sync::{Mutex, Condvar, atomic::{AtomicBool as Flag, Ordering}};
struct Gate { stopped:Flag, ready:Condvar, lock:Mutex<()> }
impl Gate {
    fn wait(&self) {
        self.stopped.store(true, Ordering::Release);
        let guard=self.lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stopped.load(Ordering::Acquire) {
            drop(self.ready.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner));
        }
        self.ready.notify_all();
        let mut v:Vec<usize>=Vec::new();
        v.push(1);
        let _=v.len();
    }
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 9);
    assert_eq!(v["coverage"]["standard_method_calls"], 9);
    assert_eq!(v["graph"]["edges"].as_array().unwrap().len(), 0);
}

#[test]
fn shadows_and_unsupported_signatures_do_not_acquire_a_provider() {
    let r = Repo::new("mod client; mod source; mod domain; mod provider;");
    r.put("src/domain.rs", "pub struct Gauge;");
    r.put(
        "src/provider.rs",
        "impl crate::domain::Gauge {pub fn read(&self){}}",
    );
    r.put("src/source.rs","use crate::domain::Gauge; pub fn make()->Gauge{Gauge} fn hidden()->Gauge{Gauge} pub async fn later()->Gauge{Gauge}");
    r.put(
        "src/client.rs",
        r#"
use crate::{domain::Gauge,source::make};
mod std {pub struct Bad;}
enum Option<T>{Some(&'static str), Other(T)}
fn f(x:Option<Gauge>, fake:std::sync::Mutex<()>, real: ::std::sync::Mutex<()>) {
    let make=||"shadow";
    make().read();
    crate::source::hidden().read();
    crate::source::later().read();
    crate::source::make(1).read();
    if let Some(a)=x {a.read();}
    fake.lock();
    real.lock(0);
    real.lock();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 7);
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
}

#[test]
fn explicit_deref_must_stop_before_a_user_impl_and_mut_does_not_override_clone() {
    let r = Repo::new(
        r#"
#[derive(Clone)] struct Inner;
impl Inner {fn read(&self)->u8{1}}
#[derive(Clone)] struct Outer(Inner);
impl std::ops::Deref for Outer {
    type Target=Inner;
    fn deref(&self)->&Inner{&self.0}
}
impl Outer {fn read(&self)->u8{2} fn clone(&mut self)->u8{3}}
fn f(x:&Outer,mut y:Outer)->(u8,u8,Outer){((*x).read(),(**x).read(),y.clone())}
"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["resolved_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn free_function_shadows_end_with_the_arm_and_ordered_collections_have_no_capacity_factory() {
    let r = Repo::new(
        r#"
use std::collections::BTreeMap as Index;
struct Item;
impl Item {fn read(&self){} fn len(&self)->usize {1}}
fn make()->Item{Item}
trait Build {fn with_capacity(n:usize)->Item;}
impl Build for Index<u8,u8>{fn with_capacity(_:usize)->Item{Item}}
fn f(x:Option<fn()->Item>){
    if let Some(make)=x {make().read();}
    make().read();
    Index::<u8,u8>::with_capacity(2).len();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["standard_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn variant_imports_shadow_the_prelude_at_the_pattern_site() {
    let r = Repo::new("mod left; mod right; mod renamed; mod client;");
    r.put("src/left.rs", "pub struct A; impl A{pub fn read(&self){}}");
    r.put("src/right.rs", "pub struct B; impl B{pub fn read(&self){}}");
    r.put(
        "src/renamed.rs",
        r#"
use std::result::Result::Err as Ok;
pub fn f(x:Result<crate::left::A,crate::right::B>){
    if let Ok(value)=x {value.read();}
}"#,
    );
    r.put(
        "src/client.rs",
        r#"
type Pair=Result<crate::left::A,crate::right::B>;
fn g(x:Pair,y:Pair){
    {use std::result::Result::Err as Ok;
     match x {Ok(value)=>value.read(), _=>{}}}
    if let Ok(value)=y {value.read();}
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(edge(&v, "client", "left")["kinds"]["method"], 1);
}

#[test]
fn mutable_reference_deref_does_not_make_clone_inherent() {
    let r = Repo::new(
        r#"
#[derive(Clone)] struct Item;
impl Item {fn clone(&mut self)->u8{1}}
fn duplicate(x:&mut Item)->Item {(*x).clone()}"#,
    );
    assert_eq!(r.read()["coverage"]["resolved_method_calls"], 0);
    r.put(
        "src/lib.rs",
        r#"#[derive(Clone)] struct Item;
impl Item {fn clone(&mut self)->u8{1}}
fn direct(x:&mut Item)->u8{x.clone()}"#,
    );
    assert_eq!(r.read()["coverage"]["resolved_method_calls"], 1);
}

#[test]
fn a_standard_method_never_targets_an_unrelated_local_provider() {
    let r = Repo::new("mod provider; mod client;");
    r.put(
        "src/provider.rs",
        "pub struct Local; impl Local {pub fn lock(&self){}}",
    );
    r.put(
        "src/client.rs",
        "use std::sync::Mutex; fn f(m:&Mutex<()>) {drop(m.lock());}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
}

#[test]
fn copying_a_dereferenced_place_resets_the_binding_borrow() {
    let r = Repo::new("mod model; mod provider; mod client;");
    r.put(
        "src/model.rs",
        "#[derive(Copy,Clone)] pub struct Item; pub struct Parent(pub Item);",
    );
    r.put(
        "src/provider.rs",
        "impl crate::model::Item { pub fn bump(&mut self){} }",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::{Item,Parent};
fn f(x:&mut Item,p:&mut Parent) {
    let frozen=*x;
    frozen.bump();
    let mut local=*x;
    local.bump();
    x.bump();
    let field=p.0;
    field.bump();
    let mut other=p.0;
    other.bump();
    (*x).bump();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 4);
    let lines: Vec<_> = edge(&v, "client", "provider")["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![6, 7, 11, 12]);
}

#[test]
fn success_patterns_distinguish_reference_matching_from_a_copied_value() {
    let r = Repo::new("mod model; mod provider; mod client;");
    r.put("src/model.rs", "#[derive(Copy,Clone)] pub struct Item;");
    r.put(
        "src/provider.rs",
        "impl crate::model::Item {pub fn clone(&mut self)->u8{1}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Item;
fn f(x:&mut Option<Item>) {
    if let Some(v)=x { let _:u8=v.clone(); }
    if let Some(v)=*x { let _:Item=v.clone(); }
    match x { Some(v)=>{let _:u8=v.clone();}, None=>{} }
    match *x { Some(v)=>{let _:Item=v.clone();}, None=>{} }
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    let calls = &edge(&v, "client", "provider")["evidence"];
    assert_eq!(calls[0]["line"], 3);
    assert_eq!(calls[1]["line"], 5);
}

#[test]
fn explicit_mut_patterns_and_nested_borrows_cannot_claim_a_mutable_clone() {
    let r = Repo::new("mod model; mod provider; mod client;");
    r.put("src/model.rs", "#[derive(Copy,Clone)] pub struct Item;");
    r.put(
        "src/provider.rs",
        "impl crate::model::Item {pub fn clone(&mut self)->u8{1}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Item;
type View = &'static Item;
fn f(x:&mut Option<Item>,y:&mut Option<&Item>,z:&mut Option<View>,r:&mut Result<Item,()>) {
    if let Some(mut v)=x { let _:Item=v.clone(); }
    match x { Some(mut v)=>{let _:Item=v.clone();}, None=>{} }
    if let Some(v)=y { let _=v.clone(); }
    match y { Some(v)=>{let _=v.clone();}, None=>{} }
    if let Some(v)=z { let _=v.clone(); }
    if let Ok(mut v)=r { let _:Item=v.clone(); }
    if let Some(v)=x { let _:u8=v.clone(); }
    if let Ok(v)=r { let _:u8=v.clone(); }
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 6);
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    let calls = &edge(&v, "client", "provider")["evidence"];
    assert_eq!(calls[0]["line"], 10);
    assert_eq!(calls[1]["line"], 11);
}

#[test]
fn standard_sequences_keep_adapters_separate_from_local_methods() {
    let r = Repo::new(
        r#"mod local;
fn f(x:&[f64], y:[u8;4], z:Vec<u8>) {
    let _=x.iter().cloned().fold(0.,|a,b|a+b);
    let _=y.iter().map(|n|n+1).collect::<Vec<_>>();
    let _=z.iter().enumerate().count();
    let _=x.is_empty() || y.len()==0;
    let _=z.first().is_some();
}"#,
    );
    r.put(
        "src/local.rs",
        "pub struct Other; impl Other{pub fn iter(&self){} pub fn count(&self){}}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 13);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 0);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
}

#[test]
fn borrowed_sequence_items_resolve_only_shared_methods_on_the_exact_element() {
    let r = Repo::new("mod model; mod reader; mod client; mod unrelated;");
    r.put("src/model.rs", "pub struct Meter;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Meter { pub fn read(&self){} pub fn reset(&mut self){} }",
    );
    r.put(
        "src/unrelated.rs",
        "pub struct Meter; impl Meter {pub fn read(&self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Meter as Unit;
fn f(x:&[Unit],y:Vec<Unit>)->Option<()> {
    x.first()?.read();
    y.last().expect("item").read();
    for elem in x {elem.read();}
    for elem in y.iter() {elem.read();}
    x.first()?.reset();
    y.last().unwrap().reset();
    y.iter().map(|_|"").next().unwrap().read();
    Some(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 4);
    let calls = &edge(&v, "client", "reader")["evidence"];
    assert_eq!(
        calls
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![3, 4, 5, 6]
    );
    assert!(v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["to"] != "unrelated"));
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
}

#[test]
fn path_and_integer_receivers_require_a_known_origin() {
    let r = Repo::new(
        r#"use std::path::{Path as P, PathBuf as Owned};
fn f(input:&P,n:usize) {
    let p=Owned::from(input);
    let _=p.as_path().join("child").display().to_string();
    let _=input.to_path_buf().file_name().is_some();
    let _=n.saturating_sub(1).saturating_add(2);
    let _="word".to_string();
    let _=p.display(1);
    let _=input.unknown().display();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 10);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
}

#[test]
fn sequence_lookalikes_and_competing_traits_do_not_create_standard_evidence() {
    let r = Repo::new(
        r#"mod api;
use crate::api::{Fake as Vec,Other as Path};
trait Extension {fn iter(&self)->usize;}
impl Extension for [u8;4] { fn iter(&self)->usize{0} }
fn f(x:Vec,y:&Path,a:[u8;4],z:&[u8]) {
    x.iter().count();
    y.display();
    a.iter();
    z.first(2);
    z.missing().count();
}"#,
    );
    r.put("src/api.rs", "pub struct Fake; pub struct Other;");
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 7);
}

#[test]
fn shared_pointer_projection_does_not_invent_mutable_receivers() {
    let r = Repo::new("mod domain; mod reader; mod client;");
    r.put("src/domain.rs", "pub struct Packet {pub data: Vec<u8>}");
    r.put("src/reader.rs","impl crate::domain::Packet{pub fn size(&self)->usize{0} pub fn reset(&mut self){} pub fn take(self){} }");
    r.put(
        "src/client.rs",
        r#"use std::{rc::Rc as Handle,sync::Arc};
use crate::domain::Packet;
fn f(x:Handle<Packet>, y:&Arc<Packet>) {
    x.size();
    y.size();
    x.data.len();
    x.reset();
    y.take();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 2);
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn standard_adapters_respect_local_extension_scope_and_missing_prelude() {
    let r = Repo::new("mod extension; mod client;");
    r.put(
        "src/extension.rs",
        "pub trait Extra {fn iter(&self)->u8;} impl Extra for Vec<u8> {fn iter(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        "pub fn f(v:Vec<u8>) {let _=v.iter().count();}",
    );
    assert_eq!(r.read()["coverage"]["standard_method_calls"], 2);
    r.put(
        "src/client.rs",
        "use crate::extension::Extra as _; pub fn f(v:Vec<u8>)->u8 {v.iter()}",
    );
    assert_eq!(r.read()["coverage"]["unresolved_method_calls"], 1);
    let bare = Repo::new("#![no_implicit_prelude] fn f(x:&[u8]) {let _=x.iter().count();}");
    let v = bare.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn owned_handle_clone_is_standard_and_never_uses_the_inner_clone() {
    let r = Repo::new("mod model;mod client;mod wrong;");
    r.put("src/model.rs", "pub struct Node;");
    r.put(
        "src/wrong.rs",
        "impl crate::model::Node {pub fn clone(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use std::{rc::Rc,sync::Arc};
use crate::model::Node;
fn f(x:&Rc<Node>,y:Arc<Node>){
    let _:Rc<Node>=x.clone();
    let _:Arc<Node>=y.clone();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert!(v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["to"] != "wrong"));
}

#[test]
fn an_imported_trait_impl_on_a_handle_precedes_the_pointee() {
    let r = Repo::new("mod model;mod client;mod wrong;");
    r.put("src/model.rs", "pub struct Node; pub struct Delta;");
    r.put(
        "src/wrong.rs",
        "impl crate::model::Node {pub fn add(&self,_:crate::model::Delta)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use std::{ops::Add,rc::Rc as Handle};
use crate::model::{Node,Delta};
impl Add<Delta> for Handle<Node> {type Output=(); fn add(self,_:Delta){}}
fn f(x:Handle<Node>){let _:()=x.add(Delta);}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert!(v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["to"] != "wrong"));
}

#[test]
fn conditional_or_workspace_traits_can_change_the_item_type() {
    let r = Repo::new("mod model;mod client;");
    r.put(
        "src/model.rs",
        "pub struct A; impl A{pub fn read(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::A;
trait Ext {#[cfg(unix)] fn first(&self)->Option<&u8>;}
impl Ext for Vec<A>{#[cfg(unix)] fn first(&self)->Option<&u8>{None}}
fn f(x:Vec<A>){x.first().unwrap().read();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    r.put("Cargo.toml","[workspace]\nmembers=['extra']\n[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nextra={path='extra'}\n");
    r.put(
        "extra/Cargo.toml",
        "[package]\nname='extra'\nversion='1.0.0'\nedition='2021'\n",
    );
    r.put(
        "extra/src/lib.rs",
        r#"pub trait Ext {fn iter(&self)->Vec<B>;}
pub struct B; impl B{pub fn read(&self)->u16{1}}
impl<T> Ext for Vec<T>{fn iter(&self)->Vec<B>{vec![B]}}"#,
    );
    r.put(
        "src/client.rs",
        "use extra::Ext as _; fn f(x:Vec<crate::model::A>){for v in x.iter(){let _:u16=v.read();}}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
}

#[test]
fn unknown_transformations_and_nested_references_never_reuse_the_item_provider() {
    let r = Repo::new("mod model;mod client;mod reader;");
    r.put("src/model.rs", "pub struct Item;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Item {pub fn read(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Item;
fn f(x:&[Item],refs:&[&Item],a:Result<Item,()>,b:Result<Item,()>) {
    x.get(1..).unwrap().read();
    refs.first().unwrap().read();
    for y in x.iter().map(|_|"text"){y.read();}
    b.map(|_|"text").unwrap().read();
    a.map_err(|_|0).unwrap().read();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(edge(&v, "client", "reader")["evidence"][0]["line"], 7);
}

#[test]
fn path_buffer_mutation_requires_writable_access() {
    let r = Repo::new(
        r#"use std::path::PathBuf;
fn f(x:&PathBuf,y:&mut PathBuf) {
    x.push("no");
    y.push("ok");
    let fixed=PathBuf::new();
    fixed.push("no");
    let mut owned=PathBuf::new();
    owned.push("ok");
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn extension_imports_use_real_destinations_and_the_callers_block() {
    let r = Repo::new("mod extension;mod api;mod client;");
    r.put(
        "src/extension.rs",
        r#"pub trait Extra{fn iter(&self)->u8;}
impl Extra for Vec<u8>{fn iter(&self)->u8{1}}"#,
    );
    r.put(
        "src/api.rs",
        "pub use crate::extension::Extra as Access; pub struct Label;",
    );
    r.put(
        "src/client.rs",
        r#"use std::vec::Vec as List;
use crate::api::Label;
pub fn f(v:List<u8>,_:Label) {
    let saved=v.iter();
    {
        use crate::api::Access as _;
        let _:u8=v.iter();
        let _=saved.count();
    }
    let _=v.iter().count();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 4);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    let gaps: Vec<_> = v["graph"]["unresolved"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["reason"] == "method_dispatch")
        .map(|item| item["line"].as_u64().unwrap())
        .collect();
    assert_eq!(gaps, vec![7]);
    r.put(
        "src/client.rs",
        "use std::vec::Vec as List; fn f(v:List<u8>){let _=v.iter().count();}",
    );
    assert_eq!(r.read()["coverage"]["standard_method_calls"], 2);
    r.put(
        "src/client.rs",
        "use crate::extension::Extra as Renamed; fn f(v:Vec<u8>)->u8{v.iter()}",
    );
    assert_eq!(r.read()["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn importing_a_workspace_type_does_not_import_its_sibling_trait() {
    let r = Repo::new("use extra::Token; pub fn f(xs:Vec<u8>,_:Token)->usize{xs.len()}");
    r.put("Cargo.toml","[workspace]\nmembers=['extra']\n[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nextra={path='extra'}\n");
    r.put(
        "extra/Cargo.toml",
        "[package]\nname='extra'\nversion='1.0.0'\nedition='2021'\n",
    );
    r.put("extra/src/lib.rs","pub struct Token; pub trait Count {fn len(self)->u8;} impl Count for Vec<u8>{fn len(self)->u8{1}}");
    assert_eq!(r.read()["coverage"]["standard_method_calls"], 1);
    r.put(
        "src/lib.rs",
        "use extra::{Count as _,Token}; pub fn f(xs:Vec<u8>,_:Token)->u8{xs.len()}",
    );
    assert_eq!(r.read()["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn a_visible_glob_trait_does_not_leak_out_of_its_block() {
    let r = Repo::new(
        r#"mod ext;
fn f(x:[u8;2]){
    { use crate::ext::*; let _:u8=x.iter(); }
    let _=x.iter().count();
}"#,
    );
    r.put(
        "src/ext.rs",
        "pub trait Extra {fn iter(&self)->u8;} impl Extra for [u8;2]{fn iter(&self)->u8{0}}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    let gaps: Vec<_> = v["graph"]["unresolved"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["reason"] == "method_dispatch")
        .map(|item| item["line"].as_u64().unwrap())
        .collect();
    assert_eq!(gaps, vec![3]);
}

#[test]
fn wrapped_self_keeps_the_implementation_namespace() {
    let r = Repo::new("mod model;mod factory;mod reader;mod client;");
    r.put("src/model.rs", "pub struct Token;");
    r.put(
        "src/factory.rs",
        r#"use crate::model::Token as Local;
use std::sync::Arc as Shared;
impl Local {
    pub fn open()->Result<Self,()>{Ok(Local)}
    pub fn start()->Shared<Self>{Shared::new(Local)}
    pub fn again(&self)->Option<Self>{Some(Local)}
    pub async fn later()->Option<Self>{Some(Local)}
}"#,
    );
    r.put(
        "src/reader.rs",
        "impl crate::model::Token {pub fn read(&self){} pub fn write(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Token;
fn f()->Result<(),u8>{
    let x=Token::open().map_err(|_|0)?;
    x.read();
    Token::start().read();
    x.again().unwrap().read();
    Token::start().write();
    Token::later().unwrap().read();
    Ok(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 3);
    let calls = &edge(&v, "client", "reader")["evidence"];
    assert_eq!(
        (calls[0]["line"].as_u64(), calls[2]["line"].as_u64()),
        (Some(4), Some(6))
    );
}

#[test]
fn indexing_requires_a_scalar_index_and_preserves_receiver_access() {
    let r = Repo::new("mod model; mod reader; mod client;");
    r.put("src/model.rs", "pub struct Row;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Row {pub fn read(&self){} pub fn write(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Row;
fn f(rows:&[Row], i:usize, other:std::ops::Range<usize>, mut buf:Vec<Row>)->Option<()> {
    rows[i].read();
    rows[0].read();
    rows.get(i)?.read();
    buf.get(0).expect("item").read();
    buf[i].write();
    rows[i].write();
    rows[other].read();
    rows.get(1..)?.read();
    {let i=0..2; rows[i].read();}
    for row in &rows[1..] {row.read();}
    Some(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 6);
    let sites: Vec<_> = v["graph"]["unresolved"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["reason"] == "method_dispatch")
        .map(|x| x["line"].as_u64().unwrap())
        .collect();
    assert_eq!(sites, vec![8, 9, 10, 11]);
}

#[test]
fn typed_closure_items_do_not_escape_or_survive_unknown_transforms() {
    let r = Repo::new("mod model;mod reader;mod client;");
    r.put("src/model.rs", "pub struct Item;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Item {pub fn value(&self)->u8{1}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Item;
fn f(x:&[Item], y:&str) {
    let _=x.iter().map(|y| y.value()).count();
    x.iter().for_each(|item|{let _=item.value();});
    y.value();
    let _=x.iter().map(|_|"text").map(|v|v.value()).count();
    x.iter().for_each(|v|{let v="text";v.value();});
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 2);
    let calls = &edge(&v, "client", "reader")["evidence"];
    assert_eq!(calls[0]["line"], 3);
    assert_eq!(calls[1]["line"], 4);
}

#[test]
fn lifetime_parameters_must_be_free_distinct_and_exhaustive() {
    let r = Repo::new("mod domain;mod provider;mod client;");
    r.put(
        "src/domain.rs",
        "pub struct Pair<'a,'b>(pub &'a str,pub &'b str);",
    );
    r.put(
        "src/client.rs",
        "fn f(x:&crate::domain::Pair<'_, '_>){x.read();}",
    );
    for (selector, count) in [
        ("impl<'a,'b> crate::domain::Pair<'a,'b>", 1),
        ("impl<'a> crate::domain::Pair<'a,'a>", 0),
        ("impl<'a> crate::domain::Pair<'static,'a>", 0),
        ("impl<'a:'b,'b> crate::domain::Pair<'a,'b>", 0),
        ("impl<'a,'b> crate::domain::Pair<'a,'b> where 'b:'a", 0),
    ] {
        r.put(
            "src/provider.rs",
            &format!("{selector} {{pub fn read(&self){{}}}}"),
        );
        let v = r.read();
        assert_eq!(v["coverage"]["local_method_calls"], count, "{selector}");
        if count == 1 {
            assert_eq!(edge(&v, "client", "provider")["kinds"]["method"], 1);
        }
    }
}

#[test]
fn proven_macro_results_obey_the_existing_namespace_policy() {
    let r = Repo::new(
        r#"fn f(){
    let message=format!("hello {}",1);
    let _=message.clone();
    let mut list=vec![1,2];
    list.push(3);
    let _=list.iter().count();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 4);
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 2);
    r.put(
        "src/lib.rs",
        r#"macro_rules! format {()=>{42}}
macro_rules! vec {()=>{42}}
fn f(){format!().clone(); vec!().iter(); ::std::format!("ok").clone();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["opaque_macro_calls"], 2);
}

#[test]
fn numbers_strings_timers_and_cell_guards_have_bounded_signatures() {
    let r = Repo::new(
        r#"use std::{time::Instant,cell::{RefCell,Ref},rc::Rc};
struct Item;
impl Item {fn read(&self){} fn edit(&mut self){}}
fn f(n:usize,x:f64,s:&str,cell:&Rc<RefCell<Item>>,guard:Ref<'_,Item>){
    let _=n.saturating_sub(1).min(10);
    let _=x.max(0.0).min(1.0);
    let _=s.split(' ').count();
    let _=Instant::now().elapsed().as_secs();
    cell.borrow().read();
    guard.read();
    guard.edit();
    x.max();
    n.min(1,2);
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 9);
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
}

#[test]
fn an_impl_omitting_a_defaulted_parameter_cannot_be_universal() {
    let r = Repo::new("mod model;mod limited;mod client;");
    for (definition, actual) in [
        ("pub struct Token<'a,T=u8>(pub &'a T);", "Token<'_,u16>"),
        (
            "pub struct Token<'a,const N:usize=1>(pub &'a [u8;N]);",
            "Token<'_,2>",
        ),
    ] {
        r.put("src/model.rs", definition);
        r.put(
            "src/limited.rs",
            "impl<'a> crate::model::Token<'a> {pub fn read(&self){}}",
        );
        r.put(
            "src/client.rs",
            &format!("fn f(x:&crate::model::{actual}){{x.read();}}"),
        );
        let v = r.read();
        assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
        assert!(v["graph"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["to"] != "limited"));
    }
}

#[test]
fn a_slice_trait_does_not_claim_an_element_method_or_override_value_precedence() {
    let r = Repo::new("mod model;mod reader;mod client;");
    r.put("src/model.rs", "#[derive(Copy,Clone)] pub struct Row;");
    r.put("src/reader.rs","impl crate::model::Row {pub fn read(&self)->u8{1} pub fn into(&self)->u8{0} pub fn open()->Option<Self>{Some(Self)}}");
    r.put(
        "src/client.rs",
        r#"use crate::model::Row;
trait Batch{fn read(&self)->u32;}
impl Batch for [Row]{fn read(&self)->u32{0}}
fn f(rows:&[Row],i:usize){
    let _:u8=rows[i].read();
    let _:u32=rows[1..].read();
    let _:Row=rows[0].into();
    let _:Row=Row::open().unwrap().into();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(edge(&v, "client", "reader")["evidence"][0]["line"], 5);
    r.put(
        "src/client.rs",
        r#"use crate::model::Row;
trait ByValue{fn read(self)->u32;}
impl<T> ByValue for T{fn read(self)->u32{1}}
fn f(rows:&[Row]){let _:u32=rows[0].read();}"#,
    );
    assert_eq!(r.read()["coverage"]["local_method_calls"], 0);
}

#[test]
fn vec_macro_clone_cannot_reach_a_homonymous_project_method() {
    let r = Repo::new("mod other; fn f(){let x=vec![1u8];let _=x.clone();}");
    r.put(
        "src/other.rs",
        "pub struct X; impl X {pub fn clone(&self){}}",
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["graph"]["edges"], serde_json::json!([]));
}

#[test]
fn consuming_iterator_defaults_precede_an_inherent_auto_borrow() {
    let r = Repo::new("mod model;mod client;mod decoy;");
    r.put(
        "src/model.rs",
        r#"#[derive(Copy,Clone)] pub struct Row;
impl Iterator for Row{type Item=u8;fn next(&mut self)->Option<u8>{None}}
impl Row{pub fn open()->Option<Self>{Some(Self)}}"#,
    );
    r.put(
        "src/decoy.rs",
        "impl crate::model::Row{pub fn count(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Row;
fn f(x:&[Row]){
    let _:usize=x[0].count();
    let _:usize=Row::open().unwrap().count();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert!(v["graph"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["to"] != "decoy"));
}

#[test]
fn a_shadowed_usize_or_custom_index_is_not_an_element_selector() {
    let r = Repo::new("mod model;mod reader;mod client;");
    r.put("src/model.rs", "pub struct Row; pub struct Key;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Row{pub fn read(&self)->u8{0}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::{Key as usize,Row};
impl std::ops::Index<usize> for Vec<Row>{
    type Output=str;
    fn index(&self,_:usize)->&str{""}
}
fn f(x:Vec<Row>,k:usize){x[k].read();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn shared_cell_borrow_does_not_infer_a_mutable_guard_or_competing_borrow() {
    let r = Repo::new("mod model;mod client;mod reader;");
    r.put("src/model.rs", "pub struct Row;");
    r.put(
        "src/reader.rs",
        "impl crate::model::Row {pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    let source="use std::cell::RefCell; use crate::model::Row;\nfn f(c:&RefCell<Row>){c.borrow().read();c.borrow().edit();}";
    r.put("src/client.rs", source);
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    r.put(
        "src/client.rs",
        &format!("use std::borrow::Borrow as _;\n{source}"),
    );
    assert_eq!(r.read()["coverage"]["local_method_calls"], 0);
}

#[test]
fn typed_casts_and_format_arguments_keep_exact_call_counts() {
    let r = Repo::new(
        r#"struct Item; impl Item{fn read(&self)->u8{1}}
fn f(x:&Item,n:u8){
    let s=format!("value: {}",x.read());
    let _=s.clone();
    let _=(n as usize).saturating_add(1);
    let _=(n as f64).abs();
    let _=n.unknown().abs();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["method_calls"], 6);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["standard_method_calls"], 3);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 1);
}

#[test]
fn tuple_returns_keep_slot_origin_arity_and_shared_access() {
    let r = Repo::new("mod left;mod right;mod make;mod client;");
    r.put(
        "src/left.rs",
        "pub struct X;impl X{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put("src/right.rs", "pub struct X;impl X{pub fn read(&self){}}");
    r.put("src/make.rs","use crate::left::X as A;use crate::right::X as B;pub fn pair()->Result<(A,B),()>{Ok((A,B))}");
    r.put(
        "src/client.rs",
        r#"use crate::right::X as A;
fn check(p:&(crate::left::X,A))->Result<(),()> {
 let (_,b)=crate::make::pair()?;
 b.read();
 crate::make::pair()?.0.read();
 let (a,_)=p;
 a.read();
 a.edit();
 let (..,tail)=p;
 tail.read();
 let (x,)=p;
 x.read();
 Ok(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 3);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(edge(&v, "client", "left")["kinds"]["method"], 2);
    assert_eq!(edge(&v, "client", "right")["kinds"]["method"], 1);
}

#[test]
fn self_factory_and_preserved_success_require_known_output() {
    let r = Repo::new(
        r#"struct Item; impl Item{
 fn new()->Self{Self}
 fn read(&self){}
 fn edit(&mut self){}
 async fn delayed()->Self{Self}
 fn run(v:&Option<Item>,mut w:Option<Item>)->Result<(),()>{
   Self::new().read();
   Self::new(1).read();
   Self::delayed().read();
   v.as_ref().ok_or(())?.read();
   v.as_ref().ok_or(())?.edit();
   w.take().ok_or_else(||())?.read();
   w.map(|_| 0u8).ok_or(())?.read();
   Ok(())
 }
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 3);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
    assert_eq!(v["coverage"]["standard_method_calls"], 8);
}

#[test]
fn concrete_clone_and_library_returns_respect_namespace_and_edition() {
    let r = Repo::new("mod model;mod copier;mod client;");
    r.put("src/model.rs", "pub struct A;impl A{pub fn read(&self){}}");
    r.put(
        "src/copier.rs",
        "impl Clone for crate::model::A{fn clone(&self)->Self{Self}}",
    );
    let source = r#"type Reply<'a,T>=Result<(T,&'a str),()>;
 fn parse(x:&str)->Reply<'_,u8>{Ok((1,x))}
 fn f(a:crate::model::A,x:u64){
 a.clone().read();
 u32::try_from(x).unwrap_or(0);
 i64::from(1u8).saturating_mul(2);
 parse("").map_err(|_|false);
 }"#;
    r.put("src/client.rs", source);
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    assert_eq!(edge(&v, "client", "copier")["kinds"]["method"], 1);
    assert_eq!(v["coverage"]["standard_method_calls"], 3);
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\nedition='2018'\n",
    );
    r.put("src/copier.rs","trait Clone{fn clone(&self)->Self;}impl Clone for crate::model::A{fn clone(&self)->Self{Self}}");
    r.put(
        "src/client.rs",
        &format!("struct Result<A,B>(A,B);\n{source}"),
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
}

#[test]
fn forwarding_macro_requires_exact_body_and_unique_origin_even_with_cache() {
    let r = Repo::new("mod writer;mod client;");
    let def = r#"pub struct Sink;impl Sink{pub fn emit(&mut self,n:u8,s:&str){}}
 #[macro_export] macro_rules! note { ($s:expr, $l:expr, $($a:tt)*) => {{ let _ = $s.emit($l, &format!($($a)*)); }}; }"#;
    r.put("src/writer.rs", def);
    let src = r#"use crate::note;fn f(x:&mut crate::writer::Sink,n:u8){note!(x,1,"{}",n.saturating_add(1));}"#;
    r.put("src/client.rs", src);
    let mut cache = CaptureCache::default();
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["analyzed_macro_calls"], 1);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(edge(&v, "client", "writer")["kinds"]["method"], 1);
    r.put("src/writer.rs", &def.replace("let _", "let _ = 1; let _"));
    let v = cache.capture(&r.0).unwrap();
    assert_eq!(v["coverage"]["opaque_macro_calls"], 1);
    assert_eq!(v["coverage"]["method_calls"], 0);
    r.put("src/writer.rs", def);
    r.put(
        "src/client.rs",
        &format!("macro_rules! format{{($($t:tt)*)=>{{\"\"}};}}\n{src}"),
    );
    assert_eq!(r.read()["coverage"]["method_calls"], 0);
}

#[test]
fn reference_clones_and_enum_variants_do_not_select_a_hidden_method() {
    let r = Repo::new(
        r#"struct Item; impl Item {fn clone(&self)->u8{1} fn read(&self)->u8{1}}
 struct Node; impl Clone for Node{fn clone(&self)->Self{Self}}
 trait Get<'a>{fn get(&self)->&'a Node;}
 impl<'a> Get<'a> for &'a Node {fn get(&self)->&'a Node{self.clone()}}
 fn f(t:(&&Item,u8),v:&Node,ref w:&Node) {
 let _: &Item=t.0.clone();
 let ref a=v;
 let _: &Node=a.clone();
 let _: &Node=w.clone();
 let _:Node=v.clone();
 }
 enum Tag{new()}
 impl Tag{fn new()->Item{Item} fn run(){let _:u16=Self::new().read();} fn read(&self)->u16{2}}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 5);
}

#[test]
fn forwarded_arguments_stop_at_hidden_bindings_and_conditional_imports() {
    let r = Repo::new(
        r#"
 #[macro_export] macro_rules! note { ($s:expr, $l:expr, $($a:tt)*) => {{ let _ = $s.emit($l, &format!($($a)*)); }}; }
 #[macro_export] macro_rules! quiet { ($($a:tt)*)=>{{}};}
 mod client;"#,
    );
    for change in [
        r#"#[cfg(target_pointer_width="64")]use crate::quiet as note;"#,
        "macro_rules! bind {($n:ident)=>{let $n=Sink;};} bind!(x);",
    ] {
        let src = r#"use crate::note;struct Sink;impl Sink{fn emit(&self,n:u8,s:&str){}}
 fn f(x:&Sink,n:u8){CHANGE note!(x,1,"{}",n.saturating_add(1));}"#;
        r.put("src/client.rs", &src.replace("CHANGE", change));
        let v = r.read();
        assert_eq!(v["coverage"]["method_calls"], 0);
        assert_eq!(v["coverage"]["forwarded_macro_calls"], 0);
    }
}

#[test]
fn legacy_absolute_alias_can_designate_a_local_core_module() {
    let r = Repo::new(
        r#"pub mod core{pub mod result{pub enum Result<T,E>{Good(T),Bad(E)}
 impl<T,E> Result<T,E>{pub fn map_err(&self,_:())->bool{true}}}}
 type Reply<'a,T>=::core::result::Result<(T,&'a str),()>;
 fn parse(x:&str)->Reply<'_,u8>{::core::result::Result::Good((1,x))}
 fn f(x:&str)->bool{parse(x).map_err(())}"#,
    );
    r.put(
        "Cargo.toml",
        "[package]\nname='app'\nversion='1.0.0'\nedition='2015'\n",
    );
    assert_eq!(r.read()["coverage"]["standard_method_calls"], 0);
}

#[test]
fn caller_supplied_macro_pattern_invalidates_the_prior_receiver_only_in_its_block() {
    let r = Repo::new(
        r#"struct X;impl Clone for X{fn clone(&self)->Self{Self}}
 macro_rules! bind { ($n:ident, $v:expr) => {let $n=$v;};}
 fn f(x:&X){
   {bind!(x,&x);let _:&X=x.clone();}
   let _:X=x.clone();
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
}

#[test]
fn map_values_keep_their_provider_and_entry_access() {
    let r = Repo::new("mod key;mod value;mod reader;mod client;");
    r.put(
        "src/key.rs",
        "#[derive(Hash,Eq,PartialEq)]pub struct Key;impl Key{pub fn read(&self){}}",
    );
    r.put("src/value.rs", "pub struct Value;");
    r.put(
        "src/reader.rs",
        "impl crate::value::Value{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use std::collections::HashMap;
use crate::{key::Key,value::Value};
fn inspect(m:&mut HashMap<Key,Value>,k:Key)->Option<()>{
 m.get(&k)?.read();
 m.get(&k)?.edit();
 m.entry(k).or_insert(Value).edit();
 Some(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 4);
    assert_eq!(v["coverage"]["local_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 2);
}

#[test]
fn pair_alias_uses_the_actual_slot_and_argument_namespace() {
    let r = Repo::new("mod origin;mod reader;mod client;");
    r.put(
        "src/origin.rs",
        r#"pub struct Row;impl Row{pub fn read(&self){}}
 pub type Pair<T>=(Row,T);
 pub type Parsed<'a,T>=Result<(T,&'a str),()>;"#,
    );
    r.put(
        "src/reader.rs",
        "impl crate::client::Row{pub fn read(&self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::origin::{Pair,Parsed};
pub struct Row;
fn inspect(p:Pair<Row>,q:Parsed<'_,Row>)->Result<(),()> {
 let (a,b)=p;
 a.read();
 b.read();
 let (c,_)=q.map_err(|_|())?;
 c.read();
 Ok(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 3);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 2);
    assert_eq!(edge(&v, "client", "origin")["kinds"]["method"], 1);
}

#[test]
fn dynamic_calls_keep_only_the_proven_any_return() {
    let r = Repo::new(
        r#"use std::any::Any;
trait Source{fn view(&self)->&dyn Any; fn edit(&mut self)->&mut dyn Any;}
fn f(x:&mut dyn Source){
 x.view().downcast_ref::<u32>().unwrap();
 x.edit().downcast_mut::<u32>().unwrap();
 x.view().downcast_mut::<u32>();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["standard_method_calls"], 4);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
}

#[test]
fn debug_builders_have_distinct_arities_and_mutability() {
    let r = Repo::new(
        r#"use std::fmt;
fn render(f:&mut fmt::Formatter<'_>, shared:&fmt::Formatter<'_>){
 let mut b=f.debug_struct("Row");
 b.field("id",&42).finish();
 b.field(&42);
 shared.debug_list();
 f.debug_tuple("Row").field(&42).finish();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 6);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn typed_constants_and_time_calls_respect_shadows() {
    let r = Repo::new(
        r#"use std::time::SystemTime;
const LIMIT:u16=50;
fn f(t:SystemTime,m:&std::fs::Metadata) {
 LIMIT.saturating_sub(2);
 t.duration_since(SystemTime::UNIX_EPOCH).unwrap();
 m.len().saturating_mul(512);
 {let LIMIT=unknown();LIMIT.saturating_sub(1);}
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 5);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn projections_require_an_unambiguous_declaration() {
    let r = Repo::new(
        r#"struct Row; impl Row{fn read(&self)->u8{1} fn into(&self)->u8{1}}
 struct Other;impl Other{fn read(&self)->u32{2}}
 trait Build{type Out<T>;}
 impl Build for Row{type Out<T>=(Other,Row);}
 type Pair<T: Build>=T::Out<(T,Other)>;
 fn f(p:Pair<Row>,m:&mut std::collections::HashMap<u8,Row>){
 let _:u32=p.0.read();
 let _:&mut Row=m.entry(1).or_insert(Row).into();
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn competing_trait_cannot_supply_a_dynamic_return() {
    let r = Repo::new(
        r#"trait View{fn expose(&self)->&dyn std::any::Any;}
 trait Redirect{fn expose(self)->Shadow;}
 struct Shadow;
 impl Redirect for &mut dyn View{fn expose(self)->Shadow{Shadow}}
 impl Shadow{fn downcast_ref<T>(&self)->Option<T>{None}}
 fn read(x:&mut dyn View){x.expose().downcast_ref::<u16>().unwrap();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
}

#[test]
fn glob_or_opaque_binding_cannot_prove_a_numeric_constant() {
    let r = Repo::new(
        r#"const LIMIT:u16=50;
 mod other{pub struct Row;impl Row{pub fn saturating_sub(&self,_:u8)->bool{false}} pub const LIMIT:Row=Row;pub fn helper(){}}
 fn glob()->bool{use crate::other::*;helper();LIMIT.saturating_sub(1)}
 fn opaque()->bool{macro_rules! def{($id:ident)=>{const $id:crate::other::Row=crate::other::Row;}}def!(LIMIT);LIMIT.saturating_sub(1)}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn unix_metadata_extension_is_scoped_to_the_importing_block() {
    let r = Repo::new(
        r#"fn f(m:&std::fs::Metadata) {
 {use std::os::unix::fs::MetadataExt as _; m.blocks().saturating_mul(512);}
 m.blocks();
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn mutable_cell_projection_requires_a_writable_guard() {
    let r = Repo::new(
        r#"use std::cell::RefCell;
 struct Row;impl Row{fn edit(&mut self){}}
 fn f(c:&RefCell<Row>){
 let v=&mut *c.borrow_mut();v.edit();
 let g=c.borrow_mut();let w=&mut *g;w.edit();
 let x=&*c.borrow_mut();x.edit();
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 3);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn inherited_signature_keeps_dynamic_dispatch_unknown_and_projects_rows() {
    let r = Repo::new("mod api;mod model;mod reader;mod client;");
    r.put("src/model.rs", "pub struct Row;");
    r.put("src/api.rs","use crate::model::Row;pub trait Load{fn rows(&self,n:usize)->Result<Vec<Row>,()>;}pub trait Store:Load{}");
    r.put(
        "src/reader.rs",
        "impl crate::model::Row{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::api::Store;
struct Row;
fn f(x:&dyn Store)->Result<(),()>{
 let rows=x.rows(1)?;
 for item in &rows{item.read();item.edit();}
 x.rows().unwrap();
 Ok(())
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["standard_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 1);
}

#[test]
fn trait_output_requires_a_unique_synchronous_signature() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn read(&self){}}
 trait A{fn load(&self)->Row;} trait B{fn load(&self)->Row;}
 trait Both:A+B{} trait Later{async fn load(&self)->Row;}
 fn f(x:&dyn Both, y:&dyn Later){x.load().read();y.load().read();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
}

#[test]
fn enum_payload_borrow_and_owner_follow_the_matching_variant() {
    let r = Repo::new("mod model;mod reader;mod client;");
    r.put(
        "src/model.rs",
        "pub struct Meter;pub enum Node{Value(Meter),Empty}",
    );
    r.put(
        "src/reader.rs",
        "impl crate::model::Meter{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::model::Node as State;
struct Meter;enum Other{Value(Meter)}
fn inspect(cell:&std::cell::RefCell<State>){
 let g=cell.borrow();
 match &*g{State::Value(x)=>{x.read();x.edit();},_=>{}}
 if let Other::Value(x)=&*g{x.read();}
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(edge(&v, "client", "reader")["kinds"]["method"], 1);
}

#[test]
fn primitive_arithmetic_needs_compatible_numeric_operands() {
    let r = Repo::new(
        r#"struct Curve{gain:f64}struct Bias;
fn f(x:f64,c:&Curve,b:Bias,y:f32){
 let v=(-(x-1.0)*c.gain).exp();
 (v/x).abs();
 (x+b).abs();
 (b-x).sqrt();
 (1.0+2.0).sqrt();
 (x+y).abs();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
}

#[test]
fn raw_pointer_methods_distinguish_mutability_arity_and_terminal_reads() {
    let r = Repo::new(
        r#"unsafe fn inspect(mut p:*const u8,q:*mut u8){
 q.add(1).cast::<u16>().write_unaligned(2);
 p.wrapping_sub(1).write(1);
 p.read().is_null();
 p.offset();
}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 5);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
    assert_eq!(v["coverage"]["local_method_calls"], 0);
}

#[test]
fn standard_path_and_none_bindings_do_not_leak_into_shadows() {
    let r = Repo::new(
        r#"fn f(p:&std::path::Path){
 let mut v=None;
 v=Some(1u8);
 v.expect("value");
 p.parent().unwrap().to_path_buf();
 p.symlink_metadata().unwrap().is_file();
 {use crate::fake::None; None.expect("other");}
}
mod fake{pub struct None;}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 7);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn shared_map_iterators_bind_the_key_and_value_without_granting_write_access() {
    let r = Repo::new("mod key;mod value;mod client;");
    r.put(
        "src/key.rs",
        "pub struct Key;impl Key{pub fn name(&self){}}",
    );
    r.put(
        "src/value.rs",
        "pub struct Value;impl Value{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::{key::Key,value::Value};
 fn sample(rows:&std::collections::HashMap<Key,Value>){
 for (k,v) in rows.iter(){k.name();v.read();v.edit();}
 rows.iter().for_each(|(k,v)| {k.name();v.read();});
 let (_,v)=rows.iter().next().unwrap();
 v.read();
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 5);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
    assert_eq!(edge(&v, "client", "key")["kinds"]["method"], 2);
    assert_eq!(edge(&v, "client", "value")["kinds"]["method"], 3);
}

#[test]
fn supertrait_collisions_and_implicit_conversions_withhold_the_output() {
    let r = Repo::new(
        r#"struct A;impl A{fn read(&self)->u8{1}}
 struct B;impl B{fn read(&self)->u32{2}}
 mod api{pub trait Parent{fn row(&mut self)->crate::B;}
 pub trait Source:Parent{fn row(&self)->crate::A;}}
 trait Feed{fn into_iter(&self)->A;}
 impl Iterator for B{type Item=();fn next(&mut self)->Option<()>{None}}
 impl IntoIterator for &mut (dyn Feed + '_){type Item=();type IntoIter=B;fn into_iter(self)->B{B}}
 fn f(x:&mut dyn api::Source,y:&mut dyn Feed){x.row().read();y.into_iter().read();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 0);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 4);
}

#[test]
fn binding_macros_remain_opaque_through_renaming_and_forwarding() {
    let r = Repo::new(
        r#"macro_rules! bind {($id:ident)=>{let $id=Bias;}}
 struct Bias;
 fn alias(x:f64,y:f64){use bind as replace;replace!(x);(x+y).abs();}
 fn relay(x:f64,y:f64){macro_rules! pass{($n:ident)=>{bind!($n);}} pass!(y);(x+y).abs();}
 fn clean(x:f64,y:f64){(x+y).abs();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn range_collect_and_let_else_follow_proven_inputs() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn read(&self){}}
 fn f(n:usize,v:Option<Row>){
 let _:Vec<_>=(0..n).map(|i|i).collect();
 let Some(row)=v else{return;};row.read();
 (0..unknown()).map(|x|x);
 }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn layered_variant_and_unknown_implementations_do_not_guess_a_provider() {
    let r = Repo::new(
        r#"struct Item;impl Item{fn into(&self)->u8{1}}
 enum Node{V(&'static &'static Item)}
 fn inspect(n:Node)->&'static &'static Item{match n{Node::V(x)=>x.into()}}
 struct Wrapper<T>(T);impl<T> Wrapper<T>{fn consume(self){}}
 trait Build<T>{fn build(self)->Wrapper<T>;}
 fn examine(x:impl Build<u8>){x.build().consume();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(v["coverage"]["local_method_calls"], 1);
}

#[test]
fn filesystem_results_require_standard_paths() {
    let r = Repo::new(
        r#"use std::fs::metadata;
 fn f(p:&std::path::Path){
 metadata(p).unwrap().is_file();
 p.extension().unwrap().to_string_lossy().into_owned();
 {use crate::fake::metadata;metadata(p).unwrap();}
 }
 mod fake{pub fn metadata(_: &std::path::Path) {}}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 6);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn scoped_impl_selects_the_body_and_its_return() {
    let r = Repo::new("mod api;mod model;mod engine;mod other;mod client;");
    r.put(
        "src/model.rs",
        "pub struct X;pub struct Row;impl Row{pub fn read(&self){}}",
    );
    r.put(
        "src/api.rs",
        "pub trait Get{fn row(&self)->crate::model::Row;}",
    );
    r.put("src/engine.rs","impl crate::api::Get for crate::model::X{fn row(&self)->crate::model::Row{crate::model::Row}}");
    r.put(
        "src/other.rs",
        "pub trait Alt{fn row(&self);}impl Alt for crate::model::X{fn row(&self){}}",
    );
    r.put(
        "src/client.rs",
        r#"fn f(x:&crate::model::X){
        {use crate::api::Get as _; x.row().read();}
        {use crate::other::Alt; x.row();}
        {use crate::other::Alt; use crate::api::Get; x.row();}
        x.row();
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    for target in ["model", "engine", "other"] {
        assert_eq!(edge(&v, "client", target)["kinds"]["method"], 1);
    }
}

#[test]
fn pointer_extension_requires_the_right_receiver_and_scope() {
    let r = Repo::new("mod ext;mod client;");
    r.put("src/ext.rs","pub trait Metric{fn as_usize(self)->usize;}impl<T> Metric for *const T{fn as_usize(self)->usize{0}}");
    r.put(
        "src/client.rs",
        r#"fn f(x:*const u8){
        {use crate::ext::Metric; x.as_usize(); x.as_usize(0);}
        x.as_usize();
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
    assert_eq!(edge(&v, "client", "ext")["kinds"]["method"], 1);
}

#[test]
fn owned_enumeration_distinguishes_shared_and_mutable_items() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn edit(&mut self){}}
    fn f(xs:Vec<Row>){
        for (_,mut row) in xs.iter().enumerate(){ row.edit(); }
        for (_,mut row) in xs.into_iter().enumerate(){ row.edit(); }
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn bound_iteration_resolves_named_fields_only_for_the_standard_trait() {
    let r = Repo::new(
        r#"struct Row{item:Item}struct Item;impl Item{fn read(&self){}}
    fn f<I>(rows:I) where I:IntoIterator<Item=Row>{for Row{item} in rows{item.read();}}
    mod faux{pub trait IntoIterator{type Item;}}
    fn g<I:faux::IntoIterator<Item=Row>>(rows:I){for Row{item} in rows{item.read();}}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 1);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn standard_collection_evidence_stops_at_dynamic_dispatch() {
    let r = Repo::new(
        r#"trait Job{fn run(&mut self);}
    fn make<T>(_:T)->Vec<T>{loop{}}
    fn f(xs:&[u8], jobs:&mut Vec<Box<dyn Job>>,mut labels:Vec<String>){
        labels.insert(0,String::new());
        labels.join(",");
        make(1).into_iter().map(|x|x);
        for (i,_) in xs.iter().enumerate(){jobs[i].as_mut().run();}
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 7);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn extension_priority_and_hidden_competitors_prevent_false_links() {
    let r = Repo::new(
        r#"#[derive(PartialEq,Eq,PartialOrd,Ord)] struct N(u8);
    trait Alt{fn max(&self,x:N)->bool;}impl Alt for N{fn max(&self,_:N)->bool{false}}
    fn f(x:N,y:N){let _:N=x.max(y);}
    struct It;impl Iterator for It{type Item=u8;fn next(&mut self)->Option<u8>{None}}
    trait Step{fn step_by(&self,n:usize)->bool;}impl Step for It{fn step_by(&self,_:usize)->bool{false}}
    fn g(x:It){let _:std::iter::StepBy<It>=x.step_by(2);}
    mod a{pub trait A{fn pick(&self)->u8;}impl A for crate::N{fn pick(&self)->u8{1}}}
    mod b{pub trait B{fn pick(self)->u16;}impl B for crate::N{fn pick(self)->u16{2}}}
    mod pre{pub use crate::b::B as _;}
    mod c{use crate::{a::A,pre::*}; fn h(x:crate::N)->u16{x.pick()}}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
}

#[test]
fn pointer_trait_does_not_override_an_unrelated_local_binding() {
    let r = Repo::new(
        r#"trait Address{fn as_usize(self)->usize;}
        impl<T> Address for *const T{fn as_usize(self)->usize{0}}
        struct Local;impl Local{fn as_usize(&self)->bool{true}}
        fn f(x:*const u8,other:Local){{let x=other;let _:bool=x.as_usize();}let _:usize=x.as_usize();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["local_method_calls"], 2);
}

#[test]
fn layers_and_conditional_imports_can_change_the_provider() {
    let r = Repo::new(
        r#"struct Item;impl Item{fn into(&self)->u8{1}}
    fn f<I:IntoIterator<Item=&'static &'static Item>>(v:I){
       for x in v{let _:&'static &'static Item=x.into();}
    }
    #[cfg(target_pointer_width="64")] use crate::fake::Parcel as Box;
    mod fake{pub struct Parcel<T>(pub T);impl<T> Parcel<T>{pub fn as_ref(&self)->bool{true}}}
    fn g(x:Box<u8>){let _:bool=x.as_ref();}"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["unresolved_method_calls"], 2);
}

#[test]
fn map_defaults_do_not_inherit_the_success_type() {
    let r = Repo::new(
        r#"fn f(t:std::time::SystemTime,p:&std::path::Path) {
        t.elapsed().map_or_else(|e|e.as_secs(), |d|d.as_secs());
        p.file_name().map_or_else(String::new,|n|n.to_string_lossy().into_owned());
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 7);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

#[test]
fn standard_flush_needs_a_writable_receiver_and_the_write_trait() {
    let r = Repo::new(
        r#"trait Log{fn flush(&mut self);}struct Local;impl Log for Local{fn flush(&mut self){}}
    fn f(file:&mut std::fs::File,shared:&std::fs::File,log:&mut dyn Log){
        {use std::io::Write;file.flush();std::io::stdout().flush();shared.flush();log.flush();}
        file.flush();
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 2);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 3);
}

#[test]
fn numeric_conversions_keep_a_known_float_family() {
    let r = Repo::new(
        r#"fn f(x:u8,factor:f32){
        (f32::from(x)*factor).round();
        2.0_f32.mul_add(factor,1.0).rem_euclid(1.0);
        unknown().rem_euclid(1.0);
    }"#,
    );
    let v = r.read();
    assert_eq!(v["coverage"]["standard_method_calls"], 3);
    assert_eq!(v["coverage"]["unresolved_method_calls"], 1);
}

fn method_gaps(report: &Value) -> Vec<u64> {
    report["graph"]["unresolved"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["reason"] == "method_dispatch")
        .map(|item| item["line"].as_u64().unwrap())
        .collect()
}

#[test]
fn variant_slots_keep_their_declaring_module_and_exact_position() {
    let r = Repo::new(
        "mod left;mod right;mod client;pub enum Pair<T>{Both(left::Row,right::Row,Vec<T>)}",
    );
    r.put(
        "src/left.rs",
        "pub struct Row;impl Row{pub fn read(&self){}}",
    );
    r.put(
        "src/right.rs",
        "pub struct Row;impl Row{pub fn read(&self){} pub fn edit(&mut self){}}",
    );
    r.put(
        "src/client.rs",
        r#"use crate::Pair;
    fn f<T>(p:&Pair<T>){
        // Each read must use the implementation for its own slot.
        if let Pair::Both(a,b,xs)=p{
            a.read();
            b.read();
            b.edit();
            xs.len();
        }
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [7]);
    for (provider, line) in [("left", 5), ("right", 6)] {
        assert_eq!(edge(&v, "client", provider)["evidence"][0]["line"], line);
    }
}

#[test]
fn typed_fold_tracks_both_parameters_and_split_slices() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn read(&self){}fn edit(&mut self){}}
    fn f(xs:&[Row]){
        let (head,tail)=xs.split_at(1);
        head.iter().fold(Vec::new(), |mut acc,row| {
            row.read();
            row.edit();
            acc.push(0);
            acc
        });
        tail.iter().map(|_|0).fold(Vec::new(), |acc,row|{
            acc.push(0);
            row.read();
            acc
        });
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [6, 11, 12]);
}

#[test]
fn iterator_adapters_and_nested_slots_keep_only_proven_items() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn read(&self){}}
    fn f(xs:Vec<(u8,Row)>){
        for (_,(_,row)) in xs.into_iter().skip(1).take(4).filter(|_|true).enumerate(){
            row.read();
        }
    }
    fn g(v:Result<Row,u8>,w:Option<Row>){
        v.is_ok_and(|r|{r.read();true});
        v.is_err_and(|e|{e.read();true});
        w.is_some_and(|r|{r.read();true});
        w.is_none_or(|r|{r.read();true});
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [9]);
}

#[test]
fn boxed_implementations_require_a_concrete_target_and_visible_trait() {
    let r=Repo::new("mod engine;mod client;mod api;pub struct Model;impl Model{pub fn new()->Box<Self>{Box::new(Self)}}");
    r.put("src/api.rs", "pub trait Get{fn get(&self);}");
    r.put(
        "src/engine.rs",
        "impl crate::api::Get for crate::Model{fn get(&self){}}",
    );
    r.put(
        "src/client.rs",
        r#"fn f(d:Box<dyn crate::api::Get>){
        let x=crate::Model::new();
        {use crate::api::Get as _; x.get();}
        x.get();
        d.get();
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [4, 5]);
    assert_eq!(edge(&v, "client", "engine")["kinds"]["method"], 1);
}

#[test]
fn implicit_guard_projection_obeys_write_access() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn edit(&mut self){}}
    fn f(cell:&std::cell::RefCell<Row>){
        cell.borrow_mut().edit();
        let guard=cell.borrow_mut();
        guard.edit();
        let mut writable=cell.borrow_mut();
        writable.edit();
        cell.borrow().edit();
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [5, 8]);
}

#[test]
fn hidden_trait_and_generic_return_respect_lexical_types() {
    let r = Repo::new(
        r#"mod elsewhere{pub trait Sink{fn send(self);}impl Sink for u8{fn send(self){}}}
    struct Log;impl Log{fn send(&mut self){}}
    fn score<T>(_:T)->f64{1.0}
    fn identity<T>(v:T)->T{v}
    fn f(mut x:Log){
        x.send();
        score(0).max(0.0);
        identity(x).send();
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [8]);
}

#[test]
fn standard_text_time_and_path_results_are_bounded() {
    let r = Repo::new(
        r#"fn f(s:&str, p:&std::path::Path,t:std::time::SystemTime,d:std::time::Duration){
        s.chars().next().unwrap().is_lowercase();
        s.split('.').peekable().next().expect("part").to_string();
        s.repeat(2).as_str();
        p.strip_prefix(p).unwrap().components().map(|c|c.as_os_str().to_string_lossy().to_ascii_lowercase());
        p.as_os_str().as_encoded_bytes().len();
        t.checked_add(d).unwrap().elapsed();
        s.chars().map(|_|0).next().unwrap().is_lowercase();
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [8]);
}

#[test]
fn receiver_precedence_can_hide_the_inner_method() {
    let r = Repo::new(
        r#"struct Model;
    impl Model{fn read(&self)->u8{0}fn flush(&mut self)->u8{1}}
    trait Outer{fn read(&self)->u16{2}}impl Outer for Box<Model>{}
    mod other{pub trait Alt:Sized{fn flush(self)->u16{2}}impl Alt for crate::Model{}}
    fn f(x:Box<Model>,mut y:Model){
        let _:u16=x.read();
        {#[cfg(target_pointer_width="64")] use crate::other::Alt as _; y.flush();}
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [6, 7]);
}

#[test]
fn a_fold_seed_may_coerce_to_a_different_type() {
    let r = Repo::new(
        r#"struct Inner;struct Wrapper(Inner);
    impl std::ops::Deref for Wrapper{type Target=Inner;fn deref(&self)->&Inner{&self.0}}
    impl Wrapper{fn read(&self)->u8{1}}impl Inner{fn read(&self)->u32{2}}
    fn f<'a>(xs:&[u8],w:&'a Wrapper)->&'a Inner{
        xs.iter().fold::<&Inner,_>(w,|acc,_|{
            let _:u32=acc.read();
            acc
        });
        xs.iter().fold(w,|acc,_|{
            let _:u32=acc.read();
            acc
        })
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [6, 10]);
}

#[test]
fn index_fields_and_signed_methods_need_exact_primitives() {
    let r = Repo::new(
        r#"struct Row;impl Row{fn read(&self){}}
    struct Index{key:usize,other:u16}
    fn f(key:&Index,rows:&[Row],delta:isize,unsigned:usize){
        rows[key.key].read();
        rows[key.other].read();
        delta.unsigned_abs().saturating_add(1);
        unsigned.unsigned_abs();
    }"#,
    );
    let v = r.read();
    assert_eq!(method_gaps(&v), [5, 7]);
}

/// What `src/a.rs` takes from `src/lib.rs` that comes from outside, and
/// whether the link carries anything else.
fn outside(lib: &str, a: &str, others: &[(&str, &str)]) -> (Value, bool) {
    let r = Repo::new(lib);
    r.put("src/a.rs", a);
    for (file, body) in others {
        r.put(file, body);
    }
    let v = r.read();
    let found = v["relocation"]["a"]["outside"]["lib"].clone();
    let uses = ["imports", "paths"].map(|k| found[k].as_u64().unwrap_or(0));
    let all = edge(&v, "a", "lib")["weight"] == uses[0] + uses[1];
    (found, all)
}

const DEPENDENCY: (&str, &str) = (
    "Cargo.toml",
    "[package]
name='app'
version='1.0.0'
edition='2021'
[features]
default=['fast']
fast=[]
[dependencies]
serde='1'
",
);

#[test]
fn names_passed_on_from_outside_keep_their_source() {
    let map = "::std::collections::BTreeMap";
    let set = "::std::collections::BTreeSet";
    let cases = [
        (
            "mod a; use std::collections::{BTreeMap as Map, BTreeSet as Set};",
            "use super::{Map, Set as Bag}; pub fn f() -> Map<u8, Bag<u8>> { Map::new() }",
            json!({"imports":2,"paths":1,"names":{"Map":map,"Set":set}}),
        ),
        // Through another file, and from an inline module.
        (
            "mod a; mod b; use b::Map;",
            "use crate::Map; pub fn f(_: Map<u8, u8>) {}",
            json!({"imports":1,"paths":0,"names":{"Map":map}}),
        ),
        (
            "mod a; pub mod kit { pub use serde::Serialize; }",
            "use crate::kit::Serialize; pub fn f(_: impl Serialize) {}",
            json!({"imports":1,"paths":0,"names":{"Serialize":"::serde::Serialize"}}),
        ),
        // The import goes further than what is passed on.
        (
            "mod a; use std::collections;",
            "use super::collections::BTreeMap; pub fn f(_: BTreeMap<u8, u8>) {}",
            json!({"imports":1,"paths":0,"names":{"BTreeMap":map}}),
        ),
        (
            "mod a; mod b; use std::collections as kit; use b::Deep;",
            "use super::Deep; pub fn f(_: Deep<u8, u8>) {}",
            json!({"imports":1,"paths":0,"names":{"Deep":map}}),
        ),
        // Only a wildcard gives the name.
        (
            "mod a; mod b; pub use b::*;",
            "use super::Map; pub fn f(_: Map<u8, u8>) {}",
            json!({"imports":1,"paths":0,"names":{"Map":map}}),
        ),
        // A wildcard and a macro that leave this name alone.
        (
            "mod a; mod b; mod c { pub struct Other; } pub use c::*; use b::Map; macro_rules! make { () => { Map::new() } } make!(); thread_local! { static T: u8 = 0; }",
            "use super::Map; pub fn f(_: Map<u8, u8>) {}",
            json!({"imports":1,"paths":0,"names":{"Map":map}}),
        ),
        // A macro of the file that uses the name.
        (
            "mod a; use std::collections::BTreeMap as Map;",
            "use super::Map; make! { Map } pub fn f() { Map::<u8, u8>::new(); }",
            json!({"imports":1,"paths":1,"names":{"Map":map}}),
        ),
        // Reserved words, and what follows an import in a macro.
        (
            "mod a; use serde::r#type::r#gen::X as Map; macro_rules! make { () => { { use b::c } Map::new(); use b::c; Map::new() } }",
            "use super::Map; pub fn f(_: Map) {}",
            json!({"imports":1,"paths":0,"names":{"Map":"::serde::r#type::r#gen::X"}}),
        ),
        // Without an import, and inside a function.
        (
            "mod a; use std::collections::BTreeMap as Map;",
            "pub fn f() { super::Map::<u8, u8>::new(); }",
            json!({"imports":0,"paths":1,"names":{"Map":map}}),
        ),
        (
            "mod a; use std::collections::BTreeMap as Map;",
            "pub fn f() { use super::Map; Map::<u8, u8>::new(); }",
            json!({"imports":1,"paths":1,"names":{"Map":map}}),
        ),
    ];
    for (lib, a, expected) in cases {
        let b = "pub use std::collections::BTreeMap as Map; pub use crate::kit::BTreeMap as Deep;";
        let (found, all) = outside(lib, a, &[DEPENDENCY, ("src/b.rs", b)]);
        assert_eq!(found, expected, "{lib}");
        assert!(all, "{lib}");
    }
    // The rest of the link still counts.
    let (found, all) = outside(
        "mod a; use std::collections::BTreeMap as Map; pub struct Local;",
        "use super::{Local, Map}; pub fn f(_: Map<u8, Local>) {}",
        &[],
    );
    assert_eq!(found["names"], json!({"Map":map}));
    assert!(!all);
    // A name of the project and one from outside are not confused.
    for a in [
        "use super::BTreeMap as Local; use super::collections::BTreeMap;",
        "use super::collections::BTreeMap; use super::BTreeMap as Local;",
    ] {
        let lib = "mod a; use std::collections; pub struct BTreeMap;";
        let (found, all) = outside(lib, a, &[]);
        assert!(found.is_null() || found["names"] == json!({}), "{a}");
        assert!(!all, "{a}");
    }
    // So does an import whose path starts with a new name.
    let (found, all) = outside(
        "mod a; use std::collections as kit;",
        "use super::kit as k; use k::BTreeMap; pub fn f(_: BTreeMap<u8, u8>) {}",
        &[],
    );
    assert_eq!(found["names"], json!({"kit":"::std::collections"}));
    assert!(!all);
}

#[test]
fn a_doubt_on_the_source_gives_no_name() {
    let long = format!("mod a; use std::{}::X as Map;", "x".repeat(300));
    let plain = "use super::Map; pub fn f(_: Map) {}";
    let cases = [
        // Defined here, even when it only renames something else.
        ("mod a; pub struct Map;", plain),
        (
            "mod a; type Map = std::collections::BTreeMap<u8, u8>;",
            plain,
        ),
        // Another condition can give the name another source.
        ("mod a; #[cfg(feature=\"fast\")] use serde::Map;", plain),
        (
            "mod a; #[cfg_attr(docsrs, doc(inline))] pub use serde::Map;",
            plain,
        ),
        ("mod a; #[cfg(feature=\"fast\")] mod b; use b::Map;", plain),
        ("mod a; #[cfg(feature=\"fast\")] use b::Map; mod b;", plain),
        (
            "mod a; #[cfg(feature=\"fast\")] pub use b::*; mod b;",
            plain,
        ),
        (
            "mod a; #[cfg(feature=\"fast\")] mod kit { pub use serde::Map; }",
            "use crate::kit::Map; pub fn f(_: Map) {}",
        ),
        (
            "mod a; mod b; use serde::Map; #[cfg(feature=\"slow\")] use b::Map;",
            plain,
        ),
        // A name on the way depends on a condition.
        (
            "mod a; mod b; #[cfg(feature=\"fast\")] use b as bridge; use bridge::Map;",
            plain,
        ),
        (
            "mod a; mod b; #[cfg(feature=\"fast\")] use b as bridge; pub use bridge::*;",
            plain,
        ),
        (
            "mod a; mod b; #[cfg(feature=\"fast\")] use b as bridge;",
            "use super::bridge::Map; pub fn f(_: Map) {}",
        ),
        // The name stands for two elements at once, such as a trait and the macro
        // that derives it. A wildcard or a macro can bring the other one.
        (
            "mod a; mod b; pub use b::*; pub use serde::Other;",
            "use super::Other; pub fn f(_: Other) {}",
        ),
        (
            "mod a; mod b; mod c { pub use crate::b::*; } pub use c::*; pub use serde::Other;",
            "use super::Other; pub fn f(_: Other) {}",
        ),
        ("mod a; mod b; pub use b::*; use serde::Map;", plain),
        ("mod a; pub use serde::*; use serde::Map;", plain),
        (
            "mod a; mod c { pub use serde::*; } pub use c::*; use serde::Map;",
            plain,
        ),
        (
            "mod a; mod b; pub use b::*; pub use serde::Lost;",
            "use super::Lost; pub fn f(_: Lost) {}",
        ),
        (
            "mod a; use serde::Map; pub enum Kind { Map } pub use Kind::*;",
            plain,
        ),
        (
            "mod a; use serde::Map; enum Kind { Map, Two(u8) } use Kind::*; fn k(v: Kind) { match v { Two(_) => (), _ => () } }",
            plain,
        ),
        (
            "mod a; use serde::Map; enum Kind { #[cfg_attr(docsrs, doc(hidden))] Map, Two(u8) } use Kind::*; fn k(v: Kind) { match v { Two(_) => (), _ => () } }",
            plain,
        ),
        (
            "mod a; mod c { pub enum Kind { Map } } use serde::Map; use c::Kind::*;",
            plain,
        ),
        ("mod a; use serde::Map; make! { pub fn Map() {} }", plain),
        (
            "mod a; use serde::Map; macro_rules! make { () => { pub fn Map() {} } } make!();",
            plain,
        ),
        ("mod a; use serde::Map; include!(\"more.rs\");", plain),
        (
            "mod a; use serde::Map; macro_rules! make { () => { pub use other::{a, Map}; } } make!();",
            plain,
        ),
        (
            "mod a; use serde::Map; macro_rules! make { () => { pub use other::X as Map; } } make!();",
            plain,
        ),
        (
            "mod a; use serde::Map; macro_rules! make { () => { pub use crate::b::*; } } make!();",
            plain,
        ),
        (
            "#[macro_use] mod b; mod a; use serde::Map; elsewhere!();",
            plain,
        ),
        (
            "mod a; use serde::Map; wrap! { pub use crate::b::*; }",
            plain,
        ),
        (
            "mod a; use serde::Map; #[cfg(feature=\"slow\")] pub fn Map() {}",
            plain,
        ),
        ("mod a; use serde::Map; extern \"C\" { fn Map(); }", plain),
        // A macro that calls another one.
        (
            "mod a; use serde::Map; macro_rules! inner { () => { pub fn Map() {} } } macro_rules! outer { () => { inner!(); } } outer!();",
            plain,
        ),
        (
            "mod a; use serde::Map; macro_rules! named { ($n:ident) => { pub fn $n() {} } } macro_rules! outer { () => { named!(Map); } } outer!();",
            plain,
        ),
        (
            "#[macro_use] mod b; mod a; use serde::Map; wrap! { elsewhere!(); }",
            plain,
        ),
        (
            "mod a; use serde::Map; macro_rules! declare { () => { pub fn Map() {} } } use declare as first; use first as emit; emit!();",
            plain,
        ),
        (
            "mod a; use serde::Map; macro_rules! load { () => { include!(\"more.rs\"); } } load!();",
            plain,
        ),
        // The same when a wildcard already gives the first element.
        ("mod a; mod b; pub use b::*; elsewhere!();", plain),
        ("mod a; mod b; pub use b::*; make! { pub fn Map() {} }", plain),
        // In the first file, the crate name is or could be something else.
        ("mod a; extern crate serde as std; use std::Map;", plain),
        (
            "mod a; use serde::Serialize as Map; #[cfg(feature=\"slow\")] mod serde {}",
            plain,
        ),
        ("mod a; use serde::de; use self::de::Map;", plain),
        (
            "mod a; mod b; use serde::de as kit; use b::Far;",
            "use super::Far; pub fn f(_: Far) {}",
        ),
        // The import repeats the name, so where it stands for the crate is unclear.
        (
            "mod a; pub use serde as kit;",
            "use super::kit::kit::Map; pub fn f(_: Map) {}",
        ),
        // Everything at once, or a name too long to report.
        (
            "mod a; use serde::Map;",
            "use super::*; pub fn f(_: Map) {}",
        ),
        ("mod a; use serde::de;", "use super::de::*;"),
        (long.as_str(), plain),
    ];
    for (lib, a) in cases {
        let others = [
            DEPENDENCY,
            (
                "src/b.rs",
                "pub use serde::Map; pub struct Other;
                use crate::kit as k; pub use k::Map as Far; pub use crate::nowhere::Lost;
                macro_rules! elsewhere { () => { pub fn Map() {} } }",
            ),
        ];
        let lib = format!("{lib} pub struct Used;");
        let a = format!("{a} pub fn g(_: crate::Used) {{}}");
        let (found, _) = outside(&lib, &a, &others);
        assert_eq!(found, Value::Null, "{lib} / {a}");
    }
    // Only recent editions read `::serde` as the crate.
    let lib = "mod a; use serde::Map; pub struct Used;";
    let a = "use super::Map; pub fn f(_: Map, _: crate::Used) {}";
    for (edition, known) in [("2015", false), ("2018", true), ("2999", false)] {
        let manifest = DEPENDENCY.1.replace("2021", edition);
        let (found, _) = outside(lib, a, &[(DEPENDENCY.0, &manifest)]);
        assert_eq!(found.is_object(), known, "{edition}");
    }
    // Many wildcards, one after the other.
    let chain = |n: usize| {
        let mut lib = format!("{lib} pub use m0::*;");
        for i in 0..n {
            lib += &format!(
                "mod m{i} {{ pub struct S{i}; pub use crate::m{}::*; }}",
                i + 1
            );
        }
        lib + &format!("mod m{n} {{ pub struct Last; }}")
    };
    let names = |lib: &str, a: &str| outside(lib, a, &[DEPENDENCY]).0["names"].clone();
    let known = json!({"Map":"::serde::Map"});
    assert_eq!(names(&chain(50), a), known);
    assert_eq!(names(&chain(70), a), Value::Null);
    // Many macros.
    let macros = |n: usize| {
        let calls = (0..n).map(|i| format!("macro_rules! n{i} {{ () => {{}} }} n{i}!();"));
        format!("{lib} {}", calls.collect::<String>())
    };
    assert_eq!(names(&macros(50), a), known);
    assert_eq!(names(&macros(70), a), Value::Null);
    // One name with two sources.
    let (found, all) = outside(
        "mod a; pub mod x { pub use serde::Map; } pub mod y { pub use std::fmt as Map; }",
        "mod p { use crate::x::Map; } mod q { use crate::y::Map; }",
        &[DEPENDENCY],
    );
    assert_eq!(found["names"], json!({}));
    assert!(!all);
}

#[test]
fn nothing_in_the_file_that_uses_a_name_can_hide_the_crate() {
    let hidden = [
        "use serde::*;",
        "use crate::b::*;",
        "mod std {}",
        "use crate::b as std;",
        "#[cfg(feature=\"slow\")] mod std {}",
        "macro_rules! make { () => { mod std {} } } make!();",
    ];
    for before in hidden {
        let a = format!("{before} use super::Map; pub fn f(_: Map) {{}}");
        let lib = "mod a; mod b; use std::fmt as Map;";
        let b = ("src/b.rs", "pub mod std {} pub use crate::Map as Again;");
        let (found, _) = outside(lib, &a, &[DEPENDENCY, b]);
        assert_eq!(found["names"], json!({"Map":"::std::fmt"}), "{before}");
    }
}

#[test]
fn another_crate_may_not_have_the_same_dependencies() {
    let r = Repo::new("pub use serde::Serialize; pub use std::fmt::Debug;");
    r.put(
        DEPENDENCY.0,
        &format!("{}[workspace]\nmembers=['two']\n", DEPENDENCY.1),
    );
    r.put(
        "two/Cargo.toml",
        "[package]\nname='two'\nversion='1.0.0'\nedition='2021'\n[dependencies]\napp={path='..'}\nserde='1'\n",
    );
    r.put(
        "two/src/lib.rs",
        "use app::{Debug, Serialize}; pub fn f(_: impl Debug + Serialize) {}",
    );
    let v = r.read();
    assert_eq!(edge(&v, "two__lib", "lib")["weight"], 2);
    assert_eq!(v["relocation"]["two__lib"]["outside"], json!({}));
}
