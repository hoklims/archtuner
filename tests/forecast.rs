use arch_engine::{J, model::Config, plan};
use serde_json::json;
use std::{fs, path::Path, process::Command};

fn sample(root: &Path, imports: &str) {
    project(
        root,
        &[
            ("lib.rs", "mod a; mod b; mod c; mod error;"),
            ("a.rs", "pub struct A;"),
            ("b.rs", "pub struct B;"),
            ("c.rs", "pub struct C;"),
            ("error.rs", imports),
        ],
    );
}
fn fixture() -> (tempfile::TempDir, Config, J, J) {
    let d = tempfile::tempdir().unwrap();
    let base = d.path().join("base");
    sample(&base, "use crate::a::A;\nuse crate::b::B;\n");
    let raw = arch_capture::capture(&base).unwrap();
    let mut c = Config::load(
        Some(Path::new("examples/semver-policy.json")),
        Some(Path::new("examples/semver-forecast.json")),
        None,
    )
    .unwrap();
    c.cat.discover = false;
    for (name, requires) in [("a", vec![]), ("b", vec!["a".to_string()])] {
        c.cat.actions.push(arch_engine::model::Action {
            id: name.into(),
            kind: "move_symbol".into(),
            subject: name.into(),
            requires,
            remove_edges: vec![("error".into(), name.into())],
            files: vec!["src/error.rs".into()],
            ..Default::default()
        });
    }
    let report = plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap();
    assert_eq!(report["chosen"].as_array().unwrap().len(), 2);
    arch_engine::save(&d.path().join("decision.json"), &report).unwrap();
    (d, c, raw, report)
}

fn cli(root: &Path, flags: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_archtuner"))
        .current_dir(root)
        .args([
            "reconcile",
            "--root",
            "base",
            "--candidate",
            "copy",
            "--decision",
            "decision.json",
            "--json",
        ])
        .args(flags)
        .output()
        .unwrap()
}

