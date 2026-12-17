#![forbid(unsafe_code)]
mod compare;
mod git_input;
mod pull;
mod quickstart;
use arch_engine::{service::*, *};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const HELP: &str = "ArchTuner • local architecture diagnostics and planning
  archtuner [scan] [DIR] [--json] [--portable] [--out NEW_DIR]
  archtuner check [DIR] [--max-drift 0..100] [--strict] [--json] [--portable]
  --strict requires complete imports. Portable scans are always advisory.
  archtuner diff BASE [HEAD] | diff --before SCAN_DIR --after SCAN_DIR
  archtuner pr --base TARGET [--head HEAD]  (local merge base)
  archtuner pr NUMBER [--repo OWNER/REPO] | pr https://github.com/OWNER/REPO/pull/NUMBER
  Comparison flags: --root DIR --base REV --head REV --json | --markdown
    --out NEW_DIR --fail-on-regression --portable --policy FILE --forecast FILE --catalog FILE
  Only numbered or URL pull requests contact GitHub. No comment is posted.
  archtuner init [DIR]
  archtuner mcp-config [DIR] [--client codex|vscode|cursor|claude]
  archtuner mcp --stdio [--root DIR] [--state DIR]
  Quick scans run without executing project code. Lower drift is better.
Advanced commands
  archtuner analyze|optimize|watch --root DIR --state DIR [--out DIR]
  archtuner validate [--policy FILE --forecast FILE --catalog FILE]
  archtuner explain --plan ID | replay --decision ID | events --after N
  archtuner mcp --stdio --root DIR --state DIR [--candidate DIR --runner rustc|cargo]
  archtuner assign --input FILE
  archtuner render --graph FILE [--target FILE] --out DIR
  archtuner simulate --graph FILE [--policy FILE --forecast FILE --catalog FILE] [--out DIR]
  archtuner demo
  archtuner receipt --job ID --root DIR --state DIR
  archtuner verify --root DIR --candidate DIR --runner rustc|cargo --plan ID --state DIR
  archtuner inspect --root DIR [--out DIR]
