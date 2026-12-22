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

Le profil Cargo exploite la syntaxe Rust. Le [profil portable](../../crates/capture/PORTABLE.md) reconnaît des motifs locaux dans 11 langages et reste consultatif. Ajoute `--portable` sur un dépôt mixte qui contient un Cargo.toml à la racine.

## Comprendre la couverture des imports

Le profil Rust reconnaît les variantes d’un enum local importées avec `*` lorsqu’un usage actif, visible et non masqué en apporte la preuve. Il suit aussi les alias externes et les réexportations simples. `scan --json` et `check --json` donnent les totaux dans `import_coverage`. Même avec zéro import non résolu, `limitations` peut signaler un script de construction ou des imports de bloc dont la portée reste incertaine. Dans ce cas, le contrôle strict reste indéterminé en l’absence de violation établie.
