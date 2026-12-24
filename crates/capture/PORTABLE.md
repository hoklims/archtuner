# Advisory capture of mixed source trees

The portable profile reads local source files without invoking build tools, package managers, interpreters or the inspected repository. It emits the [Archify Code Analysis module graph v1](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json) contract by theshyfan and tt-a1i. This is an independent lexical implementation. It needs only `serde_json` and `sha2`.

Run `archtuner scan . --portable` to select this profile in a mixed Cargo repository. Without a Cargo.toml at the root the CLI selects it automatically.

Each production file becomes a module. The identifier combines a readable path stem and a 16-digit SHA-256 suffix derived from the relative path. Always resolve ownership through `graph.fileModules`. Changes to file contents keep IDs stable. Renames produce new IDs. The revision is a SHA-256 fingerprint of sorted file paths and their content digests. It identifies the captured subset and carries no Git or build guarantee.

## Scope of local link inference

| Source | Patterns recognized | Important exclusions |
|---|---|---|
| JavaScript, TypeScript | Relative static imports, side effects, reexports, type-only imports, literal CommonJS require and dynamic import, extensionless files and index modules, ESM JavaScript-to-TypeScript extension substitutions, local `tsconfig.json`/`jsconfig.json` `baseUrl` and `paths` (with relative `extends`, also followed when comparing Git revisions), and local `package.json` workspace/self `exports`, `imports` (`#...`), `main`, and `module` mappings | External third-party packages, computed strings, bundler plugins and transpiler behavior |
| Python | Absolute imports under the repository root or src, package initializers, relative dots, grouped imports and aliases, concrete submodules | Runtime search path, dynamically constructed imports, implicit package side effects, symbol lookup and conditional execution |
| Go | Import strings under the nearest go.mod module path with a single source file in the target directory | Multi-file target packages, replacements, build constraints and generated code |
| Java, C# | Explicit Java class imports matched by package and filename, C# namespace imports with a single candidate | Wildcards, extension methods, class paths, partial types and multi-file namespaces |
| PHP, Ruby | Literal PHP includes and simple __DIR__ concatenation, Ruby require_relative | Runtime include paths, interpolation and autoloading |
| C, C++ | Local quoted includes relative to the importer | Include search paths, preprocessing and generated headers |
| Rust | File-backed mod declarations and simple crate, self or super paths | Cargo feature selection, dependencies, attributes, inline modules, traits and macro expansion |

These are lexical observations. Unusual syntax, escaped text, directives and shadowing can hide real dependencies or cause false positives. A link may occur in unreachable code. The graph records the import path rather than all runtime or symbol-level dependencies. Repeated observations increase edge weight. Each ordered pair contributes once to degrees. `kinds.typeOnly` counts the JavaScript and TypeScript type-only imports of a pair. A pair with no other import cannot close a cycle. Evidence is capped at five examples per pair. Its line number identifies the start of the declaration or the import literal. Ambiguous and unresolvable paths contribute to reason counts instead of creating speculative edges. At most 1,000 individual diagnostics are emitted. Literal import strings and raw source text are omitted from the report.

For JavaScript and TypeScript, `declarations` sits next to `graph`, outside the Archify contract. `modules` describes the files that can belong to a runtime cycle: the names each one imports, its top-level declarations with what they use, the imported names whose origin is `unknown`, and in `unnamed` the number of imports per target that give no name. A file that cannot be read with certainty is left out, for example when a generic type in a `.tsx` file looks like a JSX element. `modules` is limited to 200,000 names, declarations and uses, and files that do not fit are left out. `unsettled` lists the files with a runtime import that may lead anywhere in the project. An unresolved package counts as external only when a `package.json` above the file declares it, without a local version or a `paths` alias other than `*` alone, or when Node.js provides it. Neither applies when the nearest `tsconfig.json` or `jsconfig.json` cannot be read, except for names with the `node:` prefix. An `extends` that cannot be read is not taken into account. Files that hold no code, such as styles, images and JSON, count as external too.

## Coverage, privacy and budgets

The profile is `portable-static-v1`. Every completeness flag is false, including `syntax_complete`, `imports_complete`, `public_api_complete` and `semantic_complete`. `observed_imports` and `observed_import_edges` quantify the inferred links. Confirmed counters are zero, and `public_api` is empty. This profile must stay advisory even when the unresolved count is zero. It cannot authorize edits or certify compatibility.

Only recognized source extensions and selected package or lock files are considered. Conventional tests and fixtures are hashed separately and excluded from production edges. The inventory skips hidden entries, common dependency and build directories, known generated names and common credential filenames. It does not follow symlinks or Windows reparse points. It does not inspect arbitrary source for embedded secrets. Keep reports local because repository-relative paths remain visible. Inspect an immutable tree to avoid concurrent path changes.

Individual files above 4 MiB are skipped, as are binary, non-UTF-8 sources, and individual files exceeding 200,000 tokens (recorded with `token_limit_exceeded` in `unresolved` and `coverage.limitations`). `skipped_entries` counts skipped links, oversize files, token-limit files, configured `exclude_paths`, and rejected source encodings. It does not enumerate every descendant of an excluded directory. Excluding a directory, by name or by glob, also ignores the configs it contains when another config extends them. The scanner returns an error above 50,000 inventoried files, 256 MiB read, depth 96, or when no supported production source remains after skipping. A source tree without supported production files returns `PORTABLE_NO_SUPPORTED_SOURCE`.

## Local checks

With the dependencies already cached, run `cargo test --locked --offline` and `cargo clippy --locked --offline --all-targets` from the workspace with `-p arch-capture`. Tests cover positive edges, unresolved references, excluded files, deterministic identities, evidence limits, ambiguity and mixed repositories. The additional symbolic-link test is enabled on Unix.
