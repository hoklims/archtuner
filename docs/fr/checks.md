# Analyses, contrôles et couverture

[README](../../README.fr.md) · [English](../checks.md)

## Résultats et seuils

```sh
archtuner
archtuner scan . --out archtuner-report
archtuner check . --max-drift 50 --json
archtuner check . --strict --max-drift 50 --json
```

La première commande affiche un résumé sans écrire sur disque ni exécuter le projet. La deuxième produit une carte interactive hors ligne dans `archtuner-report/architecture.html`. Choisis un nouveau dossier à chaque export. La troisième échoue si la borne haute dépasse 50 sur 100, si la couverture des métriques est insuffisante ou si une règle obligatoire est violée ou indécidable.

La quatrième exige en plus un inventaire complet des imports du profil choisi. Le champ JSON `check_status` vaut `pass` (code 0), `fail` (code 1) ou `indeterminate` (code 1). Une violation établie reste prioritaire. En mode strict, si les imports sont incomplets et qu’aucune violation n’est établie, le résultat est indéterminé. Le profil portable reste consultatif. Une couverture des métriques de 100 % ne garantit pas la résolution des imports.

Dans `scan` et `check`, le chemin `src/a.rs:1 → src/b.rs:2 → src/a.rs` indique la ligne de chaque dépendance d’un cycle. Le tableau JSON `cycle_witness` fournit `from`, `to`, `file` et `line` pour chaque étape. Il est vide si aucun cycle n’est observé et vaut `null` pour une carte sans score. Les cinq premiers problèmes d’import figurent dans `import_issues`. Le graphe exporté contient les diagnostics collectés dans `unresolved.items`.

**Plus la dérive est basse, mieux c’est.** Par défaut les cycles pèsent 45 %, la propagation des changements 35 % et le nombre maximal de dépendances sortantes 20 %. Une valeur de 4 527 en JSON correspond à 45,27 sur 100. Le score porte sur les liens observés. Consulte aussi les imports non résolus.

Le profil Cargo exploite la syntaxe Rust, à la racine ou [dans les dossiers](rust.md#projets-dans-un-dossier) d’un dépôt mixte. Le [profil portable](../../crates/capture/PORTABLE.md) reconnaît des motifs locaux dans 11 langages et reste consultatif. Ajoute `--portable` sur un dépôt mixte qui contient un Cargo.toml à la racine.

## Séparer deux parties du projet

Écris une fois qu’une partie du projet ne doit pas en utiliser une autre, et ArchTuner signale chaque lien qui le fait. Lance `archtuner init .` si `.archtuner/policy.json` n’existe pas encore, puis ajoutes-y une ligne par règle :

```json
"forbid_links": [
  { "from": "src/ui", "to": "src/data", "reason": "Les écrans passent par les services." },
  { "from": "src/facturation", "to": "src/boutique", "reason": "La facturation reste indépendante." }
]
```

`from` et `to` sont un dossier, un fichier ou un motif comme `**/*.view.ts`, écrits depuis le dossier qui contient `.archtuner`. Dans une politique donnée avec `--policy`, ils partent du dossier du projet, ou de la racine du dépôt pour une comparaison. Une règle couvre tout ce qui est sous un dossier, dans un seul sens.

- **Une comparaison juge le changement.** Dans `diff`, `pr` et [`arch_diff`](agents.md#vérifier-un-changement-avant-que-tu-le-relises), un nouveau lien interdit est une `regression`, avec son fichier, sa ligne et ta raison. Les liens déjà là sont comptés, jamais reprochés à un nouveau changement. Un fichier déplacé suit les règles de son nouvel emplacement.
- **`scan` et `check` jugent tout le projet.** Ils listent les liens interdits, anciens compris, et `check` échoue s’il y en a un. En CI, utilise `pr` tant qu’il reste des liens anciens. Ils comptent aussi les imports non résolus qui pourraient enfreindre une règle sans être vus, ce que `check` accepte, mais pas les fichiers qui ne sont pas lus. En Go, l’import d’un paquet de plusieurs fichiers en fait partie.
- **Une règle qui ne protège rien est signalée**, par exemple si un nom est faux ou si un dossier a bougé. Un changement qui la rend inutile est `indeterminate`, comme celui qui retire une règle, et `check` ne réussit pas.
- **Les conseils suivent les règles que tu leur donnes.** Avec `--policy .archtuner/policy.json`, `optimize` ne propose ni un lien qu’elles interdisent, ni une fusion des deux parties. Sans cette option, une note dit qu’elles sont ignorées.

Limites :

- Seuls les liens directs comptent. Si `src/ui` utilise `src/commun`, qui utilise `src/data`, aucune règle n’est enfreinte.
- Un import de types seuls compte comme un lien : le changer en import réel n’en ajoute aucun. Un lien que du code Rust crée sans `use` aussi, quand ArchTuner [le résout](rust.md).
- Quand une partie contient l’autre, comme `src` et `src/data`, la plus petite peut toujours s’utiliser elle-même.
- Seuls les liens entre fichiers de code comptent. Importer un style, une image ou un fichier JSON n’enfreint aucune règle.
- Une règle voit ce que montre la carte. Un import qu’ArchTuner ne peut pas résoudre crée un doute, comme un fichier modifié de `from` qui n’est pas lu, par exemple `.vue` ou `.kt`. Certains liens ne laissent aucune trace : en Rust, le corps d’une macro du projet, un fichier ajouté avec `include!` ou du code derrière une feature désactivée, et ailleurs un alias défini dans un bundler, un script dans une page HTML, `new Worker(new URL(…))`, `/// <reference path>` ou un dossier atteint par un lien symbolique.
- Les tests ne sont pas lus, donc les règles ne les couvrent pas.
- Git reconnaît un fichier déplacé à son contenu. Si l’essentiel change en même temps, ses anciens liens comptent comme nouveaux.
- En Rust, `src/ui.rs` n’est pas dans le dossier `src/ui`. Le motif `src/ui*` couvre les deux.

## Comprendre la couverture des imports

Le profil Rust reconnaît les variantes d’un enum local importées avec `*` lorsqu’un usage actif, visible et non masqué en apporte la preuve. Il suit aussi les alias externes et les réexportations simples. `scan --json` et `check --json` donnent les totaux dans `import_coverage`. Même avec zéro import non résolu, `limitations` peut signaler un script de construction ou des imports de bloc dont la portée reste incertaine. Dans ce cas, le contrôle strict reste indéterminé en l’absence de violation établie.
