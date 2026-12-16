# ArchTuner

Un exécutable Rust pour cartographier les dépendances d’un projet, évaluer son architecture et comparer le coût de plusieurs refactorisations. [Télécharger la dernière version](https://github.com/hoklims/archtuner/releases/latest) · [Documentation complète](README.md) · [Licence MIT](LICENSE)

La représentation de l’architecture et les conventions de dessin viennent d’**[Archify](https://github.com/tt-a1i/archify)**, de tt-a1i et Cocoon AI. Le graphe suit le contrat **Archify Code Analysis** de theshyfan et tt-a1i. Les [licences et mentions d’origine](licences/) sont incluses.

[Essai sur ArchTuner lui-même](docs/self-review.md) · 13 modules dans des cycles avant refactorisation, 6 après. La borne haute de dérive est passée de 63,13 à 45,27 sur 100.

## Premier essai

Décompresse l’archive de ta plateforme, ajoute le dossier du binaire au PATH, puis ouvre un terminal à la racine du projet. Si tu disposes de Rust stable, Git et d’un compilateur C, tu peux aussi installer depuis les sources.

```sh
cargo install --locked --git https://github.com/hoklims/archtuner --tag v0.2.0 archtuner
```

```sh
archtuner
archtuner scan . --out archtuner-report
archtuner check . --max-drift 50 --json
```

La première commande affiche un résumé sans écrire sur disque ni exécuter le projet. La deuxième produit une carte interactive hors ligne dans `archtuner-report/architecture.html`. Choisis un nouveau dossier à chaque export. La troisième échoue si la borne haute dépasse 50 sur 100, si la couverture des métriques est insuffisante ou si une règle obligatoire est violée ou indécidable.

**Plus la dérive est basse, mieux c’est.** Par défaut les cycles pèsent 45 %, la propagation des changements 35 % et le nombre maximal de dépendances sortantes 20 %. Une valeur de 4 527 en JSON correspond à 45,27 sur 100. Le score porte sur les liens observés. Consulte aussi les imports non résolus.

Le profil Cargo exploite la syntaxe Rust. Le [profil portable](crates/capture/PORTABLE.md) reconnaît des motifs locaux dans 11 langages et reste consultatif. Ajoute `--portable` sur un dépôt mixte qui contient un Cargo.toml à la racine.

## Politique et agents

```sh
archtuner init .
archtuner mcp-config . --client codex
archtuner watch --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json
```

La première commande crée trois fichiers de configuration sous `.archtuner` sans écraser les fichiers existants. La seconde affiche le bloc TOML à intégrer dans Codex. Elle accepte également `vscode`, `cursor` et `claude`. La troisième surveille le projet tant que le processus reste lancé.

L’agent doit lire `arch_events` ou écouter `arch://local/signals`. Le serveur ne réveille pas un agent arrêté. Une recommandation consultative demande une revue. Vérifier un changement avec `--runner` exécute du code du projet et nécessite un environnement de confiance. Voir le [protocole MCP](crates/protocol/README.md) et le [solveur](crates/search/README.md).
