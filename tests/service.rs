use arch_engine::{service::*, *};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;
fn write(p: &Path, s: &str) {
    fs::write(p, s).unwrap()
}
fn project(p: &Path) {
    fs::create_dir_all(p.join("src")).unwrap();
    write(
        &p.join("Cargo.toml"),
        "[package]\nname=\"demo\"\nversion=\"1.0.0\"\nedition=\"2021\"\n",
    );
    write(&p.join("src/lib.rs"), "pub mod error; pub mod parse;");
    write(
        &p.join("src/error.rs"),
        "use crate::parse::Error;\npub fn kind(_: Error){}",
    );
    write(
        &p.join("src/parse.rs"),
        "pub struct Error; use crate::error::kind; pub fn run() { kind(Error) }",
    );
}
fn fixture() -> (TempDir, Arc<Service>) {
    let t = tempfile::tempdir().unwrap();
    let b = t.path().join("base");
    let c = t.path().join("other");
    project(&b);
    project(&c);
    let state = t.path().join("db");
    let path = |n: &str| Some(PathBuf::from(format!("examples/semver-{n}.json")));
    let host = Service::open(Options {
        root: b,
        state,
        candidate: Some(c),
        runner: "off".into(),
        policy: path("policy"),
        forecast: path("forecast"),
        catalog: path("catalog"),
        actor: "client".into(),
    })
    .unwrap();
    (t, host)
}
fn analyze(s: &Service) -> J {
    s.cli_job(
        "arch_analyze",
        json!({"source_id":"current","policy_id":"current","forecast_id":"current"}),
    )
    .unwrap()
    .1
}
fn prepare(s: &Service) -> J {
    let snapshot = analyze(s);
    let (id,plan)=s.cli_job("arch_optimize",json!({"snapshot_id":snapshot["snapshot_id"],"mode":"ticket","intent_id":"maintain","max_nodes":500})).unwrap();
    assert_eq!(plan["decision"], "refactor.propose", "{plan}");
    let db = s.db().unwrap();
    let rep = db.require("report", &id).unwrap();
    assert_eq!(
        s.replay(rep["decision_id"].as_str().unwrap()).unwrap()["identical"],
        true
    );
    let e = db.events(0, 20).unwrap()["events"][0].clone();
    json!({"request_id":"claim","snapshot_id":snapshot["snapshot_id"],"event_id":e["event_id"],"plan_id":e["plan_id"]})
}
fn renew(l: &J) -> J {
    json!({"request_id":"rn","claim_id":l["claim_id"],"epoch":l["epoch"]})
}
#[test]
fn idempotency_expiry_fences_old_owner() {
    let (_t, s) = fixture();
    let mut a = prepare(&s);
    let l = s.invoke("arch_claim", a.clone()).unwrap();
    assert_eq!(l, s.invoke("arch_claim", a.clone()).unwrap());
    let mut mismatch = a.clone();
    mismatch["event_id"] = json!("another");
    assert_eq!(
        s.invoke("arch_claim", mismatch).unwrap_err(),
        "IDEMPOTENCY_CONFLICT"
    );
    let db = s.db().unwrap();
    let mut saved = db.require("meta", "active").unwrap();
    saved["until"] = json!(0);
    db.put("meta", "active", &saved).unwrap();
    assert_eq!(
        s.invoke("arch_claim", a.clone()).unwrap_err(),
        "STALE_LEASE"
    );
    a["request_id"] = json!("claim2");
    let l2 = s.invoke("arch_claim", a).unwrap();
    assert_eq!(l2["epoch"], 2);
    assert_eq!(
        s.invoke("arch_renew", renew(&l)).unwrap_err(),
        "STALE_LEASE"
    );
}
#[test]
fn stale_and_two_sources() {
    let (t, s) = fixture();
    let a = prepare(&s);
    let l = s.invoke("arch_claim", a).unwrap();
    let base = t.path().join("base/src/lib.rs");
    write(&base, "pub mod error; pub mod parse; // revision 2");
    assert_eq!(
        s.invoke("arch_renew", renew(&l)).unwrap_err(),
        "STALE_SNAPSHOT"
    );
    analyze(&s);
    let db = s.db().unwrap();
    assert!(db.require("meta", "active").unwrap().is_null());
    assert_eq!(db.events(0, 1).unwrap()["has_more"], true);
    assert_eq!(db.events(1, 1).unwrap()["events"][0]["kind"], "plan.stale");
}
#[test]
fn two_claims_one_winner() {
    let (_t, s) = fixture();
    let a = prepare(&s);
    let handles = (0..2)
        .map(|i| {
            let svc = Arc::clone(&s);
            let mut args = a.clone();
            args["request_id"] = json!(format!("race{i}"));
            std::thread::spawn(move || svc.invoke("arch_claim", args))
        })
        .collect::<Vec<_>>();
    let mut outcomes = vec![];
    for h in handles {
        outcomes.push(h.join().unwrap())
    }
    assert_eq!(outcomes.iter().filter(|v| v.is_ok()).count(), 1);
    assert!(
        outcomes
            .iter()
            .any(|e| e.as_ref().err().is_some_and(|s| s == "LEASE_BUSY"))
    );
}
#[test]
fn evidence_missing_or_bad_patch_stops_finish() {
    let (t, s) = fixture();
    let claim = s.invoke("arch_claim", prepare(&s)).unwrap();
    write(
        &t.path().join("other/src/lib.rs"),
        "pub mod error; pub mod parse; pub fn unplanned(){}",
    );
    let (id,proof)=s.cli_job("arch_verify",json!({"claim_id":claim["claim_id"],"epoch":claim["epoch"],"plan_id":claim["plan_id"],"candidate_id":"current"})).unwrap();
    assert_eq!(proof["result"], "fail");
    for id in ["scope", "public_api", "whole_graph"] {
        assert!(proof["failures"].as_array().unwrap().contains(&json!(id)))
    }
    let finish = json!({"request_id":"finish","claim_id":claim["claim_id"],"epoch":claim["epoch"],"outcome":"submit","verification_job_id":id});
    assert_eq!(
        s.invoke("arch_finish", finish).unwrap_err(),
        "CHECKS_FAILED"
    );
}
#[test]
fn same_source_never_counts_twice() {
    let (_t, s) = fixture();
    let _ = analyze(&s);
    let db = s.db().unwrap();
    let first = db.require("zone", "semver-error").unwrap();
    analyze(&s);
    assert_eq!(first, db.require("zone", "semver-error").unwrap());
}

