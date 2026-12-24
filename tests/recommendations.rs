use arch_engine::{J, model::Config, plan};
use serde_json::json;
use std::path::Path;

/// `simulate` on the historical graph, with or without a forecast.
fn simulate(forecast: Option<&Path>) -> (J, String) {
    let tmp = tempfile::tempdir().unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_archtuner"));
    if let Some(file) = forecast {
        command.arg("simulate").arg("--forecast").arg(file);
    } else {
        command.arg("simulate");
    }
    let out = command
        .args(["--graph", "docs/self/before.json"])
        .args(["--catalog", "examples/self-catalog.json", "--out"])
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: J =
        serde_json::from_slice(&std::fs::read(tmp.path().join("decision.json")).unwrap()).unwrap();
    assert_eq!(
        report["search"],
        serde_json::from_slice::<J>(&out.stdout).unwrap()
    );
    let md = std::fs::read_to_string(tmp.path().join("recommendations.md")).unwrap();
    (report, md)
}

#[test]
fn cli_exports_the_modeled_gain_and_its_breakpoint() {
    let (report, md) = simulate(Some(Path::new("examples/self-forecast.json")));
    assert_eq!(report["recommendations"]["default_forecast"], false);
    for text in [
        "126,5 min",
        "81,5 min",
        "120 min",
        "surcoût de 7 min",
        "Conserver l’existant",
        "first_step_below_threshold",
    ] {
        assert!(md.contains(text), "{text}");
    }
}

#[test]
fn times_are_hidden_under_the_default_forecast() {
    let (own, _) = simulate(Some(Path::new("examples/self-forecast.json")));
    let (report, md) = simulate(None);
    assert_eq!(report["recommendations"]["default_forecast"], true);
    let mut words = md.split(|c: char| !c.is_alphanumeric());
    assert!(!words.any(|word| word == "min"), "{md}");
    for text in ["Gain net", "Horizon", "surcoût", "seuil"] {
        assert!(!md.contains(text), "{text}: {md}");
    }
    let cycles = &report["recommendations"]["keep"]["cycle_modules"];
    let first = &report["recommendations"]["options"][0];
    let row = |name: &str, files: usize, key: &str| {
        let after = &first[key]["cycle_modules"];
        format!("| {name} | {files} | {cycles} → {after} |")
    };
    assert!(md.contains(&row("Plan complet", 8, "plan")), "{md}");
    assert!(md.contains(&row("Première étape", 4, "first_step")), "{md}");
    assert!(md.contains("--forecast"));
    // Advice, order and figures for other tools do not depend on the display.
    assert_eq!(
        report["recommendations"]["options"],
        own["recommendations"]["options"]
    );

    // The file written by `archtuner init` holds the same values.
    let copy = tempfile::tempdir().unwrap();
    let file = copy.path().join("forecast.json");
    std::fs::write(&file, include_str!("../examples/default-forecast.json")).unwrap();
    assert_eq!(simulate(Some(&file)).1, md);

    // Any stated frequency or cost makes it a forecast of the project.
    let mut forecast = Config::load(None, None, None).unwrap().f;
    assert!(forecast.is_default());
    forecast.source_id = Some("src_1".into());
    forecast.previous_drift_bp = Some(10);
    assert!(forecast.is_default());
    forecast.scenarios[0]
        .frequency
        .insert("all_modules".into(), 3);
    assert!(!forecast.is_default());
}

fn historical() -> (Config, J) {
    let c = Config::load(None, None, Some(Path::new("examples/self-catalog.json"))).unwrap();
    let graph: J = serde_json::from_str(include_str!("../docs/self/before.json")).unwrap();
    (
        c,
        json!({"graph":graph,"files":{},"coverage":{"profile":"imported-v1","complete":false,
        "imports_complete":false,"syntax_complete":false,"public_api_complete":false}}),
    )
}

