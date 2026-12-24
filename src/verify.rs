//! Vérification indépendante sur deux copies enregistrées par l'hôte.
use crate::{J, R, evaluate::*, hash, model::*, now};
use quote::ToTokens;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn run(c: &mut Command, dir: &Path) -> R<String> {
    let output = c
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("runner unavailable: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "checks failed (exit {:?}, {}, stderr digest {:x})",
            output.status.code(),
            if String::from_utf8_lossy(&output.stderr).contains("LNK1181") {
                "LNK1181"
            } else {
                "runner"
            },
            Sha256::digest(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| "invalid runner output".into())
}
fn suites(root: &Path, runner: &str, bin: &Path) -> R<J> {
    fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let mut records = vec![];
    if runner == "cargo" {
        let result = run(
            Command::new("cargo")
                .args([
                    "test",
                    "--frozen",
                    "--workspace",
                    "--lib",
                    "--tests",
                    "--target-dir",
                ])
                .arg(bin)
                .args(["--", "--test-threads=1"]),
            root,
        )?;
        records.push(("cargo".to_owned(), result));
    } else if runner == "rustc" {
        let manifest = fs::read_to_string(root.join("Cargo.toml"))
            .map_err(|e| e.to_string())?
            .parse::<toml::Table>()
            .map_err(|_| "bad manifest")?;
        let name = manifest
            .get("lib")
            .and_then(|v| v.get("name"))
            .or_else(|| manifest.get("package")?.get("name"))
            .and_then(|v| v.as_str())
            .ok_or("missing crate name")?
            .replace('-', "_");
        let edition = manifest
            .get("package")
            .and_then(|v| v.get("edition"))
            .and_then(|v| v.as_str())
            .unwrap_or("2015");
        if !ident(&name) || !matches!(edition, "2015" | "2018" | "2021" | "2024") {
            return Err("unsupported lib".into());
        }
        let lib = bin.join(format!("lib{name}.rlib"));
        let rustc = || {
            let mut cmd = Command::new("rustc");
            cmd.args(["--edition", edition, "--cfg", "feature=\"std\""]);
            cmd
        };
        run(
            rustc()
                .args([
                    "--crate-type=lib",
                    "--crate-name",
                    &name,
                    "src/lib.rs",
                    "-o",
                ])
                .arg(&lib),
            root,
        )?;
        let mut tests = vec![root.join("src/lib.rs")];
        if root.join("tests").is_dir() {
            for f in fs::read_dir(root.join("tests")).map_err(|e| e.to_string())? {
                let file = f.map_err(|e| e.to_string())?.path();
                if file.extension().is_some_and(|x| x == "rs") {
                    tests.push(file)
                }
            }
        }
        tests.sort();
        for (i, p) in tests.iter().enumerate() {
            let mut cmd = rustc();
            let file = p.strip_prefix(root).map_err(|_| "invalid test")?;
            if file == Path::new("src/lib.rs") {
                cmd.args(["--crate-name", &name]);
            } else {
                cmd.args(["--extern", &format!("{name}={}", lib.display())]);
            }
            let exe = bin.join(format!("suite_{i}{}", std::env::consts::EXE_SUFFIX));
            run(cmd.arg("--test").arg(file).arg("-o").arg(&exe), root)?;
            let text = run(Command::new(&exe).arg("--test-threads=1"), root)?;
            records.push((file.to_string_lossy().replace('\\', "/"), text));
        }
    } else {
        return Err("host runner disabled".into());
    }
    let mut tests = vec![];
    let mut passed = 0usize;
    let mut ignored = 0usize;
    for (suite, s) in records {
        for line in s
            .lines()
            .filter(|l| l.starts_with("test ") && l.contains(" ... "))
        {
            let (test, result) = line.rsplit_once(" ... ").unwrap();
            if result == "ok" {
                passed += 1
            } else if result.starts_with("ignored") {
                ignored += 1
            } else {
                return Err("failed or unrecognized test".into());
            }
            tests.push(format!("{suite}/{test}/{result}"));
        }
    }
    tests.sort();
    if passed == 0 {
        return Err("no passing tests".into());
    }
    Ok(
        json!({"passed":passed,"ignored":ignored,"failed":0,"suite_digest":hash("tests",&tests),"runner":runner}),
    )
}

fn signatures(raw: &J) -> Set<String> {
    raw["public_api"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}
// Un changement de fichier est accepté pour un symbole public uniquement si le
// module d'origine le réexporte explicitement et la signature reste identique.
fn api_matches(a: &J, b: &J, op: &Action, root: &Path) -> bool {
    let old = signatures(a);
    let new = signatures(b);
    if old == new {
        return true;
    }
    if op.kind != "move_symbol" {
        return false;
    }
    let lost = old.difference(&new).collect::<Vec<_>>();
    let added = new.difference(&old).collect::<Vec<_>>();
    if lost.len() != 1 || added.len() != 2 {
        return false;
    }
    let Some((origin, sig)) = lost[0].split_once("::") else {
        return false;
    };
    if !sig.starts_with(&format!("{}:", op.subject)) {
        return false;
    }
    let Some(dest) = added
        .iter()
        .find_map(|s| s.strip_suffix(&format!("::{sig}")))
    else {
        return false;
    };
    if !op.files.iter().any(|f| f == origin) || !op.files.iter().any(|f| f == dest) {
        return false;
    }
    let Some(module) = dest
        .strip_prefix("src/")
        .and_then(|s| s.strip_suffix(".rs"))
    else {
        return false;
    };
    if module.contains('/') || !ident(module) {
        return false;
    }
    let Ok(code) = fs::read_to_string(root.join(origin)) else {
        return false;
    };
    let Ok(file) = syn::parse_file(&code) else {
        return false;
    };
    file.items.iter().any(|v| {
        if let syn::Item::Use(u) = v {
            let tok = u.tree.to_token_stream().to_string();
            matches!(&u.vis, syn::Visibility::Public(_))
                && tok == format!("crate :: {module} :: {}", op.subject)
                && added.contains(&&format!(
                    "{origin}:::use:{:x}",
                    Sha256::digest(tok.as_bytes())
                ))
        } else {
            false
        }
    })
}
fn protected(a: &J) -> Vec<(String, String)> {
    let mut v = a["coverage"]["test_regions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| (x["file"].to_string(), x["sha256"].to_string()))
        .collect::<Vec<_>>();
    v.sort();
    v
}
pub fn delta(a: &J, b: &J) -> Set<String> {
    let x = a["files"].as_object().unwrap();
    let y = b["files"].as_object().unwrap();
    x.keys()
        .chain(y.keys())
        .filter(|k| x.get(*k) != y.get(*k))
        .cloned()
        .collect()
}
/// Exclusions followed by the capture of every one of these projects.
pub fn perimeter<'a>(excludes: &'a [String], roots: &[&Path]) -> &'a [String] {
    if roots.iter().all(|root| arch_capture::honors_excludes(root)) {
        excludes
    } else {
        &[]
    }
}
fn extra(root: &Path, excludes: &[String]) -> R<Map<String, String>> {
    fn walk(root: &Path, dir: &Path, excludes: &[String], m: &mut Map<String, String>) -> R<()> {
        for file in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = file.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if matches!(name.as_str(), ".git" | "target" | "node_modules")
                || name.starts_with(".env")
            {
                continue;
            }
            let path = entry.path();
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if arch_capture::portable::path_excluded(&key, excludes) {
                continue;
            }
            let info = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if info.file_attributes() & 0x400 != 0 {
                    return Err("reparse point".into());
                }
            }
            if info.is_symlink() {
                return Err("symlink".into());
            }
            if info.is_dir() {
                walk(root, &path, excludes, m)?;
                continue;
            }
            if !info.is_file() {
                return Err("special file".into());
            }
            let mut file = fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut h = Sha256::new();
            std::io::copy(&mut file, &mut h).map_err(|e| e.to_string())?;
            m.insert(key, format!("{:x}", h.finalize()));
        }
        Ok(())
    }
    let mut m = Map::new();
    walk(root, root, excludes, &mut m)?;
    Ok(m)
}
pub fn fingerprint(root: &Path, excludes: &[String]) -> R<String> {
    Ok(hash("tree", &extra(root, excludes)?))
}
/// Static comparisons include changes outside the source capture as well.
pub fn changed_files(root: &Path, candidate: &Path, excludes: &[String]) -> R<Set<String>> {
    let left = extra(root, excludes)?;
    let right = extra(candidate, excludes)?;
    Ok(left
        .keys()
        .chain(right.keys())
        .filter(|k| left.get(*k) != right.get(*k))
        .cloned()
        .collect())
}
pub struct Verifier<'a> {
    pub cfg: &'a Config,
    pub root: &'a Path,
    pub candidate: &'a Path,
    pub runner: &'a str,
    pub dir: &'a Path,
}
impl Verifier<'_> {
    pub fn check(&self, base: &J, plan: &J, wanted: &str) -> R<J> {
        let configured = &self.cfg.p.exclude_paths;
        let excludes = perimeter(configured, &[self.root, self.candidate]);
        let capture = |root| arch_capture::capture_with_excludes(root, configured);
        let raw = capture(self.candidate)?;
        let id = Config::source_id(&raw);
        if wanted != "current" && wanted != id {
            return Err("STALE_CANDIDATE".into());
        }
        let op: Action = serde_json::from_value(plan["first"]["operation"].clone())
            .map_err(|_| "INVALID_PLAN")?;
        let original = Graph::from_snapshot(base)?;
        let actual = Graph::from_snapshot(&raw)?;
        let expected = original.apply(&op).ok_or("INVALID_PLAN")?;
        let mut fail = vec![];
        let mut receipts = vec![];
        let mut test_evidence = J::Null;
        let xa = extra(self.root, excludes)?;
        let xb = extra(self.candidate, excludes)?;
        let mut changed: Set<_> = xa
            .keys()
            .chain(xb.keys())
            .filter(|k| xa.get(*k) != xb.get(*k))
            .cloned()
            .collect();
        changed.extend(delta(base, &raw));
        if changed.is_empty()
            || changed.iter().any(|p| {
                !op.files.contains(p)
                    || !p.ends_with(".rs")
                    || p.starts_with("tests/")
                    || p.ends_with("build.rs")
            })
        {
            fail.push("scope")
        }
        if protected(base) != protected(&raw) {
            fail.push("protected_tests")
        }
        if !api_matches(base, &raw, &op, self.candidate) {
            fail.push("public_api")
        }
        if actual.nodes != expected.nodes
            || actual.edges != expected.edges
            || actual.owners != expected.owners
        {
            fail.push("whole_graph")
        }
        if !actual.api
            || !actual.complete
            || !original.api
            || !original.complete
            || raw["coverage"]["syntax_complete"] != true
        {
            fail.push("coverage")
        }
        let eval = EvaluationContext {
            cfg: self.cfg,
            raw: &raw,
            base: &original,
            at: now(),
        }
        .evaluate(&actual, &[&op])?;
        let gain = down(eval.gain, eval.den)?;
        if !eval.unknown.is_empty()
            || !eval.failures.is_empty()
            || gain < self.cfg.p.minimum_gain_min.saturating_mul(1000)
            || gain <= 0
            || eval.score != plan["first"]["score"]
            || plan["first"]["value_milli_min"] != gain
        {
            fail.push("reevaluate")
        }
        if fail.is_empty() && self.runner != "off" {
            let run_both = || -> R<J> {
                let a = suites(self.root, self.runner, &self.dir.join("base"))?;
                let b = suites(self.candidate, self.runner, &self.dir.join("candidate"))?;
                if a != b {
                    return Err("different passing tests".into());
                }
                Ok(json!({"before":a,"after":b}))
            };
            match run_both() {
                Ok(v) => {
                    receipts.push(hash("checks", &v));
                    test_evidence = v
                }
                Err(e) => {
                    test_evidence = json!({"error":e});
                    fail.push("compile_or_tests")
                }
            }
        }
        let stale = xa != extra(self.root, excludes)?
            || xb != extra(self.candidate, excludes)?
            || capture(self.root)?["files"] != base["files"]
            || capture(self.candidate)?["files"] != raw["files"];
        let verdict = if stale {
            "stale"
        } else if !fail.is_empty() {
            "fail"
        } else if self.runner == "off" {
            fail.push("runner_disabled");
            "unknown"
        } else {
            "pass"
        };
        let mut proof = json!({"project":self.cfg.p.project,"plan_id":plan["search"]["best"]["plan_id"],"base":Config::source_id(base),"base_tree":hash("tree",&xa),"candidate_tree":hash("tree",&xb),"candidate_id":id,"changes":changed,"checks":test_evidence,"failures":fail,"actual_metrics":eval.details,"verified_gain_milli_min":gain,"evaluator":crate::build_id(),"verdict":verdict});
        proof["graph_delta"] = crate::forecast::difference(&expected, &actual, &raw);
        receipts.push(hash("proof", &proof));
        let artifact = json!({"plan_id":plan["search"]["best"]["plan_id"],"candidate_id":id,"result":verdict,"actual":eval.score,"evidence_ids":receipts,"failures":fail});
        Ok(json!({"artifact":artifact,"proof":proof}))
    }
}
