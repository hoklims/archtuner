# Politique et agents

[README](../../README.fr.md) · [English](../agents.md)

Le champ JSON `settings` des scans et des instantanés indique l’origine et l’empreinte des trois réglages. Les commandes à état gardent les paramètres fournis par l’hôte. Vérifie `ignored_project_files` pour identifier les fichiers locaux ignorés. Quand le moteur reste en observation, `snapshot.observation` précise le seuil, le compteur, le nombre attendu et le motif. Relancer le même état source ne fait pas progresser le compteur.

```sh
archtuner init .
archtuner mcp-config . --client codex
archtuner watch --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json
```

La première commande crée trois fichiers de configuration sous `.archtuner` sans écraser les fichiers existants. La seconde affiche le bloc TOML à intégrer dans Codex. Elle accepte également `vscode`, `cursor` et `claude`. La troisième surveille le projet tant que le processus reste lancé.

L’agent doit lire `arch_events` ou écouter `arch://local/signals`. Le serveur ne réveille pas un agent arrêté. Une recommandation consultative demande une revue. Vérifier un changement avec `--runner` exécute du code du projet et nécessite un environnement de confiance. Voir le [protocole MCP](../../crates/protocol/README.md) et le [solveur](../../crates/search/README.md).
