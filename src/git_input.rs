//! Read committed blobs directly. No checkout, filters, index updates or lazy fetch.
//! A working tree is first recorded in a temporary repository, never in its own.
use arch_capture::portable;
use arch_engine::R;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
use tempfile::TempDir;

const MAX_METADATA: u64 = 16 * 1024 * 1024;
const MAX_FILES: usize = 50_000;
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_INPUT: u64 = 256 * 1024 * 1024;

fn git(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    // A caller can be running in a Git hook for a completely different repo.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(repo)
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-replace-objects",
            "--no-optional-locks",
            "--no-lazy-fetch",
            "--no-pager",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn finish<T>(mut child: Child, result: R<T>, failure: &str) -> R<T> {
    drop(child.stdin.take());
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let value = result?;
    if !status.success() {
        return Err(failure.into());
    }
    Ok(value)
}

fn output(repo: &Path, args: &[&str], failure: &str) -> R<String> {
    read(git(repo).args(args), failure)
}

fn read(command: &mut Command, failure: &str) -> R<String> {
    let mut child = command.spawn().map_err(|e| format!("start git: {e}"))?;
    let mut data = String::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(MAX_METADATA + 1)
        .read_to_string(&mut data)
        .map_err(|e| format!("git requires UTF-8 paths: {e}"))
        .and_then(|n| {
            if n as u64 > MAX_METADATA {
                Err("git metadata exceeds 16 MiB".into())
            } else {
                Ok(data)
            }
        });
    finish(child, result, failure)
}

fn oid(value: &str) -> R<&str> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value)
    } else {
        Err("expected one full Git object ID".into())
    }
}

pub(crate) fn resolve(repo: &Path, rev: &str) -> R<String> {
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.contains([':', '\\'])
        || rev.contains("..")
        || rev.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("expected a single Git revision".into());
    }
    let commit = output(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
        &format!("cannot resolve commit {rev} locally. Check repository and fetched history"),
    )?;
    Ok(oid(commit.trim())?.to_owned())
}

pub(crate) fn merge_base(repo: &Path, base: &str, head: &str) -> R<String> {
    let bases = output(
        repo,
        &["merge-base", "--all", oid(base)?, oid(head)?],
        "no common ancestor available. Fetch the complete history of both branches",
    )?;
    if bases.lines().count() != 1 {
        return Err("ambiguous merge base. Choose a commit explicitly with diff".into());
    }
    Ok(oid(bases.trim())?.to_owned())
}

