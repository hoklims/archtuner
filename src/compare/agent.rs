//! The comparison for a coding agent that is still editing: the same result as
//! `pr --base BASE --worktree`, cut down to what it needs to correct its change.
use super::{delta, input, report};
use crate::{cli::Args, git_input};
use arch_engine::{J, R, boundaries::warning, service::Service};
use arch_protocol::{Backend, Fault};
use serde_json::json;
use std::{collections::BTreeMap as Map, fs, path::PathBuf, sync::Arc};

const LISTED: usize = 10;

/// The MCP service with the one tool that reads Git.
pub(crate) struct Agent {
    service: Arc<Service>,
    /// The settings on the disk when the server started. Git may not record them, and
    /// nothing else would show that an agent changed them to hide something.
    settings: Map<PathBuf, Vec<u8>>,
}

impl Backend for Agent {
    fn call(&self, name: &str, args: J) -> Result<J, Fault> {
        if name != "arch_diff" {
            return self.service.call(name, args);
        }
        let base = args["base"].as_str().unwrap_or_default();
        // Reading deeply nested code needs more room than the caller has.
        let result = std::thread::scope(|scope| {
            let reader = std::thread::Builder::new().stack_size(12 * 1024 * 1024);
            let reader = reader.spawn_scoped(scope, || self.diff(base));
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
        self.service.latest()
    }
}

impl Agent {
    pub(crate) fn new(service: Arc<Service>) -> Self {
        let root = service.opts.root.clone();
        let folders = [git_input::top(&root).ok(), Some(root)];
        let paths = folders.iter().flatten();
        let paths = paths.flat_map(|folder| git_input::SETTINGS.map(|path| folder.join(path)));
        let opts = &service.opts;
        let given = [&opts.policy, &opts.forecast, &opts.catalog];
        let paths = paths.chain(given.into_iter().flatten().cloned());
        let settings = paths.filter_map(|path| Some((path.clone(), fs::read(path).ok()?)));
        Self {
            settings: settings.collect(),
            service,
        }
    }

    fn diff(&self, base: &str) -> R<J> {
        let service = &self.service;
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
        let mut hidden = Vec::new();
        for (name, path) in [
            ("policy", &opts.policy),
            ("forecast", &opts.forecast),
            ("catalog", &opts.catalog),
        ] {
            if let Some(path) = path
                .as_ref()
                .filter(|_| origins[name]["origin"] == "explicit")
            {
                hidden.push(path.clone());
                let path = path.to_str().ok_or("non-UTF8 path")?;
                flags.insert(format!("--{name}"), path.into());
            }
        }
        let pair = input::inputs("pr", &Args(flags), None)?;
        hidden.extend(pair.unrecorded.iter().cloned());
        let differs = |p: &&PathBuf| self.settings.get(*p) != fs::read(p).ok().as_ref();
        if let Some(path) = hidden.iter().find(differs) {
            let name = path.strip_prefix(&opts.root).unwrap_or(path).display();
            return Err(format!(
                "SETTINGS_CHANGED: {name} is not as it was when the server started, and the answer \
                 would not show it. A person must check it, then restart the server."
            ));
        }
        let result = delta::compare(&pair)?;
        let mut answer = answer(&result, broken_rules(&pair.head, &result));
        if let Some(path) = &pair.unused {
            let summary = answer["summary"].as_str().unwrap_or_default();
            let more = "is not used: the settings at the top of the repository come first.";
            answer["summary"] = json!(format!("{summary} {path} {more}"));
        }
        Ok(answer)
    }
}

/// The new links that the project forbids, then the new failures of the other rules,
/// with the new link that breaks the rule when there is one.
fn broken_rules(head: &input::Scan, v: &J) -> Vec<J> {
    let rules = list(&head.summary["rules"]);
    let modules = list(&head.graph["modules"]);
    let path = |id: &J| modules.iter().find(|m| m["id"] == *id).map(|m| &m["path"]);
    let describe = |id: &J| {
        let rule = rules.iter().find(|r| r["id"] == *id);
        let link = match rule.map(|r| list(&r["witness"])) {
            Some([from, to]) => {
                let ends = (path(from), path(to));
                let new = &mut list(&v["edges"]["added"]).iter();
                new.find(|e| (Some(&e["from"]), Some(&e["to"])) == ends)
            }
            _ => None,
        };
        let part = |key: &str| link.map(|e| &e[key]);
        json!({"id":id,"reason":rule.map(|r| &r["reason"]),
            "file":part("file"),"line":part("line"),"to":part("to")})
    };
    let forbidden = list(&v["forbidden_links"]["added"]).iter().map(|link| {
        json!({"id":link["rule"],"reason":link["reason"],
            "file":link["file"],"line":link["line"],"to":link["to"]})
    });
    let others = list(&v["new_rule_failures"]).iter().map(describe);
    forbidden.chain(others).collect()
}

fn list(j: &J) -> &[J] {
    j.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn answer(v: &J, mut rules: Vec<J>) -> J {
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
    let doubts = if v["status"] == "clear" {
        Vec::new()
    } else {
        doubts(v)
    };
    let files = list(&v["files"]);
    let mapped = files.iter().filter(|f| f["module"] == true).count();
    let base = v["base"]["commit"].as_str().unwrap_or_default();
    let forbidden = !list(&v["forbidden_links"]["added"]).is_empty();
    let summary = match v["status"].as_str() {
        Some("regression") => {
            let link = |s: &J| {
                let text = |key: &str| s[key].as_str().unwrap_or("?").to_owned();
                format!("{}:{} → {}", text("file"), s["line"], text("to"))
            };
            let mut out = String::new();
            let cycle = cycles.iter().find(|c| c["starts_with_new_link"] == true);
            if let Some(cycle) = cycle {
                out += "This change closes a dependency cycle with the link ";
                out += &link(&cycle["path"][0]);
                out += ". ";
            }
            if let Some(rule) = rules.first() {
                let text = |key: &str| rule[key].as_str().unwrap_or("?");
                let (id, reason) = (text("id"), text("reason"));
                out += &if forbidden {
                    format!("It breaks the rule “{id}” ({reason})")
                } else {
                    format!("It breaks the hard rule {id} ({reason})")
                };
                if !rule["file"].is_null() {
                    out += &format!(" with the link {}", link(rule));
                }
                out += ". ";
                if forbidden && rules.len() > 1 {
                    out += &format!("See broken_rules for {} more. ", rules.len() - 1);
                }
            }
            out + "Correct it, then ask again."
        }
        Some("clear") if files.is_empty() => format!(
            "Nothing was compared: no file that ArchTuner follows differs from {}. If the work is \
             already committed, give the commit or the branch where it started.",
            &base[..base.len().min(12)]
        ),
        Some("clear") => {
            let links = &v["forbidden_links"];
            let (what, old) = match links["existing"].as_u64() {
                Some(1..) => ("cycle or forbidden link", "cycles and forbidden links"),
                Some(0) => ("cycle or forbidden link", "cycles"),
                None => ("cycle", "cycles"),
            };
            format!(
                "No new dependency {what} was seen. This does not prove that none exists, and \
                 older {old} can remain."
            )
        }
        _ => {
            let what = match v["forbidden_links"] {
                J::Null => "cycle",
                _ => "cycle or a forbidden link",
            };
            format!(
                "Not an approval: this change could hide a new dependency {what}, or could not be \
                 compared. The doubts say why."
            )
        }
    };
    let useless = report::useless(v).map(|rule| format!(" {}", warning(rule, str::to_owned)));
    let summary = summary + &useless.take(LISTED).collect::<String>();
    let mut omitted = json!({"cycles":cycles.len().saturating_sub(LISTED),
        "doubts":doubts.len().saturating_sub(LISTED)});
    if forbidden {
        omitted["broken_rules"] = json!(rules.len().saturating_sub(LISTED));
        rules.truncate(LISTED);
    }
    cycles.truncate(LISTED);
    json!({"status":v["status"],"summary":summary,"base":base,
        "changed_files":{"count":files.len(),"in_map":mapped},
        "cycles":cycles,"broken_rules":rules,
        "doubts":doubts.iter().take(LISTED).collect::<Vec<_>>(),"omitted":omitted})
}

fn limited(reason: &str) -> String {
    format!("The two versions cannot be fully compared: {reason}.")
}

/// Each reason not to conclude, with its place when there is one.
fn doubts(v: &J) -> Vec<J> {
    let item = |reason: &str, d: &J, message: String| json!({"reason":reason,"file":d["file"],"line":d["line"],"message":message});
    let place = |d: &J| format!("{}:{}", d["file"].as_str().unwrap_or("?"), d["line"]);
    let mut out = Vec::new();
    let cycles = list(&v["cycles"]["newly_observed"]);
    let inside = |link: &&J| {
        let ends = [&link["from"], &link["to"]];
        cycles
            .iter()
            .any(|c| ends.iter().all(|end| list(c).contains(end)))
    };
    for link in list(&v["edges"]["newly_observed"]).iter().filter(inside) {
        let to = link["to"].as_str().unwrap_or("?");
        let message = format!(
            "{} · This link to {to} is new, or was there and could not be seen. \
             It takes part in a cycle.",
            place(link)
        );
        out.push(item("newly_visible_link", link, message));
    }
    for d in list(&v["doubts"]) {
        let reason = d["reason"].as_str().unwrap_or("?");
        out.push(item(reason, d, report::doubt(d, str::to_owned)));
    }
    let reasons = list(&v["score"]["reasons"]).iter().filter_map(J::as_str);
    if v["status"] != "indeterminate" || !list(&v["doubts"]).is_empty() {
        // A doubt about a rule does not say that the settings changed.
        let settings = reasons.filter(|r| r.starts_with("different "));
        for reason in settings.filter(|_| v["status"] == "indeterminate") {
            out.push(item("limited_comparison", &J::Null, limited(reason)));
        }
        return out;
    }
    let new = [&v["imports"]["added"], &v["qualified_paths"]["added"]];
    let new: Vec<_> = new.into_iter().flat_map(list).collect();
    for i in &new {
        let message = "This reference cannot be resolved. It could hide a link.";
        let message = format!("{} · {message}", place(i));
        out.push(item("unresolved_reference", i, message));
    }
    let imports = "incomplete import coverage";
    for reason in reasons
        .clone()
        .filter(|r| *r != imports && !r.starts_with("new unresolved"))
    {
        out.push(item("limited_comparison", &J::Null, limited(reason)));
    }
    // Always true for some projects, so only when nothing says more.
    if out.is_empty() && reasons.clone().any(|r| r == imports) {
        let some = match v["head"]["unresolved_imports"].as_u64() {
            Some(1) => "One import of this project cannot be resolved".into(),
            Some(n) if n > 0 => format!("{n} imports of this project cannot be resolved"),
            _ => "Some links of this project cannot be read".into(),
        };
        let message = format!(
            "{some}, so a hidden cycle can never be ruled out here. \
             No new unresolved import was seen in this change."
        );
        out.push(item("limited_comparison", &J::Null, message));
    }
    if out.is_empty() {
        let message = "A hard rule could not be decided.";
        out.push(item("limited_comparison", &J::Null, message.into()));
    }
    out
}
