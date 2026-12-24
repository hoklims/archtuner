# Monorepos TypeScript et JavaScript

[README](../../README.fr.md) · [English](../typescript.md)

Disponible depuis la 0.19.

```jsonc
// packages/core/package.json, dont la source est src/index.ts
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

Lancée à la racine du monorepo, la commande `archtuner scan .` relie `main.ts` à `packages/core/src/index.ts`, `apps/web/src/ui/button.ts` et `apps/web/src/env.ts`. La capture lit `package.json`, `tsconfig.json` et `jsconfig.json` de façon statique. Elle ne lance ni gestionnaire de paquets, ni compilateur, ni bundler.

- La capture applique `baseUrl` et `paths` du `tsconfig.json` ou `jsconfig.json` le plus proche, puis les noms des paquets locaux avec `exports`, `main` et `module`. Un import `#` utilise d’abord le champ `imports` du `package.json` le plus proche. Une cible de `package.json` absente d’un dossier de compilation comme `dist` ou `lib` est recherchée dans les sources du paquet, quelle que soit son extension publiée : `dist/index.mjs` et `dist/esm/index.js` mènent tous deux à `src/index.ts`. Si plusieurs sources conviennent aussi bien, ou si deux paquets portent le même nom, l’import reste non résolu avec `ambiguous_path`.
- Les `extends` relatifs sont suivis sur quatre niveaux au maximum, y compris avec `diff` et `pr`. Un nom de paquet comme `"extends": "@acme/tsconfig/base.json"` n’est pas pris en charge. Les alias définis uniquement dans ce fichier restent non résolus.
- `import type` et `export type … from` restent sur la carte et comptent dans la propagation et les degrés, mais ne ferment jamais un cycle, car ils disparaissent avant l’exécution. Dans `module-graph.json`, `kinds.typeOnly` donne leur nombre pour chaque lien. `import { type Props } from "./view"` suit le `tsconfig.json` le plus proche : l’import subsiste avec `verbatimModuleSyntax`, `preserveValueImports` ou `importsNotUsedAsValues`, et disparaît sans eux. Il compte comme un import réel quand ces réglages manquent ou ne peuvent pas être lus en entier, par exemple derrière `"extends": "@acme/tsconfig"`, ou quand un autre `tsconfig.*.json` placé à côté, ou un projet cité dans `references`, le conserve. Les réglages d’autres outils, comme Babel ou la suppression des types par Node.js, ne sont pas lus.
- Un plan propose les nouveaux fichiers à côté du code concerné, dans le même langage. Les fichiers produits par un outil, reconnus à un nom comme `routes.gen.ts` ou à une mention en tête comme `@generated`, restent sur la carte sans jamais être une cible. `coverage.generated_files` les liste et `generated_targets` compte ceux qui ont été écartés. Le profil Rust ne recherche pas ces mentions.
- Une source de plus de 200 000 jetons est ignorée et signalée par `token_limit_exceeded` sans interrompre l’analyse. Si l’analyse de plusieurs modules trouve des imports non résolus mais aucun lien, `check` renvoie `indeterminate`.
- Le tableau facultatif `exclude_paths` de la politique, par exemple `["packages/legacy", "**/*.stories.ts"]`, retire des fichiers ou des dossiers de la capture portable. Toutes les commandes qui lisent le projet le respectent. `inspect` utilise `.archtuner/policy.json` sauf si `--policy` est fourni, `reconcile` reprend les exclusions enregistrées dans le plan, et `diff` et `pr` lisent les deux côtés avec celles de la version la plus récente. `analyze`, `optimize`, `watch`, `verify` et `mcp` les prennent uniquement dans `--policy`. Le profil Rust ne les utilise pas. Une commande qui ne peut pas appliquer les exclusions affiche une note sur stderr. Un motif qui ne correspond à rien n’est pas signalé.

Le profil portable reste consultatif. `check --strict` ne réussit jamais avec ce profil, même si tous les imports sont résolus. Voir les [langages reconnus et leurs limites](../../crates/capture/PORTABLE.md).