// Use the same portable relative path rules on Unix and Windows.
fn validate_path(path: &str) -> R<()> {
    if path.len() > 4096
        || path.split('/').count() > 97
        || path.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        || path.chars().any(char::is_control)
    {
        return Err("unsupported Git path or depth".into());
    }
    for part in path.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        let device = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"));
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.eq_ignore_ascii_case(".git")
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || device.is_some_and(|s| {
                matches!(
                    s,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        {
            return Err("unsafe or non-portable Git path".into());
        }
    }
    Ok(())
}

pub(crate) fn ignored(path: &str) -> bool {
    path.split('/').any(|p| {
        let p = p.to_ascii_lowercase();
        p.starts_with(".env")
            || p.ends_with(".env")
            || matches!(p.as_str(), "node_modules" | "target" | "vendor")
    })
}

fn input(path: &str) -> bool {
    if ignored(path) {
        return false;
    }
    SETTINGS.contains(&path)
        || (!path.split('/').any(|part| part.starts_with('.'))
            && (path.ends_with(".rs")
                || matches!(path.rsplit('/').next(), Some("Cargo.toml" | "Cargo.lock"))))
        || portable::accepts_path(path)
}

/// The rest of a path in the folder of `--root`. The case can differ between the disk
/// and Git, on a system that ignores it.
fn inside<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    let (start, rest) = path.split_at_checked(folder.len())?;
    (start.to_lowercase() == folder.to_lowercase()).then_some(rest)
}

/// Settings of the folder of `--root`.
fn settings(path: &str, folder: &str) -> bool {
    inside(path, folder).is_some_and(|path| SETTINGS.contains(&path))
}

pub(crate) const SETTINGS: [&str; 3] = [
    ".archtuner/policy.json",
    ".archtuner/forecast.json",
    ".archtuner/catalog.json",
];

/// The folder that holds the whole checkout.
pub(crate) fn top(root: &Path) -> R<PathBuf> {
    let args = ["rev-parse", "--show-toplevel"];
    let top = output(root, &args, "expected a Git checkout with files")?;
    let top = Path::new(top.trim_end_matches(['\r', '\n']));
    top.canonicalize().map_err(|e| e.to_string())
}

/// The folder of `root` in its repository, such as `packages/app/`, or nothing.
pub(crate) fn folder(root: &Path) -> R<String> {
    let failure = "expected a Git repository";
    let folder = output(root, &["rev-parse", "--show-prefix"], failure)?;
    Ok(folder.trim_end_matches(['\r', '\n']).to_owned())
}

fn reject_symlink(path: &str, folder: &str) -> bool {
    let own = |path: &str| path == ".archtuner" || path.starts_with(".archtuner/");
    own(path) || inside(path, folder).is_some_and(own) || input(path)
}

#[derive(Default)]
struct TreeEntries<'a> {
    files: Vec<(&'a str, &'a str)>,
    // JSON files read only if a selected config extends them, as path -> blob.
    configs: BTreeMap<&'a str, &'a str>,
    seen: BTreeMap<(&'a str, String), &'a str>,
    skipped_symlinks: usize,
}

impl<'a> TreeEntries<'a> {
    fn select(&mut self, id: &'a str, path: &'a str) -> R<()> {
        if self.files.len() == MAX_FILES {
            return Err("more than 50000 source files in Git revision".into());
        }
        // Check directory spelling too: Foo/a.rs and foo/b.rs would merge on Windows.
        let mut start = 0;
        for part in path.split('/') {
            let key = (&path[..start], part.to_lowercase());
            if self
                .seen
                .insert(key, part)
                .is_some_and(|other| other != part)
            {
                return Err("Git paths differ only in case".into());
            }
            start += part.len() + 1;
        }
        self.files.push((id, path));
        Ok(())
    }

    /// Select the configs extended by files already written from index `from`.
    fn select_extended(&mut self, root: &Path, from: usize) -> R<()> {
        let mut found = BTreeSet::new();
        for (_, path) in &self.files[from..] {
            // After the first pass every new file is itself a referenced config.
            if from == 0 && !portable::is_extends_root(path) {
                continue;
            }
            let file = root.join(path);
            // Capture never parses these, so their `extends` cannot matter.
            let size = fs::metadata(&file).map_err(|e| e.to_string())?.len();
            if size > portable::MAX_CONFIG_FILE as u64 {
                continue;
            }
            let data = fs::read(&file).map_err(|e| e.to_string())?;
            let Ok(text) = String::from_utf8(data) else {
                continue;
            };
            for target in portable::extends_candidates(path, &text).flatten() {
                if let Some((&known, _)) = self.configs.get_key_value(target.as_str()) {
                    found.insert(known);
                }
            }
        }
        for path in found {
            if let Some(id) = self.configs.remove(path) {
                self.select(id, path)?;
            }
        }
        Ok(())
    }
}

fn entries<'a>(tree: &'a str, folder: &str) -> R<TreeEntries<'a>> {
    let mut parsed = TreeEntries::default();
    for record in tree.split_terminator('\0') {
        let (header, path) = record.split_once('\t').ok_or("invalid Git tree")?;
        validate_path(path)?;
        let id = match header.split_once(' ') {
            Some(("100644" | "100755", rest)) => {
                // `ls-tree`, then an index without any conflict.
                let id = rest.strip_prefix("blob ").or(rest.strip_suffix(" 0"));
                oid(id.ok_or("expected Git blob")?)?
            }
            Some(("120000", _)) => {
                if reject_symlink(path, folder) {
                    return Err(format!("Git symlink not supported: {path}"));
                }
                parsed.skipped_symlinks += 1;
                continue;
            }
            Some(("160000", _)) => return Err(format!("Git submodule not supported: {path}")),
            _ => return Err("unsupported Git tree entry".into()),
        };
        if input(path) || settings(path, folder) {
            parsed.select(id, path)?;
        } else if !ignored(path) && portable::accepts_referenced_config(path) {
            parsed.configs.insert(path, id);
        }
    }
    Ok(parsed)
}

