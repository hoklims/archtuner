"""Trust-boundary tests for the campaign launcher; no AssertLedger needed.

Run with: python -m unittest discover -s tools/tests
"""

import contextlib
import importlib.util
import io
import json
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = "tools/run_assertledger_campaign.py"
IDENTITY = {
    f"GIT_{role}_{field}": value
    for role in ("AUTHOR", "COMMITTER")
    for field, value in (("NAME", "test"), ("EMAIL", "test@example.invalid"))
}
# Under a Git hook these would redirect the fixtures to the real repository.
for key in [key for key in os.environ if key.startswith("GIT_")]:
    del os.environ[key]


def load(root):
    spec = importlib.util.spec_from_file_location("campaign_under_test", root / SCRIPT)
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict("sys.modules", {spec.name: module}):
        spec.loader.exec_module(module)
    return module


SOURCES = sorted(
    {bug.rel_path for spec in load(REPO).TARGET_SPECS.values() for bug in [*spec.bugs, spec.neutral]}
)


class CampaignTrust(unittest.TestCase):
    def repo(self):
        """A committed repository holding the real script and the real mutated sources."""
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        root = pathlib.Path(tmp.name).resolve()
        for rel in [SCRIPT, ".gitignore", *SOURCES]:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(REPO / rel, root / rel)
        self.write(root, ".github/workflows/ci.yml", "on: push\n")
        self.git(root, "init", "-q", "-b", "work")
        self.commit(root)
        self.git(root, "update-ref", "refs/remotes/origin/main", "HEAD")
        return root

    def write(self, root, rel, text):
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def append(self, root, rel):
        with (root / rel).open("a", encoding="utf-8") as file:
            file.write("\n")

    def git(self, root, *args):
        subprocess.run(
            ["git", *args], cwd=root, check=True, capture_output=True, env={**os.environ, **IDENTITY}
        )

    def commit(self, root):
        self.git(root, "add", "-A")
        self.git(root, "commit", "-q", "-m", "test: fixture")

    def launch(self, root, *argv, verdict=0):
        """Run main() with a stand-in for assertledger; return (exit code, output, verify calls).

        A non-zero verdict stands for a refusal, which writes no manifest.
        """
        module, real_run, calls = load(root), subprocess.run, []

        def run(cmd, *args, **kwargs):
            if cmd[0] != "assertledger":
                return real_run(cmd, *args, **kwargs)
            calls.append(json.loads(pathlib.Path(cmd[2]).read_text(encoding="utf-8")))
            if verdict:
                return subprocess.CompletedProcess(cmd, verdict)
            pathlib.Path(cmd[cmd.index("--out") + 1]).write_text("{}", encoding="utf-8")
            pathlib.Path(cmd[cmd.index("--report-html") + 1]).write_text("", encoding="utf-8")
            return subprocess.CompletedProcess(cmd, 0)

        output = io.StringIO()
        with (
            mock.patch.object(subprocess, "run", run),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(output),
        ):
            try:
                code = module.main(list(argv))
            except SystemExit as exit_:
                code = exit_.code
                if isinstance(code, str):
                    output.write(code)
                    code = 1
        return code, output.getvalue(), calls

    def assert_refused(self, root, expected, *argv):
        code, output, calls = self.launch(root, *argv)
        self.assertNotEqual(code, 0, output)
        self.assertIn(expected, output)
        self.assertEqual(calls, [])
        self.assertFalse((root / ".assertledger/campaign-request.json").exists())

    def test_a_refused_run_does_not_report_the_previous_manifest(self):
        root = self.repo()
        self.assertEqual(self.launch(root, "--target", "capture")[0], 0)
        code, output, calls = self.launch(root, "--target", "search", verdict=5)
        self.assertEqual((code, len(calls)), (5, 1), output)
        self.assertNotIn("Manifest saved", output)
        self.assertIn("did not write", output)

    def test_changes_that_head_does_not_contain_are_refused(self):
        source = "crates/search/src/assignment.rs"

        def staged(root):
            self.append(root, source)
            self.git(root, "add", source)

        def hidden(flag):
            def change(root):
                self.git(root, "update-index", flag, source)
                self.append(root, source)

            return change

        cases = {
            "modified": (source, lambda root: self.append(root, source)),
            "staged": (source, staged),
            "deleted": (
                "crates/visual/src/lib.rs",
                lambda root: (root / "crates/visual/src/lib.rs").unlink(),
            ),
            "assume-unchanged": (source, hidden("--assume-unchanged")),
            "skip-worktree": (source, hidden("--skip-worktree")),
            "untracked": (
                "crates/new/src/lib.rs",
                lambda root: self.write(root, "crates/new/src/lib.rs", ""),
            ),
            "ignored but snapshotted": (
                "crates/search/local.db",
                lambda root: self.write(root, "crates/search/local.db", ""),
            ),
            "committed file outside the crates": (
                ".github/workflows/ci.yml",
                lambda root: self.append(root, ".github/workflows/ci.yml"),
            ),
            "campaign script": (SCRIPT, lambda root: self.append(root, SCRIPT)),
            "module shadowing the script's imports": (
                "tools/argparse.py",
                lambda root: self.write(root, "tools/argparse.py", ""),
            ),
        }
        for name, (path, change) in cases.items():
            with self.subTest(name):
                root = self.repo()
                change(root)
                self.assert_refused(root, path, "--target", "search")

    def test_own_outputs_and_excluded_files_do_not_block_a_second_run(self):
        root = self.repo()
        self.write(root, "crates/search/target/debug/out.rs", "")
        self.write(root, "tools/__pycache__/run_assertledger_campaign.pyc", "")
        self.write(root, ".semctx/semctx.db", "")
        for attempt in ("first", "second"):
            with self.subTest(attempt):
                code, output, calls = self.launch(root, "--target", "search")
                self.assertEqual((code, len(calls)), (0, 1), output)
                self.assertTrue((root / ".assertledger/last-manifest.json").is_file())

    def test_auto_refuses_a_base_it_cannot_compare(self):
        for base in ("origin/absent", ""):
            with self.subTest(base=base):
                self.assert_refused(self.repo(), f"--base {base!r}", f"--base={base}")
        with self.subTest("no common ancestor"):
            root = self.repo()
            self.git(root, "checkout", "-q", "--orphan", "unrelated")
            self.append(root, "crates/capture/src/lib.rs")
            self.commit(root)
            self.assert_refused(root, "--base 'origin/main'")

    def test_explicit_target_does_not_need_the_base(self):
        code, output, calls = self.launch(
            self.repo(), "--target", "visual", "--base", "origin/absent"
        )
        self.assertEqual((code, len(calls)), (0, 1), output)

    def test_auto_selects_the_crate_changed_since_the_base(self):
        root = self.repo()
        self.append(root, "crates/capture/src/lib.rs")
        self.commit(root)
        code, output, calls = self.launch(root)
        self.assertEqual(code, 0, output)
        self.assertEqual(calls[0]["adapter"]["package"], "arch-capture")

    def test_auto_sees_non_ascii_paths_and_the_crate_a_file_left(self):
        def move(root):
            self.git(root, "mv", "crates/capture/src/graph.rs", "crates/search/src/graph.rs")

        cases = {
            "non-ASCII path": lambda root: self.write(root, "crates/capture/tests/données.rs", ""),
            "moved to another crate": move,
        }
        for name, change in cases.items():
            with self.subTest(name):
                root = self.repo()
                change(root)
                self.commit(root)
                target, changed = load(root).detect_target_from_git("origin/main")
                self.assertEqual(target, "capture", changed)

    def test_the_snapshot_leaves_out_no_committed_file(self):
        # AssertLedger 3.18 refuses such a request: VERIFY_DECLARED_COMMIT_UNVERIFIED.
        module = load(REPO)
        listed = subprocess.run(
            ["git", "ls-files", "-z"], cwd=REPO, check=True, capture_output=True
        ).stdout.decode("utf-8")
        committed = [path for path in listed.split("\0") if path]
        self.assertIn(SCRIPT, committed)
        for spec in module.TARGET_SPECS.values():
            with self.subTest(spec.name):
                excluded = set(module.build_request(spec, "dev")["repository"]["exclude"])
                left_out = [path for path in committed if excluded & set(path.split("/"))]
                self.assertEqual(left_out, [])

    def test_every_anchor_matches_the_current_sources_once(self):
        for spec in load(REPO).TARGET_SPECS.values():
            for bug in [*spec.bugs, spec.neutral]:
                with self.subTest(target=spec.name, world=bug.world_id):
                    source = (REPO / bug.rel_path).read_text(encoding="utf-8")
                    self.assertEqual(source.count(bug.needle), 1)


if __name__ == "__main__":
    unittest.main()
