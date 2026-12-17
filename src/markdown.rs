use arch_engine::J;
use std::fmt::Write as _;

// Paths and rule names can come from an untrusted pull request. Never accept
// raw Markdown, mentions, control sequences or HTML from repository content.
pub(crate) fn code(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
            escaped.extend(c.escape_unicode());
        } else {
            escaped.push(c)
        }
    }
    format!(
        "<code>{}</code>",
        escaped
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('@', "&#64;")
            .replace('|', "&#124;")
            .replace('`', "&#96;")
    )
}

fn minutes(v: &J) -> String {
    let Some(n) = v.as_i64() else {
        return "hors plage, voir la fraction JSON".to_owned();
    };
    let whole = n.unsigned_abs() / 1000;
    let fraction = n.unsigned_abs() % 1000;
    let value = format!("{whole},{fraction:03}");
    format!(
        "{}{} min",
        if n < 0 { "−" } else { "" },
        value.trim_end_matches('0').trim_end_matches(',')
    )
}

fn reasons(items: &J) -> String {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|v| code(v.as_str().unwrap()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn recommendations(report: &J) -> String {
    let search = &report["search"];
    let r = &report["recommendations"];
    let keep = &r["keep"];
    let mut out = String::from("# ArchTuner · Quel changement examiner ?\n\n");
    writeln!(
        out,
        "**{}** · {}\n",
        code(search["decision"].as_str().unwrap()),
        search["reason"].as_str().unwrap()
    )
    .unwrap();
    writeln!(
        out,
        "Horizon de {} jours · Seuil de gain de {} min · {} états évalués sur {} · {}\n",
        r["horizon_days"],
        r["minimum_gain_min"],
        search["evaluated"],
        r["limit"],
        code(r["stop"].as_str().unwrap())
    )
    .unwrap();
    if r["omitted_extractions"] != 0 {
        writeln!(out,"Le plafond du catalogue écarte {} extractions. Le résultat ne couvre que les actions retenues.\n",r["omitted_extractions"]).unwrap();
    }
    let state = if keep["selected"] == true {
        "choix retenu"
    } else if keep["admissible"] == true {
        "admissible"
    } else {
        "admissibilité non établie"
    };
    writeln!(out,"**Conserver l’existant** · {state} · {} modules en cycle · Gain net de référence de 0 min.\n",keep["cycle_modules"]).unwrap();
    if keep["admissible"] != true {
        writeln!(
            out,
            "Contraintes en cause · {}\n",
            reasons(&keep["blockers"])
        )
        .unwrap();
    }
    for (i, o) in r["options"].as_array().unwrap().iter().enumerate() {
        let label = if o["selected"] == true {
            "Plan retenu par le calcul"
        } else {
            "Alternative à examiner"
        };
        writeln!(out, "## {} · {label}\n", i + 1).unwrap();
        for (a, step) in o["actions"]
            .as_array()
            .unwrap()
            .iter()
            .zip(o["steps"].as_array().unwrap())
        {
            writeln!(
                out,
                "- {} · {} — {}",
                code(a["kind"].as_str().unwrap()),
                code(a["subject"].as_str().unwrap()),
                step["rationale"].as_str().unwrap()
            )
            .unwrap();
            for loc in step["locations"].as_array().unwrap().iter().take(6) {
                writeln!(
                    out,
                    "  - {} → {}",
                    code(&format!(
                        "{}:{}",
                        loc["file"].as_str().unwrap(),
                        loc["line"]
                    )),
                    code(loc["to"].as_str().unwrap())
                )
                .unwrap();
            }
        }
        out.push_str("\n| Périmètre | Migration maximale | Risque | Gain net estimé | Modules en cycle |\n|---|---:|---:|---:|---:|\n");
        for (key, name) in [("plan", "Plan complet"), ("first_step", "Première étape")] {
            let e = &o[key];
            writeln!(
                out,
                "| {name} | {} min | {} min | **{}** | {} |",
                e["migration_max_min"],
                e["risk_min"],
                minutes(&e["net_milli_min"]),
                e["cycle_modules"]
            )
            .unwrap();
        }
        if o["plan"]["meets_threshold"] == true {
            writeln!(out,"\nUn surcoût de {} min dans chaque scénario suffirait à faire échouer le critère de gain du plan.",o["plan"]["extra_cost_to_miss_min"]).unwrap();
        } else {
            out.push_str("\nLe gain du plan ne satisfait pas le seuil requis.\n");
        }
        if !o["blockers"].as_array().unwrap().is_empty() {
            writeln!(out, "\nExécution bloquée · {}", reasons(&o["blockers"])).unwrap();
        }
        out.push('\n');
    }
    out.push_str("Ces estimations dépendent des scénarios et des liens observés. Le gain net intègre la migration, le risque et les paramètres de prudence. Le temps réellement économisé reste à mesurer. Les hypothèses et les fichiers concernés figurent dans `decision.json`.\n");
    out
}
