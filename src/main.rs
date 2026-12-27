#![forbid(unsafe_code)]
mod cli;
mod compare;
mod git_input;
mod markdown;
mod pull;
mod quickstart;
mod reconcile;
use arch_engine::{service::*, *};
use cli::{Args, RUST_NOTE, note_unused, output, print};
use serde_json::json;
use std::fs;
use std::path::Path;

const HELP: &str = "ArchTuner • local architecture diagnostics and planning
  archtuner [scan] [DIR] [--json] [--portable] [--out NEW_DIR]
  archtuner check [DIR] [--max-drift 0..100] [--strict] [--json] [--portable]
  --strict requires complete imports. Portable scans are always advisory.
  archtuner diff BASE [HEAD] | diff --before SCAN_DIR --after SCAN_DIR
  archtuner diff [BASE] --worktree  (files as they are now, committed or not)
  archtuner pr --base TARGET [--head HEAD | --worktree]  (local merge base)
  archtuner pr NUMBER [--repo OWNER/REPO] | pr https://github.com/OWNER/REPO/pull/NUMBER
  Comparison flags: --root DIR --base REV --head REV --json | --markdown
    --out NEW_DIR --fail-on-regression --portable --policy FILE --forecast FILE --catalog FILE
  Only numbered or URL pull requests contact GitHub. No comment is posted.
  archtuner reconcile --root BASE --candidate COPY --decision DIR/decision.json
    [--option N | --action ID] [--full-plan] [--json] [--out NEW_DIR] [--fail-on-mismatch]
    Compare the first step by default. Use --legacy-v05 for an archived 0.5 report.
    --fail-on-mismatch accepts only match. Stable partial evidence yields observed_match (exit 1).
  archtuner init [DIR]
  archtuner mcp-config [DIR] [--client codex|vscode|cursor|claude]
  archtuner mcp --stdio [--root DIR] [--state DIR]
  Quick scans run without executing project code. Lower drift is better.
Advanced commands
  archtuner analyze|optimize|watch --root DIR --state DIR [--out DIR]
  With --out, optimize and simulate include recommendations.md and decision.json.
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
fn simulate(args: &Args, mode: &str) -> R<()> {
    let cfg = args.options()?.config()?;
    let g: J = read(Path::new(args.req("--graph")?))?;
    arch_visual::validate(&g)?;
    let raw = json!({"graph":g,"files":{},"coverage":{"profile":"imported-v1","syntax_complete":false,"imports_complete":false,"complete":false,"public_api_complete":false}});
    if !cfg.p.exclude_paths.is_empty() {
        eprintln!("note: exclude_paths has no effect on an imported graph");
    }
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
/// These commands take their settings from the host, not from the project.
fn note_perimeter(service: &Service, root: &str, advises: bool) {
    let (opts, cfg) = (&service.opts, &service.config);
    let settings = opts.settings_info(cfg);
    let ignored = settings["ignored_project_files"].as_array().unwrap();
    let local = Path::new(root).join(".archtuner").join("policy.json");
    let own = ignored.iter().any(|f| f == ".archtuner/policy.json");
    let own = own.then(|| read::<J>(&local).ok()).flatten();
    let differs = |key: &str, used: J| {
        let list = own.as_ref().and_then(|p| p[key].as_array());
        list.is_some_and(|l| !l.is_empty() && json!(l) != used)
    };
    let shown = local.display().to_string().replace('\\', "/");
    if advises && differs("forbid_links", json!(cfg.p.forbid_links)) {
        eprintln!(
            "note: the advice does not follow forbid_links of the project, use --policy {shown}"
        );
    }
    let unread = differs("exclude_paths", json!(cfg.p.exclude_paths));
    if !arch_capture::honors_excludes(&opts.root) {
        if unread || !cfg.p.exclude_paths.is_empty() {
            eprintln!("{RUST_NOTE}");
        }
    } else if unread {
        eprintln!("note: exclude_paths of the project is not applied, use --policy {shown}");
    }
}
fn run() -> R<()> {
    let mut cli = std::env::args().skip(1);
    let cmd = cli.next().unwrap_or_default();
    if matches!(cmd.as_str(), "diff" | "pr" | "reconcile") {
        let input: Vec<_> = cli.collect();
        if input == ["--help"] {
            println!("{HELP}");
            return Ok(());
        }
        if cmd == "reconcile" {
            return reconcile::run(input);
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
            let opts = args.options()?;
            let policy = match opts.policy {
                None => quickstart::project_policy(&opts.root)?,
                given => given,
            };
            let cfg = model::Config::load(policy.as_deref(), None, None)?;
            let raw = arch_capture::capture_with_excludes(&opts.root, &cfg.p.exclude_paths)?;
            note_unused(&cfg, &raw);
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
    if matches!(
        cmd.as_str(),
        "mcp" | "verify" | "analyze" | "optimize" | "watch"
    ) {
        let advises = matches!(cmd.as_str(), "optimize" | "watch" | "mcp");
        note_perimeter(&service, args.get("--root", "."), advises);
    }
    let db = service.db()?;
    match cmd.as_str() {
        "mcp" => {
            args.req("--stdio")?;
            let agent = std::sync::Arc::new(compare::Agent::new(service));
            arch_protocol::serve(agent).map_err(|e| e.to_string())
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
                        &json!({"job_id":id,"snapshot":snapshot,"decision_id":report["decision_id"],"search":search,"recommendations":report["recommendations"]}),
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