fn stream_blobs(child: &mut Child, root: &Path, files: &[(&str, &str)], total: &mut u64) -> R<()> {
    let mut writer = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    for &(id, path) in files {
        writeln!(writer, "{id}").map_err(|e| e.to_string())?;
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|e| e.to_string())?;
        let size = line
            .trim_end()
            .strip_prefix(id)
            .and_then(|s| s.strip_prefix(" blob "))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or("missing or malformed Git blob")?;
        if size > MAX_FILE || *total + size > MAX_INPUT {
            return Err(format!(
                "Git input exceeds 4 MiB per file or 256 MiB total: {path}"
            ));
        }
        *total += size;
        let dest = root.join(path);
        fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut file =
            File::create_new(&dest).map_err(|e| format!("cannot materialize {path}: {e}"))?;
        let mut end = [0];
        if io::copy(&mut reader.by_ref().take(size), &mut file).map_err(|e| e.to_string())? != size
            || reader.read_exact(&mut end).is_err()
            || end[0] != b'\n'
        {
            return Err("incomplete Git blob".into());
        }
    }
    Ok(())
}

/// The files of a checkout, as a commit of everything that Git does not ignore
/// would record them.
pub(crate) struct Worktree {
    /// A temporary repository. Its index lists the files.
    pub(crate) repo: TempDir,
    pub(crate) head: String,
    /// The folder that holds the whole checkout.
    pub(crate) top: PathBuf,
}

/// Settings that change what Git reads from the files, and what Git does without
/// them. No filter, hook or monitor.
const FILE_SETTINGS: [(&str, &str); 14] = [
    ("core.attributesfile", ""),
    ("core.autocrlf", "false"),
    ("core.checkstat", "default"),
    ("core.eol", "native"),
    ("core.excludesfile", ""),
    ("core.filemode", "true"),
    ("core.ignorecase", "false"),
    ("core.longpaths", "false"),
    ("core.precomposeunicode", "false"),
    ("core.sparsecheckout", "false"),
    ("core.sparsecheckoutcone", "true"),
    ("core.symlinks", "true"),
    ("core.trustctime", "true"),
    ("index.sparse", "false"),
];

/// Git in a temporary repository. It follows no configuration, so that it runs no
/// command of the project or of the user.
fn apart(repo: &Path) -> Command {
    let mut cmd = git(repo);
    // Nor what a caller such as a Git hook asked for its own command.
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("GIT_") && name != "GIT_EXEC_PATH" {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join("no-config"));
    cmd
}

/// Run a command that reads these paths, and give what Git says when it fails.
fn feed(command: &mut Command, paths: &[String], failure: &str) -> R<()> {
    // Not a pipe: Git can warn about more files than one holds while it still reads.
    let mut messages = tempfile::tempfile().map_err(|e| e.to_string())?;
    let copy = messages.try_clone().map_err(|e| e.to_string())?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(copy)
        .spawn()
        .map_err(|e| format!("start git: {e}"))?;
    let mut writer = child.stdin.take().unwrap();
    // When Git stops early, its own message says more than a broken pipe.
    let _ = paths.iter().try_for_each(|path| write!(writer, "{path}\0"));
    drop(writer);
    if child.wait().map_err(|e| e.to_string())?.success() {
        return Ok(());
    }
    let mut text = Vec::new();
    messages.rewind().map_err(|e| e.to_string())?;
    messages.read_to_end(&mut text).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&text);
    let line = text.lines().find(|l| !l.starts_with("warning:"));
    Err(format!("{failure}: {}", line.unwrap_or("Git stopped")))
}

/// Give new paths the case of the folders that Git knows, like `git add`.
fn known_case<'a>(paths: &mut [String], index: impl Iterator<Item = &'a str>) {
    let mut folders = BTreeMap::new();
    for path in index {
        for (at, _) in path.match_indices('/') {
            folders
                .entry(path[..at].to_lowercase())
                .or_insert(&path[..at]);
        }
    }
    for path in paths {
        let ends: Vec<_> = path.match_indices('/').map(|(at, _)| at).collect();
        let known = ends
            .into_iter()
            .rev()
            .find_map(|at| Some((at, *folders.get(&path[..at].to_lowercase())?)));
        if let Some((at, folder)) = known {
            path.replace_range(..at, folder);
        }
    }
}