fn compare(root: &Path, flags: &[&str], code: i32) -> J {
    let output = cli(root, flags);
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn port_projection_moves_only_calls_for_the_imported_type_and_keeps_facades() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let base = root.join("base");
    let token = "pub struct Token; impl Token {pub fn read(&self){}}";
    let provider =
        "pub struct Other; impl Other{pub fn read(&self){}} fn run(){crate::scanner::run();}";
    let common = [
        (
            "lib.rs",
            "mod provider; mod scanner; mod via; mod service; mod backend; mod peer;",
        ),
        (
            "backend.rs",
            "pub fn check(x:&crate::provider::Token){x.read();x.read();x.read();x.read();x.read();x.read();}",
        ),
        (
            "peer.rs",
            "use crate::provider::Other; fn f(x:&Other){x.read();}",
        ),
        ("via.rs", "pub use crate::provider::Token;"),
        (
            "service.rs",
            "use crate::via::Token; fn f(x:&Token){x.read();}",
        ),
    ];
    let before = format!("{token} {provider}");
    let mut files = common.to_vec();
    files.push((
        "scanner.rs",
        "use crate::provider::Token; pub fn run(){} fn check(x:&Token){crate::backend::check(x);}",
    ));
    files.push(("provider.rs", &before));
    project(&base, &files);
    let report = optimize(&base);
    let row = report["recommendations"]["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| {
            e["reason"] == "port_cycle_remains"
                && e["actions"][0]["targets"] == json!(["scanner", "provider"])
        });
    assert!(row.is_some());
    let row = row.unwrap();
    let action = &row["actions"][0];
    let id = action["id"].as_str().unwrap();
    let port = action["create"].as_object().unwrap().keys().next().unwrap();
    let path = action["create"][port].as_str().unwrap();
    assert_eq!(row["projection"]["symbol"], "Token");
    assert_eq!(
        row["projection"]["method_clients"],
        json!(["backend", "service"])
    );
    assert_eq!(row["projection"]["method_counts"]["backend"], 6);
    assert!(
        action["remove_edges"]
            .as_array()
            .unwrap()
            .contains(&json!(["service", "provider"]))
    );
    assert!(
        !action["remove_edges"]
            .as_array()
            .unwrap()
            .contains(&json!(["backend", "provider"]))
    );
    let raw = arch_capture::capture(&base).unwrap();
    let (selected, excluded) =
        arch_engine::forecast::selection(&report, &raw, None, Some(id), false).unwrap();
    assert!(excluded);
    let g = arch_engine::model::Graph::from_snapshot(&raw)
        .unwrap()
        .apply(&selected[0])
        .unwrap();
    for who in ["backend", "service"] {
        let pair = (who.to_owned(), port.clone());
        assert!(g.edges.contains(&pair));
        assert!(!g.imports.contains(&pair));
    }
    assert!(g.imports.contains(&("provider".into(), port.clone())));
    assert!(!g.edges.contains(&("peer".into(), port.clone())));
    assert!(
        !report["proof"]["catalogue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == id)
    );
    let scanner = format!(
        "#[path=\"{port}.rs\"] pub mod pause; use self::pause::Token; pub fn run(){{}} fn check(x:&Token){{crate::backend::check(x);}}"
    );
    let after = format!("pub use crate::scanner::pause::Token; {provider}");
    let mut files = common.to_vec();
    files.extend([
        ("scanner.rs", scanner.as_str()),
        ("provider.rs", after.as_str()),
        (path.strip_prefix("src/").unwrap(), token),
    ]);
    project(&root.join("copy"), &files);
    arch_engine::save(&root.join("decision.json"), &report).unwrap();
    let preview = compare(root, &["--action", id], 0);
    assert_eq!(preview["missing_edges"], json!([]), "{preview}");
    assert_eq!(preview["unexpected_edges"], json!([]), "{preview}");
    let delta = compare(root, &["--action", id, "--fail-on-mismatch"], 0);
    assert_eq!(delta, preview);
    assert_eq!(delta["status"], "match");
    assert_eq!(delta["matches_topology"], true);
    assert_eq!(delta["excluded"], true);
    // The implementation can move without resolving calls inside it.
    let opaque = format!("{token} impl Token {{pub fn len(&self,s:&str)->usize{{s.len()}}}}");
    fs::write(base.join("src/provider.rs"), format!("{opaque} {provider}")).unwrap();
    fs::write(root.join("copy").join(path), &opaque).unwrap();
    arch_engine::save(&root.join("decision.json"), &optimize(&base)).unwrap();
    let moved = compare(root, &["--action", id, "--fail-on-mismatch"], 1);
    assert_eq!(moved["matches_topology"], true);
    assert_eq!(moved["status"], "indeterminate");
    assert_eq!(moved["coverage_evidence"]["relocated"], 1);
    assert_eq!(moved["coverage_evidence"]["removed"], 0);
    assert_eq!(moved["coverage_evidence"]["added"], 0);
    fs::write(
        root.join("copy").join(path),
        opaque.replace("s.len()", "s.is_empty() as usize"),
    )
    .unwrap();
    let altered = compare(root, &["--action", id, "--fail-on-mismatch"], 1);
    assert_eq!(altered["coverage_evidence"]["relocated"], 0);
    assert_eq!(altered["coverage_evidence"]["removed"], 1);
    assert_eq!(altered["coverage_evidence"]["added"], 1);
    // The enriched port requires a self-contained declaration. A local
    // field dependency needs a separate transfer model.
    fs::write(base.join("src/provider.rs"),format!("pub struct Token(pub crate::peer::Key); impl Token {{pub fn read(&self){{}}}} {provider}")).unwrap();
    fs::write(
        base.join("src/peer.rs"),
        "pub struct Key; use crate::provider::Other; fn f(x:&Other){x.read();}",
    )
    .unwrap();
    let limited = optimize(&base);
    assert!(
        !limited["recommendations"]["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == id && e["reason"] == "port_cycle_remains")
    );
    for option in limited["recommendations"]["options"].as_array().unwrap() {
        if option["actions"][0]["id"] == id {
            assert!(option["actions"][0].get("method_edges").is_none());
        }
    }
}

#[test]
fn import_classification_cannot_be_forged_in_manual_or_legacy_actions() {
    let (_, mut cfg, raw, mut report) = fixture();
    assert!(cfg.validate().is_ok());
    let fake = json!([["error", "a"]]);
    let mut op = serde_json::to_value(&cfg.cat.actions[0]).unwrap();
    op["method_edges"] = fake.clone();
    let parsed: arch_engine::model::Action = serde_json::from_value(op).unwrap();
    cfg.cat.actions[0] = parsed.clone();
    assert!(cfg.validate().is_err());
    report.as_object_mut().unwrap().remove("forecast");
    report["recommendations"]["options"][0]["actions"][0]["method_edges"] = fake;
    assert!(arch_engine::forecast::selection(&report, &raw, Some(1), None, true).is_err());
    let graph = arch_engine::model::Graph::from_snapshot(&raw).unwrap();
    let mut bad = parsed;
    bad.kind = "introduce_port".into();
    bad.create.insert("new".into(), "src/new.rs".into());
    bad.method_edges = vec![("b".into(), "new".into())];
    assert!(graph.apply(&bad).is_none());
    bad.add_edges = vec![("a".into(), "b".into())];
    bad.method_edges = bad.add_edges.clone();
    assert!(graph.apply(&bad).is_none());
}

#[test]
fn splitting_data_keeps_consumers_bound_to_the_method_provider() {
    let tmp = tempfile::tempdir().unwrap();
    project(
        tmp.path(),
        &[
            ("lib.rs", "mod source; mod a; mod b;"),
            (
                "source.rs",
                "pub struct Token; impl Token {pub fn read(&self)->u8{1}} fn call(){crate::a::run();crate::b::run();}",
            ),
            (
                "a.rs",
                "use crate::source::Token; pub fn run(){} fn value(t:&Token)->u8{t.read()}",
            ),
            (
                "b.rs",
                "use crate::source::Token; pub fn run(){} fn value(t:&Token)->u8{t.read()}",
            ),
        ],
    );
    let report = optimize(tmp.path());
    let excluded = &report["recommendations"]["excluded"][0];
    assert_eq!(excluded["reason"], "method_dependencies_remain");
    assert_eq!(excluded["projection"]["method_clients"], json!(["a", "b"]));
    assert_eq!(excluded["cycle_modules"], 3);
    assert_eq!(excluded["actions"][0]["remove_edges"], json!([]));
    let operation: arch_engine::model::Action =
        serde_json::from_value(excluded["actions"][0].clone()).unwrap();
    let raw = arch_capture::capture(tmp.path()).unwrap();
    let projected = arch_engine::model::Graph::from_snapshot(&raw)
        .unwrap()
        .apply(&operation)
        .unwrap();
    let mut exported = raw.clone();
    exported["graph"] = projected.export(&raw["graph"]);
    assert_eq!(
        arch_engine::model::Graph::from_snapshot(&exported)
            .unwrap()
            .imports,
        projected.imports
    );
    for who in ["a", "b"] {
        let pair = (who.to_owned(), "source".to_string());
        assert!(projected.edges.contains(&pair));
        assert!(!projected.imports.contains(&pair));
    }
    assert_eq!(
        excluded["actions"][0]["add_edges"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let id = &excluded["actions"][0]["id"];
    assert!(
        !report["proof"]["catalogue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == *id)
    );
}

#[test]
fn method_and_macro_evidence_is_visible_and_incomplete_dispatch_fails_strictly() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    let code =
        "use crate::b::B; impl B{fn ready(&self)->bool{true}} fn f(x:&B){assert!(x.ready());}";
    sample(&r.join("base"), &format!("use crate::a::A;\n{code}"));
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let plan = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &plan).unwrap();
    sample(&r.join("copy"), code);
    let good = compare(r, &["--fail-on-mismatch"], 0);
    assert_eq!(good["status"], "match");
    assert_eq!(good["observed"]["resolved_method_calls"], 1);
    assert_eq!(good["observed"]["analyzed_macro_calls"], 1);
    for cmd in ["scan", "check"] {
        let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .current_dir(r)
            .args([cmd, "copy", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let summary: J = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(summary["method_calls"], 1);
        assert_eq!(summary["macro_calls"], 1);
        assert_eq!(summary["opaque_macro_calls"], 0);
    }
    sample(&r.join("copy"), &code.replace("x.ready()", "x.unknown()"));
    let diff = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(diff["status"], "indeterminate");
    assert_eq!(diff["observed"]["unresolved_method_calls"], 1);
    assert_eq!(diff["coverage_evidence"]["added"], 1);
    sample(&r.join("copy"), &code.replace("assert!", "unknown!"));
    let diff = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(diff["status"], "indeterminate");
    assert_eq!(diff["observed"]["opaque_macro_calls"], 1);
}

#[test]
fn cli_separates_block_imports_from_unresolved_qualified_paths() {
    let d = tempfile::tempdir().unwrap();
    sample(
        d.path(),
        "fn f(){use crate::b as api; let _:api::B;}\nfn g(){api::read();}",
    );
    for op in ["scan", "check"] {
        let out = Command::new(env!("CARGO_BIN_EXE_archtuner"))
            .current_dir(d.path())
            .args([op, ".", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let v: J = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["block_imports"], 1);
        assert_eq!(v["unresolved_block_imports"], 0);
        assert_eq!(v["qualified_paths"], 2);
        assert_eq!(v["unresolved_paths"], 1);
        assert_eq!(
            v["path_issues"][0],
            json!({"file":"src/error.rs","line":2,"reason":"unbound_path"})
        );
    }
}

#[test]
fn block_imports_reconcile_only_when_the_qualified_owner_is_known() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    let stable = "fn read(){use crate::b as api; let _:api::B; Vec::new();}";
    sample(&r.join("base"), &format!("use crate::a::A;\n{stable}"));
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &report).unwrap();
    sample(&r.join("copy"), stable);
    let good = compare(r, &["--fail-on-mismatch"], 0);
    assert_eq!(good["status"], "match");
    sample(&r.join("copy"), &stable.replace("api::B", "api::Unknown"));
    let bad = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(bad["matches_topology"], true);
    assert_eq!(bad["status"], "indeterminate");
    assert_eq!(bad["observed"]["unresolved_paths"], 1);
    sample(
        &r.join("copy"),
        &format!("{stable} fn extra(){{ let _:crate::c::C; }}"),
    );
    assert_eq!(compare(r, &["--fail-on-mismatch"], 1)["status"], "mismatch");
}

#[test]
fn classic_imports_can_match_but_changed_macro_definitions_block_success() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (side, first) in [("base", "use a::A;"), ("copy", "")] {
        sample(
            &r.join(side),
            &format!("{first} use b::B; macro_rules! m {{ () => {{ 1 }} }}"),
        );
        fs::write(
            r.join(side).join("Cargo.toml"),
            "[package]\nname='app'\nversion='1.0.0'\n",
        )
        .unwrap();
    }
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &report).unwrap();
    assert_eq!(compare(r, &["--fail-on-mismatch"], 0)["status"], "match");
    fs::write(
        r.join("copy/src/error.rs"),
        "use b::B; macro_rules! m { () => { 2 } }",
    )
    .unwrap();
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        v["coverage_evidence"]["blockers"],
        json!(["macro_definitions_changed"])
    );
}

