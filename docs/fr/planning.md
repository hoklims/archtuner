# Préparer et vérifier une refactorisation

[README](../../README.fr.md) · [English](../planning.md)

## Comparer les recommandations

```sh
archtuner optimize --root . --state ../etat-archtuner --max-nodes 500 --out ../options
archtuner simulate --graph docs/self/before.json --out ../decouverte
archtuner simulate --graph docs/self/before.json --catalog examples/self-catalog.json --forecast examples/self-forecast.json --out ../scenario
```

Ouvre `recommendations.md` dans chaque dossier. Le rapport compare le statu quo et jusqu’à trois interventions distinctes. Le gain les ordonne. Parmi les coupes découvertes et évaluées qui laissent autant de modules en cycle, un `import_directly` passe devant, car il ne déplace aucun code, puis vient la coupe qui a le moins d’usages observés, puis celle sans nom qui pourrait refermer une boucle. Le plan retenu est toujours affiché, pas toujours en premier. Les étapes écrites à la main dans un catalogue gardent leur place. Avec tes propres fréquences ou tes propres coûts dans la prévision, le gain décide seul. Avec les valeurs par défaut sous un nouveau `forecast_id`, les temps s’affichent et l’ordre reste celui des valeurs par défaut : une option à perte peut donc passer devant le plan retenu. `recommendations.by_uses` vaut `true` quand les usages ont changé les options affichées ou leur ordre, et le rapport le dit.

Sans prévision de ta part, le rapport montre le nombre minimal de fichiers concernés et les modules en cycle avant et après, sans aucun temps, car les hypothèses par défaut ne viennent pas de ton projet. Pour voir des temps estimés, copie `examples/default-forecast.json`, indique tes fréquences et tes coûts avec un nouveau `forecast_id`, puis passe le fichier avec `--forecast`. Le rapport sépare alors le coût maximal de migration, le risque et le gain net estimé du plan complet et de sa première étape. Les sorties JSON gardent toujours ces chiffres. Dans `decision.json` et dans la sortie d’`optimize` et de `watch`, `recommendations.default_forecast` indique quel cas s’applique. `simulate` et les réponses MCP ne le portent pas. Chaque option indique les liens visés et leurs lignes lorsqu’elles sont disponibles. Dans `decision.json`, `recommendations.options[].selected` désigne le plan retenu par le calcul. Seule la décision `search.decision` peut déclencher le parcours de vérification habituel. Les alternatives ne délivrent aucun droit d’écriture.

Sur le graphe historique, la découverte propose d’isoler une responsabilité partagée par plusieurs modules qui s’importent mutuellement. Vérifie dans le code que les imports désignent bien la même responsabilité. Avec le catalogue et la prévision fournis, les deux étapes valent ensemble **126,5 minutes** estimées sur 90 jours, dont **81,5 minutes** pour le premier lot pris isolément. Le lot reste sous le seuil de 120 minutes. Un surcoût uniforme de 7 minutes suffirait à faire passer le plan entier sous ce seuil. Ces valeurs modélisent une hypothèse économique. Le temps réellement gagné reste à mesurer.

Le plafond de 500 états n’augmente pas. `NODE_LIMIT` indique une recherche interrompue. `omitted_extractions` compte les extractions écartées lorsque le catalogue de découverte est plein. `omitted_links` compte les liens en boucle non examinés. Les liens dont le retrait libère le plus de modules passent en premier, puis ceux qui ont le moins d’usages. Quand le catalogue déborde, les usages changent donc les liens examinés et peuvent changer le plan retenu. Les liens découverts suivent le même ordre quand le catalogue tient, mais compte plus d’actions que la recherche ne peut en évaluer. Avec tes propres valeurs dans la prévision, les usages n’entrent pas dans ce classement. `omitted_unranked` vaut `true` si le graphe est trop grand pour les classer tous. Sur un très grand graphe dont les liens en boucle dépassent ce plafond, la recherche examine aussi moins d’états et `limit` donne le nombre autorisé. Dans tous ces cas, aucune exécution automatique n’est proposée. Les regroupements découverts ne créent jamais un module de plus de 800 lignes, même quand plusieurs partagent la même cible. `oversized_merges` compte les paires écartées parmi les liens examinés. Une option sous le seuil peut apparaître pour expliquer pourquoi conserver l’existant.

### Ce qui se déplace avec une coupe

Pour TypeScript, JavaScript et Rust, une option qui coupe un lien nomme ce qui passe par ce lien. Pour chaque nom, le rapport indique si le déplacer pourrait refermer une boucle :