#[test]
fn plan_and_first_step_have_separate_economics_and_limits() {
    let (mut c, raw) = historical();
    let r = plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap();
    let choices = &r["recommendations"];
    let best = &choices["options"][0];
    assert_eq!(best["selected"], true);
    assert_eq!(best["actions"], r["chosen"]);
    assert_eq!(choices["minimum_gain_min"], 120);
    assert_eq!(best["plan"]["migration_max_min"], 60);
    assert_eq!(best["plan"]["risk_min"], 10);
    assert_eq!(best["plan"]["net_milli_min"], 126500);
    assert_eq!(best["plan"]["extra_cost_to_miss_min"], 7);
    assert_eq!(best["first_step"]["net_milli_min"], 81500);
    assert_eq!(best["first_step"]["migration_max_min"], 35);
    assert_eq!(best["first_step"]["risk_min"], 5);
    assert_eq!(best["first_step"]["extra_cost_to_miss_min"], 0);
    for reason in [
        "first_step_below_threshold",
        "unreviewed_action",
        "incomplete_imports",
    ] {
        assert!(
            best["blockers"]
                .as_array()
                .unwrap()
                .contains(&json!(reason))
        );
    }
    assert_eq!(choices["keep"]["net_milli_min"], 0);
    assert_eq!(choices["keep"]["selected"], false);
    assert_ne!(r["search"]["decision"], "refactor.propose");
    for extra in [6, 7] {
        c.cat
            .actions
            .iter_mut()
            .find(|a| a.id == "shared_fingerprint")
            .unwrap()
            .cost_min = 25 + extra;
        let report = plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap();
        let option = &report["recommendations"]["options"][0];
        assert_eq!(option["plan"]["meets_threshold"], extra == 6);
        assert_eq!(option["plan"]["net_milli_min"], 126500 - 1000 * extra);
    }
}

