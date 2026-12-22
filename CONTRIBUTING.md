# Contributing

Run the same checks as CI before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release --bin archtuner
```

The optional [SemVer pilot](tests/pilot_semver.py) needs Python 3, rustc and a trusted copy of the published semver 1.0.28 crate. It copies the input to two new directories, uses a scripted MCP client, checks the change, runs tests and replays the decision.

```sh
python tests/pilot_semver.py --source /path/to/semver-1.0.28 --arch target/release/archtuner --out ../semver-trial
```

Contributions are welcome. Include a small reproducible example, the expected graph or decision and regression tests. Avoid private source and machine-specific logs.