#[test]
fn changing_the_macro_import_is_visible_even_with_identical_calls() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    sample(
        &r.join("base"),
        "use crate::a::A; use crate::b::B; use std::println as p; fn f(){p!(\"ok\");}",
    );
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &report).unwrap();
    sample(
        &r.join("copy"),
        "use crate::b::B; use std::eprintln as p; fn f(){p!(\"ok\");}",
    );
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(
        v["coverage_evidence"]["blockers"],
        json!(["macro_imports_changed"])
    );
}

#[test]
fn stable_rust_sites_are_informative_but_never_pass_the_strict_gate() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    let code = "fn read(x:&str){ x.len(); x.len(); trace!(x); Other::run(); }";
    sample(
        &r.join("base"),
        &format!("use crate::a::A;\nuse crate::b::B;\n{code}"),
    );
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &report).unwrap();
    sample(&r.join("copy"), &format!("use crate::b::B;\n{code}"));
    let v = compare(r, &["--fail-on-mismatch", "--out", "summary"], 1);
    assert_eq!(v["status"], "observed_match");
    assert_eq!(v["coverage_evidence"]["stable"], 4);
    assert_eq!(v["coverage_evidence"]["blockers"], json!([]));
    assert!(
        fs::read_to_string(r.join("summary/reconciliation.md"))
            .unwrap()
            .contains("observed_match")
    );
    for replacement in [
        code.replacen("x.len();", "", 1),
        code.replacen("x.len()", "x.is_empty()", 1),
        code.replace("trace!(x)", "trace!(y)"),
        code.replace("Other::run", "Other::stop"),
        code.replace("fn read", "fn copied"),
    ] {
        sample(&r.join("copy"), &format!("use crate::b::B;\n{replacement}"));
        let diff = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(diff["status"], "indeterminate");
        assert!(diff["coverage_evidence"]["removed"].as_u64().unwrap() > 0);
    }
    sample(
        &r.join("copy"),
        &format!("use crate::b::B;\n{code}\nfn extra(y:&str) {{ y.len(); }}"),
    );
    let diff = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(diff["status"], "indeterminate");
    assert_eq!(diff["coverage_evidence"]["added"], 1);
    assert_eq!(diff["coverage_evidence"]["examples"][0]["line"], 3);
    assert_eq!(
        diff["coverage_evidence"]["examples"][0]["file"],
        "src/error.rs"
    );
}

