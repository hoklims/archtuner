# arch-capture

Cette bibliothèque Rust produit une projection syntaxique locale des sources vers le [graphe de modules v1 d’Archify Code Analysis](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/schemas/module-graph.schema.json). Son implémentation est indépendante. Le contrat d’origine est crédité à theshyfan et tt-a1i, licence MIT. Le [profil Rust amont](https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/docs/RUST.md) a une portée plus large pour la résolution des appels.

## Utilisation

```rust
use arch_capture::{capture, CaptureCache};
use std::path::Path;

fn comparer(base: &Path, candidat: &Path) -> Result<bool, String> {
    let a = capture(base)?;
    let mut cache = CaptureCache::default();
    let b = cache.capture(candidat)?;
    Ok(a["public_api"] == b["public_api"])
}
```

La comparaison indique uniquement l’égalité des empreintes retenues. Une décision automatisée doit en plus vérifier la couverture de sa règle, les contrats et les tests. Le même cache peut être réutilisé pour deux captures, y compris dans deux dossiers différents. Chaque passage relit et hache les octets, réemploie les faits syntaxiques si le chemin relatif, SHA-256 et les fonctionnalités correspondent, puis reconstruit toutes les liaisons et les degrés. Les compteurs `parsed_files` et `reused_files` restent hors de l’instantané pour rendre les résultats comparables. Le cache reste en mémoire.

## Ce qui est mesuré

* `files` contient les empreintes SHA-256 de chaque fichier `.rs`, `Cargo.toml` et `Cargo.lock` inventorié. Les fichiers cachés, `target`, `vendor` et `node_modules` sont exclus. Les liens symboliques et les jonctions rencontrés dans la portée provoquent une erreur. La bibliothèque ne lance ni Cargo, ni le compilateur, ni les scripts du dépôt. Les chemins déclarés par le dépôt sont confrontés à l’inventaire. Aucun contenu de fichier ne figure dans les sorties. Les noms de chemins, de paquets et d’identifiants restent des données locales.
* `graph.repository.revision` identifie cet inventaire par l’empreinte de sa table JSON triée. L’appelant associe séparément cette valeur à la révision Git, aux paramètres du moteur et aux politiques. Utiliser une copie immuable car plusieurs lectures du système de fichiers ne forment pas une transaction.
* `graph.fileModules` porte la correspondance exacte. Un fichier de production accessible depuis une cible lib ou bin donne un module. Les modules en ligne restent dans le fichier parent. L’identifiant se déduit normalement du chemin, sans le premier dossier `src` ni l’extension, avec `__` entre les segments. Les caractères incompatibles et les collisions utilisent une empreinte de chemin. Pour comparer deux révisions, consulter la table de chacune et traiter les renommages explicitement.
* `graph.edges` agrège les couples orientés entre fichiers distincts. Chaque feuille d’import ou chemin qualifié lié ajoute une unité au poids. Les seules déclarations `mod` déterminent l’appartenance des fichiers. Les cinq premiers témoins au plus indiquent fichier, ligne de départ à partir de 1 et fichier cible. Les degrés comptent les voisins distincts. L’instabilité vaut fanOut / (fanIn + fanOut), avec `null` pour un sommet isolé. `loc` compte les lignes physiques, commentaires et tests en ligne compris.
* `coverage.module_holders` associe à chaque fichier celui du module qui le contient, avec ses déclarations `mod` et ses attributs `path`. `coverage.passed_names` donne les fichiers qui définissent les noms qu’un fichier prend à travers un module situé au-dessus de lui : la ligne (`line`), ce module (`through`), et si l’usage est certain (`sure`) ou seulement suggéré par un mot du fichier. Les deux valent `null` quand les modules transmettent trop de noms pour les suivre.
* `graph.unresolved.items` conserve les références incertaines détectées et les causes de couverture partielle. L’objet `unresolved` est vide en l’absence de tels constats.
* `public_api` inventorie des déclarations syntaxiques triées avec chemin, type de déclaration et empreinte. Les fonctions publiques utilisent leur signature sans leur corps. Les blocs d’implémentation regroupent leurs signatures et les types peuvent inclure des champs privés. Une réexportation, un déplacement ou certains changements de présentation peuvent modifier ces empreintes. Elles ne prouvent ni la visibilité effective ni la compatibilité binaire.
* `coverage.test_files` liste les fichiers exclus identifiables par les conventions `tests/` et `tests.rs`. `coverage.test_regions` identifie les éléments annotés directement par `#[test]` et `#[cfg(test)]` avec leurs lignes et l’empreinte de leurs jetons. Les tests restent hors du graphe de production. Les cibles de tests personnalisées et les conditions composées ne sont pas toutes identifiées séparément.

