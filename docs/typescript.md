# TypeScript and JavaScript monorepos

[README](../README.md) · [Français](fr/typescript.md)

Available since 0.19.

```jsonc
// packages/core/package.json, whose source is src/index.ts
{ "name": "@acme/core", "exports": { ".": "./dist/index.js" } }

// apps/web/package.json
{ "name": "web", "imports": { "#env": "./src/env.ts" } }

// apps/web/tsconfig.json
{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }
```

```ts
// apps/web/src/main.ts
import { load } from "@acme/core";
import { button } from "@/ui/button";
import { env } from "#env";
```

Running `archtuner scan .` at the workspace root links `main.ts` to `packages/core/src/index.ts`, `apps/web/src/ui/button.ts` and `apps/web/src/env.ts`. Capture reads `package.json`, `tsconfig.json` and `jsconfig.json` statically. It runs no package manager, compiler or bundler.

- Capture applies `baseUrl` and `paths` from the nearest `tsconfig.json` or `jsconfig.json`, then local package names with `exports`, `main` and `module`. A `#` import uses `imports` from the nearest `package.json` first. A `package.json` target missing from a build directory such as `dist` or `lib` is looked up in the package sources, whatever its published extension: `dist/index.mjs` and `dist/esm/index.js` both lead to `src/index.ts`. When several sources fit equally well, or when two packages share a name, the import stays unresolved as `ambiguous_path`.
- Relative `extends` are followed up to four levels, including in `diff` and `pr`. A package specifier such as `"extends": "@acme/tsconfig/base.json"` is not supported. Aliases defined only there stay unresolved.
- `import type` and `export type … from` stay on the map and count toward reach and degrees, but never close a cycle, because they disappear before the program runs. In `module-graph.json`, `kinds.typeOnly` gives their number for each link. `import { type Props } from "./view"` follows the nearest `tsconfig.json`: it survives with `verbatimModuleSyntax`, `preserveValueImports` or `importsNotUsedAsValues`, and disappears without them. It counts as a runtime import when those settings are missing or cannot be read in full, for example behind `"extends": "@acme/tsconfig"`, or when another `tsconfig.*.json` beside them, or a project listed in `references`, keeps it. The settings of other tools, such as Babel or Node.js type stripping, are not read.
- Planning proposes new files next to the code they serve, in the same language. Files written by a tool, recognized by names such as `routes.gen.ts` or by a leading notice such as `@generated`, stay on the map but are never a target. They are listed in `coverage.generated_files`, and `generated_targets` counts those set aside. The Rust profile does not look for these notices.
- A source above 200,000 tokens is skipped and reported as `token_limit_exceeded` instead of stopping the scan. When a scan of several modules finds unresolved imports but no link, `check` returns `indeterminate`.
- The optional `exclude_paths` policy array, for example `["packages/legacy", "**/*.stories.ts"]`, removes files or directories from portable capture. Every command that reads the project follows it. `inspect` uses `.archtuner/policy.json` unless `--policy` is given, `reconcile` reuses the exclusions saved in the plan, and `diff` and `pr` read both sides with those of the head. `analyze`, `optimize`, `watch`, `verify` and `mcp` take them from `--policy` only. The Rust profile does not use them. A command that cannot apply the exclusions prints a note on stderr. A pattern that matches nothing is not reported.

The portable profile remains advisory. `check --strict` never passes with it, even when every import resolves. See the [language matrix and limits](../crates/capture/PORTABLE.md).