#[test]
fn fixed_opaque_inputs_and_unknown_imports_are_not_stable_evidence() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for gap in [
        "use crate::missing::T;",
        "fn f(){ include!(\"generated.rs\"); }",
        "fn f(){ dbg!(include!(\"generated.rs\")); }",
        "use std::include as inc; fn f(){ inc!(\"generated.rs\"); }",
        "const D:&str = include_str!(\"note.txt\");",
        "#[cfg(unix)] mod native;",
        "register!(A);",
    ] {
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{gap}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{gap}"));
        let v = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(v["status"], "indeterminate", "{gap}");
        assert!(
            !v["coverage_evidence"]["blockers"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn unchanged_opaque_items_are_confined_to_unchanged_files() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    sample(&r.join("copy"), "use crate::b::B;");
    for side in ["base", "copy"] {
        fs::write(r.join(side).join("src/c.rs"), "register!(C);").unwrap();
    }
    let raw = arch_capture::capture(&r.join("base")).unwrap();
    let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    arch_engine::save(&r.join("decision.json"), &report).unwrap();
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["status"], "observed_match");
    assert_eq!(v["observed"]["imports_complete"], false);
    let mut candidate = arch_capture::capture(&r.join("copy")).unwrap();
    let (actions, _) =
        arch_engine::forecast::selection(&report, &raw, Some(1), None, false).unwrap();
    for (field, value) in [("profile", json!("portable")), ("packages", json!([]))] {
        let mut modified = candidate.clone();
        modified["coverage"][field] = value;
        let v = arch_engine::forecast::reconcile(
            &raw,
            &modified,
            &actions[..1],
            false,
            false,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(v["status"], "indeterminate");
    }
    for (field, value) in [("truncated", json!(true)), ("items", json!([]))] {
        candidate["graph"]["unresolved"][field] = value;
        let v = arch_engine::forecast::reconcile(
            &raw,
            &candidate,
            &actions[..1],
            false,
            false,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(v["status"], "indeterminate");
        candidate = arch_capture::capture(&r.join("copy")).unwrap();
    }
}

#[test]
fn reconciliation_distinguishes_first_step_from_full_plan() {
    let (d, _, _, _) = fixture();
    let r = d.path();
    sample(&r.join("copy"), "use crate::b::B;\n");
    let first = compare(r, &["--fail-on-mismatch"], 0);
    assert_eq!(first["status"], "match");
    assert_eq!(first["expected"]["edges"], 1);
    assert_eq!(first["actions"], json!(["a"]));
    let all = compare(
        r,
        &[
            "--full-plan",
            "--option",
            "1",
            "--fail-on-mismatch",
            "--out",
            "review",
        ],
        1,
    );
    assert_eq!(all["status"], "mismatch");
    assert_eq!(all["actions"], json!(["a", "b"]));
    assert_eq!(all["unexpected_edges"][0]["line"], 1);
    assert_eq!(
        arch_engine::read::<J>(&r.join("review/reconciliation.json")).unwrap(),
        all
    );
    assert!(
        fs::read_to_string(r.join("review/reconciliation.md"))
            .unwrap()
            .contains("src/error.rs:1")
    );
    assert!(!cli(r, &["--out", "review"]).status.success());
    sample(&r.join("copy"), "");
    assert_eq!(compare(r, &["--full-plan"], 0)["status"], "match");
}

#[test]
fn an_explicit_alternative_uses_its_own_operations_and_legacy_matches_stay_uncertain() {
    let (d, mut cfg, raw, _) = fixture();
    let r = d.path();
    cfg.cat.actions[1].requires.clear();
    let mut p = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
    let alternative = &p["recommendations"]["options"][1];
    assert_eq!(alternative["selected"], false);
    assert_eq!(alternative["actions"][0]["id"], "b");
    arch_engine::save(&r.join("decision.json"), &p).unwrap();
    sample(&r.join("copy"), "use crate::a::A;");
    let second = compare(r, &["--option", "2"], 0);
    assert_eq!(second["actions"], json!(["b"]));
    assert_eq!(second["status"], "match");
    assert_eq!(compare(r, &["--option", "1"], 0)["status"], "mismatch");
    p.as_object_mut().unwrap().remove("forecast");
    arch_engine::save(&r.join("decision.json"), &p).unwrap();
    assert!(!cli(r, &["--option", "2"]).status.success());
    let legacy = compare(
        r,
        &["--option", "2", "--legacy-v05", "--fail-on-mismatch"],
        1,
    );
    assert_eq!(legacy["status"], "indeterminate");
    assert_eq!(legacy["limitations"], json!(["unbound_v05"]));
}

#[test]
fn ownership_is_checked_independently_of_edges_and_node_counts() {
    let (_, _, raw, _) = fixture();
    let observed = arch_engine::model::Graph::from_snapshot(&raw).unwrap();
    let mut expected = observed.clone();
    expected.owners.insert("src/a.rs".into(), "c".into());
    let delta = arch_engine::forecast::difference(&expected, &observed, &raw);
    assert_eq!(delta["matches_topology"], false);
    assert_eq!(
        delta["owner_changes"],
        json!([{"file":"src/a.rs","expected":"c","observed":"a"}])
    );
    expected = observed.clone();
    expected.nodes.remove("c");
    expected.nodes.insert("other".into());
    let delta = arch_engine::forecast::difference(&expected, &observed, &raw);
    assert_eq!(delta["matches_topology"], false);
    assert_eq!(delta["unexpected_modules"], json!(["c"]));
    assert_eq!(delta["missing_modules"], json!(["other"]));
}

#[test]
fn swapped_edges_are_located_even_with_equal_counts_and_in_the_receipt() {
    let (d, c, raw, p) = fixture();
    let r = d.path();
    sample(&r.join("copy"), "// change\n\nuse crate::c::C;\n");
    let v = compare(r, &["--action", "a"], 0);
    assert_eq!(v["status"], "mismatch");
    assert_eq!(v["expected"]["edges"], v["observed"]["edges"]);
    assert_eq!(v["missing_edges"], json!([{"from":"error","to":"b"}]));
    assert_eq!(
        v["unexpected_edges"],
        json!([{"from":"error","to":"c","file":"src/error.rs","line":3}])
    );
    let receipt = arch_engine::verify::Verifier {
        cfg: &c,
        root: &r.join("base"),
        candidate: &r.join("copy"),
        runner: "off",
        dir: &r.join("logs"),
    }
    .check(&raw, &p, "current")
    .unwrap();
    assert_eq!(receipt["artifact"]["result"], "fail");
    assert!(
        receipt["proof"]["failures"]
            .as_array()
            .unwrap()
            .contains(&json!("whole_graph"))
    );
    assert_eq!(
        receipt["proof"]["graph_delta"]["unexpected_edges"],
        v["unexpected_edges"]
    );
}

#[test]
fn matching_edges_do_not_override_incomplete_coverage_or_scope() {
    let (d, _, _, _) = fixture();
    let r = d.path();
    sample(&r.join("copy"), "use crate::b::B; use crate::missing::T;");
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["matches_topology"], true);
    assert_eq!(v["status"], "indeterminate");
    assert_eq!(v["observed"]["unresolved_imports"], 1);
    sample(&r.join("copy"), "use crate::b::B;");
    fs::write(r.join("copy/src/a.rs"), "pub struct A; // change").unwrap();
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["outside_scope"], json!(["src/a.rs"]));
    assert_eq!(v["status"], "mismatch");
}

#[test]
fn matching_edges_with_a_macro_or_an_unrelated_file_never_pass_the_gate() {
    let (d, _, _, _) = fixture();
    let r = d.path();
    sample(
        &r.join("copy"),
        "use crate::b::B; fn load(){ include!(\"generated.rs\"); }",
    );
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["matches_topology"], true);
    assert_eq!(v["status"], "indeterminate");
    assert!(
        v["limitations"]
            .as_array()
            .unwrap()
            .contains(&json!("incomplete_capture"))
    );
    sample(&r.join("copy"), "use crate::b::B;");
    fs::write(r.join("copy/config.json"), "{}").unwrap();
    let v = compare(r, &["--fail-on-mismatch"], 1);
    assert_eq!(v["outside_scope"], json!(["config.json"]));
    assert_eq!(v["status"], "mismatch");
}