fn stateful(t: &TempDir, policy: Option<PathBuf>) -> Arc<Service> {
    Service::open(Options {
        root: t.path().join("base"),
        state: t.path().join("state"),
        candidate: None,
        runner: "off".into(),
        policy,
        forecast: None,
        catalog: None,
        actor: "observer".into(),
    })
    .unwrap()
}

#[test]
fn snapshot_reports_effective_settings_without_loading_local_overrides() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("base");
    project(&root);
    let dir = root.join(".archtuner");
    fs::create_dir(&dir).unwrap();
    for key in ["policy", "forecast", "catalog"] {
        write(&dir.join(format!("{key}.json")), "invalid if loaded");
    }
    let host = stateful(&t, None);
    let first = analyze(&host);
    let settings = &first["settings"];
    assert_eq!(settings["policy"]["origin"], "built-in");
    assert_eq!(settings["policy"]["id"], first["policy_id"]);
    assert_eq!(settings["forecast"]["id"], hash("forecast", &host.config.f));
    assert_eq!(settings["catalog"]["id"], hash("catalog", &host.config.cat));
    assert_eq!(
        settings["ignored_project_files"],
        json!([
            ".archtuner/policy.json",
            ".archtuner/forecast.json",
            ".archtuner/catalog.json"
        ])
    );
    let mut policy = host.config.p.clone();
    policy.open_bp = 5100;
    let path = dir.join("policy.json");
    save(&path, &json!(policy)).unwrap();
    let selected = stateful(&t, Some(path));
    let second = analyze(&selected);
    assert_eq!(second["settings"]["policy"]["origin"], "project");
    assert_ne!(second["policy_id"], first["policy_id"]);
    assert_eq!(
        second["settings"]["ignored_project_files"],
        json!([".archtuner/forecast.json", ".archtuner/catalog.json"])
    );
    let uri = format!(
        "arch://local/snapshot/{}",
        first["snapshot_id"].as_str().unwrap()
    );
    assert_eq!(
        selected.invoke("arch_read", json!({"uri":uri})).unwrap()["artifact"],
        first
    );

    let external = t.path().join("host.json");
    save(&external, &json!(policy)).unwrap();
    let third = analyze(&stateful(&t, Some(external)));
    assert_eq!(third["snapshot_id"], second["snapshot_id"]);
    assert_eq!(third["settings"]["policy"]["id"], second["policy_id"]);
    assert_eq!(third["settings"]["policy"]["origin"], "explicit");
    assert!(!third["settings"].to_string().contains("host.json"));
}

