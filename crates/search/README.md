# arch-search

Cette bibliothèque Rust expose un moteur générique de recherche de plans et un modèle de réaffectation de composants. Ce modèle calcule une cible statique. La preuve qu’une séquence d’opérations peut atteindre cette cible incombe à l’appelant.

## Essai local

Depuis le répertoire de la crate, avec Rust 2024 et les dépendances en cache, lancer les commandes suivantes. Dans un espace Cargo intégré, le fichier de verrouillage de la racine fait autorité.

```sh
cargo run --offline --locked --bin arch-assign -- examples/assignment.json
cargo test --offline --locked
cargo clippy --offline --locked --all-targets -- -D warnings
```

Sans chemin, `arch-assign` lit un document JSON sur l’entrée standard. Le code de sortie 0 indique qu’un rapport est disponible. Lire son statut même en cas de succès. Une erreur de lecture, de données ou de calcul produit un diagnostic sur la sortie d’erreur et le code 2. La fonction `arch_search::assign_json(&str) -> Result<String, String>` expose la même opération en mémoire.

Dans [l’exemple](examples/assignment.json), le composant HTTP reste dans `api` et le calcul des prix dans `core`. Le moteur déplace `round` et `tax` vers `core`. Les 5 unités de migration et les 3 unités d’arcs entre modules donnent un coût optimal de 8, avec 12 préfixes évalués. Le coût d’ouverture de `common` ne s’applique pas car ce module reste vide.

## Contrat JSON du placement

Les identifiants sont des chaînes non vides, comparées sans normalisation. Les champs inconnus, les identifiants répétés dans une même collection et les références absentes sont des erreurs. Les tailles, le budget et les coûts sont des entiers non négatifs sur 64 bits. Choisir la même unité pour les coûts et le budget.

| Champ | Sémantique |
|---|---|
| `modules` | Liste de modules avec `id`, `max_size`, et éventuellement `min_size` et `opening_cost`, par défaut nuls. |
| `components` | Liste de composants avec `id`, `size` strictement positive et `move_cost`. Le champ facultatif `current` indique le module initial. |
| `components[].frozen` | Si vrai, impose le module initial, qui doit être déclaré. Faux par défaut. |
| `components[].allowed_modules` | Liste des destinations permises. Si elle est absente ou nulle, toutes sont permises. Une liste vide rend le placement impossible. |
| `dependencies` | Liste facultative d’arcs orientés avec `from`, `to` et `cost`. Les extrémités désignent des composants. Les arcs parallèles ont des coûts additifs. |
| `forbidden_edges` | Paires ordonnées de modules, par défaut aucune. Une dépendance placée sur une paire interdite suffit à rejeter la cible, même si son coût est nul. |
| `acyclic` | Si vrai, interdit les cycles sur la projection des arcs entre modules distincts. Faux par défaut. |
| `budget` | Limite inclusive de migration, ouvertures comprises. |
| `max_nodes` | Limite du nombre de préfixes évalués. Entier représentable par `usize`. Zéro interrompt avant la racine. |
| `pareto` | Active la recherche de compromis. Faux par défaut. |

Chaque composant rejoint exactement un module. Les bornes de taille sont inclusives et s’appliquent aux modules occupés. Un module vide est désactivé. Un module qui accueille déjà un composant dans l’état initial a un coût d’ouverture nul. Pour un composant sans module initial, le coût de déplacement représente son coût de création.

L’objectif minimise la somme de la migration et du coût des arcs dont les extrémités sont placées dans deux modules différents. La migration additionne les déplacements et les ouvertures, chaque ouverture étant payée une seule fois. Le budget borne uniquement la migration. Les composants et les destinations sont triés par identifiant avant exploration. Un préfixe représente une affectation partielle irrévocable. Le coût déjà engagé en est une borne inférieure. La taille minimale se contrôle sur le placement complet. Les capacités maximales, les arcs interdits, les cycles et le budget sont contrôlés dès que leur violation devient irréversible.

Le rapport JSON publie `lower_cost`, `upper_cost` et `regret` en chaînes décimales exactes, ou `null` lorsqu’ils sont inconnus. Le meilleur placement `best` peut également être nul. Le moteur générique maximise l’opposé du coût total. La conversion en minimisation inverse donc les bornes. Le front de placement porte sur le coût total, la migration, le coût des traversées et leur nombre. Ce dernier compte les arcs fournis, y compris les répétitions. La sortie `alternatives` exclut le meilleur plan.

## Contrat Rust du moteur générique

Implémenter `Problem` puis appeler `search(&problem, Limits { max_depth, max_nodes, pareto }, cancelled)`. Le paramètre `cancelled` est une fermeture mutable sans argument, par exemple `|| false`. Elle est consultée avant chaque nouvelle évaluation tant que le budget le permet. L’interruption est coopérative et ne préempte pas un appel en cours.

