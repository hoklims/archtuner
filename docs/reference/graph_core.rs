//! Projection orientée des dépendances de modules, en Rust standard.
//!
//! Référence des métriques : Archify / Code Analysis, theshyfan et tt-a1i.
//! <https://github.com/tt-a1i/archify/blob/694919b8b402137380e97b4f65f0f9ae244cf622/archify/modules/code-analysis/docs/TECH-GUIDE.md>
//! Implémentation indépendante. Le calcul des consommateurs transitifs inclut
//! les dépendances directes. Les boucles explicites signalent un cycle local.
//!
//! L'appelant choisit la projection (production, test, variante de compilation)
//! et établit sa couverture. Ce module ne lit ni le code ni les poids des liens.
//! Une absence de chemin ne vaut que pour le graphe fourni.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    pub id: String,
    /// Nombre d'autres modules qui dépendent directement de celui-ci.
    pub fan_in: usize,
    /// Nombre d'autres modules dont dépend directement celui-ci.
    pub fan_out: usize,
    /// Un chemin non vide ramène au module, y compris une boucle sur lui-même.
    pub cycle: bool,
    /// Nombre d'autres modules qui atteignent celui-ci, chacun compté une fois.
    pub consumers: usize,
}

impl Stats {
    /// Rapport exact (numérateur, dénominateur) sans réduction ni arrondi.
    /// Sans voisin distinct, l'instabilité est indéfinie.
    pub fn instability(&self) -> Option<(usize, usize)> {
        let total = self.fan_in + self.fan_out;
        (total != 0).then_some((self.fan_out, total))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    DuplicateNode(String),
    UnknownNode(String),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateNode(id) => write!(f, "identifiant de module en double : {id:?}"),
            Self::UnknownNode(id) => write!(f, "module absent de la projection : {id:?}"),
        }
    }
}

impl std::error::Error for GraphError {}