Options: --mode maintenance|ticket|bootstrap, --max-nodes N, --actor NAME, --interval N, --once.
Paths supplied by the host. A test runner must be explicitly enabled on trusted code.
All service commands must use the same policy, forecast and catalogue.";
struct Args(BTreeMap<String, String>);
impl Args {
    fn parse(it: impl Iterator<Item = String>) -> R<Self> {
        let mut i = it.peekable();
        let mut opts = BTreeMap::new();
        while let Some(k) = i.next() {
            if !matches!(
                k.as_str(),
                "--root"
                    | "--state"
                    | "--policy"
                    | "--forecast"
                    | "--catalog"
                    | "--actor"
                    | "--candidate"
                    | "--runner"
                    | "--mode"
                    | "--max-nodes"
                    | "--interval"
                    | "--out"
                    | "--snapshot"
                    | "--plan"
                    | "--decision"
                    | "--job"
                    | "--after"
                    | "--input"
                    | "--graph"
                    | "--target"
                    | "--stdio"
                    | "--once"
                    | "--json"
                    | "--portable"
                    | "--strict"
                    | "--max-drift"
                    | "--client"
                    | "--source"
                    | "--intent"
            ) {
                return Err(format!("unknown option {k}"));
            }
            let v = if matches!(
                k.as_str(),
                "--stdio" | "--once" | "--json" | "--portable" | "--strict"
            ) {
                String::from("yes")
            } else {
                i.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("value required for {k}"))?
            };
            if opts.insert(k.clone(), v).is_some() {
                return Err(format!("duplicate option {k}"));
            }
        }
        Ok(Self(opts))
    }
    fn get<'a>(&'a self, k: &str, d: &'a str) -> &'a str {
        self.0.get(k).map(String::as_str).unwrap_or(d)
    }
    fn req(&self, k: &str) -> R<&str> {
        self.0
            .get(k)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {k}"))
    }
    fn path(&self, k: &str) -> Option<PathBuf> {
        self.0.get(k).map(PathBuf::from)
    }
    fn num(&self, k: &str, d: usize) -> R<usize> {
        self.get(k, &d.to_string())
            .parse()
            .map_err(|_| format!("invalid {k}"))
    }
    fn options(&self) -> R<Options> {
        let root = PathBuf::from(self.get("--root", "."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let state = self
            .path("--state")
            .unwrap_or_else(|| quickstart::state_dir(&root));
        Ok(Options {
            root,
            state,
            candidate: self.path("--candidate"),
            actor: self.get("--actor", "local").into(),
            runner: self.get("--runner", "off").into(),
            policy: self.path("--policy"),
            forecast: self.path("--forecast"),
            catalog: self.path("--catalog"),
        })
    }
}
fn print(v: &J) {
    println!("{}", serde_json::to_string_pretty(v).unwrap())
}
fn output(args: &Args, raw: &J, report: Option<&J>) -> R<()> {
    let Some(out) = args.path("--out") else {
        return Ok(());
    };
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let graph = &raw["graph"];
    save(&out.join("module-graph.json"), graph)?;
    if !raw["coverage"].is_null() {
        save(&out.join("coverage.json"), &raw["coverage"])?;
    }
    let target = report.map(|r| &r["target_graph"]).filter(|v| v.is_object());
    if let Some(r) = report {
        save(&out.join("decision.json"), r)?;
    }
    let (ir, html) = if let Some(t) = target {
        save(&out.join("target-graph.json"), t)?;
        let (base, target, html) = arch_visual::render_pair(graph, t)?;
        save(&out.join("target.architecture.json"), &target)?;
        (base, html)
    } else {
        arch_visual::render(graph, None)?
    };
    save(&out.join("observed.architecture.json"), &ir)?;
    fs::write(out.join("architecture.html"), html).map_err(|e| e.to_string())?;
    Ok(())
}
fn simulate(args: &Args, mode: &str) -> R<()> {
    let cfg = args.options()?.config()?;
    let g: J = read(Path::new(args.req("--graph")?))?;
    arch_visual::validate(&g)?;
    let raw = json!({"graph":g,"files":{},"coverage":{"profile":"imported-v1","syntax_complete":false,"imports_complete":false,"complete":false,"public_api_complete":false}});
    let report = plan::compute(
        &cfg,
        &raw,
        now(),
        mode,
        args.num("--max-nodes", cfg.p.max_nodes)?,
        true,
    )?;
    print(&report["search"]);
    output(args, &raw, Some(&report))
}
fn run() -> R<()> {
    let mut cli = std::env::args().skip(1);
    let cmd = cli.next().unwrap_or_default();
    if matches!(cmd.as_str(), "diff" | "pr") {
        let input: Vec<_> = cli.collect();
        if input == ["--help"] {
            println!("{HELP}");
            return Ok(());
        }
        return compare::run(&cmd, input);
    }
    if matches!(cmd.as_str(), "" | "scan" | "init" | "check" | "mcp-config")
        || Path::new(&cmd).is_dir()
            && !matches!(
                cmd.as_str(),
                "analyze"
                    | "optimize"
                    | "inspect"
                    | "mcp"
                    | "verify"
                    | "watch"
                    | "assign"
                    | "validate"
                    | "demo"
                    | "render"
                    | "simulate"
                    | "replay"
                    | "receipt"
                    | "events"
                    | "explain"
                    | "help"
                    | "version"
            )
        || matches!(cmd.as_str(), "--json" | "--out" | "--portable" | "--root")
    {
        return quickstart::run(cmd, cli);
    }
    let args = Args::parse(cli)?;
    if let Some(k) = args.0.keys().find(|k| {
        matches!(
            k.as_str(),
            "--json" | "--portable" | "--strict" | "--max-drift" | "--client"
        )
    }) {
        return Err(format!("invalid option {k} for {cmd}"));
    }
    let mode = args.get("--mode", "maintenance");
    if !matches!(mode, "maintenance" | "ticket" | "bootstrap") {
        return Err("invalid --mode".into());
    }
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        "--version" | "version" => {
            println!("archtuner {} {}", env!("CARGO_PKG_VERSION"), build_id());
            return Ok(());
        }
        "assign" => {
            println!(
                "{}",
                arch_search::assign_json(
                    &fs::read_to_string(args.req("--input")?).map_err(|e| e.to_string())?
                )?
            );
            return Ok(());
        }
        "validate" => {
            let c = args.options()?.config()?;
            print(&json!({"valid":true,"policy_id":c.policy_id(),"forecast_id":c.f.forecast_id}));
            return Ok(());
        }
        "render" => {
            let g: J = read(Path::new(args.req("--graph")?))?;
            let target = args
                .path("--target")
                .as_deref()
                .map(read::<J>)
                .transpose()?;
            args.req("--out")?;
            let r = target.map(|t| json!({"target_graph":t}));
            return output(&args, &json!({"graph":g}), r.as_ref());
        }
        "simulate" => return simulate(&args, mode),
        "demo" => {
            let x =
                architecture_reference::decision::solve(architecture_reference::decision::Case {
                    r: 10,
                    t: 2,
                    budget: 720,
                    previous: true,
                    ticket: false,
                    freeze: false,
                    unique: false,
                })?;
            let p = x.best.unwrap();
            print(
                &json!({"domain":"toy25","admissible":x.count,"masks":[p.r,p.t],"before_bp":x.before,"after_bp":p.drift,"gain_milli_min":p.gain.milli_floor()?,"decision":x.event}),
            );
            return Ok(());
        }
        "inspect" => {
            let raw = arch_capture::capture(&args.options()?.root)?;
            output(&args, &raw, None)?;
            print(&raw);
            return Ok(());
        }
        "mcp" => {
            args.req("--stdio")?;
        }
        "explain" | "replay" | "receipt" | "events" | "verify" | "analyze" | "optimize"
        | "watch" => (),
        _ => return Err(format!("unknown command {cmd}\n{HELP}")),
    }
    let service = Service::open(args.options()?)?;
    let db = service.db()?;
    match cmd.as_str() {
        "mcp" => {
            args.req("--stdio")?;
            arch_protocol::serve(service).map_err(|e| e.to_string())
        }
        "explain" => {
            print(&db.require("report", args.req("--plan")?)?);
            Ok(())
        }
        "replay" => {
            print(&service.replay(args.req("--decision")?)?);
            Ok(())
        }
        "receipt" => {
            print(&db.require("receipt", args.req("--job")?)?);
            Ok(())
        }
        "events" => {
            print(&db.events(args.num("--after", 0)? as u64, 100)?);
            Ok(())
        }
        "verify" => {
            let p = db.require("report", args.req("--plan")?)?;
            let raw = service.raw()?;
            if p["search"]["snapshot_id"] != service.config.snapshot_id(&raw)
                || p["first"].is_null()
            {
                return Err("PLAN_STALE".into());
            }
            let cand = service
                .opts
                .candidate
                .as_ref()
                .ok_or("CANDIDATE_NOT_REGISTERED")?;
            let dir = service.opts.state.join("runs").join(format!(
                "manual-{}-{}",
                now(),
                std::process::id()
            ));
            let v = verify::Verifier {
                cfg: &service.config,
                root: &service.opts.root,
                candidate: cand,
                runner: &service.opts.runner,
                dir: &dir,
            }
            .check(&raw, &p, "current")?;
            print(&v);
            if v["artifact"]["result"] == "pass" {
                Ok(())
            } else {
                Err("CHECKS_FAILED".into())
            }
        }
        "analyze" | "optimize" | "watch" => {
            let budget = args.num("--max-nodes", service.config.p.max_nodes)?;
            let mut last = String::new();
            loop {
                let snapshot = if let Some(id) = args.path("--snapshot") {
                    service.snapshot(&db, &id.to_string_lossy())?
                } else {
                    service.cli_job("arch_analyze",json!({"source_id":args.get("--source","current"),"policy_id":"current","forecast_id":"current"}))?.1
                };
                let sid = snapshot["snapshot_id"].as_str().unwrap();
                let raw = db.require("raw", sid)?;
                if cmd == "analyze" {
                    output(&args, &raw, None)?;
                    print(&json!({"snapshot":snapshot,"details":db.require("details",sid)?}));
                    break;
                }
                if last != sid {
                    let (id,search)=service.cli_job("arch_optimize",json!({"snapshot_id":sid,"intent_id":args.get("--intent",&service.config.f.intent_id),"mode":mode,"max_nodes":budget}))?;
                    let report = db.require("report", &id)?;
                    output(&args, &raw, Some(&report))?;
                    print(
                        &json!({"job_id":id,"snapshot":snapshot,"decision_id":report["decision_id"],"search":search}),
                    );
                    last = sid.into();
                }
                if cmd != "watch" || args.0.contains_key("--once") {
                    break;
                }
                std::thread::sleep(Duration::from_secs(
                    args.num("--interval", 60)?.max(1) as u64
                ));
            }
            Ok(())
        }
        _ => Err(format!("unknown command {cmd}\n{HELP}")),
    }
}
use std::time::Duration;
fn main() {
    let outcome = std::thread::Builder::new()
        .name("arch-main".into())
        .stack_size(12 * 1024 * 1024)
        .spawn(run)
        .expect("worker")
        .join()
        .unwrap_or_else(|_| Err("unexpected failure".into()));
    if let Err(e) = outcome {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
