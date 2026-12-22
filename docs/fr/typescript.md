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

- La capture applique `baseUrl` et `paths` du `tsconfig.json` ou `jsconfig.json` le plus proche, puis les noms des paquets locaux avec `exports`, `main` et `module`. Un import `#` utilise d’abord le champ `imports` du `package.json` le plus proche. Une cible de `package.json` absente d’un dossier de compilation comme `dist` est recherchée dans les sources du paquet.
- Les `extends` relatifs sont suivis sur quatre niveaux au maximum, y compris avec `diff` et `pr`. Un nom de paquet comme `"extends": "@acme/tsconfig/base.json"` n’est pas pris en charge. Les alias définis uniquement dans ce fichier restent non résolus.
- Une source de plus de 200 000 jetons est ignorée et signalée par `token_limit_exceeded` sans interrompre l’analyse. Si l’analyse de plusieurs modules trouve des imports non résolus mais aucun lien, `check` renvoie `indeterminate`.
- Le tableau facultatif `exclude_paths` de la politique, par exemple `["packages/legacy", "**/*.stories.ts"]`, retire des fichiers ou des dossiers de la capture portable. Le profil Rust l’ignore, tout comme `inspect` et `reconcile`.

Le profil portable reste consultatif. `check --strict` ne réussit jamais avec ce profil, même si tous les imports sont résolus. Voir les [langages reconnus et leurs limites](../../crates/capture/PORTABLE.md).
