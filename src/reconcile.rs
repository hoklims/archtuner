//! Static comparison only. No service, leases, test runners or project settings.
use crate::{cli::print, markdown::code};
use arch_engine::{J, R, forecast, model::exclude_patterns, read, save, verify};
use serde_json::json;
use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

fn text(v: &J) -> &str {
    v.as_str().unwrap_or("?")
}
fn list(v: &J) -> &[J] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn summary(v: &J) -> String {
    let verdict = match text(&v["status"]) {
        "match" => "Prévision conforme au graphe observé",
        "observed_match" => "Graphe concordant, incertitudes stables",
        "mismatch" => "Écarts constatés",
        _ => "Graphe concordant, couverture insuffisante",
    };
    let mut s = format!("# ArchTuner · {verdict}\n\n");
    let actions = list(&v["actions"])
        .iter()
        .map(|a| code(text(a)))
        .collect::<Vec<_>>()
        .join(" → ");
    writeln!(
        s,
        "{} · {actions}\n",
        if v["full_plan"] == true {
            "Plan complet"
        } else {
            "Première étape"
        }
    )
    .unwrap();
    if v["excluded"] == true {
        s.push_str("Cette intervention a été écartée de la recherche.\n\n");
    }
    if !list(&v["exclude_paths"]).is_empty() {
        let paths: Vec<_> = list(&v["exclude_paths"])
            .iter()
            .map(|p| code(text(p)))
            .collect();
        writeln!(s, "Zones exclues par le plan · {}\n", paths.join(", ")).unwrap();
    }
    s.push_str("| Mesure | Avant | Prévu | Observé |\n|---|---:|---:|---:|\n");
    for (name, k) in [
        ("Modules", "modules"),
        ("Dépendances", "edges"),
        ("Modules en cycle", "cycle_modules"),
    ] {
        writeln!(
            s,
            "| {name} | {} | {} | {} |",
            v["base"][k], v["expected"][k], v["observed"][k]
        )
        .unwrap();
    }
    let evidence = &v["coverage_evidence"];
    if v["observed"]["qualified_paths"].is_number() {
        let c = &v["observed"];
        writeln!(
            s,
            "\nAppels de méthode résolus · {} sur {} · macros analysées · {} sur {}.",
            c["resolved_method_calls"],
            c["method_calls"],
            c["analyzed_macro_calls"],
            c["macro_calls"]
        )
        .unwrap();
        writeln!(s,"\nDans la copie, imports de bloc non résolus · {} sur {} · chemins qualifiés non résolus · {} sur {}.",
            c["unresolved_block_imports"],c["block_imports"],c["unresolved_paths"],c["qualified_paths"]).unwrap();
    }
    if v["status"] == "observed_match" {
        s.push_str("\n`observed_match` · Les mêmes incertitudes subsistent. Le contrôle strict reste bloquant.\n");
    }
    for check in list(&evidence["target_os_checks"]) {
        writeln!(
            s,
            "\n- Projection statique target_os · {} · {} · {} dépendances",
            code(check["target_os"].as_str().unwrap_or("autres cibles")),
            code(text(&check["status"])),
            check["edges"]
        )
        .unwrap();
    }
    if !list(&v["limitations"]).is_empty() {
        writeln!(
            s,
            "\nSites d’incertitude · stables {} · déplacés {} · ajouts {} · retraits {}.",
            evidence["stable"], evidence["relocated"], evidence["added"], evidence["removed"]
        )
        .unwrap();
        for b in list(&evidence["blockers"]) {
            writeln!(s, "\n- Limite bloquante · {}", code(text(b))).unwrap();
        }
        for item in list(&evidence["relocation_examples"]).iter().take(10) {
            writeln!(
                s,
                "- Déplacement de {} · {} → {}",
                code(text(&item["symbol"])),
                code(&format!("{}:{}", text(&item["from"]), item["from_line"])),
                code(&format!("{}:{}", text(&item["file"]), item["line"]))
            )
            .unwrap();
        }
        for item in list(&evidence["examples"]).iter().take(10) {
            writeln!(
                s,
                "- {} · {} · {}",
                if item["change"] == "added" {
                    "Ajout"
                } else {
                    "Retrait"
                },
                code(&format!("{}:{}", text(&item["file"]), item["line"])),
                code(text(&item["reason"]))
            )
            .unwrap();
        }
    }
    for (k, name) in [
        ("unexpected_edges", "Liens imprévus"),
        ("missing_edges", "Liens prévus non observés"),
    ] {
        let rows = list(&v[k]);
        if rows.is_empty() {
            continue;
        }
        writeln!(s, "\n## {name} ({})\n", rows.len()).unwrap();
        for item in rows.iter().take(30) {
            let loc = match (item["file"].as_str(), item["line"].as_u64()) {
                (Some(f), Some(n)) => format!(" · {}", code(&format!("{f}:{n}"))),
                _ => String::new(),
            };
            writeln!(
                s,
                "- {} → {}{loc}",
                code(text(&item["from"])),
                code(text(&item["to"]))
            )
            .unwrap();
        }
    }
    for (k, name) in [
        ("unexpected_modules", "Modules imprévus"),
        ("missing_modules", "Modules manquants"),
        ("unexpected_cyclic", "Modules en cycle non anticipés"),
        (
            "missing_cyclic",
            "Modules prévus en cycle mais non observés dans un cycle",
        ),
        ("outside_scope", "Fichiers hors périmètre"),
        ("limitations", "Limites"),
    ] {
        if !list(&v[k]).is_empty() {
            writeln!(
                s,
                "\n**{name}** · {}",
                list(&v[k])
                    .iter()
                    .take(30)
                    .map(|p| code(text(p)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        }
    }
    for row in list(&v["owner_changes"]).iter().take(30) {
        writeln!(
            s,
            "\nModule de {} · {} → {}",
            code(text(&row["file"])),
            code(text(&row["expected"])),
            code(text(&row["observed"]))
        )
        .unwrap();
    }
    s.push_str("\nComparaison statique des modules, des paires dirigées et des fichiers associés. Les listes sont limitées ici. Consulter le JSON pour le détail complet. Aucun test ni contrôle d’équivalence fonctionnelle n’a été exécuté.\n");
    s
}

// Equality tests on target_os partition all targets into the named values
// plus their complement. Recheck the same action, scope and snapshots in
// every partition. Neither a partial replay nor the host OS is sufficient.
fn profile_checks(
    neutral: &J,
    inputs: [(&Path, &J); 2],
    actions: &[arch_engine::model::Action],
    excluded: bool,
    changes: &std::collections::BTreeSet<String>,
) -> R<Option<Vec<J>>> {
    let [(root, base), (candidate, raw)] = inputs;
    let e = &neutral["coverage_evidence"];
    let targets = &base["uncertainty"]["target_os"];
    if neutral["status"] != "indeterminate"
        || e["blockers"] != json!(["cfg_unknown", "incomplete_imports"])
        || e["added"] != 0
        || e["removed"] != 0
        || e["relocated"] != 0
        || e["stable"].as_u64().unwrap_or_default() == 0
        || !(1..=8).contains(&list(targets).len())
        || targets != &raw["uncertainty"]["target_os"]
        || list(targets).iter().any(|v| {
            v.as_str().is_none_or(|s| {
                s.is_empty()
                    || s.len() > 64
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
        })
        || [base, raw].iter().any(|snapshot| {
            snapshot["coverage"]["import_limitations"] != json!(["cfg_unknown"])
                || list(&snapshot["graph"]["unresolved"]["items"])
                    .iter()
                    .any(|item| {
                        item["reason"] == "cfg_unknown" && changes.contains(text(&item["file"]))
                    })
        })
    {
        return Ok(None);
    }
    let mut checks = vec![];
    for os in list(targets).iter().map(J::as_str).chain([None]) {
        let before = arch_capture::capture_for_target_os(root, os.unwrap_or_default())?;
        let after = arch_capture::capture_for_target_os(candidate, os.unwrap_or_default())?;
        if before["files"] != base["files"] || after["files"] != raw["files"] {
            return Err("Snapshot changed during target_os replay".into());
        }
        let Ok(report) = forecast::reconcile(&before, &after, actions, false, excluded, changes)
        else {
            return Ok(None);
        };
        let proof = &report["coverage_evidence"];
        if before["coverage"]["imports_complete"] != true
            || after["coverage"]["imports_complete"] != true
            || !matches!(text(&report["status"]), "match" | "observed_match")
            || proof["blockers"] != json!([])
            || proof["added"] != 0
            || proof["removed"] != 0
            || proof["relocated"] != 0
        {
            return Ok(None);
        }
        checks.push(
            json!({"target_os":os,"status":report["status"],"stable":proof["stable"],
            "edges":report["observed"]["edges"],"modules":report["observed"]["modules"],
            "imports_complete":true,"matches_topology":report["matches_topology"]}),
        );
    }
    Ok(Some(checks))
}

pub(crate) fn run(args: Vec<String>) -> R<()> {
    let mut opts = BTreeMap::new();
    let mut iter = args.into_iter();
    while let Some(k) = iter.next() {
        let value = match k.as_str() {
            "--root" | "--candidate" | "--decision" | "--option" | "--action" | "--out" => iter
                .next()
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| format!("value required for {k}"))?,
            "--full-plan" | "--json" | "--fail-on-mismatch" | "--legacy-v05" => String::new(),
            _ => return Err(format!("invalid reconcile option {k}")),
        };
        if opts.insert(k.clone(), value).is_some() {
            return Err(format!("duplicate option {k}"));
        }
    }
    let required = |k: &str| {
        opts.get(k)
            .map(Path::new)
            .ok_or_else(|| format!("missing {k}"))
    };
    let report: J = read(required("--decision")?)?;
    let root = required("--root")?;
    let candidate = required("--candidate")?;
    let rank = opts
        .get("--option")
        .map(|n| n.parse::<usize>())
        .transpose()
        .map_err(|_| "Expected --option N")?;
    let full = opts.contains_key("--full-plan");
    let legacy = opts.contains_key("--legacy-v05");
    // The plan names its own perimeter, so both copies are read as it was.
    let excludes: Vec<String> = match &report["exclude_paths"] {
        J::Null => vec![],
        list => serde_json::from_value(list.clone()).map_err(|_| "INVALID_PLAN: exclude_paths")?,
    };
    if !exclude_patterns(&excludes) {
        return Err("INVALID_PLAN: exclude_paths".into());
    }
    let base = arch_capture::capture_with_excludes(root, &excludes)?;
    let (mut actions, excluded) = forecast::selection(
        &report,
        &base,
        rank,
        opts.get("--action").map(String::as_str),
        legacy,
    )?;
    if !full {
        actions.truncate(1)
    }
    let raw = arch_capture::capture_with_excludes(candidate, &excludes)?;
    let mut changes = verify::changed_files(
        root,
        candidate,
        verify::perimeter(&excludes, &[root, candidate]),
    )?;
    changes.extend(verify::delta(&base, &raw));
    let mut v = forecast::reconcile(&base, &raw, &actions, legacy, excluded, &changes)?;
    if !legacy
        && let Some(checks) = profile_checks(
            &v,
            [(root, &base), (candidate, &raw)],
            &actions,
            excluded,
            &changes,
        )?
    {
        let evidence = &mut v["coverage_evidence"];
        evidence["neutral_blockers"] = evidence["blockers"].take();
        evidence["blockers"] = json!([]);
        evidence["target_os_checks"] = json!(checks);
        v["status"] = json!("observed_match");
    }
    v["decision_id"] = report["decision_id"].clone();
    v["full_plan"] = json!(full);
    if !excludes.is_empty() {
        v["exclude_paths"] = json!(excludes);
    }
    let md = summary(&v);
    if let Some(dir) = opts.get("--out").map(Path::new) {
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?
        }
        fs::create_dir(dir).map_err(|e| format!("choose a fresh output directory: {e}"))?;
        save(&dir.join("reconciliation.json"), &v)?;
        fs::write(dir.join("reconciliation.md"), &md).map_err(|e| e.to_string())?;
    }
    if opts.contains_key("--json") {
        print(&v)
    } else {
        print!("{md}")
    }
    if opts.contains_key("--fail-on-mismatch") && v["status"] != "match" {
        return Err(format!("reconciliation: {}", text(&v["status"])));
    }
    Ok(())
}
