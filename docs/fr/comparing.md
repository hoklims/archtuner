# Comparer des commits et des PR

[README](../../README.fr.md) · [English](../comparing.md)

```sh
archtuner diff v0.2.0 v0.3.0 --out comparaison
archtuner pr --base origin/main --head HEAD --markdown
archtuner pr 1 --repo hoklims/archtuner --out revue
archtuner diff --before capture-a --after capture-b --json
```

`diff` compare directement deux commits. La commande `pr` compare la branche proposée à son ancêtre commun avec la branche cible. Elle isole ainsi les changements de la PR. Le mode local exige les deux révisions et un Git récent prenant en charge `--no-lazy-fetch`. Il ne modifie ni la branche, ni l’index, ni les fichiers en cours. Les liens symboliques vers des sources, des manifestes ou des réglages, les sous-modules et les chemins non portables sont refusés. Les autres liens symboliques sont ignorés.

Seul un numéro ou une URL de PR GitHub déclenche une lecture en ligne. Il faut alors la CLI GitHub `gh` et un accès Git HTTPS. Les révisions manquantes sont récupérées dans un dépôt temporaire. Aucun commentaire n’est publié. Avec `--root DIR`, choisis un autre dépôt local.

Le dossier de sortie doit être neuf. Ouvre `architecture.html` pour voir les deux versions, lis `summary.md` pour la revue et utilise `comparison.json` pour la CI. Le premier lien d’un cycle signalé indique le fichier et la ligne à examiner sur la branche proposée. Une réorganisation de fichiers reconnue par Git est prise en compte dans le bilan. Deux répertoires issus de `scan --out` en version 0.4 se comparent aussi hors Git, avec détection des renommages à contenu identique et unique.

| État | Interprétation |
|---|---|
| `clear` | Aucune nouvelle régression observée dans le périmètre analysé. Des cycles peuvent déjà exister. |
| `regression` | Nouveau groupe cyclique, groupe élargi, nouveau lien interne fermant un cycle ou nouvelle violation d’une règle obligatoire. |
| `indeterminate` | La couverture ou les réglages ne permettent pas de conclure. Un cycle perdu faute de visibilité reste incertain. Un cycle qui apparaît quand un import non résolu du même fichier disparaît l’est aussi. Avec le profil portable, un paquet externe toujours importé ne masque pas un nouveau cycle. |

Si des fichiers ajoutés après détection des renommages agrandissent un groupe cyclique, le rapport signale la régression même si un ancien import devient visible en même temps. Le champ `edges.newly_observed` isole les liens de `edges.added` qui pourraient déjà exister entre anciens fichiers. L’écart de score reste indisponible si la couverture est incomplète.

Par défaut, un rapport produit avec succès renvoie 0. Avec `--fail-on-regression`, les deux derniers états renvoient 1 après écriture du rapport. Avec le profil portable, modifier une source analysée donne `indeterminate` si aucune régression n’est trouvée. Cette option y bloque donc la plupart des PR. Pour échouer seulement sur une régression, teste `status` dans `comparison.json`, comme dans [l’exemple du README](../../README.fr.md#relire-les-pr-en-ci). En cas d’erreur d’entrée, la commande échoue aussi. Pour obtenir un résumé de PR dans GitHub Actions, fournir les deux SHA et leur historique, puis lancer un binaire de confiance avec une politique approuvée.

```sh
archtuner pr --base "$BASE_SHA" --head "$HEAD_SHA" --policy "$POLICY_PATH" --markdown --fail-on-regression >> "$GITHUB_STEP_SUMMARY"
```

Chaque commit fournit ses propres réglages par défaut. Les options `--policy`, `--forecast` et `--catalog` appliquent des fichiers communs aux deux côtés. Le rapport suspend la comparaison de dérive si les profils, les versions du moteur, les réglages ou la couverture ne permettent pas une comparaison fiable. Le score seul ne déclenche pas une régression.

Le volet « Localiser les cycles par révision » donne les lignes à examiner de chaque côté. Le JSON contient un chemin fermé par groupe dans `cycles.evidence.base` et `cycles.evidence.head`, y compris pour un cycle déjà présent ou disparu. Les lignes du côté de départ conservent le nom du fichier avant renommage.