#[test]
fn shared_extraction_is_discovered_and_never_grants_a_lease() {
    let (_, raw) = historical();
    let c = Config::load(None, None, None).unwrap();
    let r = plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap();
    let options = r["recommendations"]["options"].as_array().unwrap();
    assert!(!options.is_empty() && options.len() <= 3);
    assert!(r["search"]["evaluated"].as_u64().unwrap() <= 500);
    let extraction = options
        .iter()
        .flat_map(|o| o["actions"].as_array().unwrap())
        .find(|a| a["kind"] == "split_module" && a["subject"] == "crates__capture__lib")
        .unwrap();
    assert_eq!(extraction["reviewed"], false);
    assert_eq!(extraction["remove_edges"].as_array().unwrap().len(), 2);
    assert_eq!(extraction["create"].as_object().unwrap().len(), 1);
    let (id, file) = extraction["create"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    assert_eq!(id, &arch_capture::rust_module_id(file.as_str().unwrap()));
    assert_eq!(extraction["add_edges"].as_array().unwrap().len(), 3);
    assert!(
        options
            .iter()
            .all(|o| o.get("plan_id").is_none() && !o["blockers"].as_array().unwrap().is_empty())
    );
    assert_ne!(r["search"]["decision"], "refactor.propose");
    assert_eq!(
        r,
        plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap()
    );
}

#[test]
fn cli_modules_stay_out_of_dependency_cycles() {
    let raw = arch_capture::capture(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let graph = arch_engine::model::Graph::from_snapshot(&raw).unwrap();
    let stats = graph.stats();
    for path in [
        "src/main.rs",
        "src/cli.rs",
        "src/quickstart.rs",
        "src/compare.rs",
        "src/compare/input.rs",
        "src/compare/delta.rs",
        "src/compare/report.rs",
        "src/markdown.rs",
    ] {
        let id = &graph.owners[path];
        assert!(stats.iter().any(|s| &s.id == id && !s.cycle), "{path}");
    }
}

#[test]
fn shared_extraction_requires_real_rust_files_and_respects_the_cap() {
    let c = Config::load(None, None, None).unwrap();
    for (count, ext) in [(3, "ts"), (104, "rs")] {
        let names = (0..count).map(|i| format!("m{i}")).collect::<Vec<_>>();
        let owners = names
            .iter()
            .map(|n| (format!("src/{n}.{ext}"), n))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut edges = Vec::new();
        for pair in names.windows(2) {
            for (a, b) in [(&pair[0], &pair[1]), (&pair[1], &pair[0])] {
                edges.push(json!({"from":a,"to":b,"weight":1,"kinds":{"import":1}}));
            }
        }
        let raw = json!({"graph":{"modules":names.iter().map(|n|json!({"id":n})).collect::<Vec<_>>(),
            "edges":edges,"fileModules":owners},"coverage":{"complete":true,"imports_complete":true},"files":{}});
        let report = plan::compute(&c, &raw, 10, "maintenance", 1, true);
        assert!(report.is_ok(), "{ext}");
        let r = report.unwrap();
        let catalog = r["proof"]["catalogue"].as_array().unwrap();
        if ext == "ts" {
            assert!(!catalog.iter().any(|a| a["kind"] == "split_module"));
        } else {
            assert_eq!(catalog.len(), 512);
            assert_eq!(r["recommendations"]["omitted_extractions"], 2);
            assert_eq!(r["search"]["evaluated"], 1);
        }
    }
}

#[test]
fn exploratory_cost_cannot_overflow_the_selected_result() {
    let mut c = Config::load(None, None, None).unwrap();
    c.f.scenarios[0]
        .frequency
        .insert("all_modules".into(), 1_000_000);
    c.cat.actions.push(arch_engine::model::Action {
        id: "expensive".into(),
        kind: "move_symbol".into(),
        subject: "thing".into(),
        files: vec!["src/a.rs".into()],
        remove_edges: vec![("a".into(), "b".into())],
        savings: std::collections::BTreeMap::from([("all_modules".into(), -1_000_000_000)]),
        ..Default::default()
    });
    let raw = json!({"graph":{"modules":[{"id":"a"},{"id":"b"}],"edges":[{"from":"a","to":"b"}],
        "fileModules":{"src/a.rs":"a","src/b.rs":"b"}},"coverage":{"complete":true,"imports_complete":true},"files":{}});
    let report = plan::compute(&c, &raw, 10, "maintenance", 500, true);
    assert!(report.is_ok());
    let r = report.unwrap();
    assert_eq!(r["search"]["best"]["value_milli_min"], 0);
    let e = &r["recommendations"]["options"][0]["plan"];
    assert_eq!(e.get("net_milli_min"), Some(&J::Null));
    assert!(e["gain_numerator"].as_str().unwrap().starts_with('-'));
}

#[test]
fn no_change_and_partial_search_are_explicit() {
    let (c, raw) = historical();
    let partial = plan::compute(&c, &raw, 10, "maintenance", 1, true).unwrap();
    assert_eq!(partial["recommendations"]["stop"], "NODE_LIMIT");
    assert_eq!(partial["recommendations"]["keep"]["selected"], true);
    assert_eq!(partial["recommendations"]["options"], json!([]));
    assert_eq!(partial["search"]["evaluated"], 1);
    assert_eq!(partial["search"]["decision"], "refactor.defer");
    let c = Config::load(None, None, None).unwrap();
    let clean = json!({"graph":{"modules":[{"id":"a"}],"edges":[],"fileModules":{"src/a.rs":"a"}},
        "coverage":{"complete":true,"imports_complete":true,"syntax_complete":true,"public_api_complete":true},"files":{}});
    let r = plan::compute(&c, &clean, 10, "maintenance", 500, true).unwrap();
    assert_eq!(r["recommendations"]["keep"]["selected"], true);
    assert_eq!(r["recommendations"]["keep"]["admissible"], true);
    assert_eq!(r["recommendations"]["options"], json!([]));
}