/// Chaque couple (u, v) signifie que u dépend de v. Les identifiants sont
/// comparés tels quels et les résultats suivent l'ordre de `nodes`.
///
/// Un lien répété compte une fois. Les boucles locales sont exclues des
/// degrés entre modules et du nombre de consommateurs.
///
/// Pour V nœuds, M liens fournis et E couples distincts, l'indexation coûte
/// O((V + M) log(V + 2)) comparaisons. Les parcours inverses itératifs coûtent
/// O(V (V + E)) au pire et l'ensemble occupe O(V + E) cases, hors chaînes.
/// Borner la taille des projections en amont pour les grands dépôts.
pub fn analyze(nodes: &[&str], edges: &[(&str, &str)]) -> Result<Vec<Stats>, GraphError> {
    let mut index = BTreeMap::new();
    for (i, &id) in nodes.iter().enumerate() {
        if index.insert(id, i).is_some() {
            return Err(GraphError::DuplicateNode(id.to_owned()));
        }
    }
    let resolve = |id: &str| {
        index
            .get(id)
            .copied()
            .ok_or_else(|| GraphError::UnknownNode(id.to_owned()))
    };
    let mut incoming = vec![BTreeSet::new(); nodes.len()];
    let mut outgoing = vec![0; nodes.len()];
    let mut loops = vec![false; nodes.len()];
    for &(source, target) in edges {
        let u = resolve(source)?;
        let v = resolve(target)?;
        if u == v {
            loops[u] = true;
        } else if incoming[v].insert(u) {
            outgoing[u] += 1;
        }
    }

    // L'indice de la racine sert de marque de visite pour son propre parcours.
    // Une rencontre avec la racine prouve un cycle. Retrouver un autre nœud
    // déjà vu peut simplement signaler deux chemins vers un même consommateur.
    let mut visited = vec![usize::MAX; nodes.len()];
    let mut stack = Vec::new();
    let mut result = Vec::with_capacity(nodes.len());
    for (root, &id) in nodes.iter().enumerate() {
        let mut cycle = loops[root];
        let mut consumers = 0;
        visited[root] = root;
        stack.push(root);
        while let Some(current) = stack.pop() {
            for &user in &incoming[current] {
                if user == root {
                    cycle = true;
                } else if visited[user] != root {
                    visited[user] = root;
                    consumers += 1;
                    stack.push(user);
                }
            }
        }
        result.push(Stats {
            id: id.to_owned(),
            fan_in: incoming[root].len(),
            fan_out: outgoing[root],
            cycle,
            consumers,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_isolated() {
        assert!(analyze(&[], &[]).unwrap().is_empty());
        let a = analyze(&["z", "a"], &[]).unwrap();
        assert_eq!((&a[0].id[..], &a[1].id[..]), ("z", "a"));
        assert!(
            a.iter()
                .all(|v| !v.cycle && v.consumers == 0 && v.instability().is_none())
        );
    }

    #[test]
    fn invalid_identity() {
        assert_eq!(
            analyze(&["x", "x"], &[]),
            Err(GraphError::DuplicateNode("x".into()))
        );
        for edge in [("?", "x"), ("x", "?"), ("?", "?")] {
            assert_eq!(
                analyze(&["x"], &[edge]),
                Err(GraphError::UnknownNode("?".into()))
            );
        }
    }

    #[test]
    fn repeated_edges_and_diamond() {
        let nodes = ["ui", "left", "right", "base"];
        let edges = [
            ("ui", "left"),
            ("ui", "right"),
            ("left", "base"),
            ("right", "base"),
        ];
        let a = analyze(&nodes, &edges).unwrap();
        let repeated: Vec<_> = edges.iter().rev().chain(edges.iter()).copied().collect();
        assert_eq!(analyze(&nodes, &repeated).unwrap(), a);
        assert_eq!(a[0].instability(), Some((2, 2)));
        assert_eq!(a[1].instability(), Some((1, 2)));
        assert_eq!(a[3].instability(), Some((0, 2)));
        assert_eq!(a[3].consumers, 3);
        assert!(a.iter().all(|v| !v.cycle));
    }

    #[test]
    fn explicit_self_loop() {
        let a = analyze(&["a"], &[("a", "a"), ("a", "a")]).unwrap();
        assert!(a[0].cycle);
        assert_eq!(a[0].consumers, 0);
        assert_eq!(a[0].instability(), None);
    }

    #[test]
    fn consumers_across_a_cycle() {
        let a = analyze(
            &["entry", "a", "b", "base"],
            &[("entry", "a"), ("a", "b"), ("b", "a"), ("b", "base")],
        )
        .unwrap();
        let observed: Vec<_> = a.iter().map(|v| (v.cycle, v.consumers)).collect();
        assert_eq!(observed, [(false, 0), (true, 2), (true, 2), (false, 3)]);
        assert_eq!(a[2].instability(), Some((2, 3)));
    }

    #[test]
    fn all_three_node_graphs_against_transitive_closure() {
        // Oracle indépendant par fermeture de Warshall, sans diagonale initiale.
        let ids = ["a", "b", "c"];
        for mask in 0u16..512 {
            let mut edges = Vec::new();
            let mut reach = [[false; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    if mask & (1 << (3 * i + j)) != 0 {
                        edges.push((ids[i], ids[j]));
                        reach[i][j] = true;
                    }
                }
            }
            let direct = reach;
            for k in 0..3 {
                for i in 0..3 {
                    for j in 0..3 {
                        reach[i][j] |= reach[i][k] && reach[k][j];
                    }
                }
            }
            for (i, v) in analyze(&ids, &edges).unwrap().iter().enumerate() {
                let expected = Stats {
                    id: ids[i].into(),
                    fan_in: (0..3).filter(|&j| j != i && direct[j][i]).count(),
                    fan_out: (0..3).filter(|&j| j != i && direct[i][j]).count(),
                    cycle: reach[i][i],
                    consumers: (0..3).filter(|&j| j != i && reach[j][i]).count(),
                };
                assert_eq!(*v, expected, "mask {mask:09b}");
            }
        }
    }
}