#[test]
fn reconciliation_rejects_stale_or_altered_forecasts_and_invalid_selectors() {
    let (d, _, _, mut p) = fixture();
    let r = d.path();
    sample(&r.join("copy"), "");
    for flags in [
        &["--option", "0"][..],
        &["--option", "99"],
        &["--action", "absent"],
        &["--option", "1", "--action", "a"],
        &["--runner", "cargo"],
    ] {
        let out = cli(r, flags);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    fs::write(r.join("base/src/b.rs"), "pub struct B; // stale").unwrap();
    assert!(String::from_utf8_lossy(&cli(r, &[]).stderr).contains("STALE_BASE"));
    fs::write(r.join("base/src/b.rs"), "pub struct B;").unwrap();
    let mut swapped = p.clone();
    swapped["target_graph"]["modules"] = json!([]);
    arch_engine::save(&r.join("decision.json"), &swapped).unwrap();
    assert!(String::from_utf8_lossy(&cli(r, &[]).stderr).contains("INCONSISTENT_FORECAST"));
    p["recommendations"]["options"][0]["actions"][0]["remove_edges"] = json!([]);
    arch_engine::save(&r.join("decision.json"), &p).unwrap();
    assert!(String::from_utf8_lossy(&cli(r, &[]).stderr).contains("INCONSISTENT_FORECAST"));
    assert!(!r.join("logs").exists());
}

#[test]
fn unclear_bindings_are_withheld_and_local_alias_uses_survive() {
    let tmp = tempfile::tempdir().unwrap();
    for dependency in [
        "use crate::data::*;",
        "use crate::missing::Key;",
        "type Key = type_macro!();",
    ] {
        project(
            tmp.path(),
            &[
                ("lib.rs", "mod service; mod a; mod b; mod data;"),
                (
                    "service.rs",
                    &format!(
                        "{dependency} pub struct Info(Key); fn run(){{crate::a::run();crate::b::run();}}"
                    ),
                ),
                ("a.rs", "use crate::service::Info; pub fn run(){}"),
                ("b.rs", "use crate::service::Info; pub fn run(){}"),
                ("data.rs", "pub struct Key;"),
            ],
        );
        let r = optimize(tmp.path());
        assert_eq!(
            r["recommendations"]["excluded"][0]["reason"],
            "unresolved_declarations"
        );
    }
    fs::write(tmp.path().join("src/service.rs"),"use crate::data::Key as Id; pub struct Info(self::Id); fn run(_:self::Id){crate::a::run();crate::b::run();}").unwrap();
    let r = optimize(tmp.path());
    let a = &r["recommendations"]["options"][0]["actions"][0];
    assert_eq!(a["kind"], "split_module");
    assert!(
        a["add_edges"]
            .as_array()
            .unwrap()
            .contains(&json!([a["targets"][0], "data"]))
    );
    assert!(
        !a["remove_edges"]
            .as_array()
            .unwrap()
            .contains(&json!(["service", "data"]))
    );
}

#[test]
fn only_a_concrete_shared_type_can_be_parameterized() {
    let tmp = tempfile::tempdir().unwrap();
    for (definition, field, other, mode) in [
        (
            "pub struct Key;",
            "Vec<Key>",
            "fn keep(_:Key){}",
            "parameterized",
        ),
        (
            "pub const Key:usize=4;",
            "[u8; Key]",
            "fn keep()->usize{Key}",
            "declarations",
        ),
    ] {
        project(
            tmp.path(),
            &[
                ("lib.rs", "mod service; mod a; mod b; mod data;"),
                (
                    "service.rs",
                    &format!(
                        "use crate::data::Key; pub struct Info({field}); {other} fn run(){{crate::a::run();crate::b::run();}}"
                    ),
                ),
                (
                    "a.rs",
                    "use crate::service::Info; use crate::data::Key; pub fn run(){}",
                ),
                (
                    "b.rs",
                    "use crate::service::Info; use crate::data::Key; pub fn run(){}",
                ),
                ("data.rs", definition),
            ],
        );
        let r = optimize(tmp.path());
        let o = &r["recommendations"]["options"][0];
        let p = &o["steps"][0]["projection"];
        assert_eq!(p["mode"], mode);
        assert_eq!(p["parameter"] == "Key", mode == "parameterized");
        assert_eq!(p["carried"] == json!(["data"]), mode == "declarations");
    }
}

fn project(root: &Path, sources: &[(&str, &str)]) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='1.0.0'\nedition='2021'\n",
    )
    .unwrap();
    for (name, src) in sources {
        let f = root.join("src").join(name);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, src).unwrap();
    }
}