- `root` produit l’état initial. Une liste d’actions vide représente le statu quo.
- `assess` examine l’état et le chemin. `prefix = Fail` prouve que toute la branche est interdite. `prefix = Unknown` suspend la branche et conserve sa borne. Un contrôle terminal échoué ou inconnu laisse explorer les prolongements si le préfixe est valide. Un terminal inconnu empêche une certification complète.
- `actions` donne les indices valides. Le moteur les trie puis retire les doublons. `apply` reçoit le chemin parent et l’action supplémentaire, puis construit l’état suivant.
- `Assessment.value` est obligatoire si les deux contrôles passent. Tous les candidats utilisent la même échelle entière exacte pour chaque axe. Pour des gains rationnels à dénominateur commun, utiliser leur numérateur et convertir aussi les bornes dans cette unité.
- `Assessment.upper` doit majorer le gain du préfixe et de tous ses descendants. En l’absence de preuve, utiliser `None`. Le moteur propage le minimum des bornes héritées et locales. Tout candidat évalué qui contredit cette borne produit une erreur. La validité sur les branches élaguées reste une obligation de l’intégrateur.
- Une erreur technique renvoyée par un callback est propagée. Elle ne sert jamais de preuve d’infaisabilité.

La file développe le préfixe de plus grand gain potentiel, puis le plus petit chemin lexicographique. Un majorant inconnu vaut un potentiel illimité. Chaque enfant est évalué avant insertion. Le moteur compare les candidats par gain décroissant, migration croissante, longueur croissante, puis chemin lexicographique. L’élagage scalaire n’intervient que pour un majorant strictement inférieur au gain déjà réalisé dans le modèle.

En mode Pareto, l’élagage scalaire est désactivé. Le front conserve un représentant canonique par vecteur non dominé sur les axes gain maximal, migration minimale, dérive minimale et risque minimal. Un candidat domine un autre lorsqu’il fait au moins aussi bien sur chaque axe et strictement mieux sur un axe. Le choix économique et le front sont des sorties distinctes. En cas d’égalité économique et de migration, le plan le plus court peut être dominé sur le risque. Le champ `frontier` contient tout le front observé et `alternatives` en retire le plan sélectionné s’il en fait partie. Le front n’est complet que si `pareto_complete` vaut vrai.

## Lecture du certificat

Le domaine déclaré s’arrête à `max_depth` actions incluses. Le budget de recherche compte tous les appels à `assess`, y compris la racine et les préfixes rejetés. Une interruption au milieu d’une fratrie conserve la borne du parent, qui majore encore tous les enfants en attente et les autres éléments de la file. Les contrôles inconnus conservent leurs propres bornes.

Pour un problème de maximisation, `lower` est le gain du meilleur candidat connu. La borne `upper` est le maximum de ce gain et des majorants des branches en attente ou inconnues. Une branche sans majorant rend cette borne indisponible. Lorsque les deux bornes sont disponibles, le regret maximal vaut leur différence vérifiée en `i128`. Un regret nul ne prouve pas à lui seul que le départage ou le front ont été résolus.

| Statut | Interprétation |
|---|---|
| `OPTIMAL` | Meilleur candidat certifié dans le domaine déclaré. |
| `FEASIBLE` | Un candidat est connu, avec interruption ou contrôles inconnus. |
| `INFEASIBLE` | Le domaine a été épuisé sans candidat et sans contrôle inconnu. |
| `UNKNOWN` | Aucun candidat et exploration incomplète ou preuves manquantes. |

Le champ `stop` distingue `EXHAUSTED`, `NODE_LIMIT` et `CANCELLED`. Le champ `unknown` compte les évaluations suspendues ou les fins de plans indéterminées. Le champ `pruned` compte les exclusions de préfixes et de sous-arbres par une borne stricte. Les valeurs d’un même état atteint par des chemins différents ne sont jamais fusionnées.

## Vérification et limites

Les tests opposent la recherche à une énumération indépendante de 32 chemins complets sur 40 fonctions de coût, avec chacune des 63 limites de préfixes. Les tests de placement énumèrent les 27 affectations sur 128 configurations. D’autres cas vérifient les erreurs numériques, le gel, les contrôles inconnus, le départage, le budget, l’annulation et les alternatives.

La taille de l’arbre peut croître exponentiellement. Le budget en nœuds ne borne ni la taille d’un état ni le temps d’un callback. Le front de Pareto peut lui-même devenir exponentiel. Le modèle de placement recalcule chaque préfixe et convient aux voisinages bornés. Aucun coût de migration implicite, contrat métier ou passage entre deux architectures n’est déduit automatiquement.
