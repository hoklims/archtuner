//! First run and project-local defaults. Never invoke a compiler or write into the source tree on scan.
use super::{Args, output, print};
use arch_engine::{
    J, R,
    evaluate::EvaluationContext,
    hash,
    model::{Config, Graph},
    now, save,
};
use serde_json::json;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

const DEFAULTS: [(&str, &str); 3] = [
    ("policy", include_str!("../examples/default-policy.json")),
    (
        "forecast",
        include_str!("../examples/default-forecast.json"),
    ),
    (
        "catalog",
        "{\n  \"discover\": true,\n  \"discovery_cost_min\": 120\n}\n",
    ),
];

pub fn state_dir(root: &Path) -> PathBuf {
    let dir = ["LOCALAPPDATA", "XDG_STATE_HOME"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .find(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/state"))
        })
        .unwrap_or_else(|| root.parent().unwrap_or(root).join(".archtuner-state"));
    dir.join("archtuner")
        .join(hash("root", &root.to_string_lossy()))
}

fn plain(path: &Path, dir: bool) -> R<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(format!("linked path rejected: {}", path.display()));
        }
    }
    if if dir { !meta.is_dir() } else { !meta.is_file() } {
        return Err(format!("expected plain path: {}", path.display()));
    }
    Ok(true)
}

fn settings(root: &Path, init: bool, args: &mut Args) -> R<()> {
    let dir = root.join(".archtuner");
    if !plain(&dir, true)? {
        if !init {
            return Ok(());
        }
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
    }
    for (name, default) in DEFAULTS {
        let path = dir.join(format!("{name}.json"));
        let key = format!("--{name}");
        if args.0.contains_key(&key) {
            continue;
        }
        let exists = plain(&path, false)?;
        if init {
            if !exists {
                let mut file = fs::File::create_new(&path).map_err(|e| e.to_string())?;
                file.write_all(default.as_bytes())
                    .map_err(|e| e.to_string())?;
            }
            println!(
                "{} .archtuner/{name}.json",
                if exists { "Kept" } else { "Created" }
            );
        }
        if exists || init {
            args.0
                .insert(key, path.to_str().ok_or("non-UTF8 path")?.to_owned());
        }
    }
    Ok(())
}

fn mcp(root: &Path, args: &Args) -> R<()> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let mut argv = vec![
        "mcp".to_owned(),
        "--stdio".into(),
        "--root".into(),
        root.to_str().ok_or("non-UTF8 root")?.to_owned(),
    ];
    for (k, _) in DEFAULTS {
        let key = format!("--{k}");
        if let Some(v) = args.0.get(&key) {
            argv.extend([key, v.clone()]);
        }
    }
    match args.get("--client", "codex") {
        "codex" => println!(
            "[mcp_servers.archtuner]\ncommand = {}\nargs = {}",
            json!(exe),
            json!(argv)
        ),
        client @ ("vscode" | "cursor" | "claude") => {
            let mut cfg = json!({"command":exe,"args":argv});
            let key = if client == "vscode" {
                cfg["type"] = json!("stdio");
                "servers"
            } else {
                "mcpServers"
            };
            print(&json!({(key):{"archtuner":cfg}}));
        }
        _ => return Err("choose codex, vscode, cursor or claude".into()),
    }
    Ok(())
}