fn optimize(root: &Path) -> J {
    let c = Config::load(None, None, None).unwrap();
    let raw = arch_capture::capture(root).unwrap();
    plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap()
}

#[test]
fn shared_types_carry_dependencies_and_reject_a_larger_cycle() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(
        root,
        &[
            ("lib.rs", "mod service; mod a; mod b; mod data;"),
            (
                "service.rs",
                "use crate::a::A as Model;\nuse crate::data::{Data, Other};\npub struct Order { value: Nested, model: Model, extra: Data }\nstruct Nested { id: crate::b::Id }\nfn keep(_:Other){}",
            ),
            ("a.rs", "use crate::service::Order; pub struct A;"),
            ("b.rs", "use crate::service::Order; pub struct Id;"),
            (
                "data.rs",
                "pub struct Data; pub struct Other; fn keep(_:crate::service::Order){}",
            ),
        ],
    );
    let r = optimize(root);
    let excluded = &r["recommendations"]["excluded"][0];
    assert_eq!(excluded["reason"], "would_expand_cycle");
    let a = &excluded["actions"][0];
    let shared = a["targets"][0].as_str().unwrap();
    assert_eq!(excluded["projection"]["moved"], json!(["Nested", "Order"]));
    assert_eq!(excluded["cycle_modules"], 5);
    let pairs = a["add_edges"].as_array().unwrap();
    for to in ["a", "b", "data"] {
        assert!(pairs.contains(&json!([shared, to])));
    }
    let removed = a["remove_edges"].as_array().unwrap();
    assert!(removed.contains(&json!(["service", "b"])));
    assert!(removed.contains(&json!(["service", "a"])));
    assert!(!removed.contains(&json!(["service", "data"])));
    assert!(
        !r["proof"]["catalogue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["id"] == a["id"])
    );
    arch_engine::save(&root.join("decision.json"), &r).unwrap();
    let (selected, rejected) = arch_engine::forecast::selection(
        &r,
        &arch_capture::capture(root).unwrap(),
        None,
        a["id"].as_str(),
        false,
    )
    .unwrap();
    assert!(rejected);
    assert_eq!(selected[0].id, a["id"]);
}