/// Nothing is written in the project, not even its index or the date of an object,
/// which Git itself updates when it reads a sparse index.
pub(crate) fn worktree(root: &Path) -> R<Worktree> {
    const FAILED: &str = "cannot read the working tree";
    let io = |e: io::Error| format!("{FAILED}: {e}");
    let ask = |args: &[&str]| -> R<String> {
        let answer = output(root, args, "expected a Git checkout with files")?;
        Ok(answer.trim_end_matches(['\r', '\n']).to_owned())
    };
    let head = resolve(root, "HEAD")?;
    let top = top(root)?;
    let place = |name| ask(&["rev-parse", "--path-format=absolute", "--git-path", name]);
    // Without any of these keys, Git fails and there is nothing to copy.
    let own = ["config", "-z", "--get-regexp", "^(core|index)[.]"];
    let own = output(root, &own, FAILED).unwrap_or_default();
    let own: BTreeMap<_, _> = own
        .split_terminator('\0')
        .map(|entry| entry.split_once('\n').unwrap_or((entry, "true")))
        .collect();
    let settings = FILE_SETTINGS.iter().filter_map(|(key, default)| {
        // An empty value of the project replaces the usual file by none.
        let value = own.get(key).or(Some(default).filter(|v| !v.is_empty()))?;
        Some(["-c".to_owned(), format!("{key}={value}")])
    });
    let settings: Vec<_> = settings.flatten().collect();

    let repo = tempfile::tempdir().map_err(io)?;
    let dir = repo.path().join(".git");
    let format = ask(&["rev-parse", "--show-object-format"])?;
    let format = format!("--object-format={format}");
    let init = ["init", "--quiet", "--template=", &format];
    read(apart(repo.path()).args(init), FAILED)?;
    fs::create_dir_all(dir.join("info")).map_err(io)?;
    let index = PathBuf::from(place("index")?);
    // A split index has most of its entries in another file.
    for entry in fs::read_dir(index.parent().unwrap()).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("sharedindex.") {
            fs::copy(entry.path(), dir.join(name)).map_err(io)?;
        }
    }
    for name in [
        "index",
        "info/exclude",
        "info/attributes",
        "info/sparse-checkout",
    ] {
        let from = place(name)?;
        let Ok(meta) = fs::metadata(&from) else {
            continue;
        };
        fs::copy(&from, dir.join(name)).map_err(io)?;
        // Git compares this date with those of the files to know which ones it
        // must read again.
        let copy = File::options().write(true).open(dir.join(name));
        copy.and_then(|f| f.set_modified(meta.modified()?))
            .map_err(io)?;
    }
    let files = |args: &[&str]| {
        let mut cmd = apart(repo.path());
        cmd.current_dir(&top)
            .env("GIT_DIR", &dir)
            .env("GIT_WORK_TREE", &top)
            .args(["-c", "core.compression=0"])
            .args(&settings)
            .args(args);
        cmd
    };
    let objects = dir.join("objects/info/alternates");
    let link = place("objects")? + "\n";
    fs::write(&objects, &link).map_err(io)?;
    let list = |kind: &[&str]| read(files(&["ls-files", "-z"]).args(kind), FAILED);
    if let Some(entry) = list(&["--unmerged"])?
        .split('\0')
        .next()
        .filter(|e| !e.is_empty())
    {
        let path = entry.split('\t').next_back().unwrap_or("?");
        return Err(format!(
            "merge conflict in {path}: resolve it and stage it first"
        ));
    }
    let changed = list(&["--modified"])?;
    let new = list(&["--others", "--exclude-standard"])?;
    // Another repository inside this one ends with `/`, and Git leaves it out.
    let new = new.split_terminator('\0').map(str::to_owned);
    let mut new: Vec<_> = new.collect();
    let changed: Vec<_> = changed.split_terminator('\0').collect();
    if own.get("core.ignorecase") == Some(&"true") && !new.is_empty() {
        let gone = changed.iter().filter(|p| !top.join(p).exists());
        let gone: BTreeSet<_> = gone.collect();
        let index = list(&["--cached"])?;
        let index = index.split_terminator('\0').filter(|p| !gone.contains(p));
        known_case(&mut new, index);
    }
    let changed = changed.into_iter().map(str::to_owned);
    let changed: Vec<_> = changed.chain(new).collect();
    // Git updates the date of an object that it would write again.
    fs::remove_file(&objects).map_err(io)?;
    let mut update = files(&["update-index", "-z", "--add", "--remove", "--replace"]);
    feed(update.arg("--stdin"), &changed, FAILED)?;
    fs::write(&objects, &link).map_err(io)?;
    Ok(Worktree { repo, head, top })
}