pub fn run(cmd: String, cli: impl Iterator<Item = String>) -> R<()> {
    let mut input = cli.collect::<Vec<_>>();
    let op = match cmd.as_str() {
        "init" | "scan" | "check" | "mcp-config" => cmd.as_str(),
        "" => "scan",
        _ => {
            input.insert(0, cmd.clone());
            "scan"
        }
    };
    if input.first().is_some_and(|s| !s.starts_with('-')) {
        input.insert(0, "--root".into())
    }
    let mut args = Args::parse(input.into_iter())?;
    for k in args.0.keys() {
        if k != "--root"
            && !matches!(
                (op, k.as_str()),
                (
                    "scan" | "check",
                    "--json" | "--portable" | "--policy" | "--forecast" | "--catalog"
                ) | ("scan", "--out")
                    | ("check", "--max-drift")
                    | ("mcp-config", "--client")
            )
        {
            return Err(format!("invalid option {k} for {op}"));
        }
    }
    let root = Path::new(args.get("--root", "."))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err("expected a project directory".into());
    }
    settings(&root, op == "init", &mut args)?;
    if op == "init" {
        return Ok(());
    }
    if op == "mcp-config" {
        return mcp(&root, &args);
    }
    let max = args.num("--max-drift", 100)?;
    if max > 100 {
        return Err("--max-drift expects an integer from 0 to 100".into());
    }
    let cfg = args.options()?.config()?;
    let raw=if args.0.contains_key("--portable"){arch_capture::portable::capture(&root)}else{arch_capture::capture(&root)}
        .map_err(|e|if e=="PORTABLE_NO_SUPPORTED_SOURCE"{format!("{e}: no supported production sources. Try a subdirectory or import a module graph with 'simulate --graph FILE'.")}else{e})?;
    let report = summarize(&raw, &cfg, max)?;
    if let Some(out) = args.path("--out") {
        fs::create_dir_all(
            out.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
        .map_err(|e| e.to_string())?;
        fs::create_dir(&out)
            .map_err(|e| format!("choose a new report directory ({}): {e}", out.display()))?;
        output(&args, &raw, None)?;
        save(&out.join("summary.json"), &report)?;
    }
    if args.0.contains_key("--json") {
        print(&report)
    } else {
        println!(
            "ArchTuner   {} modules   {} dependencies   {}",
            report["modules"],
            report["edges"],
            report["profile"].as_str().unwrap_or_default()
        );
        if let Some(n) = report["score"]["drift_high_bp"].as_u64() {
            let low = report["score"]["drift_low_bp"].as_u64().unwrap_or(n);
            let range = if n == low {
                String::new()
            } else {
                format!("{:.2}–", low as f64 / 100.)
            };
            println!(
                "Drift {range}{:.2}/100 (lower is better)   {} modules in cycles   hard rules: {}",
                n as f64 / 100.,
                report["cycle_modules"],
                report["score"]["hard"].as_str().unwrap_or_default()
            );
            for item in report["review"].as_array().into_iter().flatten() {
                println!(
                    "  {}   {} consumers, {} outgoing{}",
                    item["path"].as_str().unwrap_or_default().escape_debug(),
                    item["consumers"],
                    item["fan_out"],
                    if item["cycle"] == true {
                        "   cycle"
                    } else {
                        ""
                    }
                );
            }
        } else {
            println!("Map only. Scan a smaller directory to compute drift.")
        }
        println!(
            "Advisory · {} unresolved imports · observed graph only",
            report["unresolved_imports"]
        );
        if let Some(out) = args.path("--out") {
            println!("Open {}", out.join("architecture.html").display())
        } else if op == "scan" {
            println!("Add --out archtuner-report for an interactive map.")
        }
    }
    if op == "check" && report["check_passed"] != true {
        return Err(format!("check failed: {}", report["reason"]));
    }
    Ok(())
}

fn summarize(raw: &J, cfg: &Config, max: usize) -> R<J> {
    let g = Graph::from_snapshot(raw)?;
    if g.nodes.is_empty() {
        return Err("no modules captured".into());
    }
    let coverage = &raw["coverage"];
    let mut summary = json!({"version":1,"profile":coverage["profile"],"languages":coverage["languages"],
        "source_id":Config::source_id(raw),"policy_id":cfg.policy_id(),"modules":g.nodes.len(),"edges":g.edges.len(),
        "unresolved_imports":coverage["unresolved_imports"],"imports_complete":g.complete,
        "max_drift_bp":max*100,"advisory":true,"check_passed":false,"score":null});
    // Transitive impact traverses the reverse graph once for every node.
    if g.nodes.len().saturating_mul(g.nodes.len() + g.edges.len()) > 30_000_000 {
        summary["reason"] = json!("graph too large for full scoring");
        return Ok(summary);
    }
    let eval = EvaluationContext {
        cfg,
        raw,
        base: &g,
        at: now(),
    }
    .evaluate(&g, &[])?;
    let mut stats = g.stats();
    stats.sort_by_key(|s| std::cmp::Reverse((s.cycle, s.consumers, s.fan_out)));
    let paths = raw["graph"]["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (&m["id"], &m["path"]));
    let review:Vec<_>=stats.iter().take(5).map(|s|{
        let path=paths.clone().find(|(k,_)|**k==s.id).map(|(_,v)|v);
        json!({"module":s.id,"path":path,"consumers":s.consumers,"fan_out":s.fan_out,"cycle":s.cycle})
    }).collect();
    summary["review"] = json!(review);
    summary["cycle_modules"] = eval.details["geometry"]["cycle_modules"].clone();
    summary["metrics"] = eval.details["metrics"].clone();
    summary["rules"] = eval.details["rules"].clone();
    summary["score"] = eval.score;
    let reason = if summary["score"]["hard"] != "pass" {
        Some("failed or unknown hard rule")
    } else if summary["score"]["coverage_bp"].as_u64().unwrap_or(0)
        < u64::from(cfg.p.min_coverage_bp)
    {
        Some("insufficient metric coverage")
    } else if summary["score"]["drift_high_bp"]
        .as_u64()
        .is_none_or(|v| v > (max * 100) as u64)
    {
        Some("drift exceeds threshold")
    } else {
        None
    };
    summary["reason"] = json!(reason);
    summary["check_passed"] = json!(reason.is_none());
    Ok(summary)
}