- **Risque de recréer une boucle.** Le nom dépend d’un module qui ramène à son nouvel emplacement. Cherche une autre solution, comme le placer à côté du code qui l’utilise.
- **Aucune boucle repérée.** Rien de ce que l’analyse a vu ne ramène en arrière. Si le nom a besoin d’autres déclarations du même fichier, elles sont listées et doivent se déplacer avec lui. Un `let` ou un `var` se déplace avec tout le code qui lui donne une valeur, car aucun autre fichier ne peut le faire : les déclarations concernées sont listées, les autres lignes non.
- **Vient de l’extérieur.** Pour Rust, le fichier ne fait que transmettre un élément d’une autre crate, comme `::std::collections::BTreeMap`. Importe-le depuis le chemin indiqué : il n’y a rien à déplacer.
- **Impossible de savoir.** Un import n’est pas résolu en chemin, le nom utilise un `var` déclaré dans un bloc ou une variable qu’un `eval` peut changer, il n’est pas déclaré dans ce fichier, ou le fichier n’a pas pu être lu avec certitude. Vérifie dans le code.

Cette lecture porte sur le texte des fichiers, sans compilateur. Un `type` ou une `interface` n’ajoute aucun risque : les deux disparaissent avant l’exécution. Une variable locale qui porte le nom d’un import compte comme un usage : un risque peut donc être une fausse alerte. Ce constat n’est pas plus complet que la carte, et ne veut pas dire que le code compile après le déplacement. Un import sans nom, comme `import "./setup"`, reste à sa place : vérifie si le code déplacé en dépend. Une valeur remplie par d’autres lignes à travers une fonction ou une autre variable, comme un registre, n’est pas suivie, pas plus que le code lancé dans un worker. Pour Rust, les fonctions, les traits et les constantes ne sont pas décrits : une boucle peut être signalée, jamais exclue. Pour les autres langages et les graphes importés, le rapport dit que les noms ne sont pas connus. Un regroupement ne coupe aucun lien et ne nomme rien.

Quand tout ce qui passe par un lien Rust vient de l’extérieur, l’option devient `import_directly` : changer les imports et les chemins complets d’un seul fichier, sans fichier à créer ni code à déplacer. Son coût par défaut est la moitié de celui d’un déplacement. Le chemin commence par `::`, pour que rien dans le fichier ne puisse masquer la crate. ArchTuner le donne à partir de l’édition 2018, pour les noms qui n’ont qu’un sens possible. Au moindre doute, le conseil habituel reste affiché : un import soumis à une condition comme `#[cfg(feature = "std")]`, ou un `use x::*` ou une macro qui peut apporter le même nom. Seule la configuration active est lue : vérifie que le projet compile, avec ses autres features aussi. Un fichier de politique qui énumère ses propres `operators` doit contenir `import_directly` pour recevoir ce conseil. Dans tous les autres cas, les noms servent seulement à départager des coupes qui laissent autant de modules en cycle avec autant d’usages : celle sans risque de recréer une boucle passe devant.

Dans `decision.json`, chaque étape porte `crossing`, avec une entrée par lien. `elements` liste au plus 40 noms par étape avec un `status` parmi `may_loop`, `no_loop_found`, `unknown`, `external` et `type_only`, et `count` donne le total. `unnamed` compte les usages dont le nom n’est pas connu, comme `import * as`, et `known` vaut `false` quand rien n’est connu du lien. Un élément `external` donne son chemin dans `source`. Pour `import_directly`, la même liste se trouve dans `projection`, avec `mode` à `direct`.

### Les usages et le chemin jusqu’à zéro boucle

Un usage est un endroit du code qui passe par un lien, comme un import, un chemin complet ou un appel de méthode. Les nombres sont un minimum : un usage que l’analyse ne voit pas n’est pas compté. Les imports de type comptent aussi quand le même lien porte du code exécuté. Ils ne représentent jamais une durée. Dans `decision.json`, chaque étape qui coupe des liens porte `uses`, leur total observé. Un regroupement ne coupe rien et ne le porte pas.

`recommendations.cut_plan` donne les liens à couper, dans l’ordre, jusqu’à ce qu’il ne reste aucun cycle. Il vaut `null` quand le projet n’en a pas.

| Champ | Sens |
|---|---|
| `status` | `complete` quand une dernière vérification ne trouve plus aucun cycle. `partial` quand `remaining` modules restent dans des cycles qui passent par des fichiers générés, jamais proposés. `too_large` quand le graphe est trop grand pour calculer le chemin : `steps` est alors vide. |
| `links`, `uses` | Totaux de tout le chemin. |
| `least_uses` | Aucun chemin ne mène au même résultat avec moins d’usages observés. Quand il est égal à `uses`, ce chemin est l’un des plus légers. |
| `cycle_modules`, `remaining` | Modules en cycle avant la première étape et après la dernière. |
| `steps` | Pour chaque lien, `from`, `to`, le fichier (`file`) et la ligne (`line`) de son premier usage, ses `uses` et les `cycle_modules` restants une fois qu’il est coupé. Les liens qui portent le même numéro `group` vont ensemble. |

