# Résolution des dépendances Rust

[README](../../README.fr.md) · [English](../rust.md)

La capture lit la syntaxe Rust sans compiler le projet. Elle enregistre une dépendance quand le code source la prouve et signale ce qu’elle ne peut pas résoudre. Après une mise à jour d’ArchTuner, régénère les prévisions avec `archtuner optimize`.

## Projets dans un dossier

Un dépôt peut contenir du Rust à côté d’autres langages, sans `Cargo.toml` à la racine. Chaque dossier qui contient un `Cargo.toml` est alors lu comme décrit ici, avec le workspace et les paquets situés dessous, et le [profil portable](../../crates/capture/PORTABLE.md) lit tout le reste. Des projets côte à côte peuvent s’utiliser par des dépendances `path`. `exclude_paths` s’applique à l’ensemble. Le rapport reste celui du profil portable, et `scan` indique combien de modules ont été lus ainsi. `coverage.rust` contient les compteurs de cette page.

Un `Cargo.toml` placé parmi les tests ou les fixtures ne forme pas un projet, et les fichiers qu’aucune cible n’utilise sont écartés. Quand un manifeste ne peut pas être lu, une note le dit et le dossier garde le profil portable, qui manque beaucoup de liens. Pour couper des cycles, les conseils disposent de plus d’informations sur le Rust si tu lances `archtuner optimize --root DOSSIER` sur le dossier lui-même.

Avec un `Cargo.toml` à la racine, seul le Rust est lu. `--portable` lit tous les langages, et tout le Rust sans aucun manifeste.

## Imports et chemins qualifiés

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

## Méthodes et macros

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

## Retours de méthodes et déplacements (0.10)

```rust
let mesure = Capteur::nouveau();
let valeur = mesure.lire().valeur();
```

Le type, son constructeur et ses méthodes peuvent être déclarés dans des fichiers différents. Les liens de contexte `factory` indiquent le fournisseur d’une fonction associée reconnue. Ceux de contexte `method` indiquent la cible de chaque appel de méthode attribué. Le moteur suit les retours explicites vers un type local ou `Self`, y compris par référence, et les champs successifs. Il s’arrête après 32 étapes de propagation ou dès que la cible devient incertaine.

Pour `let x: Conteneur<_> = TEXTE.parse()?;`, le moteur peut déduire le paramètre de type si la source est une chaîne littérale ou une constante littérale locale et si une seule implémentation active de `std::str::FromStr` ou `core::str::FromStr` établit cette spécialisation. L’appel standard sur la chaîne peut rester indéterminé. Les implémentations génériques sans contraintes s’appliquent à tous leurs paramètres distincts. Un nom de méthode seul ne sélectionne jamais un type.

Pour un port généré à partir d’un type autonome importé, ArchTuner examine l’hypothèse d’un déplacement du type avec ses implémentations. Les appels reconnus suivent le nouveau module. Les liens qui servent encore à importer le type via l’ancienne façade restent présents. Les appels seuls ne sont pas traités comme des imports. Si les deux modules restent dans un même cycle, le port apparaît dans les interventions écartées avec le motif `port_cycle_remains`. Tu peux l’examiner avec `reconcile --action ID` sans l’autoriser.

Le champ `coverage_evidence.relocated` distingue les incertitudes de méthode déplacées avec la même implémentation des ajouts et retraits. Jusqu’à 30 correspondances sont décrites dans `relocation_examples`. Le changement de contexte reste bloquant. Le rejeu d’une archive 0.5 conserve sa prévision d’origine.

## Méthodes et variantes de plateforme (0.11)

Dans `load()?.read()`, ArchTuner suit le type de succès déclaré par une fonction accessible, synchrone et non générique. Il reconnaît aussi les liaisons simples `Some(x)` et `Ok(x)` dans `if let` et `match`. Sur un conteneur emprunté, un motif avec `mut` explicite ou un contenu lui-même emprunté reste indéterminé. Une variable mutable peut appeler une méthode qui exige `&mut self`. Dans une implémentation de trait, le type concret de `self` permet de retrouver ses méthodes propres.

