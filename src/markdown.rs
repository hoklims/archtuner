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

fn projection(out: &mut String, p: &J) {
    match p["mode"].as_str() {
        Some("port")=>{
            writeln!(out,"  - Hypothèse · déplacer {} et son implémentation dans le nouveau module. Clients dont les appels suivraient ce déplacement · {}.",code(p["symbol"].as_str().unwrap_or("?")),reasons(&p["method_clients"])).unwrap();
        }
        Some("graph_only") => out.push_str("  - Hypothèse structurelle. Vérifier les dépendances des symboles avant le déplacement.\n"),
        Some("direct") => {
            let elements = p["elements"].as_array().unwrap();
            writeln!(out, "  - À importer directement · {}.", sources(elements)).unwrap();
            let hidden = p["count"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(elements.len() as u64);
            if hidden > 0 {
                writeln!(out, "  - Autres éléments dans le même cas · {hidden}.").unwrap();
            }
        }
        Some("reviewed_catalog") => out.push_str("  - Liens déclarés dans le catalogue revu.\n"),
        Some("declarations" | "parameterized")=>{
            writeln!(out,"  - Types à extraire · {}. Les implémentations restent dans le module initial.",reasons(&p["moved"])).unwrap();
            if let Some(name)=p["parameter"].as_str() {
                writeln!(out,"  - Hypothèse à vérifier · remplacer {} par un paramètre générique et conserver un alias concret dans le module initial.",code(name)).unwrap();
            }
            for (k,name) in [("carried","Dépendances du nouveau module"),("removed_from_provider","Dépendances retirées du module initial"),("method_clients","Clients qui appellent encore des méthodes du module initial")]{
                if p[k].as_array().is_some_and(|v|!v.is_empty()) {
                    writeln!(out,"  - {name} · {}",reasons(&p[k])).unwrap();
                }
            }
        }
        _=>()
    }
}

/// Names from the code. A plain one needs no escaping, and `__name__` must not
/// turn bold.
fn names(items: &[J]) -> String {
    let show = |v: &J| {
        let name = v.as_str().unwrap_or("?");
        if name
            .chars()
            .all(|c| c.is_alphanumeric() || "_$:#".contains(c))
        {
            format!("`{name}`")
        } else {
            code(name)
        }
    };
    items.iter().map(show).collect::<Vec<_>>().join(", ")
}

/// Each element with the path to import it from.
fn sources(elements: &[J]) -> String {
    let show = |e: &J| {
        let (name, source) = (names(&[e["name"].clone()]), names(&[e["source"].clone()]));
        format!("{name} depuis {source}")
    };
    elements.iter().map(show).collect::<Vec<_>>().join(", ")
}

/// The names behind the links to cut, and what is known of their move.
fn crossing(out: &mut String, links: &[J]) {
    let (known, unknown): (Vec<_>, Vec<_>) = links.iter().partition(|l| l["known"] == true);
    for link in known.iter().take(6) {
        let elements = link["elements"].as_array().unwrap();
        let with = |status: &'static str| elements.iter().filter(move |e| e["status"] == status);
        let list =
            |status: &'static str| with(status).map(|e| e["name"].clone()).collect::<Vec<_>>();
        let file = code(link["file"].as_str().unwrap_or("?"));
        if !elements.is_empty() {
            let all: Vec<_> = elements.iter().map(|e| e["name"].clone()).collect();
            let all = names(&all);
            writeln!(
                out,
                "  - Éléments de {file} qui passent par ce lien · {all}."
            )
            .unwrap();
        }
        for e in with("may_loop") {
            let (name, causes) = (names(&[e["name"].clone()]), reasons(&e["through"]));
            writeln!(out, "  - **Risque de recréer une boucle** si {name} est déplacé · il dépend de {causes}. Prévoir une autre solution.").unwrap();
        }
        let outside: Vec<_> = with("external").cloned().collect();
        if !outside.is_empty() {
            writeln!(
                out,
                "  - Viennent de l’extérieur du projet, à importer directement · {}.",
                sources(&outside)
            )
            .unwrap();
        }
        let doubtful = list("unknown");
        if !doubtful.is_empty() {
            writeln!(out, "  - Impossible de savoir si le déplacement recréerait une boucle · {}. À vérifier dans le code.", names(&doubtful)).unwrap();
        }
        let mut alone = Vec::new();
        for e in with("no_loop_found") {
            let Some(helpers) = e["with"].as_array() else {
                alone.push(e["name"].clone());
                continue;
            };
            let more = e["with_count"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(helpers.len() as u64);
            let more = if more > 0 {
                format!(" et {more} autres déclarations du même fichier")
            } else {
                String::new()
            };
            let (name, helpers) = (names(&[e["name"].clone()]), names(helpers));
            writeln!(
                out,
                "  - Aucune boucle repérée si {name} est déplacé avec {helpers}{more}."
            )
            .unwrap();
        }
        if !alone.is_empty() {
            let alone = names(&alone);
            writeln!(
                out,
                "  - Aucune boucle repérée en cas de déplacement · {alone}."
            )
            .unwrap();
        }
        let types = list("type_only");
        if !types.is_empty() {
            let types = names(&types);
            writeln!(out, "  - Types sans effet sur la boucle · {types}.").unwrap();
        }
        let hidden = link["count"]
            .as_u64()
            .unwrap_or(0)
            .saturating_sub(elements.len() as u64);
        if hidden > 0 {
            writeln!(
                out,
                "  - Éléments de {file} non détaillés ici · {hidden}. À vérifier dans le code."
            )
            .unwrap();
        }
        if link["unnamed"] != 0 {
            writeln!(out, "  - Usages de {file} dont l’élément n’est pas connu · {}. À vérifier dans le code.", link["unnamed"]).unwrap();
        }
    }
    if known.len() > 6 {
        writeln!(
            out,
            "  - Autres liens à couper · {}. Leur détail figure dans `decision.json`.",
            known.len() - 6
        )
        .unwrap();
    }
    if !unknown.is_empty() {
        writeln!(out, "  - Liens à couper dont les éléments ne sont pas connus · {}. Chercher dans le code ce qui passe par ces liens et ce qui recréerait une boucle.", unknown.len()).unwrap();
    }
}

/// What an option changes, without any time.
fn effects(out: &mut String, o: &J, before: &J) {
    out.push_str(
        "\n| Périmètre | Fichiers concernés (minimum) | Modules en cycle |\n|---|---:|---:|\n",
    );
    let actions = o["actions"].as_array().unwrap();
    for (key, name, n) in [
        ("plan", "Plan complet", actions.len()),
        ("first_step", "Première étape", 1),
    ] {
        let files = actions[..n]
            .iter()
            .flat_map(|a| a["files"].as_array().unwrap())
            .filter_map(J::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        writeln!(
            out,
            "| {name} | {} | {before} → {} |",
            files.len(),
            o[key]["cycle_modules"]
        )
        .unwrap();
    }
}

fn economics(out: &mut String, o: &J) {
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
    // Nobody stated how often this project changes: show no time.
    let assumed = r["default_forecast"] == true;
    if assumed {
        out.push_str("Le choix et l’ordre des options reposent sur des hypothèses par défaut, qui ne viennent pas de ce projet. Aucun temps n’est donc affiché. Pour estimer des gains, indiquer la fréquence des changements et leur coût dans un fichier passé avec `--forecast`, sous un nouveau `forecast_id`.\n\n");
    } else {
        write!(
            out,
            "Horizon de {} jours · Seuil de gain de {} min · ",
            r["horizon_days"], r["minimum_gain_min"]
        )
        .unwrap();
    }
    writeln!(
        out,
        "{} états évalués sur {} · {}\n",
        search["evaluated"],
        r["limit"],
        code(r["stop"].as_str().unwrap())
    )
    .unwrap();
    if r["omitted_extractions"] != 0 {
        writeln!(out,"Le plafond du catalogue écarte {} extractions. Le résultat ne couvre que les actions retenues.\n",r["omitted_extractions"]).unwrap();
    }
    // Reports stored by an earlier version lack these counters.
    let count = |key: &str| r[key].as_u64().unwrap_or(0);
    if count("omitted_links") > 0 {
        writeln!(out,"Le projet dépasse la taille du catalogue · {} liens en boucle n’ont pas été examinés.{}\n",count("omitted_links"),if r["omitted_unranked"]==true {" Le graphe est trop grand pour les classer tous par utilité."} else {" Ceux dont le retrait libère le plus de modules passent en premier."}).unwrap();
    }
    if count("generated_targets") > 0 {
        writeln!(
            out,
            "Fichiers produits automatiquement, écartés des propositions · {}.\n",
            count("generated_targets")
        )
        .unwrap();
    }
    if count("oversized_merges") > 0 {
        writeln!(
            out,
            "Écartés, car le module obtenu dépasserait {} lignes · {} regroupement(s).\n",
            crate::plan::MAX_MERGED_LINES,
            count("oversized_merges")
        )
        .unwrap();
    }
    if r["stop"] == "NODE_LIMIT" {
        out.push_str("La recherche s’est arrêtée à sa limite. D’autres changements ou combinaisons n’ont pas été évalués.\n\n");
    }
    let state = if keep["selected"] == true {
        "choix retenu"
    } else if keep["admissible"] == true {
        "admissible"
    } else {
        "admissibilité non établie"
    };
    writeln!(
        out,
        "**Conserver l’existant** · {state} · {} modules en cycle{}.\n",
        keep["cycle_modules"],
        if assumed {
            ""
        } else {
            " · Gain net de référence de 0 min"
        }
    )
    .unwrap();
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
            projection(&mut out, &step["projection"]);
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
            // Reports stored by an earlier version lack this field.
            if let Some(links) = step["crossing"].as_array() {
                crossing(&mut out, links);
            }
        }
        if assumed {
            effects(&mut out, o, &keep["cycle_modules"]);
        } else {
            economics(&mut out, o);
        }
        if !o["blockers"].as_array().unwrap().is_empty() {
            writeln!(out, "\nExécution bloquée · {}", reasons(&o["blockers"])).unwrap();
        }
        out.push('\n');
    }
    if let Some(excluded) = r["excluded"].as_array().filter(|v| !v.is_empty()) {
        writeln!(
            out,
            "## Extractions écartées avant la recherche ({})\n",
            excluded.len()
        )
        .unwrap();
        for item in excluded.iter().take(12) {
            let reason = match item["reason"].as_str() {
                Some("would_expand_cycle") => "Le nombre de modules en cycle augmenterait.",
                Some("port_cycle_remains") => {
                    "Le port laisserait les deux modules dans un même cycle."
                }
                Some("method_dependencies_remain") => {
                    "Les appels de méthode conservent des liens avec le module initial et le nombre de modules en cycle ne baisse pas."
                }
                Some("shared_module_still_cyclic") => "Le module extrait resterait dans un cycle.",
                Some("unresolved_declarations") => {
                    "Les déclarations à déplacer ou leurs dépendances restent incertaines."
                }
                _ => "La transformation ne peut pas être appliquée au graphe.",
            };
            writeln!(
                out,
                "- {} · {reason}",
                code(item["subject"].as_str().unwrap())
            )
            .unwrap();
            if let Some(n) = item["cycle_modules"].as_u64() {
                writeln!(
                    out,
                    "  - Modules en cycle · {} → {n}. Identifiant pour `reconcile --action` · {}",
                    keep["cycle_modules"],
                    code(item["id"].as_str().unwrap())
                )
                .unwrap();
                projection(&mut out, &item["projection"]);
            }
        }
        out.push('\n');
    }
    if assumed {
        out.push_str("Le nombre de fichiers est un minimum · un fichier qui déclare ou réexporte un module peut s’y ajouter. Les hypothèses et les fichiers connus figurent dans `decision.json`.\n");
        return out;
    }
    out.push_str("Ces estimations dépendent des scénarios et des liens observés. Le gain net intègre la migration, le risque et les paramètres de prudence. Le temps réellement économisé reste à mesurer. Les hypothèses et les fichiers concernés figurent dans `decision.json`.\n");
    out
}