Le rapport montre les totaux et les douze premiers liens. Le calcul cherche le moins d’usages, puis le meilleur ordre. Chaque étape coupe un lien, ou tous les liens de ce chemin qui entrent dans un module ou qui en sortent. Celle qui libère le plus de modules pour ses usages passe d’abord. Elle peut ne rien libérer et préparer la suivante. Un chemin plus léger peut exister quand la recherche atteint sa limite de travail, ou quand plusieurs groupes de fichiers générés retiennent des modules dans des boucles. Le rapport le dit alors. Le chemin porte sur tout le graphe, quels que soient le focus et la politique, et suppose que chaque lien disparaît sans en créer un autre : vérifie d’abord ce qui passe par ce lien.

## Vérifier une prévision sur une copie

Prépare une copie de ton projet Rust et conserve les rapports et le dossier d’état à l’extérieur des deux arbres. Commence sur la version d’origine.

```sh
archtuner optimize --root ./avant --state ./etat --out ./prevision
```

Choisis une intervention dans `prevision/recommendations.md`. Applique sa première étape dans `./apres`, puis compare cette copie à la prévision d’origine.

```sh
archtuner reconcile --root ./avant --candidate ./apres --decision ./prevision/decision.json --option 1 --out ./ecarts
```

Ouvre `ecarts/reconciliation.md` pour voir les nombres de modules, de dépendances et de modules en cycle avant le changement, dans la prévision et dans la copie. Le rapport donne les fichiers et lignes des liens imprévus, les liens attendus non observés et les fichiers modifiés hors périmètre. `reconciliation.json` conserve le détail complet. Un lien non observé peut résulter d’une limite de capture.

- `--option N` commence à 1. Sans sélecteur, la commande prend la proposition retenue. Si le statu quo est préféré, indique une option explicitement. `--action ID` permet aussi d’examiner une extraction écartée dont le graphe a pu être calculé.
- `--full-plan` compare le résultat de toute la séquence dans son ordre prévu. Par défaut, seule la première opération est appliquée au modèle.
- `--json` écrit le rapport sur la sortie standard. Par défaut, la production du rapport renvoie 0. Avec `--fail-on-mismatch`, seul `match` renvoie 0. Une erreur de lecture ou un rapport périmé provoque aussi une sortie non nulle.
- Le rapport d’origine doit provenir d’un `optimize` sur les mêmes sources avec le même moteur. `--legacy-v05` autorise explicitement une comparaison indicative avec une décision 0.5 sans empreinte de prévision. Elle ne peut pas obtenir `match`.

| Statut | Interprétation | Code avec `--fail-on-mismatch` |
|---|---|---:|
| `match` | Le graphe et le périmètre concordent avec une capture complète. | 0 |
| `observed_match` | Le graphe et le périmètre concordent. Les mêmes incertitudes syntaxiques persistent, avec le même nombre d’occurrences. | 1 |
| `indeterminate` | Le graphe concorde, mais une incertitude a changé ou un obstacle subsiste, par exemple un import inconnu ou une inclusion de code. | 1 |
| `mismatch` | Le graphe diffère ou un fichier a changé hors du périmètre prévu. Ce constat est prioritaire. | 1 |

Le champ `coverage_evidence` compte les occurrences comparables stables, ajoutées ou retirées. Il donne les motifs de blocage et jusqu’à 30 exemples d’écarts. L’identité d’une occurrence dépend du fichier, du module, du contexte syntaxique et des jetons concernés. Un décalage de lignes est toléré. Les appels de méthode non attribués, certaines références qualifiées et les macros opaques restent incertains. Une invocation de macro qui déclare des éléments exige en plus un fichier inchangé. Le calcul ne résout ni les types à l’exécution ni les expansions. Régénère les prévisions 0.6 à 0.9 avec ce moteur.

La comparaison porte sur les modules, les paires orientées et l’association des fichiers aux modules. Les poids, la nature précise de chaque lien et l’équivalence fonctionnelle ne sont pas établis. La commande ne lance aucun code du projet et ne donne aucun droit d’exécution. Le parcours de vérification habituel conserve ses contrôles et joint les écarts au reçu dans `proof.graph_delta`.

Pour une extraction automatique, le moteur suit les types locaux utilisés par les déclarations qui se déplacent. Il conserve les dépendances encore nécessaires aux implémentations du module d’origine. Une hypothèse de paramétrisation apparaît explicitement dans le rapport. Une extraction qui rend le nouveau module cyclique ou dont les déclarations restent incertaines apparaît dans `recommendations.excluded`. Les graphes importés sans sources ne permettent qu’une hypothèse structurelle.
