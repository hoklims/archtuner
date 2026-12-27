# Politique et agents

[README](../../README.fr.md) · [English](../agents.md)

Le champ JSON `settings` des scans et des instantanés indique l’origine et l’empreinte des trois réglages. Les commandes à état gardent les paramètres fournis par l’hôte. Vérifie `ignored_project_files` pour identifier les fichiers locaux ignorés. Quand le moteur reste en observation, `snapshot.observation` précise le seuil, le compteur, le nombre attendu et le motif. Relancer le même état source ne fait pas progresser le compteur.

```sh
archtuner init .
archtuner mcp-config . --client codex
archtuner watch --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json
```

La première commande crée trois fichiers de configuration sous `.archtuner` sans écraser les fichiers existants. La seconde affiche le bloc TOML à intégrer dans Codex. Elle accepte également `vscode`, `cursor` et `claude`. La troisième surveille le projet tant que le processus reste lancé.

## Vérifier un changement avant que tu le relises

`arch_diff` dit à l’agent si son travail en cours ferme un cycle de dépendances ou enfreint une règle du projet, comme [un lien que tu interdis](checks.md#séparer-deux-parties-du-projet), fichiers non commités compris. Ajoute ceci aux règles de ton projet :

> Avant de rendre un changement, appelle arch_diff avec le commit ou la branche d’où le travail est parti. Sur `regression`, corrige le lien indiqué, puis redemande. `indeterminate` est un doute, pas un accord : lis ses raisons et signale-les.

La réponse contient un `status`, un `summary`, le chemin de chaque nouveau cycle avec fichiers et lignes, les règles enfreintes avec le lien et ta raison, et les raisons de chaque doute. L’outil lit tout le dépôt Git, n’y écrit rien et n’exécute aucun code du projet. Tu obtiens la même réponse avec

```sh
archtuner pr --base main --worktree
```

Avec `HEAD` comme base, seuls les changements non commités comptent. Quand Git n’enregistre pas les réglages de `.archtuner`, les modifier ne laisse aucune trace : `arch_diff` refuse alors de répondre jusqu’à ce qu’une personne redémarre le serveur. [Ce que veut dire chaque état](comparing.md)

Rien n’oblige un agent à l’appeler. Garde [le contrôle en CI](../../README.fr.md#relire-les-pr-en-ci) pour cela.

## Suivre un plan

L’agent doit lire `arch_events` ou écouter `arch://local/signals`. Le serveur ne réveille pas un agent arrêté. Une recommandation consultative demande une revue. Vérifier un changement avec `--runner` exécute du code du projet et nécessite un environnement de confiance. Voir le [protocole MCP](../../crates/protocol/README.md) et le [solveur](../../crates/search/README.md).
