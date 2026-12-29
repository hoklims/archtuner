//! Read-only comparisons of two immutable Git trees or two saved scans.
mod agent;
mod delta;
mod input;
mod nesting;
mod report;
use crate::cli::{Args, print};
pub(super) use agent::Agent;
use arch_engine::{R, save};
use std::{collections::BTreeMap as Map, fs};

fn parse(cmd: &str, input: Vec<String>) -> R<(Args, Option<String>)> {
    let mut flags = Map::new();
    let mut it = input.into_iter();
    let mut values = Vec::new();
    while let Some(k) = it.next() {
        let value = match k.as_str() {
            "--markdown" | "--json" | "--portable" | "--fail-on-regression" | "--worktree" => {
                "yes".to_owned()
            }
            "--base" | "--head" | "--root" | "--out" | "--before" | "--after" | "--repo"
            | "--policy" | "--forecast" | "--catalog" => it
                .next()
                .filter(|v| !v.starts_with('-'))
                .ok_or_else(|| format!("value required for {k}"))?,
            _ if !k.starts_with('-') => {
                values.push(k);
                continue;
            }
            _ => return Err(format!("invalid option {k} for {cmd}")),
        };
        if flags.insert(k.clone(), value).is_some() {
            return Err(format!("duplicate option {k}"));
        }
    }
    if flags.contains_key("--json") && flags.contains_key("--markdown") {
        return Err("select one output format".into());
    }
    let saved = flags.contains_key("--before") || flags.contains_key("--after");
    if saved {
        if cmd != "diff"
            || !values.is_empty()
            || flags.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "--before"
                        | "--after"
                        | "--json"
                        | "--markdown"
                        | "--out"
                        | "--fail-on-regression"
                )
            })
        {
            return Err(
                "saved scans accept only diff --before DIR --after DIR and output options".into(),
            );
        }
    } else if cmd == "pr" && values.len() == 1 {
        if ["--base", "--head", "--worktree"]
            .iter()
            .any(|k| flags.contains_key(*k))
        {
            return Err("a GitHub PR supplies its own base and head".into());
        }
        return Ok((Args(flags), values.pop()));
    } else {
        if flags.contains_key("--repo") {
            return Err("--repo requires a GitHub PR number".into());
        }
        if values.len() > 2 {
            return Err("expected BASE [HEAD]".into());
        }
        for (k, v) in ["--base", "--head"].into_iter().zip(values) {
            if flags.insert(k.into(), v).is_some() {
                return Err(format!("duplicate {k}"));
            }
        }
        if flags.contains_key("--worktree") && flags.contains_key("--head") {
            return Err("--worktree is the head, so choose only a base".into());
        }
    }
    Ok((Args(flags), None))
}

pub(super) fn run(cmd: &str, input: Vec<String>) -> R<()> {
    let (args, number) = parse(cmd, input)?;
    let pair = input::inputs(cmd, &args, number.as_deref())?;
    let result = delta::compare(&pair)?;
    let markdown = report::summary(&result);
    if let Some(dir) = args.path("--out") {
        let html = arch_visual::render_review(&pair.base.graph, &pair.head.graph, &result)?;
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?
        }
        fs::create_dir(&dir).map_err(|e| format!("choose a new comparison directory: {e}"))?;
        save(&dir.join("comparison.json"), &result)?;
        fs::write(dir.join("summary.md"), &markdown).map_err(|e| e.to_string())?;
        fs::write(dir.join("architecture.html"), html).map_err(|e| e.to_string())?;
    }
    if args.0.contains_key("--json") {
        print(&result)
    } else if args.0.contains_key("--markdown") {
        print!("{markdown}")
    } else {
        print!("{}", report::terminal(&result));
        if let Some(dir) = args.path("--out") {
            println!("Report: {}", dir.join("summary.md").display());
        }
    }
    if args.0.contains_key("--fail-on-regression") && result["status"] != "clear" {
        return Err(format!(
            "architecture comparison: {}",
            result["status"].as_str().unwrap()
        ));
    }
    Ok(())
}
