//! First run and project-local defaults. Never invoke a compiler or write into the source tree on scan.
use crate::cli::{Args, note_unused, output, print};
use arch_engine::{
    J, R, boundaries,
    evaluate::EvaluationContext,
    hash,
    model::{B, Config, Graph, site, type_only},
    now, save,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque, btree_map::Entry},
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

/// Only the policy matters to `inspect`, which measures nothing.
pub(super) fn project_policy(root: &Path) -> R<Option<PathBuf>> {
    let dir = root.join(".archtuner");
    let path = dir.join("policy.json");
    Ok((plain(&dir, true)? && plain(&path, false)?).then_some(path))
}

pub(super) fn settings(root: &Path, init: bool, args: &mut Args) -> R<()> {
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
                    | ("check", "--max-drift" | "--strict")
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
    let (raw, report) = capture(&mut Default::default(), &args, max, now(), None, "")?;
    note_unused(&args.options()?.config()?, &raw);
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
        save(&out.join("file-digests.json"), &raw["files"])?;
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
            if let Some(cycle) = report["cycle_witness"].as_array()
                && let Some(first) = cycle.first()
            {
                print!("Cycle: ");
                for step in cycle {
                    let file = step["file"].as_str().unwrap_or_default().escape_debug();
                    print!("{file}:{} → ", step["line"]);
                }
                println!(
                    "{}",
                    first["file"].as_str().unwrap_or_default().escape_debug()
                );
            }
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
        forbidden_links(&report["forbidden_links"]);
        println!(
            "Advisory · {} unresolved imports · imports complete: {} · observed graph only",
            report["unresolved_imports"], report["imports_complete"]
        );
        let rust = &report["rust"];
        if let Some(n @ 1..) = rust["modules"].as_u64() {
            let folders = rust["roots"].as_array().into_iter().flatten();
            let folders: Vec<_> = folders.filter_map(J::as_str).collect();
            println!(
                "Rust · {n} modules read with the Cargo.toml of {} · {} unresolved imports",
                folders.join(", ").escape_debug(),
                rust["unresolved_imports"]
            );
        }
        if let Some(limits) = report["import_coverage"]["limitations"].as_array() {
            let c = &report["import_coverage"];
            println!(
                "Imports · {} local · {} external · {} total",
                c["local"], c["external"], c["total"]
            );
            if !limits.is_empty() {
                println!(
                    "Import coverage limited by {}",
                    limits
                        .iter()
                        .filter_map(J::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
        if report["qualified_paths"].is_number() {
            println!(
                "Rust calls · {} of {} methods resolved · {} of {} macro invocations analyzed",
                report["resolved_method_calls"],
                report["method_calls"],
                report["analyzed_macro_calls"],
                report["macro_calls"]
            );
            println!(
                "Rust · {} of {} block imports unresolved · {} of {} qualified paths unresolved",
                report["unresolved_block_imports"],
                report["block_imports"],
                report["unresolved_paths"],
                report["qualified_paths"]
            );
        }
        for issue in ["import_issues", "path_issues"]
            .iter()
            .flat_map(|key| report[*key].as_array().into_iter().flatten())
        {
            println!(
                "  {}:{}   {}",
                issue["file"].as_str().unwrap_or_default().escape_debug(),
                issue["line"],
                issue["reason"].as_str().unwrap_or_default().escape_debug()
            );
        }
        if report["strict"] == true && report["check_passed"] == true {
            println!("Strict check passed.");
        } else if op == "scan"
            && report["check_status"] == "indeterminate"
            && let Some(why) = report["reason"].as_str()
        {
            println!("Warning: {why}");
        }
        if let Some(out) = args.path("--out") {
            println!("Open {}", out.join("architecture.html").display())
        } else if op == "scan" {
            println!("Add --out archtuner-report for an interactive map.")
        }
    }
    if op == "check" && report["check_passed"] != true {
        let verdict = if report["check_status"] == "indeterminate" {
            "indeterminate"
        } else {
            "failed"
        };
        return Err(format!(
            "check {verdict}: {}",
            report["reason"].as_str().unwrap_or_default()
        ));
    }
    Ok(())
}

// A single reverse BFS finds a shortest cycle through the first ranked cyclic
// module. Captures emit edges in stable order, with evidence for each pair.
fn cycle_witness(graph: &J, root: &str) -> Vec<J> {
    let mut incoming = BTreeMap::<&str, Vec<&J>>::new();
    for edge in graph["edges"].as_array().unwrap() {
        if type_only(edge) {
            continue;
        }
        incoming
            .entry(edge["to"].as_str().unwrap())
            .or_default()
            .push(edge);
    }
    let mut next = BTreeMap::<&str, &J>::new();
    let mut queue = VecDeque::from([root]);
    'search: while let Some(node) = queue.pop_front() {
        for &edge in incoming.get(node).into_iter().flatten() {
            let from = edge["from"].as_str().unwrap();
            if let Entry::Vacant(slot) = next.entry(from) {
                slot.insert(edge);
                if from == root {
                    break 'search;
                }
                queue.push_back(from);
            }
        }
    }
    let mut steps = Vec::new();
    let mut at = root;
    while let Some(arc) = next.get(at) {
        let evidence = site(arc);
        steps.push(json!({"from":at,"to":arc["to"],
            "file":evidence["file"],"line":evidence["line"]}));
        at = arc["to"].as_str().unwrap();
        if at == root {
            break;
        }
    }
    steps
}

pub(super) fn scan_id(graph: &J, coverage: &J, summary: &J) -> String {
    hash("scan", &(graph, coverage, summary))
}

/// The rules that this project breaks and those that protect nothing.
fn forbidden_links(v: &J) {
    let text = |v: &J| v.as_str().unwrap_or_default().escape_debug().to_string();
    if let Some(total) = v["total"].as_u64() {
        println!("Forbidden links: {total}");
    }
    for link in v["links"].as_array().into_iter().flatten().take(5) {
        println!(
            "  {}:{} → {}   {}: {}",
            text(&link["file"]),
            link["line"],
            text(&link["to"]),
            text(&link["rule"]),
            text(&link["reason"])
        );
    }
    let unresolved = &v["unresolved"];
    if let Some(n @ 1..) = unresolved["count"].as_u64() {
        let first = &unresolved["items"][0];
        let place = format!("{}:{}", text(&first["file"]), first["line"]);
        println!("Unresolved imports that could break a rule: {n}, such as {place}");
    }
    for rule in v["without_effect"].as_array().into_iter().flatten() {
        println!(
            "Warning: {}",
            boundaries::warning(rule, |s| s.escape_debug().to_string())
        );
    }
}

/// `excludes` replaces the exclusions of the policy, to read two revisions alike.
/// The paths of the policy start at `folder`, empty or with a final slash. `cache` saves
/// the time of the files that a revision read before has as well.
pub(super) fn capture(
    cache: &mut arch_capture::CaptureCache,
    args: &Args,
    max: usize,
    at: u64,
    excludes: Option<&[String]>,
    folder: &str,
) -> R<(J, J)> {
    let opts = args.options()?;
    let mut cfg = opts.config()?;
    cfg.p.start_at(folder);
    let excludes = excludes.unwrap_or(&cfg.p.exclude_paths);
    let raw = if args.0.contains_key("--portable") {
        arch_capture::portable::capture_with_excludes(&opts.root, excludes)
    } else {
        cache.capture_with_excludes(&opts.root, excludes)
    }
    .map_err(|e| {
        if e == "PORTABLE_NO_SUPPORTED_SOURCE" {
            format!("{e}: no supported production sources. Try a subdirectory or import a module graph with 'simulate --graph FILE'.")
        } else {
            e
        }
    })?;
    let mut report = summarize(&raw, &cfg, max, args.0.contains_key("--strict"), at)?;
    // An unused exclusion is not part of the perimeter.
    if !excludes.is_empty() && raw["coverage"]["profile"] == "portable-static-v1" {
        report["exclude_paths"] = json!(excludes);
    }
    report["settings"] = opts.settings_info(&cfg);
    report["engine"] = json!(arch_engine::build_id());
    report["scan_id"] = json!(scan_id(&raw["graph"], &raw["coverage"], &report));
    Ok((raw, report))
}

fn summarize(raw: &J, cfg: &Config, max: usize, strict: bool, at: u64) -> R<J> {
    let g = Graph::from_snapshot(raw)?;
    if g.nodes.is_empty() {
        return Err("no modules captured".into());
    }
    let coverage = &raw["coverage"];
    let unresolved = &raw["graph"]["unresolved"];
    let issues: Vec<_> = unresolved["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["kind"] == "import" || unresolved["advisory"] == true && i["kind"] != "path")
        .take(5)
        .map(|i| json!({"file":i["file"],"line":i["line"],"reason":i["reason"]}))
        .collect();
    let mut summary = json!({"version":1,"profile":coverage["profile"],"languages":coverage["languages"],
        "source_id":Config::source_id(raw),"policy_id":cfg.policy_id(),"modules":g.nodes.len(),"edges":g.edges.len(),
        "unresolved_imports":coverage["unresolved_imports"],"imports_complete":g.complete,"import_issues":issues,
        "max_drift_bp":max*100,"advisory":true,"strict":strict,"check_passed":false,
        "check_status":"indeterminate","cycle_witness":null,"score":null});
    if coverage["rust"].is_object() {
        summary["rust"] = coverage["rust"].clone();
    }
    if coverage["import_limitations"].is_array() {
        summary["import_coverage"] = json!({"total":coverage["imports"], "local":coverage["confirmed_imports"],
            "external":coverage["external_imports"], "unresolved":coverage["unresolved_imports"],
            "limitations":coverage["import_limitations"]});
    }
    if coverage["qualified_paths"].is_number() {
        for field in [
            "method_calls",
            "resolved_method_calls",
            "standard_method_calls",
            "local_method_calls",
            "unresolved_method_calls",
            "macro_calls",
            "analyzed_macro_calls",
            "forwarded_macro_calls",
            "opaque_macro_calls",
            "block_imports",
            "unresolved_block_imports",
            "qualified_paths",
            "unresolved_paths",
        ] {
            summary[field] = coverage[field].clone();
        }
        summary["path_issues"] = J::Array(
            unresolved["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["kind"] == "path")
                .take(5)
                .map(
                    |item| json!({"file":item["file"],"line":item["line"],"reason":item["reason"]}),
                )
                .collect(),
        );
    }
    let rules = &cfg.p.forbid_links;
    if !rules.is_empty() {
        summary["forbidden_links"] = boundaries::summary(rules, raw);
    }
    let forbidden = &summary["forbidden_links"];
    let broken = forbidden["total"].as_u64().is_some_and(|n| n > 0);
    let useless = forbidden["without_effect"].as_array();
    let useless = useless.is_some_and(|list| !list.is_empty());
    const FORBIDDEN: &str = "a link that forbid_links does not allow";
    // Transitive impact traverses the reverse graph once for every node.
    if g.nodes.len().saturating_mul(g.nodes.len() + g.edges.len()) > 30_000_000 {
        summary["reason"] = json!("graph too large for full scoring");
        if broken {
            summary["check_status"] = json!("fail");
            summary["reason"] = json!(FORBIDDEN);
        }
        return Ok(summary);
    }
    let eval = EvaluationContext {
        cfg,
        raw,
        base: &g,
        at,
    }
    .evaluate(&g, &[])?;
    let mut stats = g.stats();
    stats.sort_by_key(|s| std::cmp::Reverse((s.cycle, s.consumers, s.fan_out)));
    summary["cycle_witness"] = J::Array(
        stats
            .first()
            .filter(|s| s.cycle)
            .map(|s| cycle_witness(&raw["graph"], &s.id))
            .unwrap_or_default(),
    );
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
    let unresolved_imports = coverage["unresolved_imports"].as_u64().unwrap_or(0);
    let empty_unresolved_portable = coverage["profile"] == "portable-static-v1"
        && g.nodes.len() > 1
        && g.edges.is_empty()
        && unresolved_imports > 0;
    // Keep a certain violation visible even if other evidence is missing.
    let (status, reason) = if summary["score"]["hard"] == "fail" {
        ("fail", Some("failed or unknown hard rule"))
    } else if broken {
        ("fail", Some(FORBIDDEN))
    } else if strict && eval.low > (max * 100) as i128 * B {
        ("fail", Some("drift exceeds threshold"))
    } else if summary["score"]["hard"] != "pass" {
        ("indeterminate", Some("failed or unknown hard rule"))
    } else if useless {
        (
            "indeterminate",
            Some("a rule of forbid_links has no effect"),
        )
    } else if summary["score"]["coverage_bp"].as_u64().unwrap_or(0)
        < u64::from(cfg.p.min_coverage_bp)
    {
        ("indeterminate", Some("insufficient metric coverage"))
    } else if strict && !g.complete {
        ("indeterminate", Some("incomplete import coverage"))
    } else if summary["score"]["drift_high_bp"]
        .as_u64()
        .is_none_or(|v| v > (max * 100) as u64)
    {
        ("fail", Some("drift exceeds threshold"))
    } else if empty_unresolved_portable {
        (
            "indeterminate",
            Some("no local imports resolved across multiple modules; drift=0 is unverified"),
        )
    } else {
        ("pass", None)
    };
    summary["check_status"] = json!(status);
    summary["reason"] = json!(reason);
    summary["check_passed"] = json!(reason.is_none());
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arch_engine::model::Boundary;

    #[test]
    fn a_graph_too_large_for_a_score_still_shows_its_forbidden_links() {
        let module = |i: usize| json!({"id":format!("m{i}"),"path":format!("src/{i}.ts")});
        let modules: Vec<_> = (0..6000).map(module).collect();
        let edge = json!({"from":"m1","to":"m2","weight":1,"evidence":[{"line":4}]});
        let raw = json!({"graph":{"modules":modules,"edges":[edge]},"coverage":{},"files":{}});
        let mut cfg = Config::load(None, None, None).unwrap();
        let status = |cfg: &Config| {
            let v = summarize(&raw, cfg, 100, false, 1).unwrap();
            assert_eq!(v["score"], J::Null);
            (v["check_status"].clone(), v["reason"].clone())
        };
        assert_eq!(status(&cfg).0, "indeterminate");
        cfg.p.forbid_links = vec![Boundary {
            from: "src/1.ts".into(),
            to: "src/2.ts".into(),
            reason: "apart".into(),
        }];
        let (status, reason) = status(&cfg);
        assert_eq!(status, "fail");
        assert_eq!(reason, "a link that forbid_links does not allow");
    }
}
