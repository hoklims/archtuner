//! Shared CLI values, state location and output. Command handlers depend on these helpers.
use arch_engine::{J, R, hash, model::Config, save, service::Options};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

fn state_dir(root: &Path) -> PathBuf {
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

pub(crate) struct Args(pub(crate) BTreeMap<String, String>);
impl Args {
    pub(crate) fn parse(it: impl Iterator<Item = String>) -> R<Self> {
        let mut i = it.peekable();
        let mut opts = BTreeMap::new();
        while let Some(k) = i.next() {
            if !matches!(
                k.as_str(),
                "--root"
                    | "--state"
                    | "--policy"
                    | "--forecast"
                    | "--catalog"
                    | "--actor"
                    | "--candidate"
                    | "--runner"
                    | "--mode"
                    | "--max-nodes"
                    | "--interval"
                    | "--out"
                    | "--snapshot"
                    | "--plan"
                    | "--decision"
                    | "--job"
                    | "--after"
                    | "--input"
                    | "--graph"
                    | "--target"
                    | "--stdio"
                    | "--once"
                    | "--json"
                    | "--portable"
                    | "--strict"
                    | "--max-drift"
                    | "--client"
                    | "--source"
                    | "--intent"
            ) {
                return Err(format!("unknown option {k}"));
            }
            let v = if matches!(
                k.as_str(),
                "--stdio" | "--once" | "--json" | "--portable" | "--strict"
            ) {
                String::from("yes")
            } else {
                i.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("value required for {k}"))?
            };
            if opts.insert(k.clone(), v).is_some() {
                return Err(format!("duplicate option {k}"));
            }
        }
        Ok(Self(opts))
    }
    pub(crate) fn get<'a>(&'a self, k: &str, d: &'a str) -> &'a str {
        self.0.get(k).map(String::as_str).unwrap_or(d)
    }
    pub(crate) fn req(&self, k: &str) -> R<&str> {
        self.0
            .get(k)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {k}"))
    }
    pub(crate) fn path(&self, k: &str) -> Option<PathBuf> {
        self.0.get(k).map(PathBuf::from)
    }
    pub(crate) fn num(&self, k: &str, d: usize) -> R<usize> {
        self.get(k, &d.to_string())
            .parse()
            .map_err(|_| format!("invalid {k}"))
    }
    pub(crate) fn options(&self) -> R<Options> {
        let root = PathBuf::from(self.get("--root", "."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let state = self.path("--state").unwrap_or_else(|| state_dir(&root));
        Ok(Options {
            root,
            state,
            candidate: self.path("--candidate"),
            actor: self.get("--actor", "local").into(),
            runner: self.get("--runner", "off").into(),
            policy: self.path("--policy"),
            forecast: self.path("--forecast"),
            catalog: self.path("--catalog"),
        })
    }
}
pub(crate) const RUST_NOTE: &str =
    "note: exclude_paths has no effect here, the Rust profile does not use it";
/// Exclusions the capture did not follow are announced, never dropped silently, and so
/// are the Rust projects that it could only read in part.
pub(crate) fn note_unused(cfg: &Config, raw: &J) {
    if !cfg.p.exclude_paths.is_empty() && cfg.applied_excludes(raw).is_empty() {
        eprintln!("{RUST_NOTE}");
    }
    let unread = raw["coverage"]["rust"]["unread"].as_array();
    for project in unread.into_iter().flatten() {
        let text = |key: &str| project[key].as_str().unwrap_or_default().escape_debug();
        eprintln!(
            "note: many Rust links are missing in {}, as its Cargo.toml cannot be followed: {}",
            text("folder"),
            text("reason")
        );
    }
}
pub(crate) fn print(v: &J) {
    println!("{}", serde_json::to_string_pretty(v).unwrap())
}
pub(crate) fn output(args: &Args, raw: &J, report: Option<&J>) -> R<()> {
    let Some(out) = args.path("--out") else {
        return Ok(());
    };
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let graph = &raw["graph"];
    save(&out.join("module-graph.json"), graph)?;
    if !raw["coverage"].is_null() {
        save(&out.join("coverage.json"), &raw["coverage"])?;
    }
    let target = report.map(|r| &r["target_graph"]).filter(|v| v.is_object());
    if let Some(r) = report {
        save(&out.join("decision.json"), r)?;
        if r["recommendations"].is_object() {
            fs::write(
                out.join("recommendations.md"),
                crate::markdown::recommendations(r),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let (ir, html) = if let Some(t) = target {
        save(&out.join("target-graph.json"), t)?;
        let (base, target, html) = arch_visual::render_pair(graph, t)?;
        save(&out.join("target.architecture.json"), &target)?;
        (base, html)
    } else {
        arch_visual::render(graph, None)?
    };
    save(&out.join("observed.architecture.json"), &ir)?;
    fs::write(out.join("architecture.html"), html).map_err(|e| e.to_string())?;
    Ok(())
}
