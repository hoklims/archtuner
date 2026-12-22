# ArchTuner

Un exécutable Rust pour cartographier les dépendances d’un projet, évaluer son architecture et comparer le coût de plusieurs refactorisations. [Télécharger la dernière version](https://github.com/hoklims/archtuner/releases/latest) · [Documentation complète](README.md) · [Licence MIT](LICENSE)

La représentation de l’architecture et les conventions de dessin viennent d’**[Archify](https://github.com/tt-a1i/archify)**, de tt-a1i et Cocoon AI. Le graphe suit le contrat **Archify Code Analysis** de theshyfan et tt-a1i. Les [licences et mentions d’origine](licences/) sont incluses.

[Essai sur ArchTuner lui-même](docs/self-review.md) · Avec la version 0.3.0, les mêmes sources montrent 17 modules en cycle avant refactorisation et 12 après. La version 0.2.0 en voyait 13 puis 6. Les imports globaux et les alias révèlent des liens supplémentaires. Recalcule les deux révisions avec le même exécutable avant de comparer les scores.

## Premier essai

Décompresse l’archive de ta plateforme et ajoute le dossier du binaire au PATH. Vérifie avec `archtuner --version` que tu as la version 0.3.0 ou ultérieure pour utiliser `--strict`. Avec Rust stable et un compilateur C, tu peux aussi installer cette version depuis la racine des sources.

```sh
cargo install --locked --path .
```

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

Le profil Cargo exploite la syntaxe Rust. Le [profil portable](crates/capture/PORTABLE.md) reconnaît des motifs locaux dans 11 langages et reste consultatif. Ajoute `--portable` sur un dépôt mixte qui contient un Cargo.toml à la racine.

## Comparer deux commits et analyser une PR en 0.4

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
| `indeterminate` | La couverture ou les réglages ne permettent pas de conclure. Un cycle perdu faute de visibilité reste incertain. |

Si des fichiers ajoutés après détection des renommages agrandissent un groupe cyclique, le rapport signale la régression même si un ancien import devient visible en même temps. Le champ `edges.newly_observed` isole les liens de `edges.added` qui pourraient déjà exister entre anciens fichiers. L’écart de score reste indisponible si la couverture est incomplète.

Par défaut, un rapport produit avec succès renvoie 0. Avec `--fail-on-regression`, les deux derniers états renvoient 1 après écriture du rapport. En cas d’erreur d’entrée, la commande échoue aussi. Pour obtenir un résumé de PR dans GitHub Actions, fournir les deux SHA et leur historique, puis lancer un binaire de confiance avec une politique approuvée.

```sh
archtuner pr --base "$BASE_SHA" --head "$HEAD_SHA" --policy "$POLICY_PATH" --markdown --fail-on-regression >> "$GITHUB_STEP_SUMMARY"
```

Chaque commit fournit ses propres réglages par défaut. Les options `--policy`, `--forecast` et `--catalog` appliquent des fichiers communs aux deux côtés. Le rapport suspend la comparaison de dérive si les profils, les versions du moteur, les réglages ou la couverture ne permettent pas une comparaison fiable. Le score seul ne déclenche pas une régression.

Le volet « Localiser les cycles par révision » donne les lignes à examiner de chaque côté. Le JSON contient un chemin fermé par groupe dans `cycles.evidence.base` et `cycles.evidence.head`, y compris pour un cycle déjà présent ou disparu. Les lignes du côté de départ conservent le nom du fichier avant renommage.

## Imports Rust et chemins qualifiés

La capture lit l’édition de chaque paquet, y compris celle héritée du workspace. En Rust 2015, un `use` sans préfixe part de la racine de la cible. Dans les éditions suivantes, un module enfant peut porter le même nom qu’une dépendance externe. Le préfixe `::` permet de viser la dépendance.

ArchTuner suit les alias déclarés avec `extern crate` et rattache un import explicite de macro `#[macro_export]` au fichier qui la définit dans la cible concernée. Les macros définies par le projet restent opaques. Un `use Mode::*` dans un bloc peut aussi être confirmé par une variante sans champ dans un bras de `match` si l’énumération locale est connue et qu’aucune autre liaison ne masque la variante.

Un `use` dans une fonction reste limité à son bloc et à ses descendants. Il peut apparaître après sa première utilisation. Le moteur suit les alias, les imports groupés et les réexportations. Pour confirmer un import avec `*`, il cherche un usage actif et non masqué. Plusieurs imports de variantes dans un même bloc sont admis lorsque leurs énumérations sont connues et que leurs noms de variantes sont disjoints.

```rust
fn lire() {
    use crate::catalogue as api;
    api::charger();
}
```

Ici, `api` désigne `catalogue` uniquement dans `lire`. Le moteur sait également rattacher `crate::catalogue::Produit::nouveau()` au fichier qui déclare le type ou le réexporte. Si un import de `Produit` établit déjà ce lien, `Produit::nouveau()` ne le compte pas deux fois. La capture reconnaît aussi les paramètres de type, `Self` dans une implémentation ou un trait, les types primitifs et les noms usuels du prélude. Elle identifie le propriétaire de la dépendance sans vérifier l’existence du membre associé.

Dans `scan --json` et `check --json`, consulte `block_imports`, `unresolved_block_imports`, `qualified_paths` et `unresolved_paths`. Les imports de bloc sont compris dans le total des imports. Les chemins qualifiés sont comptés séparément. `path_issues` donne jusqu’à cinq emplacements. Le rapport `reconcile` présente les quatre compteurs de la copie sous `observed`. Le contrôle `check --strict` conserve sa règle sur les imports. Le contrôle `reconcile --fail-on-mismatch` exige toujours une capture complète.

## Méthodes et macros Rust

```rust
use crate::domain::Gauge;

fn check(g: &Gauge) {
    assert!(g.read() > 0);
}
```

Si le type est déclaré dans `domain.rs` et que son unique méthode inhérente `read` accessible est définie dans `provider.rs`, le graphe relève les deux dépendances. Le lien vers le fichier de l’implémentation porte le contexte `method` et la ligne de l’appel. Une extraction de données conserve les liens de méthode vers le fournisseur initial. `projection.method_clients` liste les clients concernés.

Le moteur examine notamment `self`, les paramètres et variables de type concret, les champs directs et certains constructeurs dont le retour est explicitement `Self`. Il vérifie le nom, le nombre d’arguments, la visibilité et le type du récepteur. Les traits, les types externes, les spécialisations non prouvées et les chaînes de retours inconnus peuvent conserver le diagnostic `method_dispatch`. L’analyse syntaxique ne remplace pas la vérification des types par Rust.

Pour les formes reconnues de `vec!`, `assert!`, `matches!`, `format!`, `write!` et d’autres macros standard, ArchTuner visite les expressions des arguments sans exécuter ni développer la macro. Un argument peut donc révéler un nouveau lien ou une incertitude. Les appels personnalisés, masqués ou non pris en charge restent `opaque_macro`. Les inclusions restent bloquantes pour une concordance complète.

| Compteurs Rust | Total | Traités | Incertains |
|---|---|---|---|
| Méthodes | `method_calls` | `resolved_method_calls` | `unresolved_method_calls` |
| Macros | `macro_calls` | `analyzed_macro_calls` | `opaque_macro_calls` |

Les compteurs de `scan --json`, `check --json`, `coverage.json` et `reconcile.observed` comptent les occurrences visitées. Deux appels sur une même ligne comptent deux fois. Les diagnostics publics restent regroupés par fichier, ligne et motif. Une macro opaque ne donne aucune visibilité sur ses arguments.

## Suivre les imports d’un monorepo TypeScript ou JavaScript en 0.19

```jsonc
// packages/core/package.json, dont la source est src/index.ts
{ "name": "@acme/core", "exports": { ".": "./dist/index.js" } }

// apps/web/package.json
{ "name": "web", "imports": { "#env": "./src/env.ts" } }

// apps/web/tsconfig.json
{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["src/*"] } } }
```

```ts
// apps/web/src/main.ts
import { load } from "@acme/core";
import { button } from "@/ui/button";
import { env } from "#env";
```

Lancée à la racine du monorepo, la commande `archtuner scan .` relie `main.ts` à `packages/core/src/index.ts`, `apps/web/src/ui/button.ts` et `apps/web/src/env.ts`. La capture lit `package.json`, `tsconfig.json` et `jsconfig.json` de façon statique. Elle ne lance ni gestionnaire de paquets, ni compilateur, ni bundler.

- La capture applique `baseUrl` et `paths` du `tsconfig.json` ou `jsconfig.json` le plus proche, puis les noms des paquets locaux avec `exports`, `main` et `module`. Un import `#` utilise d’abord le champ `imports` du `package.json` le plus proche. Une cible de `package.json` absente d’un dossier de compilation comme `dist` est recherchée dans les sources du paquet.
- Les `extends` relatifs sont suivis sur quatre niveaux au maximum, y compris avec `diff` et `pr`. Un nom de paquet comme `"extends": "@acme/tsconfig/base.json"` n’est pas pris en charge. Les alias définis uniquement dans ce fichier restent non résolus.
- Une source de plus de 200 000 jetons est ignorée et signalée par `token_limit_exceeded` sans interrompre l’analyse. Si l’analyse de plusieurs modules trouve des imports non résolus mais aucun lien, `check` renvoie `indeterminate`.
- Le tableau facultatif `exclude_paths` de la politique, par exemple `["packages/legacy", "**/*.stories.ts"]`, retire des fichiers ou des dossiers de la capture portable. Le profil Rust l’ignore, tout comme `inspect` et `reconcile`.

Le profil portable reste consultatif. `check --strict` ne réussit jamais avec ce profil, même si tous les imports sont résolus. Voir les [langages reconnus et leurs limites](crates/capture/PORTABLE.md).

## Suivre les champs de variantes et les itérateurs en 0.18

```rust
struct Row(u8);
impl Row {
    fn read(&self) -> u8 { self.0 }
}

enum Entry<T> {
    Ready(T, Row),
    Pending,
}

fn sample<T>(entry: &Entry<T>) -> Option<u8> {
    match entry {
        Entry::Ready(_, row) => Some(row.read()),
        Entry::Pending => None,
    }
}
```

Dans `Entry::Ready`, le second champ est un `Row`, même si le premier a un type générique. ArchTuner retrouve donc la méthode `read` et le fichier qui la définit. L’emprunt partagé de `entry` interdit toujours de modifier `row`.

- L’analyse suit les deux tranches de `split_at`, les tuples imbriqués dans `enumerate` et les éléments de certains itérateurs après `skip`, `take` ou `filter`. Elle distingue l’accumulateur et l’élément courant de `fold`. Un `map` qui peut changer le type interrompt le suivi de l’élément.
- Les appels sur `Box<T>` et `RefMut<T>` peuvent être attribués à un type local concret. Une méthode concurrente sur la boîte, une conversion possible de l’accumulateur ou un appel dynamique peuvent laisser le fournisseur indéterminé.
- L’analyse reconnaît davantage de résultats intermédiaires sur les chaînes, les chemins et les durées. Elle vérifie aussi le type des champs servant d’indice.

Régénérez la prévision avec `archtuner optimize` avant d’appeler `reconcile`. Seul `match` donne le code 0 en mode strict. La comparaison porte sur les graphes observés et ne démontre pas l’équivalence fonctionnelle du code.

## Retrouver l’implémentation d’une méthode Rust en 0.17

```rust
struct Row(u8);
trait Read {
    fn read(&self) -> u8;
}
impl Read for Row {
    fn read(&self) -> u8 { self.0 }
}

fn total<I: IntoIterator<Item = Row>>(rows: I) -> u64 {
    let mut sum = 0;
    for row in rows {
        sum += u64::from(row.read());
    }
    sum
}
```

La contrainte `Item = Row` donne le type de `row`. Si `Read` est visible et que son implémentation est la seule compatible, ArchTuner attribue `row.read()` au fichier qui contient `impl Read for Row`. Deux traits concurrents, une signature incompatible ou un receveur `dyn Read` laissent cet appel indéterminé.

L’analyse suit aussi les champs nommés extraits dans la boucle et distingue les valeurs consommées par `Vec::into_iter` des références partagées de `iter`. Après `enumerate`, le premier élément est un indice. Après `map`, le résultat peut avoir changé de type et l’analyse cesse de réutiliser le type initial. Sur les pointeurs bruts vers des nombres primitifs, seules les extensions locales `as_usize` et `distance` dont l’implémentation couvre tout type de pointeur de la même mutabilité sont prises en compte.

Régénérez les décisions avec `archtuner optimize` avant la comparaison. Si la copie conserve une incertitude, `reconcile --fail-on-mismatch` renvoie toujours le code 1 pour `observed_match`.

## Suivre le résultat d’une méthode de trait en 0.16

```rust
trait Load {
    fn row(&self) -> Option<Row>;
}

trait Store: Load {}

fn sample(store: &dyn Store) -> Option<u8> {
    Some(store.row()?.read())
}
```

L’implémentation de `row()` est choisie à l’exécution. Sa signature indique toutefois que `read()` s’applique à une valeur de type `Row`. ArchTuner suit une chaîne simple de traits parents locaux et conserve l’incertitude sur le premier appel. Une déclaration concurrente, un type de retour associé ou une signature non reconnue peuvent interrompre cette déduction.

- L’analyse retrouve l’origine des valeurs extraites de variantes à un champ, des itérations partagées sur un dictionnaire et de certaines déclarations `let ... else`. Un emprunt partagé ne donne pas accès en écriture.
- Les calculs flottants exigent des opérandes primitifs compatibles. L’analyse suit aussi certaines plages entières, les retours du système de fichiers et les pointeurs bruts explicitement typés. Elle distingue `*const` de `*mut` et s’arrête après une lecture. Elle ne garantit pas la sûreté des accès mémoire.
- Une macro locale peut masquer une variable même si elle est appelée par un alias ou une autre macro. L’analyse tient compte de cette possibilité sans exécuter les macros.

Régénérez les décisions avec `archtuner optimize` avant d’utiliser `reconcile`. Seul `match` passe le contrôle strict. Un graphe visible conforme à la prévision peut encore comporter des appels indéterminés.

## Suivre une valeur Rust en 0.15

```rust
use std::collections::HashMap;

fn sample(rows: &HashMap<u8, Meter>) -> Option<u8> {
    Some(rows.get(&0)?.read())
}
```

Dans ce dictionnaire, les valeurs sont de type `Meter`. L’analyse suit l’emprunt partagé obtenu par `get`, puis le passage par `?` ou `unwrap()`, pour retrouver le module qui implémente `read`. Une entrée accessible en écriture peut fournir un emprunt mutable. Une transformation comme `map` peut changer le type et interrompt cette déduction.

- Pour les alias simples de paires, l’analyse résout le type fourni au point d’utilisation et le type fixe au point de déclaration. Elle suit aussi certaines paires renvoyées dans `Result` ou `Option`.
- La signature d’une méthode de trait peut garantir un retour par référence vers `dyn Any`. L’analyse peut alors reconnaître la conversion suivante tout en laissant l’appel dynamique indéterminé.
- Les vérifications couvrent aussi le formatage, les métadonnées de fichiers, les durées et certaines constantes numériques. Les extensions Unix exigent un import visible. Un trait concurrent, un nom masqué ou un accès en écriture insuffisant peuvent laisser un appel indéterminé.

Régénérez les décisions avec `archtuner optimize` avant d’utiliser `reconcile`. Seul `match` passe le contrôle strict. Un graphe conforme ne garantit pas l’équivalence du comportement.

## Suivre les appels de méthodes Rust en 0.14

```rust
fn sample(pair: Option<(Meter, u8)>) -> Result<u8, ()> {
    let (meter, _) = pair.ok_or(())?;
    Ok(meter.read())
}
```

La position dans le tuple indique que `meter` est de type `Meter`. L’analyse suit les déstructurations simples et les champs numérotés, certaines opérations sur `Option` et `Result` qui conservent le type de la valeur, ainsi que les retours déclarés des fonctions appelées via `Self`. Un emprunt partagé reste partagé. Après une transformation comme `map`, le type initial ne suffit plus pour attribuer un appel.

L’analyse reconnaît aussi certaines implémentations explicites de `Clone` sur des types concrets, les conversions entre entiers et la famille des alias génériques simples. Un alias peut inverser ses paramètres. Son premier argument ne suffit donc pas à établir la cible d’un appel.

Le nouveau compteur `forwarded_macro_calls` détaille une partie de `analyzed_macro_calls`. Il recense les macros locales exportées dont l’unique règle transmet un récepteur, un événement et des arguments formatés à une seule méthode. L’analyse compte cet appel et ceux des arguments une fois chacun. Elle peut ainsi révéler des appels indéterminés supplémentaires. Elle n’exécute aucune macro. Les imports ambigus, les instructions supplémentaires et les formes non reconnues restent opaques.

Relancez `optimize` avant de comparer la copie avec `reconcile`. Seul `match` valide le mode strict. Le statut `observed_match` indique que le graphe visible correspond à la prévision et que la couverture reste incomplète.

## Suivre le type d’un appel Rust en 0.13

```rust
pub fn sample(rows: &[Meter], i: usize) -> Option<u8> {
    let meter = rows.get(i)?;
    Some(meter.read())
}
```

Quand l’indice désigne un seul élément, ArchTuner peut relier `read()` au module qui implémente la méthode sur `Meter`. Un intervalle désigne une tranche. Un type d’indice inconnu, une indexation personnalisée, un élément transformé ou une méthode concurrente peuvent laisser la destination indéterminée.

La capture suit aussi certains paramètres de fermetures sur les itérateurs partagés et les retours explicites `Option<Self>`, `Result<Self, E>`, `Rc<Self>` et `Arc<Self>` des implémentations non génériques. Elle interprète `Self` dans le module de définition et reconnaît les implémentations dont les durées de vie sont distinctes et sans contraintes. Elle couvre de nouvelles opérations sur les chaînes, les nombres, le temps et les emprunts partagés. Elle utilise le résultat de `format!` et de `vec!` uniquement après vérification de leur provenance standard, sans développer les macros du projet.

Après mise à jour, relance `archtuner optimize` sur les sources d’origine. Seul `match` passe le contrôle strict. La résolution Rust reste une approximation statique.

## Appels sur les collections et chemins Rust en 0.12

```rust
fn sample(values: &[Meter]) -> Option<u64> {
    let first = values.first()?;
    Some(first.read())
}
```

Ici, `first()` compte comme un appel à la bibliothèque standard. Le type des éléments permet de rattacher `read()` au module qui implémente `Meter::read(&self)`. ArchTuner suit les références partagées obtenues par `first()`, `last()` et les boucles simples sur les tranches, les vecteurs empruntés et leurs itérateurs partagés. Il vérifie aussi les accès partagés via les types standard `Rc` et `Arc`.

La résolution couvre certaines chaînes d’itérateurs, les chemins, les chaînes littérales, des opérations sur les collections et les entiers. Elle tient compte du récepteur, du nombre d’arguments et des noms de méthodes concurrents. Elle s’arrête quand le type dépend de la transformation dans `map`, de la collection produite par `collect` ou d’un intervalle d’indices. Les références imbriquées et les traits concurrents peuvent laisser un appel indéterminé. L’analyse statique ne vérifie ni les types des arguments ni les implémentations de traits externes au projet.

Après mise à jour, régénère la prévision sur les sources d’origine avec `archtuner optimize`. Seul `match` passe le contrôle `reconcile --fail-on-mismatch`.

## Méthodes Rust et variantes de plateforme en 0.11

Dans `load()?.read()`, ArchTuner suit le type de succès déclaré par une fonction accessible, synchrone et non générique. Il reconnaît aussi les liaisons simples `Some(x)` et `Ok(x)` dans `if let` et `match`. Sur un conteneur emprunté, un motif avec `mut` explicite ou un contenu lui-même emprunté reste indéterminé. Une variable mutable peut appeler une méthode qui exige `&mut self`. Dans une implémentation de trait, le type concret de `self` permet de retrouver ses méthodes propres.

`resolved_method_calls` additionne `local_method_calls` et `standard_method_calls`. Seuls les appels locaux peuvent créer un lien entre fichiers du projet. Pour certaines opérations de synchronisation, de collection et de traitement de chaînes, d’options ou de résultats, ArchTuner vérifie le chemin du type standard, le nom de la méthode, le nombre d’arguments et l’emprunt. Cette attribution statique laisse de côté le typage des arguments, les macros arbitraires et les appels dynamiques.

Quand les dernières conditions inconnues sont des `cfg(target_os = …)` dans des fichiers inchangés et que les autres incertitudes restent stables, `reconcile` peut rejouer la même intervention pour chaque système nommé (huit au maximum) et pour toutes les autres valeurs regroupées. Le champ `coverage_evidence.target_os_checks` liste les projections réussies, avec `null` pour ce dernier groupe. Chacune exige des imports complets, un graphe conforme et des incertitudes inchangées. La capture sans cible conserve ses limites et `neutral_blockers`. Le meilleur résultat de ce contrôle est `observed_match` (code strict 1). Ces projections ne compilent ni n’exécutent le projet sur ces systèmes.

## Retours de méthodes et déplacements en 0.10

```rust
let mesure = Capteur::nouveau();
let valeur = mesure.lire().valeur();
```

Le type, son constructeur et ses méthodes peuvent être déclarés dans des fichiers différents. Les liens de contexte `factory` indiquent le fournisseur d’une fonction associée reconnue. Ceux de contexte `method` indiquent la cible de chaque appel de méthode attribué. Le moteur suit les retours explicites vers un type local ou `Self`, y compris par référence, et les champs successifs. Il s’arrête après 32 étapes de propagation ou dès que la cible devient incertaine.

Pour `let x: Conteneur<_> = TEXTE.parse()?;`, le moteur peut déduire le paramètre de type si la source est une chaîne littérale ou une constante littérale locale et si une seule implémentation active de `std::str::FromStr` ou `core::str::FromStr` établit cette spécialisation. L’appel standard sur la chaîne peut rester indéterminé. Les implémentations génériques sans contraintes s’appliquent à tous leurs paramètres distincts. Un nom de méthode seul ne sélectionne jamais un type.

Pour un port généré à partir d’un type autonome importé, ArchTuner examine l’hypothèse d’un déplacement du type avec ses implémentations. Les appels reconnus suivent le nouveau module. Les liens qui servent encore à importer le type via l’ancienne façade restent présents. Les appels seuls ne sont pas traités comme des imports. Si les deux modules restent dans un même cycle, le port apparaît dans les interventions écartées avec le motif `port_cycle_remains`. Tu peux l’examiner avec `reconcile --action ID` sans l’autoriser.

Le champ `coverage_evidence.relocated` distingue les incertitudes de méthode déplacées avec la même implémentation des ajouts et retraits. Jusqu’à 30 correspondances sont décrites dans `relocation_examples`. Le changement de contexte reste bloquant. Le rejeu d’une archive 0.5 conserve sa prévision d’origine.

## Vérifier une prévision sur une copie en 0.19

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

## Comparer les recommandations

```sh
archtuner optimize --root . --state ../etat-archtuner --max-nodes 500 --out ../options
archtuner simulate --graph docs/self/before.json --out ../decouverte
archtuner simulate --graph docs/self/before.json --catalog examples/self-catalog.json --out ../scenario
```

Ouvre `recommendations.md` dans chaque dossier. Le rapport compare le statu quo et jusqu’à trois interventions distinctes. Il sépare le coût maximal de migration, le risque et le gain net estimé du plan complet et de sa première étape. Chaque option indique les liens visés et leurs lignes lorsqu’elles sont disponibles. Dans `decision.json`, `recommendations.options[].selected` désigne le plan retenu par le calcul. Seule la décision `search.decision` peut déclencher le parcours de vérification habituel. Les alternatives ne délivrent aucun droit d’écriture.

Sur le graphe historique, la découverte propose d’isoler une responsabilité partagée par plusieurs modules qui s’importent mutuellement. Vérifie dans le code que les imports désignent bien la même responsabilité. Avec le catalogue fourni, les deux étapes valent ensemble **126,5 minutes** estimées sur 90 jours, dont **81,5 minutes** pour le premier lot pris isolément. Le lot reste sous le seuil de 120 minutes. Un surcoût uniforme de 7 minutes suffirait à faire passer le plan entier sous ce seuil. Ces valeurs modélisent une hypothèse économique. Le temps réellement gagné reste à mesurer.

Le plafond de 500 états n’augmente pas. `NODE_LIMIT` indique une recherche interrompue. `omitted_extractions` compte les extractions écartées lorsque le catalogue de découverte est plein. Dans les deux cas, aucune exécution automatique n’est proposée. Une option sous le seuil peut apparaître pour expliquer pourquoi conserver l’existant.

### Comprendre la couverture des imports

Le profil Rust reconnaît les variantes d’un enum local importées avec `*` lorsqu’un usage actif, visible et non masqué en apporte la preuve. Il suit aussi les alias externes et les réexportations simples. `scan --json` et `check --json` donnent les totaux dans `import_coverage`. Même avec zéro import non résolu, `limitations` peut signaler un script de construction ou des imports de bloc dont la portée reste incertaine. Dans ce cas, le contrôle strict reste indéterminé en l’absence de violation établie.

## Politique et agents

Le champ JSON `settings` des scans et des instantanés indique l’origine et l’empreinte des trois réglages. Les commandes à état gardent les paramètres fournis par l’hôte. Vérifie `ignored_project_files` pour identifier les fichiers locaux ignorés. Quand le moteur reste en observation, `snapshot.observation` précise le seuil, le compteur, le nombre attendu et le motif. Relancer le même état source ne fait pas progresser le compteur.

```sh
archtuner init .
archtuner mcp-config . --client codex
archtuner watch --root . --policy .archtuner/policy.json --forecast .archtuner/forecast.json --catalog .archtuner/catalog.json
```

La première commande crée trois fichiers de configuration sous `.archtuner` sans écraser les fichiers existants. La seconde affiche le bloc TOML à intégrer dans Codex. Elle accepte également `vscode`, `cursor` et `claude`. La troisième surveille le projet tant que le processus reste lancé.

L’agent doit lire `arch_events` ou écouter `arch://local/signals`. Le serveur ne réveille pas un agent arrêté. Une recommandation consultative demande une revue. Vérifier un changement avec `--runner` exécute du code du projet et nécessite un environnement de confiance. Voir le [protocole MCP](crates/protocol/README.md) et le [solveur](crates/search/README.md).