## Portée du profil syn-rust-local-default-v1

La découverte considère les manifestes de paquets présents sous la racine. Elle traite les cibles usuelles, les modules imbriqués, les attributs de chemin littéraux, les dépendances locales renommées ou héritées du workspace, les fonctionnalités simples par défaut, les imports groupés, les alias, `crate`, `self`, `super` et les chemins qualifiés. Elle ne reproduit pas toute la sélection de membres et de cibles de Cargo. La sélection des options transitives, les macros, les variantes conditionnelles fines, les dépendances générées, certains réexports ou alias en chaîne et la résolution de types exigent des contrôles complémentaires. Les appels sans qualification ne créent pas un deuxième lien après un import.

### Imports globaux à partir de la version 0.3.0

Pour `use crate::b::*`, un usage visible comme `from_b()` justifie un seul lien d’import vers le module fournisseur, même si plusieurs appels utilisent le même symbole. Le collecteur distingue les valeurs, les types et les préfixes de chemin. Les imports nommés priment. Les alias de modules et les réexportations simples conservent le passage par la façade. Les réexportations par `*` sont traitées avant les portées consommatrices, sans expansion récursive des chaînes de globaux.

Un import sans usage démontrable (`unproven_glob`), plusieurs fournisseurs possibles (`ambiguous_glob`), une visibilité insuffisante (`private_symbol`) ou un import global dans un bloc (`block_import`) limitent la couverture. Les noms liés localement sont écartés dans l’élément englobant. Une condition imbriquée inactive ou indécidable peut écarter les usages de cet élément. Ce choix prudent peut laisser des liens réels sans preuve. Les méthodes de traits, les variantes d’énumérations et le contenu des macros restent hors du mécanisme de preuve des globaux.

### Indicateurs de couverture

| Champ | Interprétation |
|---|---|
| `syntax_complete` | Fichiers actifs accessibles et parsés dans le profil choisi |
| `imports_complete` | Inventaire des imports explicites sans lacune bloquante connue de portée, ni feuille non résolue |
| `public_api_complete` | Inventaire des signatures syntaxiques prises en charge, hors génération et expansion |
| `complete` | Aucune incertitude détectée sur cette projection syntaxique |
| `semantic_complete` | Toujours faux. La résolution sémantique complète est hors du profil |

`confirmed_imports` compte les feuilles locales résolues, `confirmed_import_edges` les couples inter-fichiers distincts possédant au moins un import, et `external_imports` les feuilles classées hors du graphe. Les diagnostics de méthodes, macros et conditions imbriquées peuvent limiter la couverture globale malgré une lecture complète des imports explicites.

## Vérification hors ligne

Depuis la crate, avec les dépendances déjà disponibles, lancer `cargo test --offline`. Pour le cas réel facultatif, fournir le chemin local de `semver-1.0.28` dans `ARCH_CAPTURE_SEMVER` puis lancer `cargo test --offline -- --include-ignored`. Le test vérifie les témoins des deux dépendances croisées entre `src/error.rs` et `src/parse.rs`, ainsi que les degrés et l’instabilité de chaque module. Les tests synthétiques comparent également la capture incrémentale à une reconstruction à froid.
