//! Service transactionnel partagé par l'interface locale et le transport MCP.
use crate::{J, R, evaluate::*, hash, model::*, now, plan, store::Store, timestamp, verify};
use arch_protocol::{Backend, Fault};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Options {
    pub root: PathBuf,
    pub state: PathBuf,
    pub candidate: Option<PathBuf>,
    pub runner: String,
    pub policy: Option<PathBuf>,
    pub forecast: Option<PathBuf>,
    pub catalog: Option<PathBuf>,
    pub actor: String,
}
impl Options {
    pub fn config(&self) -> R<Config> {
        Config::load(
            self.policy.as_deref(),
            self.forecast.as_deref(),
            self.catalog.as_deref(),
        )
    }

    /// Empreintes du contenu effectif. Un fichier local ignoré n'est jamais chargé ici.
    pub fn settings_info(&self, cfg: &Config) -> J {
        let mut ignored = Vec::new();
        let mut setting = |name: &str, path: &Option<PathBuf>, id: String| {
            let relative = format!(".archtuner/{name}.json");
            let local = self.root.join(&relative);
            let origin = match path {
                None => "built-in",
                Some(p) if p == &local || p.canonicalize().is_ok_and(|src| src == local) => {
                    "project"
                }
                Some(_) => "explicit",
            };
            if origin != "project" && local.is_file() {
                ignored.push(relative);
            }
            json!({"id":id, "origin":origin})
        };
        let policy = setting("policy", &self.policy, cfg.policy_id());
        let forecast = setting("forecast", &self.forecast, hash("forecast", &cfg.f));
        let catalog = setting("catalog", &self.catalog, hash("catalog", &cfg.cat));
        json!({"policy":policy,"forecast":forecast,"catalog":catalog,"ignored_project_files":ignored})
    }
}
pub struct Service {
    pub opts: Options,
    pub config: Config,
    cache: Mutex<arch_capture::CaptureCache>,
    host: String,
    worker: String,
}
fn code(e: &str) -> String {
    let k = e.split(':').next().unwrap_or("");
    if k.len() < 64 && ident(k) && k == k.to_uppercase() {
        k.into()
    } else {
        "ENGINE_ERROR".into()
    }
}
fn failure(e: String) -> J {
    json!({"code":code(&e),"message":e.chars().take(180).collect::<String>(),"retryable":matches!(code(&e).as_str(),"LEASE_BUSY"|"STORE_ERROR")})
}
fn text<'a>(v: &'a J, key: &str) -> R<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| format!("MISSING_ARGUMENT: {key}"))
}
fn number(v: &J, key: &str) -> R<u64> {
    v[key]
        .as_u64()
        .ok_or_else(|| format!("MISSING_ARGUMENT: {key}"))
}
fn alias(value: &J, expected: &str) -> R<()> {
    if value == "current" || value == expected {
        Ok(())
    } else {
        Err("STALE_SNAPSHOT".into())
    }
}
impl Service {
    pub fn open(mut opts: Options) -> R<Arc<Self>> {
        let canonical = |p: &PathBuf| {
            p.canonicalize()
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        opts.root = canonical(&opts.root)?;
        if !opts.root.is_dir()
            || !ident(&opts.actor)
            || !matches!(opts.runner.as_str(), "off" | "cargo" | "rustc")
        {
            return Err("INVALID_HOST".into());
        }
        if let Some(dir) = &opts.candidate {
            let d = canonical(dir)?;
            if !d.is_dir() || d.starts_with(&opts.root) || opts.root.starts_with(&d) {
                return Err("ISOLATION_REQUIRED".into());
            }
            opts.candidate = Some(d);
        }
        std::fs::create_dir_all(&opts.state).map_err(|e| e.to_string())?;
        opts.state = canonical(&opts.state)?;
        if opts.state.starts_with(&opts.root)
            || opts
                .candidate
                .as_ref()
                .is_some_and(|p| opts.state.starts_with(p))
        {
            return Err("STATE_MUST_BE_OUTSIDE_SOURCES".into());
        }
        let config = opts.config()?;
        let host = hash(
            "host",
            &json!([config, opts.candidate, opts.runner, crate::build_id()]),
        );
        let worker = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let me = Arc::new(Self {
            opts,
            config,
            cache: Mutex::default(),
            host,
            worker,
        });
        me.db()?.initialize(&me.config.p.project, &me.opts.root)?;
        let weak = Arc::downgrade(&me);
        std::thread::Builder::new()
            .name("arch-worker".into())
            .stack_size(12 * 1024 * 1024)
            .spawn(move || {
                while let Some(service) = weak.upgrade() {
                    let active = match service.work_one() {
                        Ok(v) => v,
                        Err(e) => {
                            eprintln!("arch-worker: {e}");
                            false
                        }
                    };
                    drop(service);
                    if !active {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(me)
    }
    pub fn db(&self) -> R<Store> {
        Store::open(&self.opts.state)
    }
    pub fn raw(&self) -> R<J> {
        self.cache
            .lock()
            .map_err(|_| "CAPTURE_FAILURE")?
            .capture_with_excludes(&self.opts.root, &self.config.p.exclude_paths)
    }
    /// Digest of a registered copy, within the perimeter of the captures.
    fn tree(&self, dir: &Path) -> R<String> {
        let mut roots = vec![self.opts.root.as_path()];
        roots.extend(self.opts.candidate.as_deref());
        let excludes = verify::perimeter(&self.config.p.exclude_paths, &roots);
        verify::fingerprint(dir, excludes)
    }
    fn live(&self, sid: &J) -> R<J> {
        self.current_policy()?;
        let raw = self.raw()?;
        if *sid != self.config.snapshot_id(&raw) {
            return Err("STALE_SNAPSHOT".into());
        }
        Ok(raw)
    }
    fn current_policy(&self) -> R<()> {
        if hash("config", &self.opts.config()?) != hash("config", &self.config) {
            return Err("POLICY_CHANGED: reload host".into());
        }
        Ok(())
    }
    fn context(&self, time: u64) -> String {
        hash(
            "context",
            &json!([self.config, self.config.freshness(time), crate::build_id()]),
        )
    }

    fn describe_snapshot(&self, snapshot: &mut J, zone: &J, time: u64) {
        let policy = &self.config.p;
        let until = zone["cooldown_until"].as_u64().unwrap_or(0);
        let ready = self.ready_at(zone, time);
        let reason = if ready {
            "ready"
        } else if time < until {
            "cooldown"
        } else if zone["armed"] != true && until == 0 {
            "disarmed"
        } else if snapshot["score"]["drift_low_bp"].as_u64().unwrap_or(0)
            < u64::from(policy.open_bp)
        {
            "below_open_threshold"
        } else {
            "waiting_for_distinct_source"
        };
        snapshot["settings"] = self.opts.settings_info(&self.config);
        snapshot["observation"] = json!({
            "open_bp":policy.open_bp, "required":policy.observations,
            "streak":zone["streak"], "armed":zone["armed"], "cooldown_until":until,
            "ready":ready, "reason":reason
        });
    }

    // L'instantané archivé reste immuable. Seul le contexte actif peut actualiser
    // le diagnostic de lecture, notamment lors d'un retour à une révision déjà vue.
    fn read_resource(&self, db: &Store, uri: &str) -> R<J> {
        let mut result = db.read(uri)?;
        let time = now();
        if result["kind"] == "snapshot"
            && let Some(zone) = db.get("zone", self.config.zone())?
            && zone["sid"] == result["artifact"]["snapshot_id"]
            && zone["context"] == self.context(time)
        {
            self.describe_snapshot(&mut result["artifact"], &zone, time);
        }
        Ok(result)
    }

    pub fn snapshot(&self, db: &Store, sid: &str) -> R<J> {
        let mut result = self.read_resource(db, &format!("arch://local/snapshot/{sid}"))?;
        Ok(result["artifact"].take())
    }

    pub fn analyze(&self, db: &Store, raw: &J) -> R<J> {
        let time = now();
        let sid = self.config.snapshot_at(raw, time);
        let src = Config::source_id(raw);
        let pid = self.config.policy_id();
        let g = Graph::from_snapshot(raw)?;
        let e = EvaluationContext {
            cfg: &self.config,
            raw,
            base: &g,
            at: time,
        }
        .evaluate(&g, &[])?;
        let ctx = self.context(time);
        let mut observed = db.get("zone", self.config.zone())?.unwrap_or(J::Null);
        if observed["context"] != ctx {
            observed = json!({"context":ctx,"streak":0,"armed":true,"cooldown_until":0})
        }
        if observed["src"] != src {
            if observed["cooldown_until"] == 0 {
                observed["armed"] = json!(true);
            }
            let previous = observed["score"].clone();
            observed["previous"] = previous;
            observed["score"] = e.score.clone();
            let mut count = observed["streak"].as_u64().unwrap_or(0);
            if e.low >= i128::from(self.config.p.open_bp) * B {
                count = count.saturating_add(1)
            } else {
                count = 0
            }
            if e.high < i128::from(self.config.p.rearm_bp) * B {
                observed["armed"] = json!(true);
            }
            observed["streak"] = json!(count);
            observed["src"] = json!(src);
        }
        if let Some(l) = db.get("meta", "active")?
            && !l.is_null()
            && l["zone"] == self.config.zone()
            && l["snapshot_id"] != sid
        {
            db.event(
                text(&l, "claim_id")?,
                "plan.stale",
                &l["snapshot_id"],
                &l["plan_id"],
                self.config.zone(),
                "La référence a changé.",
            )?;
            db.put("meta", "active", &J::Null)?;
        }
        if let Some(review) = db.get("review_src", &src)?
            && review["integrated"] != true
            && review["tree"] == self.tree(&self.opts.root)?
        {
            let mut r = review;
            r["integrated"] = json!(true);
            db.put("review_src", &src, &r)?;
            observed["armed"] = json!(false);
            observed["cooldown_until"] =
                json!(time + u64::from(self.config.p.cooldown_hours) * 3600);
            observed["streak"] = json!(0);
        }
        observed["sid"] = json!(sid);
        db.put("zone", self.config.zone(), &observed)?;
        if db.get("raw", &sid)?.is_none() {
            let mut s = json!({"snapshot_id":sid,"source_id":src,"policy_id":pid,"score":e.score,"observed_at":timestamp(time)});
            self.describe_snapshot(&mut s, &observed, time);
            db.put("raw", &sid, raw)?;
            db.put("snapshot", &sid, &s)?;
            db.put("details", &sid, &e.details)?;
            db.put("config", &sid, &json!(self.config))?;
            return Ok(s);
        }
        self.snapshot(db, &sid)
    }
    fn ready(&self, db: &Store, sid: &J) -> R<bool> {
        let z = db.require("zone", self.config.zone())?;
        if z["sid"] != *sid {
            return Err("STALE_SNAPSHOT".into());
        }
        Ok(self.ready_at(&z, now()))
    }
    fn ready_at(&self, z: &J, time: u64) -> bool {
        let until = z["cooldown_until"].as_u64().unwrap_or(0);
        z["streak"].as_u64().unwrap_or(0) >= u64::from(self.config.p.observations)
            && time >= until
            && (z["armed"] == true || until > 0)
    }
    pub fn save_plan(&self, db: &Store, id: &str, report: &J) -> R<()> {
        let s = &report["search"];
        let sid = &s["snapshot_id"];
        let pid = &s["best"]["plan_id"];
        db.put("search", id, s)?;
        db.put("report", id, report)?;
        let did = text(report, "decision_id")?;
        db.put("report", did, report)?;
        if let Some(p) = pid.as_str()
            && db.get("report", p)?.is_none()
        {
            db.put("report", p, report)?;
            db.put("search", p, s)?;
        }
        let kind = text(s, "decision")?;
        if kind != "observe" {
            db.event(did, kind, sid, pid, self.config.zone(), text(s, "reason")?)?;
        }
        if kind == "refactor.propose" {
            let mut z = db.require("zone", self.config.zone())?;
            z["armed"] = json!(false);
            z["cooldown_until"] = json!(0);
            db.put("zone", self.config.zone(), &z)?;
        }
        Ok(())
    }
    fn lease(&self, db: &Store, a: &J) -> R<J> {
        let l = db.get("meta", "active")?.unwrap_or(J::Null);
        if l.is_null()
            || l["claim_id"] != a["claim_id"]
            || l["epoch"] != a["epoch"]
            || l["actor"] != self.opts.actor
            || l["host"] != self.host
            || number(&l, "until")? <= now()
        {
            return Err("STALE_LEASE".into());
        }
        Ok(l)
    }
    fn change(&self, db: &Store, name: &str, a: &J, key: &str) -> R<J> {
        let actor = &self.opts.actor;
        match name {
            "arch_analyze" | "arch_optimize" | "arch_verify" => {
                self.current_policy()?;
                let mut args = a.clone();
                if name == "arch_analyze" {
                    alias(&a["policy_id"], &self.config.policy_id())?;
                    alias(&a["forecast_id"], &self.config.f.forecast_id)?;
                } else if name == "arch_optimize" {
                    if a["intent_id"] != self.config.f.intent_id {
                        return Err("UNKNOWN_INTENT".into());
                    }
                    db.require("snapshot", text(a, "snapshot_id")?)?;
                } else {
                    let l = self.lease(db, a)?;
                    if l["plan_id"] != a["plan_id"] {
                        return Err("PLAN_STALE".into());
                    }
                    self.live(&l["snapshot_id"])?;
                    let cand = self
                        .opts
                        .candidate
                        .as_ref()
                        .ok_or("CANDIDATE_NOT_REGISTERED")?;
                    let cid = Config::source_id(&arch_capture::capture_with_excludes(
                        cand,
                        &self.config.p.exclude_paths,
                    )?);
                    alias(&a["candidate_id"], &cid).map_err(|_| "STALE_CANDIDATE")?;
                    args["candidate_id"] = json!(cid);
                    args["tree"] = json!(self.tree(cand)?);
                    args["snapshot_id"] = l["snapshot_id"].clone();
                }
                let id = hash("j", &json!([key, a, self.host]));
                db.enqueue(&id, actor, &self.host, &json!({"name":name,"args":args}))?;
                Ok(json!({"job_id":id,"state":"queued"}))
            }
            "arch_claim" => {
                let event = text(a, "event_id")?;
                let p = text(a, "plan_id")?;
                let e = db.require("event", event)?;
                if db.get("closed", event)?.is_some() {
                    return Err("EVENT_CLOSED".into());
                }
                if e["kind"] != "refactor.propose"
                    || e["snapshot_id"] != a["snapshot_id"]
                    || e["plan_id"] != p
                    || self.config.p.execution != "isolated_patch"
                {
                    return Err("NOT_AUTHORIZED".into());
                }
                self.live(&e["snapshot_id"])?;
                if db
                    .get("meta", "active")?
                    .is_some_and(|l| l["until"].as_u64().unwrap_or(0) > now())
                {
                    return Err("LEASE_BUSY".into());
                }
                let report = db.require("report", p)?;
                let epoch = db
                    .get("meta", "epoch")?
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    + 1;
                let until = now() + 600;
                let claim_id = hash("claim", &json!([event, epoch, actor]));
                let ticket = json!({"claim_id":claim_id,"zone":self.config.zone(),"epoch":epoch,"actor":actor,"host":self.host,"until":until,"event_id":event,"plan_id":p,"snapshot_id":e["snapshot_id"]});
                db.put("meta", "active", &ticket)?;
                db.put("meta", "epoch", &json!(epoch))?;
                let best = &report["search"]["best"];
                Ok(
                    json!({"claim_id":claim_id,"epoch":epoch,"snapshot_id":e["snapshot_id"],"plan_id":p,"expires_at":timestamp(until),"first_batch":best["operations"][0],"checks":best["checks"]}),
                )
            }
            "arch_renew" => {
                let mut l = self.lease(db, a)?;
                self.live(&l["snapshot_id"])?;
                self.lease(db, a)?;
                let until = now() + 600;
                l["until"] = json!(until);
                db.put("meta", "active", &l)?;
                Ok(
                    json!({"claim_id":l["claim_id"],"epoch":l["epoch"],"expires_at":timestamp(until)}),
                )
            }
            "arch_finish" => {
                let l = self.lease(db, a)?;
                let id = text(&l, "claim_id")?;
                let outcome = match text(a, "outcome")? {
                    "abandon" if a["verification_job_id"].is_null() => "abandoned",
                    "submit" => {
                        self.live(&l["snapshot_id"])?;
                        let job = text(a, "verification_job_id")?;
                        let rec = db.require("receipt", job)?;
                        if rec["claim_id"] != id
                            || rec["epoch"] != l["epoch"]
                            || rec["artifact"]["plan_id"] != l["plan_id"]
                            || rec["artifact"]["result"] != "pass"
                        {
                            return Err("CHECKS_FAILED".into());
                        }
                        let candidate = self
                            .opts
                            .candidate
                            .as_ref()
                            .ok_or("CANDIDATE_NOT_REGISTERED")?;
                        let tree = self.tree(candidate)?;
                        if rec["proof"]["candidate_tree"] != tree
                            || rec["proof"]["base_tree"] != self.tree(&self.opts.root)?
                        {
                            return Err("STALE_CANDIDATE".into());
                        }
                        db.put(
                            "review_src",
                            text(&rec["artifact"], "candidate_id")?,
                            &json!({"tree":tree,"integrated":false,"job_id":job}),
                        )?;
                        "ready_for_review"
                    }
                    _ => return Err("INVALID_OUTCOME".into()),
                };
                let out = json!({"state":outcome,"claim_id":id});
                self.lease(db, a)?;
                if outcome == "abandoned" {
                    let mut z = db.require("zone", self.config.zone())?;
                    z["armed"] = json!(true);
                    db.put("zone", self.config.zone(), &z)?;
                }
                db.put("closed", text(&l, "event_id")?, &out)?;
                db.put("meta", "active", &J::Null)?;
                Ok(out)
            }
            _ => Err("UNKNOWN_TOOL".into()),
        }
    }
    pub fn invoke(&self, name: &str, a: J) -> R<J> {
        let db = self.db()?;
        match name {
            "arch_job" => db.require("job", text(&a, "job_id")?),
            "arch_read" => self.read_resource(&db, text(&a, "uri")?),
            "arch_events" => db.events(number(&a, "after")?, number(&a, "limit")?),
            _ => db.atomic(|| {
                let key = hash(
                    "key",
                    &json!([
                        self.opts.actor,
                        self.config.p.project,
                        name,
                        text(&a, "request_id")?
                    ]),
                );
                let digest = hash("args", &a);
                if let Some(r) = db.get("req", &key)? {
                    if r["digest"] != digest {
                        return Err("IDEMPOTENCY_CONFLICT".into());
                    }
                    if matches!(name, "arch_claim" | "arch_renew") {
                        self.lease(&db, &r["result"])?;
                    }
                    return Ok(r["result"].clone());
                }
                let out = self.change(&db, name, &a, &key)?;
                db.put("req", &key, &json!({"digest":digest,"result":out}))?;
                Ok(out)
            }),
        }
    }

    fn execute(&self, db: &Store, id: &str, q: &J) -> R<()> {
        let a = &q["args"];
        self.current_policy()?;
        match text(q, "name")? {
            "arch_analyze" => {
                let raw = self.raw()?;
                alias(&a["source_id"], &Config::source_id(&raw))?;
                db.atomic(|| {
                    let s = self.analyze(db, &raw)?;
                    db.finish(
                        id,
                        &self.worker,
                        Ok(&format!(
                            "arch://local/snapshot/{}",
                            text(&s, "snapshot_id")?
                        )),
                    )
                })
            }
            "arch_optimize" => {
                let sid = &a["snapshot_id"];
                let raw = self.live(sid)?;
                let ready = self.ready(db, sid)?;
                let data = plan::compute(
                    &self.config,
                    &raw,
                    now(),
                    text(a, "mode")?,
                    number(a, "max_nodes")? as usize,
                    ready,
                )?;
                self.live(sid)?;
                db.atomic(|| {
                    if ready != self.ready(db, sid)? {
                        return Err("PLAN_STALE".into());
                    }
                    self.save_plan(db, id, &data)?;
                    db.finish(id, &self.worker, Ok(&format!("arch://local/search/{id}")))
                })
            }
            "arch_verify" => {
                let l = self.lease(db, a)?;
                let raw = self.live(&l["snapshot_id"])?;
                let cand = self
                    .opts
                    .candidate
                    .as_ref()
                    .ok_or("CANDIDATE_NOT_REGISTERED")?;
                if a["tree"] != self.tree(cand)? {
                    return Err("STALE_CANDIDATE".into());
                }
                let plan = db.require("report", text(a, "plan_id")?)?;
                // MSVC's linker may reject a long canonical object path even if rustc
                // could write it. Hash the whole attempt, keep the full identity in SQLite.
                let attempt = hash("run", &(id, &self.worker));
                let dir = self.opts.state.join("runs").join(&attempt[4..28]);
                let verifier = verify::Verifier {
                    cfg: &self.config,
                    root: &self.opts.root,
                    candidate: cand,
                    runner: &self.opts.runner,
                    dir: &dir,
                };
                let mut rec = verifier.check(&raw, &plan, text(a, "candidate_id")?)?;
                rec["claim_id"] = l["claim_id"].clone();
                rec["epoch"] = l["epoch"].clone();
                if a["tree"] != rec["proof"]["candidate_tree"] {
                    return Err("STALE_CANDIDATE".into());
                }
                self.live(&l["snapshot_id"])?;
                db.atomic(|| {
                    self.lease(db, a)?;
                    db.put("receipt", id, &rec)?;
                    db.put("verification", id, &rec["artifact"])?;
                    let (kind, why) = if rec["artifact"]["result"] == "pass" {
                        (
                            "candidate.verified",
                            "Correctif contrôlé, en attente de soumission.",
                        )
                    } else {
                        (
                            "candidate.rejected",
                            "Un ou plusieurs contrôles ne permettent pas la soumission.",
                        )
                    };
                    db.event(
                        id,
                        kind,
                        &l["snapshot_id"],
                        &l["plan_id"],
                        self.config.zone(),
                        why,
                    )?;
                    db.finish(
                        id,
                        &self.worker,
                        Ok(&format!("arch://local/verification/{id}")),
                    )
                })
            }
            _ => Err("UNKNOWN_JOB".into()),
        }
    }
    fn work_one(&self) -> R<bool> {
        let db = self.db()?;
        let Some((id, q)) = db.next(&self.opts.actor, &self.host, &self.worker)? else {
            return Ok(false);
        };
        let res =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.execute(&db, &id, &q)))
                .unwrap_or_else(|_| Err("WORKER_FAILURE".into()));
        if let Err(e) = res {
            db.atomic(|| db.finish(&id, &self.worker, Err(failure(e))))?
        }
        Ok(true)
    }
    pub fn wait(&self, job: &J) -> R<J> {
        let start = Instant::now();
        loop {
            let j = self.db()?.require("job", text(job, "job_id")?)?;
            match text(&j, "state")? {
                "done" => {
                    return self
                        .read_resource(&self.db()?, text(&j, "artifact_uri")?)
                        .map(|v| v["artifact"].clone());
                }
                "failed" | "cancelled" => return Err(j["error"].to_string()),
                _ => {
                    if start.elapsed().as_secs() > 1200 {
                        return Err("WAIT_TIMEOUT".into());
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }
            }
        }
    }
    pub fn cli_job(&self, method: &str, mut args: J) -> R<(String, J)> {
        args["request_id"] = json!(format!(
            "cli-{}-{}",
            self.worker,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let j = self.invoke(method, args)?;
        let result = self.wait(&j)?;
        Ok((text(&j, "job_id")?.into(), result))
    }
    pub fn replay(&self, id: &str) -> R<J> {
        let db = self.db()?;
        let stored = db.require("report", id)?;
        let sid = text(&stored["search"], "snapshot_id")?;
        let raw = db.require("raw", sid)?;
        let c: Config =
            serde_json::from_value(db.require("config", sid)?).map_err(|e| e.to_string())?;
        let p = &stored["proof"];
        let t = number(p, "evaluated_at_s")?;
        if c.snapshot_at(&raw, t) != sid {
            return Err("EVALUATOR_MISMATCH".into());
        }
        let replay = plan::compute(
            &c,
            &raw,
            t,
            text(p, "mode")?,
            number(p, "limit")? as usize,
            p["ready"] == true,
        )?;
        if replay != stored {
            return Err("REPLAY_MISMATCH".into());
        }
        Ok(
            json!({"identical":true,"decision_id":stored["decision_id"],"status":stored["search"]["status"]}),
        )
    }
}
impl Backend for Service {
    fn call(&self, name: &str, args: J) -> Result<J, Fault> {
        self.invoke(name, args).map_err(|err| {
            let v = failure(err);
            Fault {
                code: v["code"].as_str().unwrap().into(),
                message: v["message"].as_str().unwrap().into(),
                retryable: v["retryable"] == true,
            }
        })
    }
    fn latest(&self) -> u64 {
        self.db().and_then(|d| d.seq()).unwrap_or_default()
    }
}
