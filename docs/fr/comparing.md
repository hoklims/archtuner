# Comparer des commits et des PR

[README](../../README.fr.md) · [English](../comparing.md)

```sh
archtuner diff --worktree
archtuner diff v0.2.0 v0.3.0 --out comparaison
archtuner pr --base origin/main --head HEAD --markdown
archtuner pr 1 --repo hoklims/archtuner --out revue
archtuner diff --before capture-a --after capture-b --json
```

`diff` compare directement deux commits. La commande `pr` compare la branche proposée à son ancêtre commun avec la branche cible. Elle isole ainsi les changements de la PR. Le mode local exige les deux révisions et un Git récent prenant en charge `--no-lazy-fetch`. Il ne modifie ni la branche, ni l’index, ni les fichiers en cours. Les liens symboliques vers des sources, des manifestes ou des réglages, les sous-modules et les chemins non portables sont refusés. Les autres liens symboliques sont ignorés.

`--worktree` prend les fichiers tels qu’ils sont maintenant, commités ou non. Les nouveaux comptent, ceux que Git ignore non. `diff --worktree` les compare au dernier commit, `diff BASE --worktree` à un autre, et `pr --base main --worktree` au point de départ de la branche. La réponse est celle qu’on aurait en commitant tout. Rien n’est écrit dans le projet, et aucun filtre, hook ou moniteur de Git ne s’exécute. Un fichier qu’un filtre transformerait est donc lu tel qu’il est sur le disque. Les fichiers marqués `assume-unchanged` ou `skip-worktree` comptent comme inchangés, comme pour Git, et un dépôt placé dans le projet est laissé de côté. Les réglages de `.archtuner` que Git ignore valent pour les deux versions. Sinon, chaque version lit les siens : ceux à la racine du dépôt, ou à défaut ceux du dossier donné avec `--root`, dont les chemins partent alors de ce dossier. Quand les premiers remplacent les seconds, la réponse le dit. Pendant une fusion, résous et indexe d’abord les conflits. Avec un index clairsemé (`sparse index`), Git peut mettre à jour la date de ses propres objets. Les [agents de code](agents.md#vérifier-un-changement-avant-que-tu-le-relises) obtiennent la même comparaison.

Seul un numéro ou une URL de PR GitHub déclenche une lecture en ligne. Il faut alors la CLI GitHub `gh` et un accès Git HTTPS. Les révisions manquantes sont récupérées dans un dépôt temporaire. Aucun commentaire n’est publié. Avec `--root DIR`, choisis un autre dépôt local.

Le dossier de sortie doit être neuf. Ouvre `architecture.html` pour voir les deux versions, lis `summary.md` pour la revue et utilise `comparison.json` pour la CI. Le premier lien d’un cycle signalé indique le fichier et la ligne à examiner sur la branche proposée. Une réorganisation de fichiers reconnue par Git est prise en compte dans le bilan. Deux répertoires issus de `scan --out` en version 0.4 se comparent aussi hors Git, avec détection des renommages à contenu identique et unique.

| État | Interprétation |
|---|---|
| `clear` | Aucune nouvelle régression observée dans le périmètre analysé. Cela signifie « pas de nouveau cycle ni de nouveau lien interdit », pas « correction confirmée » : il peut déjà en exister, et un cycle disparu d’une capture portable reste dans `cycles.uncertain`. |
| `regression` | Nouveau groupe cyclique, groupe élargi, nouveau lien interne fermant un cycle, nouveau lien que le projet [interdit](checks.md#séparer-deux-parties-du-projet) ou nouvelle violation d’une règle obligatoire. |
| `indeterminate` | La couverture ou les réglages ne permettent pas de conclure. Un cycle perdu faute de visibilité reste incertain. Un cycle qui apparaît quand un import non résolu du même fichier disparaît l’est aussi. Avec le profil portable, un paquet externe toujours importé ne masque pas un nouveau cycle. En TypeScript et JavaScript, un paquet déclaré qui disparaît non plus. |

### TypeScript et JavaScript

ArchTuner ne peut pas résoudre tous les imports, par exemple `import(name)` ou un alias défini dans un bundler. D’autres ont plusieurs cibles, comme `b.ts` et `b.ios.ts`, ou une par condition d’un `package.json`. Un tel import peut mener à n’importe quel fichier du projet. La comparaison ne doute que de ce que le changement touche : les imports qu’il ne modifie pas et n’atteint pas ne comptent pas. Dans le JSON, `doubts` donne chaque raison avec le fichier et la ligne qui l’expliquent.

| `reason` | Signification |
|---|---|
| `open_import_changed` | Le changement ajoute, déplace ou modifie un tel import, ses réglages, ou un fichier qui contient un import calculé. |
| `new_link_reaches_open_import` | Un nouveau lien, ou un lien d’un fichier déplacé, mène à un tel import. `link` le donne. |
| `unread_file_changed` | Un fichier modifié n’est pas lu, par exemple un fichier `.vue`, généré, trop gros ou d’un type inconnu qu’un import nomme, et `open` donne un import qui pourrait y mener. Un test ne compte que s’il ramène au programme et qu’un import y mène, peut le nommer ou mène à un fichier non lu. |
| `language_without_open_imports` | Le changement touche un autre langage, `go.mod`, ou ce qu’un `Cargo.toml` dit des liens. Rust ne crée pas ce doute quand [tous ses imports sont résolus](#rust). Sinon, `detail` vaut `unresolved_rust_imports`. |
| `hard_rule_not_decided` | Une règle obligatoire de la politique ne peut pas être vérifiée. |
| `open_imports_not_listed` | Une capture ne liste pas ces imports, ou en compte plus de 1 000. |
| `forbidden_link_newly_visible` | Un lien que le projet interdit est nouveau, ou existait déjà sans pouvoir être vu. `to` et `rule` le donnent. |
| `rule_removed` | Le changement retire `rule` ou modifie ses chemins. `detail` est la raison qu’elle donnait. |
| `rule_without_effect` | Avec ce changement, aucun fichier ne correspond à une partie de `rule`, qui ne protège donc rien. |
| `type_import_in_rule` | Un import de types nouveau ou déplacé ne peut pas être résolu, et pourrait enfreindre `rule`. |
| `unread_file_in_rule` | Un fichier modifié mais non lu, comme un fichier `.vue` ou `.kt`, pourrait enfreindre `rule`. |

Les cinq dernières viennent de [tes propres règles](checks.md#séparer-deux-parties-du-projet), dans tous les langages. Les paquets déclarés, les modules de Node.js, les styles et les images ne créent aucun doute, et la modification d’un fichier de données comme `.yml` ou `.sql` non plus. Certains changements restent invisibles :

- Les captures enregistrées ne gardent pas trace des fichiers écartés, comme les fichiers `.vue` et les dossiers générés. Compare des commits pour les voir.
- Des fichiers non lus, comme deux fichiers `.vue`, peuvent former un cycle entre eux. Sans import non résolu dans les fichiers lus, les modifier ne crée aucun doute.
- Les réglages de Vite, webpack ou Babel, et un `tsconfig` hérité d’un paquet, ne sont pas lus. Modifier leur seul contenu ne crée aucun doute.
- Un import calculé peut recevoir une nouvelle valeur d’un fichier modifié sans nouveau lien.
- Un import calculé est supposé ne pas charger un test. Un fichier généré non plus, ni un alias dont la dernière partie n’est pas le nom du test. Seul un import qui nomme `x.test.ts` le charge.
- Un paquet déclaré avec une vraie version compte comme externe, même si un dossier non lu contient un paquet de ce nom. Les noms fréquents de ces dossiers, comme `keys`, font exception.
- Les réglages d’un bundler peuvent remplacer un paquet déclaré ou un module de Node.js par un fichier du projet.
- Un fichier de `dist`, `build` ou `out` qu’un `package.json` nomme est supposé compilé depuis les sources lues, même s’il est écrit à la main ou s’il vient d’un fichier non lu.
- Le `package.json` d’un dossier non lu, comme `vendor/x/package.json`, peut changer ce vers quoi il mène. Les champs que seuls certains outils utilisent, comme `svelte` ou `source`, ne sont pas suivis.
- Des formes très rares peuvent échapper, comme `require` écrit avec une séquence d’échappement, un fichier de plateforme tel que `b.ios.ts` trop gros pour être lu, ou deux conditions d’un `package.json` qui échangent seulement leur place.
- Du code peut charger des fichiers avec un chargeur qu’il construit lui-même ou obtient indirectement, par exemple avec la classe `Module` de Node.js ou une liste de noms calculée pour `define` d’AMD.

### Rust

Un module Rust et les modules qu’il contient s’utilisent souvent l’un l’autre : `mod part;` et un appel à `part::run()` d’un côté, `use super::*` de l’autre. Un cycle qui reste à l’intérieur du module situé à son sommet n’est pas signalé, ni comme nouveau, ni comme agrandissement d’un autre. Ce sommet peut aussi être la racine de la crate, `lib.rs` ou `main.rs`, que ses modules utilisent avec `crate::`. Un cycle qui passe par un autre module, comme `a.rs` → `x.rs` → `a/part.rs` → `a.rs` quand rien dans le cycle ne contient `x.rs`, est signalé avec tous ses liens. Un nom qu’un module ne fait que transmettre, par exemple avec `pub use users::User;`, compte comme un usage du fichier qui le définit : quand `orders.rs` le prend avec `use super::User;` et que `users.rs` utilise `orders.rs`, les deux fichiers forment un cycle signalé, avec un chemin qui passe par ce module. Après `use super::*`, un mot du fichier peut seulement suggérer un tel usage, par exemple dans une macro, un motif ou une méthode de trait. Un cycle qui en dépend est dans `cycles.newly_observed`, et la réponse est `indeterminate` sauf si un autre cycle est certain. Un nom que seul le texte d’une macro du projet utilise reste invisible. Quand les cycles d’un projet sont trop denses pour être départagés en un temps borné, ils sont tous signalés. Ils le sont aussi quand ses modules transmettent trop de noms pour les suivre, et une modification de son code ne donne alors jamais `clear`. `cycles.inside_rust_modules` compte, de chaque côté, les modules pris seulement dans des cycles écartés ainsi. Le score, `cycle_modules` et la carte les comptent toujours.

Dans un dépôt sans `Cargo.toml` à la racine, le Rust de chaque dossier qui en contient un est [lu comme un projet à la racine](rust.md#projets-dans-un-dossier), et le reste avec le profil portable. Une modification de ce Rust peut donner `clear` une fois tous ses imports résolus, sauf si un nouveau lien mène à un chemin sans cible connue. Un nouveau lien qui vient d’un appel de méthode dans un fichier inchangé pouvait déjà exister sans être vu : il ne compte pas comme nouveau. Quand un seul côté a pu lire un fichier avec son `Cargo.toml`, la comparaison reste `indeterminate` avec `different readings of Rust` : des liens vus pour la première fois ne passent pas pour nouveaux.

Si des fichiers ajoutés après détection des renommages agrandissent un groupe cyclique, le rapport signale la régression même si un ancien import devient visible en même temps. Le champ `edges.newly_observed` isole les liens de `edges.added` qui pourraient déjà exister entre anciens fichiers. L’écart de score reste indisponible si la couverture est incomplète.

Par défaut, un rapport produit avec succès renvoie 0. Avec `--fail-on-regression`, les deux derniers états renvoient 1 après écriture du rapport. Avec le profil portable, modifier une source autre que TypeScript, JavaScript ou [Rust avec un `Cargo.toml`](#rust) donne `indeterminate` si aucune régression n’est trouvée. Pour ces langages, cette option bloque donc la plupart des PR. Pour échouer seulement sur une régression, teste `status` dans `comparison.json`, comme dans [l’exemple du README](../../README.fr.md#relire-les-pr-en-ci). En cas d’erreur d’entrée, la commande échoue aussi. Pour obtenir un résumé de PR dans GitHub Actions, fournir les deux SHA et leur historique, puis lancer un binaire de confiance avec une politique approuvée.

```sh
archtuner pr --base "$BASE_SHA" --head "$HEAD_SHA" --policy "$POLICY_PATH" --markdown --fail-on-regression >> "$GITHUB_STEP_SUMMARY"
```

Chaque commit fournit ses propres réglages par défaut. Les options `--policy`, `--forecast` et `--catalog` appliquent des fichiers communs aux deux côtés. Le rapport suspend la comparaison de dérive si les profils, les versions du moteur, les réglages ou la couverture ne permettent pas une comparaison fiable. Le score seul ne déclenche pas une régression.

Le volet « Localiser les cycles par révision » donne les lignes à examiner de chaque côté. Le JSON contient un chemin fermé par groupe dans `cycles.evidence.base` et `cycles.evidence.head`, y compris pour un cycle déjà présent ou disparu. Les lignes du côté de départ conservent le nom du fichier avant renommage.