/// The inputs of one version. Its settings are those that it records.
pub(crate) struct Materialized {
    pub(crate) dir: TempDir,
    pub(crate) skipped_symlinks: usize,
}

/// Without a commit, read the index of `repo`.
pub(crate) fn materialize(repo: &Path, sha: Option<&str>, folder: &str) -> R<Materialized> {
    let failure = "cannot list Git tree";
    let tree = match sha {
        Some(sha) => {
            let args = ["ls-tree", "-rz", "--full-tree", oid(sha)?, "--"];
            output(repo, &args, failure)?
        }
        None => read(apart(repo).args(["ls-files", "-z", "--stage"]), failure)?,
    };
    let mut parsed = entries(&tree, folder)?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let mut total = 0;
    let mut written = 0;
    // One pass for the inputs, then one per level of `extends`.
    for depth in 0..=portable::MAX_EXTENDS_DEPTH {
        let mut child = git(repo)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("start git cat-file: {e}"))?;
        let result = stream_blobs(&mut child, dir.path(), &parsed.files[written..], &mut total);
        finish(child, result, "git cat-file failed")?;
        let from = written;
        written = parsed.files.len();
        if depth < portable::MAX_EXTENDS_DEPTH {
            parsed.select_extended(dir.path(), from)?;
        }
        if parsed.files.len() == written {
            break;
        }
    }
    Ok(Materialized {
        dir,
        skipped_symlinks: parsed.skipped_symlinks,
    })
}

pub(crate) type Change = (String, Option<String>, String);

