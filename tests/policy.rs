use arch_engine::{evaluate::*, model::*, plan, *};
use serde_json::json;
use std::path::Path;
fn demo() -> (Config, J) {
    let mut c = Config::load(
        Some(Path::new("docs/exemples/politique.json")),
        Some(Path::new("docs/exemples/scenarios.json")),
        None,
    )
    .unwrap();
    c.cat = Catalog {
        contracts: vec!["checkout-v1".into()],
        ..Default::default()
    };
    c.f.ticket_family = Some("discount".into());
    let raw = json!({"graph":{"modules":[{"id":"cart"},{"id":"order"},{"id":"invoice"}],"edges":[],"fileModules":{"src/cart.rs":"cart","src/order.rs":"order","src/invoice.rs":"invoice"}},"coverage":{"complete":true,"imports_complete":true,"syntax_complete":true,"public_api_complete":true},"files":{}});
    (c, raw)
}
fn fixtures(c: &mut Config, r: i64, t: i64, budget: i64) {
    c.f.scenarios[0].frequency.insert("discount".into(), r);
    c.f.scenarios[0].frequency.insert("tax".into(), t);
    c.p.budget_min = budget;
}
#[test]
fn profile_matches_reference_cases() {
    for (r, t, budget, cnt, subject, val, after) in [
        (10, 2, 720, 9, "discount", 360, 1000),
        (2, 10, 720, 9, "tax", 360, 1000),
        (10, 2, 360, 1, "", 0, 6000),
        (10, 2, 480, 7, "discount", 30, 3500),
        (8, 0, 540, 5, "discount", 180, 0),
        (8, 8, 720, 9, "tax", 180, 4000),
        (10, 10, 1080, 25, "tax", 720, 0),
    ] {
        let (mut c, raw) = demo();
        fixtures(&mut c, r, t, budget);
        let report = plan::compute(
            &c,
            &raw,
            10,
            if t == 0 { "ticket" } else { "maintenance" },
            1000,
            t != 0,
        )
        .unwrap();
        let s = &report["search"];
        assert_eq!(s["status"], "OPTIMAL");
        assert_eq!(s["admissible"], cnt);
        assert_eq!(s["best"]["value_milli_min"], val * 1000);
        assert_eq!(
            s["best"]["operations"][0]["subject"].as_str().unwrap_or(""),
            subject
        );
        assert_eq!(s["best"]["target"]["drift_low_bp"], after);
        if t != 0 && budget >= 720 {
            assert_eq!(s["evaluated"], 25)
        }
        if val < 120 {
            assert_eq!(s["decision"], "refactor.defer")
        }
    }
}
#[test]
fn obligations_cannot_be_bought() {
    let (mut c, raw) = demo();
    fixtures(&mut c, 3, 2, 720);
    c.cat
        .group_members
        .insert("consumers".into(), c.f.module_bit_order.clone());
    c.p.rules.push(serde_json::from_value(json!({"id":"unique","scope":"shop","kind":"unique_rule","phase":"terminal","reason":"centralize","parameters":{"rule_id":"tax","consumer_group":"consumers"}})).unwrap());
    let report = plan::compute(&c, &raw, 10, "maintenance", 1000, false).unwrap();
    assert_eq!(report["search"]["decision"], "compliance.review");
    assert_eq!(report["search"]["best"]["value_milli_min"], -360000);
    c.p.rules.push(serde_json::from_value(json!({"id":"lock","scope":"invoice","kind":"freeze","phase":"invariant","reason":"do not edit","parameters":{"source_id":"current"}})).unwrap());
    c.validate().unwrap();
    let s = plan::compute(&c, &raw, 10, "maintenance", 1000, false).unwrap();
    assert_eq!(s["search"]["status"], "INFEASIBLE");
    assert!(s["search"]["best"].is_null());
    assert_eq!(s["search"]["decision"], "policy.conflict");
}
#[test]
fn no_false_optimum_after_cutoff() {
    let (c, raw) = demo();
    let s = plan::compute(&c, &raw, 10, "ticket", 1, false).unwrap();
    assert_eq!(s["search"]["status"], "FEASIBLE");
    assert_eq!(s["search"]["evaluated"], 1);
    assert_eq!(s["search"]["best"]["value_milli_min"], 0);
    assert_ne!(s["search"]["decision"], "refactor.propose");
}
#[test]
fn graph_coverage_missing_and_trigger() {
    let (mut c, mut raw) = demo();
    raw["coverage"]["complete"] = json!(false);
    let s = plan::compute(&c, &raw, 10, "maintenance", 1000, true).unwrap();
    assert_eq!(s["search"]["status"], "UNKNOWN");
    assert_eq!(s["search"]["decision"], "evidence.missing");
    raw["coverage"]["complete"] = json!(true);
    c.f.ticket_family = None;
    assert_eq!(
        plan::compute(&c, &raw, 10, "ticket", 500, false).unwrap()["search"]["decision"],
        "evidence.missing"
    );
}
#[test]
fn invalid_units_risk_and_policy() {
    let (c, _) = demo();
    let mut v = c.clone();
    v.p.metrics[0].unit = "bytes".into();
    assert!(v.validate().is_err());
    let mut v = c.clone();
    v.p.rearm_bp = v.p.open_bp;
    assert!(v.validate().is_err());
    let mut v = c.clone();
    v.p.lambda_bp = 100;
    assert!(v.validate().is_err());
    let mut v = c.clone();
    v.f.scenarios[0].mass_bp = 9999;
    assert!(v.validate().is_err());
    let mut v = c;
    v.p.metrics[0].weight_bp = 0;
    assert!(v.validate().is_err());
}
#[test]
fn deterministic_report_and_epsilon() {
    let (mut c, raw) = demo();
    let x = plan::compute(&c, &raw, 100, "maintenance", 500, true).unwrap();
    assert_eq!(
        x,
        plan::compute(&c, &raw, 100, "maintenance", 500, true).unwrap()
    );
    c.p.metrics[0].weight_bp = 9000;
    c.p.metrics.push(Metric {
        id: "edges".into(),
        weight_bp: 1000,
        good: 0,
        bad: 10,
        unit: "count".into(),
        epsilon_bp: 0,
    });
    let y = plan::compute(&c, &raw, 100, "maintenance", 500, true).unwrap();
    assert_eq!(y["search"]["admissible"], 1);
    assert_eq!(y["search"]["decision"], "refactor.defer");
}
#[test]
fn prerequisites_not_pruned_by_family_name() {
    let (mut c, raw) = demo();
    c.f.module_bit_order.clear();
    c.p.metrics[0].id = "future_work".into();
    c.f.units_min.insert("discount".into(), 60);
    let mut first = Action {
        id: "bonus".into(),
        kind: "share_rule".into(),
        subject: "discount".into(),
        requires: vec!["init".into()],
        group: "share.first".into(),
        ..Default::default()
    };
    first.savings.insert("discount".into(), 40);
    let init = Action {
        id: "init".into(),
        kind: "share_rule".into(),
        subject: "discount".into(),
        group: "share.init".into(),
        ..Default::default()
    };
    c.cat.actions = vec![first, init];
    c.validate().unwrap();
    let r = plan::compute(&c, &raw, 10, "maintenance", 500, true).unwrap();
    assert_eq!(r["proof"]["actions"], json!(["init", "bonus"]));
    assert_eq!(r["search"]["best"]["value_milli_min"], 300000);
}
#[test]
fn three_valued_rule_and_stale_measurement() {
    let (mut c, mut raw) = demo();
    c.p.rules.clear();
    c.p.rules.push(serde_json::from_value(json!({"id":"layers","scope":"shop","kind":"forbid_path","phase":"invariant","reason":"layers","parameters":{"from":"cart","to":"invoice","edge_kind":"import"}})).unwrap());
    raw["coverage"]["imports_complete"] = json!(false);
    let mut g = Graph::from_snapshot(&raw).unwrap();
    for (expected, edges) in [
        ("unknown", vec![]),
        ("fail", vec![("cart", "order"), ("order", "invoice")]),
    ] {
        g.imports = edges
            .into_iter()
            .map(|(a, b)| (a.into(), b.into()))
            .collect();
        let e = EvaluationContext {
            cfg: &c,
            raw: &raw,
            base: &g,
            at: 1,
        }
        .evaluate(&g, &[])
        .unwrap();
        assert_eq!(e.score["hard"], expected);
    }
}

