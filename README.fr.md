<div align="center">

# ArchTuner

**Vois comment ton code dépend vraiment de lui-même. Repère les nouveaux cycles avant de merger.**

[![CI](https://github.com/hoklims/archtuner/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hoklims/archtuner/actions/workflows/ci.yml)
[![Version](https://img.shields.io/github/v/release/hoklims/archtuner)](https://github.com/hoklims/archtuner/releases/latest)
[![Licence MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)

[Installer](#installer) · [Premier essai](#premier-essai) · [Documentation](#documentation) · [English](README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/map-dark.png">
  <img src="docs/assets/map-light.png" width="920" alt="Carte interactive du code source d’ArchTuner : 49 modules et 130 dépendances, avec les modules en cycle entourés en orange">
</picture>

<sub>La carte du code source d’ArchTuner, produite par ArchTuner.</sub>

</div>

ArchTuner est un exécutable local. Donne-lui un dépôt : il cartographie les dépendances entre fichiers, localise les cycles à la ligne près et compare deux commits. Il peut aussi classer des refactorisations possibles et fournir ses résultats à un agent de code.

- **Local.** Aucun compte, et une analyse n’exécute jamais le code de ton projet.
- **Précis.** Les liens et les cycles indiquent un fichier et une ligne.
- **Honnête.** Ce qu’il ne sait pas résoudre est compté et signalé. Quand une comparaison manque de preuves, le verdict est `indeterminate`, pas un feu vert.

## Il nous a repérés en premier

L’ajout de TypeScript a créé un cycle dans ArchTuner lui-même. Les tests et la CI passaient. La comparaison des deux commits a montré le problème :

```console
$ archtuner diff v0.18.0 4cea1f8 --markdown

ArchTuner · Comparison · Regression detected

Observed             Base   Head
Modules                47     48
Dependency pairs      124    128
Modules in cycles      10     12

portable/js_config.rs:6 → portable/resolve.rs:3 → portable/js_config.rs
```

<sub>Sortie abrégée et remise en forme. La [correction](https://github.com/hoklims/archtuner/pull/7) a déplacé deux fonctions utilitaires.</sub>

## Installer

Télécharge l’archive pour Linux, macOS ou Windows depuis la [dernière version](https://github.com/hoklims/archtuner/releases/latest) et place l’exécutable dans ton PATH. Par exemple, sous Linux x64 :

```sh
curl -fsSL https://github.com/hoklims/archtuner/releases/latest/download/archtuner-x86_64-unknown-linux-gnu.tar.gz | tar -xz archtuner
./archtuner --version
```

Ou compile-le avec une version stable récente de Rust et un compilateur C :

```sh
cargo install --locked --git https://github.com/hoklims/archtuner archtuner
```

Chaque version fournit un fichier `SHA256SUMS`. Les binaires ne sont ni signés ni notariés.

## Premier essai

Lance la commande depuis le dossier de ton projet. Elle n’écrit rien sur le disque :

```sh
archtuner
```

```text
ArchTuner   49 modules   130 dependencies   syn-rust-local-default-v1
Drift 61.72–61.73/100 (lower is better)   10 modules in cycles   hard rules: pass
Cycle: crates/capture/src/graph.rs:2 → crates/capture/src/cargo.rs:2 → crates/capture/src/lib.rs:14 → …
```

Choisis ensuite selon ton besoin :

| Je veux… | Commande |
|---|---|
| Explorer une carte interactive hors ligne | `archtuner scan . --out rapport`, puis ouvrir `rapport/architecture.html` |
| Voir ce que change ma branche | `archtuner pr --base origin/main` |
| Comparer deux commits | `archtuner diff v1.0.0 HEAD` |
| Relire une PR GitHub | `archtuner pr 42 --repo owner/repo` |
| Échouer si la dérive dépasse un budget | `archtuner check . --max-drift 50` |
| Interdire à une partie du projet d’en utiliser une autre | Une ligne dans `.archtuner/policy.json`, [expliquée ici](docs/fr/checks.md#séparer-deux-parties-du-projet) |
| Classer des refactorisations possibles | `archtuner optimize --root . --state ../etat --out ../plan` |

La **dérive** réunit trois mesures dans un score de 0 à 100 : les modules en cycle, la portée d’un changement et le plus grand nombre de dépendances sortantes. Plus elle est basse, mieux c’est. Compare-la à ton propre point de départ plutôt qu’à un autre projet. [Lire un contrôle](docs/fr/checks.md)

## Relire les PR en CI

Ce job GitHub Actions écrit une revue dans le résumé du job. Il n’échoue que sur une régression de structure, comme un nouveau cycle ou un lien que tu [interdis](docs/fr/checks.md#séparer-deux-parties-du-projet) :

```yaml
name: Architecture
on: pull_request
permissions:
  contents: read
jobs:
  archtuner:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Install ArchTuner
        run: curl -fsSL https://github.com/hoklims/archtuner/releases/latest/download/archtuner-x86_64-unknown-linux-gnu.tar.gz | tar -xz -C "$RUNNER_TEMP" archtuner
      - name: Compare with the target branch
        env:
          BASE: ${{ github.event.pull_request.base.sha }}
          HEAD: ${{ github.event.pull_request.head.sha }}
        run: |
          "$RUNNER_TEMP/archtuner" pr --base "$BASE" --head "$HEAD" --out "$RUNNER_TEMP/review" --markdown >> "$GITHUB_STEP_SUMMARY"
          jq -e '.status != "regression"' "$RUNNER_TEMP/review/comparison.json"
```

L’option `--fail-on-regression`, plus stricte, échoue aussi sur `indeterminate`. En TypeScript et JavaScript, cela n’arrive que si le changement peut cacher un nouveau cycle ou un lien interdit, et le rapport nomme le fichier à regarder. Dans les autres langages hors Rust, c’est le résultat habituel dès qu’un fichier source change. Si ton dépôt accepte des contributions externes, fixe une version et fournis ta propre politique. [Comparer des commits et des PR](docs/fr/comparing.md)

## Ce qu’il comprend

| Projet | Prise en charge |
|---|---|
| **Rust** avec un `Cargo.toml`, à la racine ou dans des dossiers à côté d’autres langages | Imports, chemins qualifiés, de nombreux appels de méthodes et macros standard. Lecture de la syntaxe, sans compilation. [Détails](docs/fr/rust.md) |
| **TypeScript, JavaScript** | Imports statiques, workspaces, `exports`, imports `#`, `paths` de `tsconfig` et `extends` relatifs. [Détails](docs/fr/typescript.md) |
| **Python, Go, Ruby, Java, PHP, C#, C, C++** | Imports statiques courants entre fichiers locaux. [Détails, en anglais](crates/capture/PORTABLE.md) |
| **Tout le reste** | Fournis un [graphe de modules](docs/contrats/module-graph.schema.json) en JSON. |

Ajoute `--portable` pour un dépôt mixte avec un `Cargo.toml` à la racine.

## Travailler avec un agent de code

Un agent peut vérifier son changement avant que tu le relises : ferme-t-il un cycle ou franchit-il une limite que tu as fixée, et où ? ArchTuner inclut un serveur MCP local avec dix outils. Affiche la configuration de ton client, relis-la, puis ajoute-la à tes réglages :

```sh
archtuner mcp-config . --client claude   # ou codex, cursor, vscode
```

L’agent peut alors appeler `arch_diff` sur son travail en cours, lire le graphe et demander un plan. `archtuner diff --worktree` te donne la même réponse. Le serveur ne modifie jamais ton code. L’exécution des tests du projet reste désactivée tant que tu ne l’actives pas. [Politique et agents](docs/fr/agents.md)

## Connaître les limites

- L’analyse est statique. Les dépendances créées à l’exécution, par injection ou dans du code généré peuvent manquer.
- Hors Rust, les résultats sont consultatifs. `check --strict` n’y réussit jamais.
- Le rapport de recommandations n’affiche des gains de temps qu’avec tes propres hypothèses. Ce sont des estimations, pas des mesures. La sortie JSON les contient toujours.
- Les rapports contiennent des chemins de fichiers et des noms tirés du code. Relis-les avant de les partager.

## Documentation

| Guide | Contenu |
|---|---|
| [Analyses, contrôles et couverture](docs/fr/checks.md) | Résultats, codes de sortie, dérive, seuils et liens interdits |
| [Comparer des commits et des PR](docs/fr/comparing.md) | Verdicts, renommages, limites et CI |
| [Préparer une refactorisation](docs/fr/planning.md) | Recommandations et vérification d’un résultat face à sa prévision |
| [Politique et agents](docs/fr/agents.md) | Réglages, MCP et surveillance |
| [Rust](docs/fr/rust.md) · [TypeScript](docs/fr/typescript.md) · [Autres langages, en anglais](crates/capture/PORTABLE.md) | Ce qui est résolu et ce qui ne l’est pas |
| [Essai sur ArchTuner, en anglais](docs/self-review.md) | Une première expérience sur ce dépôt, avec ses données |
| [Solveur](crates/search/README.md) · [Protocole](crates/protocol/README.md) · [Capture Rust](crates/capture/README.md) | Fonctionnement interne |

Les notes de version sont sur la [page des versions](https://github.com/hoklims/archtuner/releases).

## Contribuer

Les signalements de bugs et les PR sont bienvenus, si possible avec un petit exemple qui reproduit le problème. Voir [CONTRIBUTING.md](CONTRIBUTING.md), en anglais.

## Crédits

Les diagrammes et le format d’architecture d’ArchTuner s’appuient sur **[Archify](https://github.com/tt-a1i/archify)** de tt-a1i, lui-même fondé sur le travail de [Cocoon AI](https://github.com/Cocoon-AI/architecture-diagram-generator). Le graphe de dépendances suit le contrat [Archify Code Analysis](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json) de theshyfan et tt-a1i. Le rendu en Rust adapte la géométrie, les masques et les thèmes d’[Archify 2.6.0](https://github.com/tt-a1i/archify/tree/v2.6.0). L’analyseur Python d’origine n’est pas inclus. L’idée de préparer le code au changement suivant reprend la [refactorisation préparatoire](https://martinfowler.com/articles/preparatory-refactoring-example.html) de Martin Fowler.

[Licence MIT](LICENSE) · [Licence Archify](licences/Archify-MIT.txt) · [Licence Code Analysis](licences/Code-Analysis-MIT.txt) et [mentions](licences/Code-Analysis-NOTICE.txt) · [Dépendances Rust](licences/Rust-dependencies.txt)
