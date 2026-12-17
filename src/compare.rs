//! Read-only comparisons of two immutable Git trees or two saved scans.
mod delta;
mod report;

use super::{
    Args,
    git_input::{self, Change},
    print, pull, quickstart,
};
use arch_engine::{J, R, hash, now, read, save};
use serde_json::json;
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    fs,
    path::Path,
};

struct Scan {
    graph: J,
    summary: J,
    coverage: J,
    files: Map<String, String>,
    commit: Option<String>,
}

impl Scan {
    fn revision(repo: &Path, sha: String, args: &Args, time: u64) -> R<Self> {
        let dir = git_input::materialize(repo, &sha)?;
        let root = dir.path().canonicalize().map_err(|e| e.to_string())?;
        let mut flags = Args(args.0.clone());
        flags.0.insert(
            "--root".into(),
            root.to_str().ok_or("non-UTF8 temporary path")?.to_owned(),
        );
        quickstart::settings(&root, false, &mut flags)?;
        let (mut raw, summary) =
            quickstart::capture(&flags, 100, time).map_err(|e| format!("{}: {e}", &sha[..12]))?;
        Ok(Self {
            graph: raw["graph"].take(),
            summary,
            coverage: raw["coverage"].take(),
            files: serde_json::from_value(raw["files"].take()).map_err(|e| e.to_string())?,
            commit: Some(sha),
        })
    }

    fn saved(dir: &Path) -> R<Self> {
        let mut summary: J = read(&dir.join("summary.json"))?;
        let id = summary
            .as_object_mut()
            .and_then(|o| o.remove("scan_id"))
            .ok_or(
                "missing scan_id: regenerate both scan directories with ArchTuner 0.4 or newer",
            )?;
        let graph: J = read(&dir.join("module-graph.json"))?;
        let coverage: J = read(&dir.join("coverage.json"))?;
        let files: J = read(&dir.join("file-digests.json"))?;
        if id != quickstart::scan_id(&graph, &coverage, &summary)
            || summary["source_id"] != hash("src", &files)
            || summary["profile"] != coverage["profile"]
            || summary["imports_complete"] != coverage["imports_complete"]
        {
            return Err(
                "inconsistent scan: summary, graph, coverage or file digests differ".into(),
            );
        }
        summary["scan_id"] = id;
        Ok(Self {
            graph,
            summary,
            coverage,
            files: serde_json::from_value(files).map_err(|e| e.to_string())?,
            commit: None,
        })
    }

    fn metadata(&self) -> J {
        let s = &self.summary;
        json!({"commit":self.commit,"scan_id":s["scan_id"],"engine":s["engine"],
            "profile":s["profile"],"source_id":s["source_id"],"settings":s["settings"],
            "modules":s["modules"],"edges":s["edges"],"cycle_modules":s["cycle_modules"],
            "unresolved_imports":s["unresolved_imports"],"imports_complete":s["imports_complete"],
            "limitations":self.coverage["limitations"],"score":s["score"]})
    }
}

// Saved scans lack Git rename data. Infer only unambiguous exact-content moves.
fn changes(a: &Scan, b: &Scan) -> Vec<Change> {
    let mut files = Vec::new();
    let mut deleted = Map::<&str, Vec<&String>>::new();
    let mut added = Map::<&str, Vec<&String>>::new();
    for (path, digest) in &a.files {
        match b.files.get(path) {
            None => deleted.entry(digest).or_default().push(path),
            Some(d) if d != digest => files.push(("M".into(), None, path.clone())),
            _ => {}
        }
    }
    for (path, digest) in &b.files {
        if !a.files.contains_key(path) {
            added.entry(digest).or_default().push(path)
        }
    }
    for (digest, old) in deleted {
        if old.len() == 1 && added.get(digest).is_some_and(|v| v.len() == 1) {
            files.push((
                "R".into(),
                Some(old[0].clone()),
                added.remove(digest).unwrap()[0].clone(),
            ));
        } else {
            files.extend(old.into_iter().map(|p| ("D".into(), None, p.clone())));
        }
    }
    files.extend(
        added
            .into_values()
            .flatten()
            .map(|p| ("A".into(), None, p.clone())),
    );
    files.sort_by(|l, r| l.2.cmp(&r.2));
    files
}

struct Pair {
    base: Scan,
    head: Scan,
    files: Vec<Change>,
    pull: J,
}

fn parse(cmd: &str, input: Vec<String>) -> R<(Args, Option<String>)> {
    let mut flags = Map::new();
    let mut it = input.into_iter();
    let mut values = Vec::new();
    while let Some(k) = it.next() {
        let value = match k.as_str() {
            "--markdown" | "--json" | "--portable" | "--fail-on-regression" => "yes".to_owned(),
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
        if flags.contains_key("--base") || flags.contains_key("--head") {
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
    }
    Ok((Args(flags), None))
}

fn inputs(cmd: &str, args: &Args, number: Option<&str>) -> R<Pair> {
    if args.0.contains_key("--before") || args.0.contains_key("--after") {
        let base = Scan::saved(Path::new(args.req("--before")?))?;
        let head = Scan::saved(Path::new(args.req("--after")?))?;
        return Ok(Pair {
            files: changes(&base, &head),
            base,
            head,
            pull: J::Null,
        });
    }
    let root = Path::new(args.get("--root", "."))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let remote;
    let (repo, base, head, pull) = if let Some(n) = number {
        remote = pull::load(&root, n, args.0.get("--repo").map(String::as_str))?;
        (
            remote.objects.as_ref().map_or(root.as_path(), |t| t.path()),
            remote.base,
            remote.head,
            remote.info,
        )
    } else {
        let target = git_input::resolve(&root, args.req("--base")?)?;
        let head = git_input::resolve(&root, args.get("--head", "HEAD"))?;
        if cmd == "pr" {
            let base = git_input::merge_base(&root, &target, &head)?;
            (root.as_path(), base, head, json!({"target":target}))
        } else {
            (root.as_path(), target, head, J::Null)
        }
    };
    let files = git_input::changes(repo, &base, &head)?;
    let time = now();
    Ok(Pair {
        base: Scan::revision(repo, base, args, time)?,
        head: Scan::revision(repo, head, args, time)?,
        files,
        pull,
    })
}

pub(super) fn run(cmd: &str, input: Vec<String>) -> R<()> {
    let (args, number) = parse(cmd, input)?;
    let pair = inputs(cmd, &args, number.as_deref())?;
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