`resolved_method_calls` additionne `local_method_calls` et `standard_method_calls`. Seuls les appels locaux peuvent créer un lien entre fichiers du projet. Pour certaines opérations de synchronisation, de collection et de traitement de chaînes, d’options ou de résultats, ArchTuner vérifie le chemin du type standard, le nom de la méthode, le nombre d’arguments et l’emprunt. Cette attribution statique laisse de côté le typage des arguments, les macros arbitraires et les appels dynamiques.

Quand les dernières conditions inconnues sont des `cfg(target_os = …)` dans des fichiers inchangés et que les autres incertitudes restent stables, `reconcile` peut rejouer la même intervention pour chaque système nommé (huit au maximum) et pour toutes les autres valeurs regroupées. Le champ `coverage_evidence.target_os_checks` liste les projections réussies, avec `null` pour ce dernier groupe. Chacune exige des imports complets, un graphe conforme et des incertitudes inchangées. La capture sans cible conserve ses limites et `neutral_blockers`. Le meilleur résultat de ce contrôle est `observed_match` (code strict 1). Ces projections ne compilent ni n’exécutent le projet sur ces systèmes.

## Collections et chemins (0.12)

```rust
fn sample(values: &[Meter]) -> Option<u64> {
    let first = values.first()?;
    Some(first.read())
}
```

Ici, `first()` compte comme un appel à la bibliothèque standard. Le type des éléments permet de rattacher `read()` au module qui implémente `Meter::read(&self)`. ArchTuner suit les références partagées obtenues par `first()`, `last()` et les boucles simples sur les tranches, les vecteurs empruntés et leurs itérateurs partagés. Il vérifie aussi les accès partagés via les types standard `Rc` et `Arc`.

La résolution couvre certaines chaînes d’itérateurs, les chemins, les chaînes littérales, des opérations sur les collections et les entiers. Elle tient compte du récepteur, du nombre d’arguments et des noms de méthodes concurrents. Elle s’arrête quand le type dépend de la transformation dans `map`, de la collection produite par `collect` ou d’un intervalle d’indices. Les références imbriquées et les traits concurrents peuvent laisser un appel indéterminé. L’analyse statique ne vérifie ni les types des arguments ni les implémentations de traits externes au projet.

Après mise à jour, régénère la prévision sur les sources d’origine avec `archtuner optimize`. Seul `match` passe le contrôle `reconcile --fail-on-mismatch`.

## Type d’un appel (0.13)

```rust
pub fn sample(rows: &[Meter], i: usize) -> Option<u8> {
    let meter = rows.get(i)?;
    Some(meter.read())
}
```

Quand l’indice désigne un seul élément, ArchTuner peut relier `read()` au module qui implémente la méthode sur `Meter`. Un intervalle désigne une tranche. Un type d’indice inconnu, une indexation personnalisée, un élément transformé ou une méthode concurrente peuvent laisser la destination indéterminée.

La capture suit aussi certains paramètres de fermetures sur les itérateurs partagés et les retours explicites `Option<Self>`, `Result<Self, E>`, `Rc<Self>` et `Arc<Self>` des implémentations non génériques. Elle interprète `Self` dans le module de définition et reconnaît les implémentations dont les durées de vie sont distinctes et sans contraintes. Elle couvre de nouvelles opérations sur les chaînes, les nombres, le temps et les emprunts partagés. Elle utilise le résultat de `format!` et de `vec!` uniquement après vérification de leur provenance standard, sans développer les macros du projet.

Après mise à jour, relance `archtuner optimize` sur les sources d’origine. Seul `match` passe le contrôle strict. La résolution Rust reste une approximation statique.

## Tuples, clones et macros transmises (0.14)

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

## Valeurs et alias (0.15)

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

## Retours des méthodes de trait (0.16)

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

## Implémentations de traits (0.17)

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

## Champs de variantes et itérateurs (0.18)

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