#[test]
fn all_references_count_even_beyond_the_five_display_samples() {
    let tmp = tempfile::tempdir().unwrap();
    for keep in ["", "fn still_needed(_:crate::data::Key){}"] {
        let fields = (0..7)
            .map(|i| format!("k{i}:crate::data::Key,"))
            .collect::<String>();
        project(
            tmp.path(),
            &[
                ("lib.rs", "mod service; mod a; mod b; mod data;"),
                (
                    "service.rs",
                    &format!(
                        "pub struct Info {{ {fields} }} {keep} fn run(){{crate::a::run();crate::b::run();}}"
                    ),
                ),
                ("a.rs", "use crate::service::Info; pub fn run(){}"),
                ("b.rs", "use crate::service::Info; pub fn run(){}"),
                ("data.rs", "pub struct Key;"),
            ],
        );
        let r = optimize(tmp.path());
        let p = &r["recommendations"]["options"][0]["steps"][0]["projection"];
        assert_eq!(p["carried"], json!(["data"]));
        assert_eq!(
            p["removed_from_provider"] == json!(["data"]),
            keep.is_empty()
        );
    }
}

#[test]
fn only_the_moved_declarations_transfer_their_links() {
    let tmp = tempfile::tempdir().unwrap();
    project(
        tmp.path(),
        &[
            ("lib.rs", "mod service; mod a; mod b; mod data;"),
            (
                "service.rs",
                "use crate::data::Key as Id; pub struct Info(Id); pub struct Config; fn run(){crate::a::run();crate::b::run();}",
            ),
            ("a.rs", "use crate::service::Info; pub fn run(){}"),
            ("b.rs", "use crate::service::Config; pub fn run(){}"),
            ("data.rs", "pub struct Key;"),
        ],
    );
    let r = optimize(tmp.path());
    let options = r["recommendations"]["options"].as_array().unwrap();
    let option = options
        .iter()
        .find(|o| o["actions"][0]["kind"] == "split_module");
    assert!(option.is_some());
    let o = option.unwrap();
    let a = &o["actions"][0];
    let new = &a["targets"][0];
    assert!(
        a["add_edges"]
            .as_array()
            .unwrap()
            .contains(&json!([new, "data"]))
    );
    assert!(
        a["remove_edges"]
            .as_array()
            .unwrap()
            .contains(&json!(["service", "data"]))
    );
    assert_eq!(o["steps"][0]["projection"]["mode"], "declarations");
    // The projection already names what moves.
    assert!(o["steps"][0].get("crossing").is_none());
    assert_eq!(a["reviewed"], false);
}

#[test]
fn target_os_requires_every_literal_and_the_remaining_branch() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    let platform = r#"
#[cfg(target_os="linux")] pub fn run() {}
#[cfg(any(target_os="macos",target_os="linux"))] pub fn one() {}
#[cfg(not(any(target_os="macos",target_os="linux")))] pub fn other() {}
fn unchanged(x:&str){ x.len(); }"#;
    sample(&r.join("copy"), "use crate::b::B;");
    for (extra, expected) in [
        ("", "observed_match"),
        (
            "#[cfg(not(any(target_os=\"linux\",target_os=\"macos\")))] use crate::absent::T;",
            "indeterminate",
        ),
        (
            "#[cfg(target_os=\"macos\")] use crate::absent::T;",
            "indeterminate",
        ),
        ("#[cfg(unix)] fn unknown(){}", "indeterminate"),
    ] {
        for side in ["base", "copy"] {
            fs::write(
                r.join(side).join("src/c.rs"),
                format!("{platform}\n{extra}"),
            )
            .unwrap();
        }
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        let v = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(v["status"], expected, "{extra}");
        if extra.is_empty() {
            let e = &v["coverage_evidence"];
            assert_eq!(e["blockers"], json!([]));
            assert_eq!(e["target_os_checks"].as_array().unwrap().len(), 3);
            assert_eq!(e["target_os_checks"][2]["target_os"], J::Null);
            assert!(
                e["neutral_blockers"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("cfg_unknown"))
            );
            assert_eq!(v["observed"]["imports_complete"], false);
        }
    }
}

