//! A numbered PR is an explicit GitHub read. Local ref comparisons never enter this module.
use crate::git_input;
use arch_engine::{J, R};
use serde_json::json;
use std::{
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

pub(super) struct Pull {
    pub base: String,
    pub head: String,
    pub info: J,
    pub objects: Option<TempDir>,
}

fn slug(raw: &str) -> R<&str> {
    let valid = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    };
    if raw
        .split_once('/')
        .is_some_and(|(a, b)| valid(a) && valid(b))
    {
        Ok(raw)
    } else {
        Err("expected GitHub OWNER/REPO".into())
    }
}

// Both the GitHub and Git commands cross this boundary after their arguments
// and working directory have been set. Tests never invoke either executable.
trait Transport {
    fn run(&mut self, command: &mut Command) -> R<String>;
    fn resolve(&mut self, root: &Path, rev: &str) -> R<String>;
}

struct Live;

impl Transport for Live {
    fn run(&mut self, command: &mut Command) -> R<String> {
        let github = command.get_program() == "gh";
        let out = command.output().map_err(|e| {
            if github {
                format!("GitHub CLI (gh) required for numbered pull requests: {e}")
            } else {
                format!("start git: {e}")
            }
        })?;
        if !out.status.success() {
            return Err(if github {
                "GitHub read failed. Check the repository, PR number and gh access, or use local --base and --head."
            } else {
                "cannot fetch GitHub revisions into a temporary repository. Check Git HTTPS access or use local refs."
            }.into());
        }
        String::from_utf8(out.stdout)
            .map(|s| s.trim().to_owned())
            .map_err(|_| "invalid command output".into())
    }

    fn resolve(&mut self, root: &Path, rev: &str) -> R<String> {
        git_input::resolve(root, rev)
    }
}

fn gh(transport: &mut impl Transport, root: &Path, args: &[&str]) -> R<String> {
    transport.run(
        Command::new("gh")
            .current_dir(root)
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .stdin(Stdio::null()),
    )
}

fn oid(s: &str) -> R<String> {
    if s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
        Ok(s.to_owned())
    } else {
        Err("GitHub returned an invalid commit ID".into())
    }
}

fn fetch(transport: &mut impl Transport, slug: &str, base: &str, head: &str) -> R<TempDir> {
    // Fetch immutable objects into a separate bare repository. No working tree,
    // persistent refs, project scripts or merge commit from the PR.
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut run = |args: &[&str]| -> R<()> {
        let mut cmd = Command::new("git");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            cmd.env_remove(key);
        }
        transport.run(
            cmd.current_dir(dir.path())
                .env("GIT_ALLOW_PROTOCOL", "https")
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::null())
                .args(args),
        )?;
        Ok(())
    };
    run(&["init", "--bare", "--template=", "--quiet"])?;
    run(&[
        "fetch",
        "--quiet",
        "--depth=1",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        &format!("https://github.com/{slug}.git"),
        base,
        head,
    ])?;
    for rev in [base, head] {
        if transport.resolve(dir.path(), rev)? != *rev {
            return Err("fetched GitHub revision mismatch".into());
        }
    }
    Ok(dir)
}

pub(super) fn load(root: &Path, request: &str, explicit: Option<&str>) -> R<Pull> {
    load_with(&mut Live, root, request, explicit)
}

