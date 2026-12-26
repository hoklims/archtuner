//! The comparison for a coding agent that is still editing: the same result as
//! `pr --base BASE --worktree`, cut down to what it needs to correct its change.
use super::{delta, input, report};
use crate::cli::Args;
use arch_engine::{J, R, service::Service};
use arch_protocol::{Backend, Fault};
use serde_json::json;
use std::{collections::BTreeMap as Map, sync::Arc};

const LISTED: usize = 10;

/// The MCP service with the one tool that reads Git.
pub(crate) struct Agent(pub(crate) Arc<Service>);

impl Backend for Agent {
    fn call(&self, name: &str, args: J) -> Result<J, Fault> {
        if name != "arch_diff" {
            return self.0.call(name, args);
        }
        let base = args["base"].as_str().unwrap_or_default();
        // Reading deeply nested code needs more room than the caller has.
        let result = std::thread::scope(|scope| {
            let reader = std::thread::Builder::new().stack_size(12 * 1024 * 1024);
            let reader = reader.spawn_scoped(scope, || diff(&self.0, base));
            let reader = reader.map_err(|e| e.to_string())?;
            reader
                .join()
                .unwrap_or_else(|_| Err("unexpected failure".into()))
        });
        result.map_err(|e| Fault {
            code: "DIFF_FAILED".into(),
            message: e.chars().take(180).collect(),
            retryable: false,
        })
    }

    fn latest(&self) -> u64 {
        self.0.latest()
    }
}

fn diff(service: &Service, base: &str) -> R<J> {
    let opts = &service.opts;
    let mut flags = Map::from([
        ("--base".to_owned(), base.to_owned()),
        ("--worktree".into(), "yes".into()),
        (
            "--root".into(),
            opts.root.to_str().ok_or("non-UTF8 root")?.into(),
        ),
    ]);
    // Settings of the project are read in each version, like the command does.
    let origins = opts.settings_info(&service.config);
    for (name, path) in [
        ("policy", &opts.policy),
        ("forecast", &opts.forecast),
        ("catalog", &opts.catalog),
    ] {
        if let Some(path) = path
            .as_ref()
            .filter(|_| origins[name]["origin"] == "explicit")
        {
            let path = path.to_str().ok_or("non-UTF8 path")?;
            flags.insert(format!("--{name}"), path.into());
        }
    }
    let pair = input::inputs("pr", &Args(flags), None)?;
    Ok(answer(&delta::compare(&pair)?))
}

fn list(j: &J) -> &[J] {
    j.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn answer(v: &J) -> J {
    let mut cycles = Vec::new();
    for (key, kind) in [
        ("added", "new"),
        ("grown", "expanded"),
        ("changed", "rewired"),
        ("newly_observed", "newly_visible"),
    ] {
        for group in list(&v["cycles"][key]) {
            let evidence = list(&v["cycles"]["evidence"]["head"]);
            let found = evidence.iter().find(|e| e["modules"] == *group);
            let path = found.map(|e| {
                let step = |s: &J| json!({"file":s["file"],"line":s["line"],"to":s["to"]});
                list(&e["path"]).iter().map(step).collect::<Vec<_>>()
            });
            cycles.push(json!({"kind":kind,"modules":list(group).len(),
                "starts_with_new_link":found.is_some_and(|e| e["changed_edge"] == true),
                "path":path.unwrap_or_default()}));
        }
    }
    let rules = list(&v["new_rule_failures"]);
    let doubts = if v["status"] == "clear" {
        Vec::new()
    } else {
        doubts(v)
    };
    let files = list(&v["files"]);
    let mapped = files.iter().filter(|f| f["module"] == true).count();
    let base = v["base"]["commit"].as_str().unwrap_or_default();
    let summary = match v["status"].as_str() {
        Some("regression") => {
            let link = cycles.iter().find(|c| c["starts_with_new_link"] == true);
            let link = link.map(|c| &c["path"][0]).map(|s| {
                let [file, to] = [&s["file"], &s["to"]].map(|p| p.as_str().unwrap_or_default());
                format!(
                    "This change closes a dependency cycle with the link {file}:{} → {to}. ",
                    s["line"]
                )
            });
            let rule = rules.first().and_then(J::as_str);
            let rule = rule.map(|id| format!("This change breaks the hard rule {id}. "));
            format!(
                "{}{}Correct it, then ask again.",
                link.unwrap_or_default(),
                rule.unwrap_or_default()
            )
        }
        Some("clear") if files.is_empty() => format!(
            "Nothing was compared: no file differs from {}. If the work is already committed, \
             give the commit or the branch where it started.",
            &base[..base.len().min(12)]
        ),
        Some("clear") => "No new dependency cycle was seen. This does not prove that none exists, \
             and older cycles can remain."
            .into(),
        _ => "Not an approval: this change could hide a new dependency cycle, or could not be \
              compared. The doubts say why."
            .into(),
    };
    let omitted = json!({"cycles":cycles.len().saturating_sub(LISTED),
        "doubts":doubts.len().saturating_sub(LISTED)});
    cycles.truncate(LISTED);
    json!({"status":v["status"],"summary":summary,"base":base,
        "changed_files":{"count":files.len(),"in_map":mapped},
        "cycles":cycles,"broken_rules":rules,
        "doubts":doubts.iter().take(LISTED).collect::<Vec<_>>(),"omitted":omitted})
}

/// Each reason not to conclude, with its place when there is one.
fn doubts(v: &J) -> Vec<J> {
    let item = |reason: &J, d: &J, message: String| json!({"reason":reason,"file":d["file"],"line":d["line"],"message":message});
    let known = list(&v["doubts"]).iter();
    let mut out: Vec<_> = known
        .map(|d| item(&d["reason"], d, report::doubt(d, str::to_owned)))
        .collect();
    if v["status"] != "indeterminate" || !out.is_empty() {
        return out;
    }
    let unresolved = [&v["imports"]["added"], &v["qualified_paths"]["added"]];
    for i in unresolved.into_iter().flat_map(list) {
        let place = format!("{}:{}", i["file"].as_str().unwrap_or("?"), i["line"]);
        let message = format!("{place} · This reference cannot be resolved. It could hide a link.");
        out.push(item(&json!("unresolved_reference"), i, message));
    }
    for reason in list(&v["score"]["reasons"]) {
        let message =
            format!("The two versions cannot be fully compared: {reason}.").replace('"', "");
        out.push(item(&json!("limited_comparison"), &J::Null, message));
    }
    if out.is_empty() {
        let message = "A hard rule could not be decided, or a cycle only became visible.";
        out.push(item(&json!("limited_comparison"), &J::Null, message.into()));
    }
    out
}