#[test]
fn exception_expires_and_cannot_cover_another_witness() {
    let (mut c, mut raw) = demo();
    c.p.rules=vec![serde_json::from_value(json!({"id":"rule1","scope":"shop","kind":"forbid_edge","phase":"invariant","parameters":{"from":"cart","to":"order","edge_kind":"import"},"reason":"example"})).unwrap()];
    raw["graph"]["edges"] = json!([{"from":"cart","to":"order","kinds":{"import":1}}]);
    let g = Graph::from_snapshot(&raw).unwrap();
    let eval = |cfg: &Config, at: u64, graph: &Graph| {
        EvaluationContext {
            cfg,
            raw: &raw,
            base: &g,
            at,
        }
        .evaluate(graph, &[])
        .unwrap()
    };
    let start = eval(&c, 50, &g);
    let id = start.details["rules"][0]["witness_id"].as_str().unwrap();
    c.cat.exceptions.push(Exception {
        rule_id: "rule1".into(),
        source_id: Config::source_id(&raw),
        witness_id: id.into(),
        approved_by: "team".into(),
        reason: "until next release".into(),
        expires_at_s: 70,
    });
    c.validate().unwrap();
    assert_eq!(eval(&c, 69, &g).score["hard"], "pass");
    assert_eq!(eval(&c, 70, &g).score["hard"], "fail");
    assert_eq!(c.snapshot_at(&raw, 68), c.snapshot_at(&raw, 69));
    assert_ne!(c.snapshot_at(&raw, 69), c.snapshot_at(&raw, 70));
    let mut other = g.clone();
    other.edges.insert(("order".into(), "invoice".into()));
    assert_eq!(eval(&c, 69, &other).score["hard"], "fail");
}
#[test]
fn external_measure_expiry_makes_obligation_unknown() {
    let (mut c, raw) = demo();
    c.p.metrics = vec![Metric {
        id: "p95".into(),
        weight_bp: 10000,
        good: 10,
        bad: 1000,
        unit: "ms".into(),
        epsilon_bp: 0,
    }];
    c.p.rules=vec![serde_json::from_value(json!({"id":"latency","scope":"shop","kind":"metric_limit","phase":"terminal","parameters":{"metric":"p95","operator":"le","unit":"ms","max_age_s":"30","value":"500"},"reason":"SLO"})).unwrap()];
    c.cat.facts.insert(
        "p95".into(),
        Measurement {
            source_id: Config::source_id(&raw),
            value: 98,
            unit: "ms".into(),
            observed_at_s: 10,
        },
    );
    c.validate().unwrap();
    let g = Graph::from_snapshot(&raw).unwrap();
    let measure = |at| {
        EvaluationContext {
            cfg: &c,
            raw: &raw,
            base: &g,
            at,
        }
        .evaluate(&g, &[])
        .unwrap()
        .score
    };
    assert_eq!(measure(40)["hard"], "pass");
    assert_eq!(measure(41)["hard"], "unknown");
    assert_ne!(c.snapshot_at(&raw, 40), c.snapshot_at(&raw, 41))
}

#[test]
fn exclude_paths_optional_preserves_fingerprint_and_validates() {
    let (base, _) = demo();
    let serialized = serde_json::to_value(&base.p).unwrap();
    assert!(serialized.get("exclude_paths").is_none());
    let base_id = base.policy_id();

    let mut with_excludes = base.clone();
    with_excludes.p.exclude_paths = vec!["docs/".into(), "generated/**/*.js".into()];
    with_excludes.validate().unwrap();
    assert_ne!(with_excludes.policy_id(), base_id);

    for bad in ["", "../escape", "/abs/path", "bad\\slash", "docs//sub"] {
        let mut invalid = base.clone();
        invalid.p.exclude_paths = vec![bad.into()];
        assert!(invalid.validate().is_err(), "expected {bad:?} to fail");
    }
}