#[test]
fn observation_explains_waiting_for_a_distinct_revision() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("base");
    project(&root);
    let host = stateful(&t, None);
    let first = analyze(&host);
    let status = &first["observation"];
    assert_eq!(status["open_bp"], 5000);
    assert_eq!(status["required"], 2);
    assert_eq!(status["streak"], 1);
    assert_eq!(status["ready"], false);
    assert_eq!(status["reason"], "waiting_for_distinct_source");
    assert_eq!(analyze(&host)["observation"], *status);
    let uri = format!(
        "arch://local/snapshot/{}",
        first["snapshot_id"].as_str().unwrap()
    );
    assert_eq!(
        host.invoke("arch_read", json!({"uri":uri})).unwrap()["artifact"],
        first
    );
    write(
        &root.join("src/lib.rs"),
        "pub mod error; pub mod parse; // revision 2",
    );
    let second = analyze(&host);
    assert_eq!(second["observation"]["streak"], 2);
    assert_eq!(second["observation"]["ready"], true);
    assert_eq!(second["observation"]["reason"], "ready");
    write(&root.join("src/lib.rs"), "pub mod error; pub mod parse;");
    let third = analyze(&host);
    assert_eq!(third["snapshot_id"], first["snapshot_id"]);
    assert_eq!(third["observation"]["streak"], 3);
    assert_eq!(
        host.db()
            .unwrap()
            .require("snapshot", first["snapshot_id"].as_str().unwrap())
            .unwrap(),
        first
    );
    write(&root.join("src/lib.rs"), "pub fn hello() {}");
    let low = analyze(&host);
    assert_eq!(low["observation"]["streak"], 0);
    assert_eq!(low["observation"]["reason"], "below_open_threshold");
}

#[test]
fn actual_passing_candidate_changed_after_verification_cannot_be_submitted() {
    let (t, first) = fixture();
    let root = first.opts.root.clone();
    let candidate = first.opts.candidate.clone().unwrap();
    let test = "\n#[cfg(test)] mod tests {#[test] fn roundtrip(){crate::parse::run();}}";
    for dir in [&root, &candidate] {
        write(
            &dir.join("src/lib.rs"),
            &format!("pub mod error; pub mod parse;{test}"),
        )
    }
    write(
        &candidate.join("src/error.rs"),
        "pub struct Error;\npub fn kind(_: Error){}",
    );
    write(
        &candidate.join("src/parse.rs"),
        "pub use crate::error::Error; use crate::error::kind; pub fn run() { kind(Error) }",
    );
    let svc = Service::open(Options {
        root,
        state: t.path().join("proof"),
        candidate: Some(candidate.clone()),
        runner: "rustc".into(),
        policy: first.opts.policy.clone(),
        forecast: first.opts.forecast.clone(),
        catalog: first.opts.catalog.clone(),
        actor: "author".into(),
    })
    .unwrap();
    let l = svc.invoke("arch_claim", prepare(&svc)).unwrap();
    let (id,proof)=svc.cli_job("arch_verify",json!({"claim_id":l["claim_id"],"epoch":l["epoch"],"plan_id":l["plan_id"],"candidate_id":"current"})).unwrap();
    assert_eq!(proof["result"], "pass", "{proof}");
    write(&candidate.join("src/error.rs"), "pub struct Error;");
    let submit = json!({"request_id":"finish","claim_id":l["claim_id"],"epoch":l["epoch"],"outcome":"submit","verification_job_id":id});
    assert_eq!(
        svc.invoke("arch_finish", submit).unwrap_err(),
        "STALE_CANDIDATE"
    );
}