fn load_with(
    transport: &mut impl Transport,
    root: &Path,
    request: &str,
    explicit: Option<&str>,
) -> R<Pull> {
    let (named, number) = if let Some(rest) = request.strip_prefix("https://github.com/") {
        let (repo, n) = rest
            .trim_end_matches('/')
            .split_once("/pull/")
            .ok_or("expected GitHub pull request URL")?;
        if explicit.is_some() {
            return Err("choose a PR URL or --repo, not both".into());
        }
        (Some(repo), n)
    } else {
        (explicit, request)
    };
    let number = number
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("expected a positive PR number or URL")?;
    let repo = match named {
        Some(s) => slug(s)?.to_owned(),
        None => slug(&gh(
            transport,
            root,
            &[
                "repo",
                "view",
                "--json",
                "nameWithOwner",
                "--jq",
                ".nameWithOwner",
            ],
        )?)?
        .to_owned(),
    };
    let mut get = |path: &str, filter: &str| {
        gh(
            transport,
            root,
            &[
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                &format!("repos/{repo}/{path}"),
                "--jq",
                filter,
            ],
        )
    };
    let details = get(&format!("pulls/{number}"), "[.base.sha,.head.sha] | @tsv")?;
    let (t, h) = details
        .split_once('\t')
        .ok_or("incomplete GitHub PR metadata")?;
    let (target, head) = (oid(t)?, oid(h)?);
    // Pin both SHA inputs even if the PR is updated during analysis.
    let base = oid(&get(
        &format!("compare/{target}...{head}?per_page=1"),
        ".merge_base_commit.sha",
    )?)?;
    let local = [&base, &head]
        .iter()
        .all(|rev| transport.resolve(root, rev).as_ref() == Ok(*rev));
    let objects = if local {
        None
    } else {
        Some(fetch(transport, &repo, &base, &head)?)
    };
    let info = json!({"number":number,"repository":repo,"target":target,
        "url":format!("https://github.com/{repo}/pull/{number}")});
    Ok(Pull {
        base,
        head,
        info,
        objects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const TARGET: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ANCESTOR: &str = "cccccccccccccccccccccccccccccccccccccccc";

    #[derive(Default)]
    struct Recorder {
        commands: Vec<(PathBuf, Vec<String>)>,
        cached: bool,
    }

    fn expected(dir: &Path, words: &[&str]) -> (PathBuf, Vec<String>) {
        (
            dir.to_owned(),
            words.iter().map(|s| s.to_string()).collect(),
        )
    }

    impl Transport for Recorder {
        fn run(&mut self, cmd: &mut Command) -> R<String> {
            let words: Vec<_> = std::iter::once(cmd.get_program())
                .chain(cmd.get_args())
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect();
            let reply = if words[1] == "repo" {
                "org/demo".into()
            } else if words.last().is_some_and(|s| s == ".merge_base_commit.sha") {
                ANCESTOR.into()
            } else if words[0] == "gh" {
                format!("{TARGET}\t{HEAD}")
            } else {
                String::new()
            };
            self.commands
                .push((cmd.get_current_dir().unwrap().to_owned(), words));
            Ok(reply)
        }

        fn resolve(&mut self, root: &Path, rev: &str) -> R<String> {
            if !self.cached && root == Path::new("checkout") {
                Err("not present".into())
            } else {
                Ok(rev.into())
            }
        }
    }

    #[test]
    fn github_commands_are_read_only_and_fetch_is_isolated() {
        let root = Path::new("checkout");
        let mut recorder = Recorder::default();
        let pull = load_with(&mut recorder, root, "42", None).unwrap();
        let bare = pull.objects.as_ref().unwrap().path();
        assert_ne!(bare, root);
        assert_eq!(
            recorder.commands,
            vec![
                expected(
                    root,
                    &[
                        "gh",
                        "repo",
                        "view",
                        "--json",
                        "nameWithOwner",
                        "--jq",
                        ".nameWithOwner"
                    ]
                ),
                expected(
                    root,
                    &[
                        "gh",
                        "api",
                        "--hostname",
                        "github.com",
                        "--method",
                        "GET",
                        "repos/org/demo/pulls/42",
                        "--jq",
                        "[.base.sha,.head.sha] | @tsv"
                    ]
                ),
                expected(
                    root,
                    &[
                        "gh",
                        "api",
                        "--hostname",
                        "github.com",
                        "--method",
                        "GET",
                        &format!("repos/org/demo/compare/{TARGET}...{HEAD}?per_page=1"),
                        "--jq",
                        ".merge_base_commit.sha"
                    ]
                ),
                expected(bare, &["git", "init", "--bare", "--template=", "--quiet"]),
                expected(
                    bare,
                    &[
                        "git",
                        "fetch",
                        "--quiet",
                        "--depth=1",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--no-write-fetch-head",
                        "https://github.com/org/demo.git",
                        ANCESTOR,
                        HEAD
                    ]
                ),
            ]
        );
    }

    #[test]
    fn github_uses_the_returned_common_ancestor() {
        let mut recorder = Recorder {
            cached: true,
            ..Default::default()
        };
        let pull = load_with(
            &mut recorder,
            Path::new("checkout"),
            "https://github.com/org/demo/pull/42",
            None,
        )
        .unwrap();
        assert_eq!(pull.base, ANCESTOR);
        assert_eq!(pull.head, HEAD);
        assert_eq!(pull.info["target"], TARGET);
        assert!(pull.objects.is_none());
        assert_eq!(recorder.commands.len(), 2);
    }
}