/// Without a head, compare with the index of `repo`.
pub(crate) fn changes(repo: &Path, base: &str, head: Option<&str>) -> R<Vec<Change>> {
    let mut cmd = match head {
        Some(_) => git(repo),
        None => apart(repo),
    };
    cmd.args(match head {
        Some(_) => ["diff-tree", "-r", "--no-commit-id"].as_slice(),
        None => &["diff-index", "--cached"],
    });
    cmd.args([
        "--name-status",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
        "--find-renames=50%",
        "-l500",
        oid(base)?,
    ]);
    cmd.args(head.map(oid).transpose()?).arg("--");
    let diff = read(&mut cmd, "cannot compare Git trees")?;
    let mut fields = diff.split_terminator('\0');
    let mut result = Vec::new();
    let mut entries = 0;
    while let Some(status) = fields.next() {
        let old = if status.starts_with('R') {
            let path = fields.next().ok_or("missing old Git path")?;
            validate_path(path)?;
            Some(path)
        } else {
            None
        };
        let path = fields.next().ok_or("missing Git path")?;
        validate_path(path)?;
        let mut from = old.filter(|p| !ignored(p));
        let hidden = ignored(path);
        // Two changes, as an import can lead to the new path.
        if let Some(from) = from.take_if(|_| hidden) {
            result.push(("D".to_owned(), None, from.to_owned()));
        }
        let entry = match (from, hidden) {
            (Some(from), _) => ("R", Some(from.to_owned()), path),
            // An import can still lead to this code, which is never read.
            (None, true)
                if portable::script(path) == Some(true)
                    && !path.split('/').any(|p| p == "node_modules") =>
            {
                (if status == "D" { status } else { "M" }, None, path)
            }
            (None, true) => continue,
            (None, false) if old.is_some() => ("A", None, path),
            (None, false) if matches!(status, "A" | "D" | "M") => (status, None, path),
            (None, false) if status == "T" && !reject_symlink(path, "") => continue,
            _ => return Err(format!("unsupported Git change {status}: {path}")),
        };
        if entries == MAX_FILES {
            return Err("too many changed files".into());
        }
        entries += 1;
        result.push((entry.0.to_owned(), entry.1, entry.2.to_owned()));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_tree_rejects_non_portable_paths_and_special_entries() {
        for name in [
            "..",
            "a/../b",
            "/src/a.rs",
            "D:/a.rs",
            "foo\\bar",
            "a//b",
            "LPT2.rs",
            "x/nul .rs",
            "x/.git/HEAD",
            "a\nb",
        ] {
            assert!(validate_path(name).is_err(), "{name:?}");
        }
        let id = "a".repeat(40);
        for mode in ["120000", "160000"] {
            assert!(entries(&format!("{mode} blob {id}\ta.rs\0"), "").is_err());
        }
        assert!(
            entries(
                &format!("100644 blob {id}\tSRC/x.rs\x00100644 blob {id}\tsrc/y.rs\0"),
                ""
            )
            .is_err()
        );
    }

    #[test]
    fn git_tree_only_exports_analyzer_inputs() {
        for file in [
            "src/a.rs",
            "tests/b.rs",
            "Cargo.toml",
            "tools/Cargo.lock",
            "src/my file.ts",
            "école/lib.py",
            ".archtuner/policy.json",
        ] {
            assert!(input(file), "{file}");
        }
        for file in [
            ".env",
            ".env.ts",
            "target/x.rs",
            "node_modules/demo/a.js",
            "tool.exe",
            ".archtuner/data.json",
            "photo.jpg",
        ] {
            assert!(!input(file), "{file}");
        }
    }

    #[test]
    fn git_tree_skips_non_source_symlinks_and_rejects_source_or_config_symlinks() {
        let id = "b".repeat(40);
        let tree = format!(
            "120000 blob {id}\t.claude/rules\x00120000 blob {id}\t.claude/skills\x00120000 blob {id}\tdocs/README.md\x00100644 blob {id}\tsrc/app.ts\0"
        );
        let parsed = entries(&tree, "").unwrap();
        assert_eq!(parsed.skipped_symlinks, 3);
        assert_eq!(parsed.files, vec![(id.as_str(), "src/app.ts")]);

        for rejected in [
            "a.rs",
            "src/app.ts",
            "package.json",
            "tsconfig.json",
            ".archtuner",
            ".archtuner/policy.json",
        ] {
            assert!(
                entries(&format!("120000 blob {id}\t{rejected}\0"), "").is_err(),
                "expected symlink at {rejected} to fail closed"
            );
        }
    }

    #[test]
    fn git_tree_keeps_only_safe_configs_available_for_extends() {
        let id = "c".repeat(40);
        let tree: String = [
            "config/base.json",
            "node_modules/x/base.json",
            "build/base.json",
            ".private/base.json",
            "config/secrets.json",
            "config/notes.md",
        ]
        .iter()
        .map(|path| format!("100644 blob {id}\t{path}\0"))
        .chain([format!("120000 blob {id}\tconfig/linked.json\0")])
        .collect();
        let parsed = entries(&tree, "").unwrap();
        assert!(parsed.files.is_empty());
        assert_eq!(parsed.skipped_symlinks, 1);
        assert_eq!(
            parsed.configs.keys().collect::<Vec<_>>(),
            [&"config/base.json"]
        );
    }

    #[test]
    fn oversized_configs_are_not_followed() {
        let id = "d".repeat(40);
        let tree =
            format!("100644 blob {id}\ttsconfig.json\x00100644 blob {id}\tconfig/base.json\0");
        let dir = tempfile::tempdir().unwrap();
        let config = r#"{"extends":["./config/base.json","./config/base"]}"#;
        for (padding, expected) in [(0, 2), (portable::MAX_CONFIG_FILE, 1)] {
            let text = format!("{config}{}", " ".repeat(padding));
            fs::write(dir.path().join("tsconfig.json"), text).unwrap();
            let mut parsed = entries(&tree, "").unwrap();
            parsed.select_extended(dir.path(), 0).unwrap();
            assert_eq!(parsed.files.len(), expected);
        }
    }
}