#[test]
fn platform_only_edge_substitution_blocks_an_otherwise_stable_projection() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (guard, status) in [
        ("#[cfg(target_os=\"macos\")]", "indeterminate"),
        ("", "mismatch"),
    ] {
        for (dir, body) in [
            (
                "base",
                "use crate::a::A; use crate::b::B; pub fn make()->A {A}",
            ),
            ("copy", "use crate::b::B; pub fn make()->B {B}"),
        ] {
            let path = r.join(dir);
            sample(&path, body);
            for t in ["A", "B"] {
                fs::write(
                    path.join(format!("src/{}.rs", t.to_lowercase())),
                    format!("pub struct {t}; impl {t} {{pub fn read(&self){{}}}}"),
                )
                .unwrap();
            }
            fs::write(path.join("src/c.rs"),format!("fn untouched(x:&str){{x.len();}}\n{guard}\nfn active(){{crate::error::make().read();}}")).unwrap();
        }
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        let v = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], 1);
        assert_eq!(v["expected"]["edges"], v["observed"]["edges"]);
        if guard.is_empty() {
            assert_eq!(v["observed"]["imports_complete"], true);
            assert_eq!(v["coverage_evidence"]["blockers"], json!([]));
            assert_eq!(v["unexpected_edges"][0]["from"], "c");
            assert_eq!(v["unexpected_edges"][0]["to"], "b");
            assert_eq!(v["missing_edges"][0]["from"], "c");
            assert_eq!(v["missing_edges"][0]["to"], "a");
        } else {
            assert_eq!(v["matches_topology"], true);
            assert!(
                !v["coverage_evidence"]["blockers"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[test]
fn complete_sequence_calls_can_pass_strict_reconcile_but_opaque_adapters_cannot() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (chain, status, code) in [
        ("v.iter().cloned().sum::<u64>()", "match", 0),
        ("v.unknown().cloned().sum::<u64>()", "observed_match", 1),
    ] {
        let body = format!("fn total(v:&[u64])->u64{{{chain}}}");
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(v["observed"]["method_calls"], 3);
        assert_eq!(
            v["observed"]["standard_method_calls"],
            if code == 0 { 3 } else { 0 }
        );
        assert_eq!(
            v["coverage_evidence"]["stable"],
            if code == 0 { 0 } else { 3 }
        );
        sample(
            &r.join("copy"),
            &format!(
                "use crate::b::B;\n{}",
                body.replace(".cloned()", ".unproven()")
            ),
        );
        let drift = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(drift["status"], "indeterminate");
        assert!(drift["coverage_evidence"]["added"].as_u64().unwrap() > 0);
    }
}

#[test]
fn strict_reconcile_distinguishes_one_item_from_a_slice_or_new_expression() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (index, status, code) in [("i", "match", 0), ("1..", "observed_match", 1)] {
        let body = format!(
            "struct Item; impl Item{{fn value(&self){{}}}} fn read(x:&[Item],i:usize){{x[{index}].value();}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(
            v["observed"]["local_method_calls"],
            if code == 0 { 1 } else { 0 }
        );
        assert_eq!(v["coverage_evidence"]["stable"], code);
        sample(
            &r.join("copy"),
            &format!(
                "use crate::b::B;\n{}",
                body.replace(".value()", ".unknown()")
            ),
        );
        let drift = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(drift["status"], "indeterminate");
        assert_eq!(drift["coverage_evidence"]["added"], 1);
    }
}

#[test]
fn strict_reconcile_tracks_tuple_slot_and_new_method_gaps() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (slot, status, code) in [(0, "match", 0), (1, "observed_match", 1)] {
        let body = format!(
            "struct X; impl X{{fn read(&self){{}}}} fn pair()->(X,u8){{(X,0)}} fn f(){{pair().{slot}.read();}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], code);
        assert_eq!(v["observed"]["local_method_calls"], 1 - code);
        sample(
            &r.join("copy"),
            &format!(
                "use crate::b::B;\n{}",
                body.replace(".read()", ".unknown()")
            ),
        );
        let drift = compare(r, &["--fail-on-mismatch"], 1);
        assert_eq!(drift["status"], "indeterminate");
        assert_eq!(drift["coverage_evidence"]["added"], 1);
    }
}

#[test]
fn map_lookup_preserves_strict_uncertainty_for_changed_payloads() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (transform, status, exit) in [("", "match", 0), (".map(|_| other)", "observed_match", 1)] {
        let body = format!(
            "struct Row; impl Row{{fn read(&self){{}}}} fn f(m:&std::collections::HashMap<u8,Row>,other:&Row){{m.get(&0){transform}.unwrap().read();}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], exit);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], exit);
        assert_eq!(v["observed"]["local_method_calls"], 1 - exit);
    }
}

#[test]
fn strict_reconcile_keeps_the_dynamic_call_after_tracing_its_return() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (source, status, code) in [
        ("x:Row", "match", 0),
        ("v:&dyn Source", "observed_match", 1),
    ] {
        let call = if code == 0 { "x" } else { "v.row()" };
        let body = format!(
            "struct Row;impl Row{{fn read(&self){{}}}}trait Source{{fn row(&self)->Row;}}fn run({source}){{{call}.read();}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], code);
        assert_eq!(v["observed"]["local_method_calls"], 1);
    }
}

#[test]
fn strict_reconcile_drops_item_evidence_after_a_map() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (transform, status, code) in [("", "match", 0), (".map(|_| Other)", "observed_match", 1)] {
        let body = format!(
            "struct Row;struct Other;impl Row{{fn read(&self){{}}}}impl Other{{fn read(&self){{}}}}fn f(rows:Vec<Row>){{rows.into_iter(){transform}.for_each(|row| row.read());}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], code);
        assert_eq!(v["observed"]["local_method_calls"], 1 - code);
    }
}

#[test]
fn strict_reconcile_checks_the_item_after_iterator_adapters() {
    let (d, cfg, _, _) = fixture();
    let r = d.path();
    for (step, status, code) in [
        ("skip(1).take(2)", "match", 0),
        ("skip(1).map(|_| Other)", "observed_match", 1),
    ] {
        let body = format!(
            "struct Row;struct Other;impl Row{{fn read(&self){{}}}}impl Other{{fn read(&self){{}}}}fn f(rows:Vec<Row>){{rows.into_iter().{step}.for_each(|row| row.read());}}"
        );
        sample(
            &r.join("base"),
            &format!("use crate::a::A;\nuse crate::b::B;\n{body}"),
        );
        let raw = arch_capture::capture(&r.join("base")).unwrap();
        let report = plan::compute(&cfg, &raw, 10, "maintenance", 500, true).unwrap();
        arch_engine::save(&r.join("decision.json"), &report).unwrap();
        sample(&r.join("copy"), &format!("use crate::b::B;\n{body}"));
        let v = compare(r, &["--fail-on-mismatch"], code);
        assert_eq!(v["status"], status);
        assert_eq!(v["coverage_evidence"]["stable"], code);
        assert_eq!(v["observed"]["local_method_calls"], 1 - code);
    }
}
