//! Read two immutable trees or saved captures in a common coordinate system.
use crate::{
    cli::{Args, note_unused},
    git_input::{self, Change, Materialized},
    pull, quickstart,
};
use arch_capture::{CaptureCache, portable};
use arch_engine::{J, R, hash, now, read};
use serde_json::json;
use std::{
    collections::BTreeMap as Map,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Scan {
    pub(super) graph: J,
    pub(super) summary: J,
    pub(super) coverage: J,
    pub(super) files: Map<String, String>,
    pub(super) commit: Option<String>,
    /// These files are not in any commit yet.
    pub(super) worktree: bool,
}

impl Scan {
    /// `excludes` imposes the perimeter of the other side. The paths of a policy in
    /// `args` start at `start`.
    #[allow(clippy::too_many_arguments)]
    fn revision(
        cache: &mut CaptureCache,
        materialized: &Materialized,
        sha: Option<String>,
        folder: &str,
        args: &Args,
        time: u64,
        excludes: Option<&[String]>,
        start: &str,
    ) -> R<Self> {
        let root = materialized
            .dir
            .path()
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let mut flags = Args(args.0.clone());
        flags.0.insert(
            "--root".into(),
            root.to_str().ok_or("non-UTF8 temporary path")?.to_owned(),
        );
        quickstart::settings(&root, false, &mut flags)?;
        // The policy that the folder keeps names its own files.
        let given = flags.0.contains_key("--policy");
        let start = spelled(&root, if given { start } else { folder });
        quickstart::settings(&root.join(folder), false, &mut flags)?;
        let (mut raw, mut summary) =
            quickstart::capture(cache, &flags, 100, time, excludes, &start).map_err(|e| {
                format!("{}: {e}", sha.as_ref().map_or("working tree", |s| &s[..12]))
            })?;
        if excludes.is_none() {
            note_unused(&flags.options()?.config()?, &raw);
        }
        if materialized.skipped_symlinks > 0 {
            if let Some(limits) = raw["coverage"]["limitations"].as_array_mut() {
                if !limits.iter().any(|v| v == "skipped_non_source_symlinks") {
                    limits.push(json!("skipped_non_source_symlinks"));
                }
            } else {
                raw["coverage"]["limitations"] = json!(["skipped_non_source_symlinks"]);
            }
            if let Some(obj) = summary.as_object_mut() {
                obj.remove("scan_id");
            }
            summary["scan_id"] = json!(quickstart::scan_id(
                &raw["graph"],
                &raw["coverage"],
                &summary
            ));
        }
        Ok(Self {
            graph: raw["graph"].take(),
            summary,
            coverage: raw["coverage"].take(),
            files: serde_json::from_value(raw["files"].take()).map_err(|e| e.to_string())?,
            worktree: sha.is_none(),
            commit: sha,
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
            worktree: false,
        })
    }

    /// Exclusions this scan followed.
    pub(super) fn excludes(&self) -> Vec<String> {
        serde_json::from_value(self.summary["exclude_paths"].clone()).unwrap_or_default()
    }

    pub(super) fn metadata(&self) -> J {
        let s = &self.summary;
        json!({"commit":self.commit,"worktree":self.worktree,"scan_id":s["scan_id"],"engine":s["engine"],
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

pub(super) struct Pair {
    pub(super) base: Scan,
    pub(super) head: Scan,
    pub(super) files: Vec<Change>,
    pub(super) pull: J,
    /// Settings of the folder that are not used.
    pub(super) unused: Option<String>,
    /// Where Git would show no change of the settings.
    pub(super) unrecorded: Vec<PathBuf>,
}

/// A folder as this version writes it. The disk can ignore the case.
fn spelled(top: &Path, folder: &str) -> String {
    let real = top.join(folder).canonicalize().ok();
    let real = real.as_ref().and_then(|p| p.strip_prefix(top).ok());
    let names = real.into_iter().flat_map(Path::components);
    let names: Option<Vec<_>> = names.map(|name| name.as_os_str().to_str()).collect();
    match names {
        Some(names) if !names.is_empty() => names.join("/") + "/",
        _ => folder.to_owned(),
    }
}

/// Add the settings on the disk that neither version records, because Git ignores
/// them. They apply to both. When a version records some, each one reads its own.
/// Those at the top of the repository come before those of the folder.
///
/// Also give the places where Git would show no change of the settings, and the
/// folder where the paths of the policy start.
fn unrecorded(
    folders: [(&Path, &str); 2],
    versions: [&Materialized; 2],
    args: &Args,
) -> R<(Args, Vec<PathBuf>, String)> {
    let keys = ["--policy", "--forecast", "--catalog"].into_iter();
    let mut open: Vec<_> = keys.zip(git_input::SETTINGS).collect();
    open.retain(|(key, _)| !args.0.contains_key(*key));
    let mut all = Args(args.0.clone());
    let mut places = Vec::new();
    let mut start = "";
    for (place, folder) in folders {
        let mut here = Args(args.0.clone());
        quickstart::settings(place, false, &mut here)?;
        open.retain(|(key, path)| {
            let recorded = |v: &&Materialized| v.dir.path().join(folder).join(path).is_file();
            if versions.iter().any(recorded) {
                return false;
            }
            places.push(place.join(path));
            let found = here.0.remove(*key);
            if found.is_some() && *key == "--policy" {
                start = folder;
            }
            found.map(|v| all.0.insert((*key).into(), v)).is_none()
        });
    }
    Ok((all, places, start.to_owned()))
}

/// The folder of `--root` when its settings give way to others at the top.
fn set_aside(top: &Path, folder: &str) -> Option<String> {
    let differs = |path: &str| {
        let [own, first] = [folder, ""].map(|f| fs::read(top.join(f).join(path)).ok());
        own.is_some() && first.is_some() && own != first
    };
    let any = !folder.is_empty() && git_input::SETTINGS.into_iter().any(differs);
    any.then(|| format!("{folder}.archtuner"))
}

pub(super) fn inputs(cmd: &str, args: &Args, number: Option<&str>) -> R<Pair> {
    if args.0.contains_key("--before") || args.0.contains_key("--after") {
        let base = Scan::saved(Path::new(args.req("--before")?))?;
        let head = Scan::saved(Path::new(args.req("--after")?))?;
        return Ok(Pair {
            files: changes(&base, &head),
            base,
            head,
            pull: J::Null,
            unused: None,
            unrecorded: Vec::new(),
        });
    }
    let root = Path::new(args.get("--root", "."))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let remote;
    let mut copy = None;
    let settings;
    let mut args = args;
    let worktree = args.0.contains_key("--worktree");
    let (repo, base, head, pull) = if let Some(n) = number {
        remote = pull::load(&root, n, args.0.get("--repo").map(String::as_str))?;
        (
            remote.objects.as_ref().map_or(root.as_path(), |t| t.path()),
            remote.base,
            Some(remote.head),
            remote.info,
        )
    } else {
        // Without a base, the working tree is compared with the last commit.
        let base = if worktree && cmd == "diff" {
            args.get("--base", "HEAD")
        } else {
            args.req("--base")?
        };
        let target = git_input::resolve(&root, base)?;
        let (repo, commit, head) = if worktree {
            copy = Some(git_input::worktree(&root)?);
            let copy = copy.as_ref().unwrap();
            (copy.repo.path(), copy.head.clone(), None)
        } else {
            let head = git_input::resolve(&root, args.get("--head", "HEAD"))?;
            (root.as_path(), head.clone(), Some(head))
        };
        if cmd == "pr" {
            let base = git_input::merge_base(&root, &target, &commit)?;
            (repo, base, head, json!({"target":target}))
        } else {
            (repo, target, head, J::Null)
        }
    };
    // A PR of another repository has nothing to do with this folder.
    let folder = match number {
        Some(_) => String::new(),
        None => git_input::folder(&root)?,
    };
    let mut files = git_input::changes(repo, &base, head.as_deref())?;
    let before = git_input::materialize(repo, Some(&base), &folder)?;
    let after = git_input::materialize(repo, head.as_deref(), &folder)?;
    let mut unused = None;
    let mut outside = Vec::new();
    let mut start = String::new();
    if let Some(copy) = &copy {
        let folders = [(copy.top.as_path(), ""), (root.as_path(), folder.as_str())];
        (settings, outside, start) = unrecorded(folders, [&before, &after], args)?;
        for (_, path) in settings.0.iter().filter(|(k, _)| !args.0.contains_key(*k)) {
            eprintln!("note: Git does not record {path}, which applies to both versions");
        }
        args = &settings;
        unused = set_aside(&copy.top, &folder);
        if let Some(path) = &unused {
            eprintln!("note: {path} is not used, the settings at the top of the repository are");
        }
    }
    let time = now();
    // The head decides what is excluded. Reading the base with other limits
    // would turn an excluded area into added or removed modules.
    let mut cache = CaptureCache::default();
    let head = Scan::revision(&mut cache, &after, head, &folder, args, time, None, &start)?;
    let excludes = head.excludes();
    let base = match Scan::revision(
        &mut cache,
        &before,
        Some(base.clone()),
        &folder,
        args,
        time,
        Some(&excludes),
        &start,
    ) {
        // Everything the base had is excluded now. Its own limits make a report
        // possible, and the comparison says that the two sides differ.
        Err(e) if !excludes.is_empty() && e.contains("PORTABLE_NO_SUPPORTED_SOURCE") => {
            let base = Some(base);
            Scan::revision(&mut cache, &before, base, &folder, args, time, None, &start)?
        }
        other => other?,
    };
    let same = base.excludes() == excludes;
    let out = |path: &String| same && portable::path_excluded(path, &excludes);
    let local = head.summary["profile"] == "portable-static-v1";
    files.retain(|(_, _, new)| local || !git_input::ignored(new));
    files.retain(|(_, old, new)| !out(new) || old.as_ref().is_some_and(|old| !out(old)));
    Ok(Pair {
        base,
        head,
        files,
        pull,
        unused,
        unrecorded: outside,
    })
}
