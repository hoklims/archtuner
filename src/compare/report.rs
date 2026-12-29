use arch_engine::{J, boundaries::warning};
use std::fmt::Write as _;

use crate::markdown::code;
fn string(j: &J) -> &str {
    j.as_str().unwrap_or("?")
}
fn list(j: &J) -> &[J] {
    j.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn label(meta: &J) -> String {
    if meta["worktree"] == true {
        return "working tree".into();
    }
    let id = meta["commit"]
        .as_str()
        .unwrap_or_else(|| string(&meta["scan_id"]));
    code(&id.chars().take(12).collect::<String>())
}
fn score(meta: &J) -> String {
    meta["score"]["drift_high_bp"]
        .as_u64()
        .map(|n| format!("{:.2}", n as f64 / 100.))
        .unwrap_or_else(|| "n/a".into())
}
fn cycle_path(path: &J) -> String {
    let steps = list(path);
    let chain = steps
        .iter()
        .take(12)
        .map(|s| code(&format!("{}:{}", string(&s["file"]), s["line"])))
        .collect::<Vec<_>>()
        .join(" → ");
    let end = if steps.len() > 12 {
        "…".to_owned()
    } else {
        code(string(&steps[0]["from"]))
    };
    format!("{chain} → {end}")
}

/// What a doubt means, for a reader who knows neither files nor reasons.
pub(super) fn doubt(d: &J, code: impl Fn(&str) -> String) -> String {
    let at = |p: &J| match p["line"].as_u64() {
        Some(line) => code(&format!("{}:{line}", string(&p["file"]))),
        None => code(string(&p["file"])),
    };
    match string(&d["reason"]) {
        "open_import_changed" => format!(
            "{} · This change adds, moves or alters an import that cannot be resolved. It could close a cycle.",
            at(d)
        ),
        "new_link_reaches_open_import" => format!(
            "{} · This import cannot be resolved, and the new or moved link {} → {} leads to it. A cycle could be hidden.",
            at(d),
            at(&d["link"]),
            code(string(&d["link"]["to"]))
        ),
        "unread_file_changed" => format!(
            "{} · This changed file is not read, and the import at {} could lead to it.",
            at(d),
            at(&d["open"])
        ),
        "language_without_open_imports" if d["detail"] == "unresolved_rust_imports" => format!(
            "{} · Some Rust imports of this repository cannot be resolved. A cycle could be hidden.",
            at(d)
        ),
        "language_without_open_imports" => format!(
            "{} · Unresolved imports are followed only in TypeScript and JavaScript.",
            at(d)
        ),
        "hard_rule_not_decided" => format!(
            "{} · This hard rule could not be decided.",
            code(string(&d["detail"]))
        ),
        "forbidden_link_newly_visible" => format!(
            "{} → {} · This forbidden link is new, or was there and could not be seen: {}.",
            at(d),
            code(string(&d["to"])),
            code(string(&d["rule"]))
        ),
        "rule_removed" => format!(
            "{} · This change removes or edits this rule: {}",
            code(string(&d["rule"])),
            code(string(&d["detail"]))
        ),
        "rule_without_effect" => warning(d, code),
        "type_import_in_rule" => format!(
            "{} · This import of types cannot be resolved, and it could break a rule: {}.",
            at(d),
            code(string(&d["rule"]))
        ),
        "unread_file_in_rule" => format!(
            "{} · This changed file is not read, and it could break a rule: {}.",
            at(d),
            code(string(&d["rule"]))
        ),
        _ => "A scan does not list all its unresolved imports.".into(),
    }
}

/// The rules without effect that no doubt names.
pub(super) fn useless(v: &J) -> impl Iterator<Item = &J> {
    let told = |rule: &J| {
        let mut doubts = list(&v["doubts"]).iter();
        doubts.any(|d| d["reason"] == "rule_without_effect" && d["rule"] == rule["rule"])
    };
    let all = list(&v["forbidden_links"]["without_effect"]).iter();
    all.filter(move |rule| !told(rule))
}

pub(super) fn summary(v: &J) -> String {
    let mut out = String::new();
    let (a, b, c, pr) = (&v["base"], &v["head"], &v["cycles"], &v["pull_request"]);
    let title = if let Some(n) = pr["number"].as_u64() {
        format!("PR #{n}")
    } else if !pr.is_null() {
        "Pull request".into()
    } else {
        "Comparison".into()
    };
    let verdict = match string(&v["status"]) {
        "regression" => "Regression detected",
        "clear" if v["unchanged_inputs"] == true => "Analyzed inputs unchanged",
        "clear" => "No new cycle or hard-rule failure observed",
        _ => "Review needed",
    };
    writeln!(out, "## ArchTuner · {title} · {verdict}\n").unwrap();
    let origin = if pr.is_null() { "Base" } else { "Merge base" };
    writeln!(
        out,
        "{origin} {} → Head {} · {} changed {} · {} in the module graph\n",
        label(a),
        label(b),
        list(&v["files"]).len(),
        if list(&v["files"]).len() == 1 {
            "file"
        } else {
            "files"
        },
        list(&v["files"])
            .iter()
            .filter(|f| f["module"] == true)
            .count()
    )
    .unwrap();
    if v["score"]["comparable"] == true {
        writeln!(
            out,
            "Drift (upper bound) **{} → {}** ({:+.2} points). Lower is better.\n",
            score(a),
            score(b),
            v["score"]["delta_bp"].as_i64().unwrap() as f64 / 100.
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "**Drift comparison withheld** · {}.\n",
            list(&v["score"]["reasons"])
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    let forbidden = &v["forbidden_links"];
    let links = list(&forbidden["added"]);
    if !links.is_empty() {
        out.push_str("### Links that the project forbids\n\n");
        for link in links.iter().take(8) {
            writeln!(
                out,
                "- {} → {} · {}: {}",
                code(&format!("{}:{}", string(&link["file"]), link["line"])),
                code(string(&link["to"])),
                code(string(&link["rule"])),
                code(string(&link["reason"]))
            )
            .unwrap();
        }
        if links.len() > 8 {
            writeln!(out, "\n{} in total.", links.len()).unwrap();
        }
        out.push('\n');
    }
    let doubts = list(&v["doubts"]);
    if !doubts.is_empty() {
        out.push_str("### Why this is not clear\n\n");
        for d in doubts.iter().take(8) {
            writeln!(out, "- {}", doubt(d, code)).unwrap();
        }
        if doubts.len() > 8 {
            writeln!(out, "\n{} in total.", doubts.len()).unwrap();
        }
        out.push('\n');
    }
    if let Some(n @ 1..) = forbidden["existing"].as_u64() {
        writeln!(out, "Forbidden links that were already there: {n}.\n").unwrap();
    }
    for rule in useless(v) {
        writeln!(out, "**Warning** · {}\n", warning(rule, code)).unwrap();
    }
    writeln!(out, "| Observed | {origin} | Head |\n|---|---:|---:|").unwrap();
    for (key, name) in [
        ("modules", "Modules"),
        ("edges", "Dependency pairs"),
        ("cycle_modules", "Modules in cycles"),
        ("unresolved_imports", "Unresolved imports"),
    ] {
        writeln!(out, "| {name} | {} | {} |", a[key], b[key]).unwrap();
        let inside = &c["inside_rust_modules"];
        if key == "cycle_modules" && (inside["base"] != 0 || inside["head"] != 0) {
            let name = "Of which only inside a Rust module, not reported";
            writeln!(out, "| {name} | {} | {} |", inside["base"], inside["head"]).unwrap();
        }
    }
    let groups = [
        ("added", "new"),
        ("grown", "expanded"),
        ("changed", "rewired"),
        ("removed", "resolved"),
        ("shrunk", "smaller"),
        ("unchanged", "existing"),
        ("uncertain", "uncertain"),
        ("newly_observed", "newly visible"),
    ]
    .into_iter()
    .filter_map(|(key, name)| {
        let n = list(&c[key]).len();
        (n > 0).then(|| format!("{n} {name}"))
    })
    .collect::<Vec<_>>();
    if groups.is_empty() {
        out.push_str("\nNo cycle observed.\n")
    } else {
        writeln!(out, "\n**Cyclic groups** · {}", groups.join(" · ")).unwrap();
    }
    if !list(&c["witnesses"]).is_empty() {
        out.push_str("\n### Review these dependencies\n\nEach path starts with a newly observed edge. Line numbers refer to the head revision.\n\n");
        for witness in list(&c["witnesses"]).iter().take(8) {
            writeln!(out, "- {}", cycle_path(witness)).unwrap();
        }
    }
    for (kind, name) in [
        ("newly_observed", "Newly visible, origin uncertain"),
        ("removed", "Resolved"),
        ("shrunk", "Smaller"),
        ("uncertain", "Uncertain, no confirmed fix"),
    ] {
        for group in list(&c[kind]).iter().take(5) {
            let names = list(group)
                .iter()
                .take(8)
                .map(|p| code(string(p)))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "- **{name}** · {names}").unwrap();
        }
    }
    for edge in list(&v["edges"]["newly_observed"]).iter().take(5) {
        writeln!(
            out,
            "- **Link may predate this change** · {} → {}",
            code(&format!("{}:{}", string(&edge["file"]), edge["line"])),
            code(string(&edge["to"]))
        )
        .unwrap();
    }
    for id in list(&v["new_rule_failures"]).iter().take(8) {
        writeln!(out, "- **New hard-rule failure** · {}", code(string(id))).unwrap();
    }
    if !list(&c["evidence"]["base"]).is_empty() {
        out.push_str("\n<details><summary>Cycle locations by revision</summary>\n\n");
        for (side, label) in [("base", origin), ("head", "Head")] {
            for entry in list(&c["evidence"][side]).iter().take(8) {
                writeln!(out, "- **{label}** · {}", cycle_path(&entry["path"])).unwrap();
            }
        }
        out.push_str("\n</details>\n");
    }
    let unresolved = list(&v["imports"]["added"])
        .iter()
        .chain(list(&v["qualified_paths"]["added"]));
    if unresolved.clone().next().is_some() {
        out.push_str("\n### Newly unresolved references\n\n");
        for i in unresolved.take(8) {
            writeln!(
                out,
                "- {} · {}",
                code(&format!("{}:{}", string(&i["file"]), i["line"])),
                code(string(&i["reason"]))
            )
            .unwrap();
        }
    }
    if !list(&v["files"]).is_empty() {
        out.push_str("\n### Changed files\n\n");
        for f in list(&v["files"]).iter().take(15) {
            let old = f["previous"]
                .as_str()
                .map(|p| format!("{} → ", code(p)))
                .unwrap_or_default();
            writeln!(
                out,
                "- {} · {old}{}",
                string(&f["status"]),
                code(string(&f["path"]))
            )
            .unwrap();
        }
    }
    out.push_str("\nAdvisory · Static dependencies only. Lists are capped here. The JSON report contains the full comparison.\n");
    out
}

pub(super) fn terminal(v: &J) -> String {
    let mut out = format!(
        "ArchTuner · {} · {} changed files\n",
        string(&v["status"]),
        list(&v["files"]).len()
    );
    let c = &v["cycles"];
    writeln!(out,"Cyclic groups: {} new, {} expanded, {} rewired, {} resolved, {} smaller, {} existing, {} uncertain",
        list(&c["added"]).len(),list(&c["grown"]).len(),list(&c["changed"]).len(),
        list(&c["removed"]).len(),list(&c["shrunk"]).len(),list(&c["unchanged"]).len(),
        list(&c["uncertain"]).len()+list(&c["newly_observed"]).len()).unwrap();
    for w in list(&c["witnesses"]).iter().take(5) {
        for step in list(w).iter().take(12) {
            write!(
                out,
                "{}:{} → ",
                string(&step["file"]).escape_debug(),
                step["line"]
            )
            .unwrap();
        }
        writeln!(
            out,
            "{}",
            if list(w).len() > 12 {
                "…"
            } else {
                string(&w[0]["from"])
            }
            .escape_debug()
        )
        .unwrap();
    }
    let forbidden = &v["forbidden_links"];
    let links = list(&forbidden["added"]);
    for link in links.iter().take(5) {
        writeln!(
            out,
            "Forbidden link: {}:{} → {} · {}: {}",
            string(&link["file"]).escape_debug(),
            link["line"],
            string(&link["to"]).escape_debug(),
            string(&link["rule"]).escape_debug(),
            string(&link["reason"]).escape_debug()
        )
        .unwrap();
    }
    if links.len() > 5 {
        writeln!(out, "Forbidden links: {} new in total", links.len()).unwrap();
    }
    if let Some(n @ 1..) = forbidden["existing"].as_u64() {
        writeln!(out, "Forbidden links that were already there: {n}").unwrap();
    }
    for rule in useless(v) {
        let text = warning(rule, |s| s.escape_debug().to_string());
        writeln!(out, "Warning: {text}").unwrap();
    }
    if v["score"]["comparable"] == true {
        writeln!(
            out,
            "Drift (upper bound): {} → {}",
            score(&v["base"]),
            score(&v["head"])
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "Drift comparison withheld: {}",
            list(&v["score"]["reasons"])
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    let doubts = list(&v["doubts"]);
    for d in doubts.iter().take(5) {
        let text = doubt(d, |s| s.escape_debug().to_string());
        writeln!(out, "Doubt: {text}").unwrap();
    }
    if doubts.len() > 5 {
        writeln!(out, "Doubts: {} in total", doubts.len()).unwrap();
    }
    for item in list(&v["imports"]["added"])
        .iter()
        .chain(list(&v["qualified_paths"]["added"]))
        .take(5)
    {
        writeln!(
            out,
            "Unresolved: {}:{} · {}",
            string(&item["file"]).escape_debug(),
            item["line"],
            string(&item["reason"]).escape_debug()
        )
        .unwrap();
    }
    let obscured = list(&v["edges"]["newly_observed"]).len();
    if obscured > 0 {
        writeln!(
            out,
            "Newly visible dependencies of uncertain origin: {obscured}"
        )
        .unwrap();
    }
    for id in list(&v["new_rule_failures"]).iter().take(5) {
        writeln!(out, "New hard-rule failure: {}", string(id).escape_debug()).unwrap();
    }
    out
}
