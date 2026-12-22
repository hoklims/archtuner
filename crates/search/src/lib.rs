//! Recherche bornée de séquences d'opérations, par gain décroissant potentiel.
//! Les hypothèses de preuve et l'exemple d'affectation figurent dans README.md.
#![forbid(unsafe_code)]

use serde::Serialize;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

mod assignment;
pub use assignment::assign_json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Pass,
    Fail,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Value {
    pub gain: i128,
    pub migration: i128,
    pub drift: i128,
    pub risk: i128,
}

impl Value {
    fn dominates(self, other: Self) -> bool {
        self != other
            && self.gain >= other.gain
            && self.migration <= other.migration
            && self.drift <= other.drift
            && self.risk <= other.risk
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Assessment {
    /// Fail interdit tout prolongement. Unknown suspend le sous-arbre.
    pub prefix: Check,
    /// Une fin de plan non admissible n'interdit pas de prolonger ce préfixe.
    pub terminal: Check,
    /// Majorant valide pour ce plan ET tous ses prolongements, sinon None.
    /// En mode scalaire (`pareto = false`), si ce majorant `U` est strictement
    /// inférieur au meilleur gain `B`, le moteur ne développe pas le sous-arbre.
    /// Un descendant de gain `G > U` échappe alors au contrôle `INVALID_UPPER_BOUND`.
    /// Le modèle [`Problem`] doit garantir la validité des majorants des branches élaguées.
    pub upper: Option<i128>,
    /// Valeur exacte du candidat, requise lorsque les deux contrôles passent.
    pub value: Option<Value>,
}

pub trait Problem {
    type State: Clone;
    fn root(&self) -> Result<Self::State, String>;
    fn assess(&self, state: &Self::State, path: &[usize]) -> Result<Assessment, String>;
    fn actions(&self, state: &Self::State, path: &[usize]) -> Result<Vec<usize>, String>;
    /// path est le préfixe parent. L'action proposée n'est pas encore dans path.
    fn apply(
        &self,
        state: &Self::State,
        path: &[usize],
        action: usize,
    ) -> Result<Self::State, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Nombre maximal d'actions dans le domaine déclaré.
    pub max_depth: usize,
    /// Nombre maximal d'appels à assess, racine comprise.
    pub max_nodes: usize,
    /// Désactive l'élagage scalaire pour explorer les compromis.
    pub pareto: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Optimal,
    Feasible,
    Infeasible,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Stop {
    Exhausted,
    NodeLimit,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub path: Vec<usize>,
    pub value: Value,
}

impl Candidate {
    fn preference(&self) -> (Reverse<i128>, i128, usize, &[usize]) {
        (
            Reverse(self.value.gain),
            self.value.migration,
            self.path.len(),
            &self.path,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub status: Status,
    pub stop: Stop,
    pub best: Option<Candidate>,
    /// Bornes sur le gain optimal, dans l'unité exacte du modèle.
    pub lower: Option<i128>,
    pub upper: Option<i128>,
    pub regret: Option<i128>,
    pub nodes: usize,
    /// Nombre de contrôles indéterminés conservés dans le certificat.
    pub unknown: usize,
    /// Nombre de sous-arbres exclus par impossibilité ou par borne stricte.
    pub pruned: usize,
    /// Un représentant par vecteur non dominé parmi les candidats évalués.
    pub frontier: Vec<Candidate>,
    pub pareto_complete: bool,
    /// Front sans le candidat retenu. Vide lorsque pareto vaut false.
    pub alternatives: Vec<Candidate>,
}

// None dans l'API signifie +∞. Aucune valeur de i128 n'est réservée.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Bound {
    AtMost(i128),
    Unbounded,
}

impl From<Option<i128>> for Bound {
    fn from(value: Option<i128>) -> Self {
        value.map_or(Self::Unbounded, Self::AtMost)
    }
}

struct Pending<S> {
    state: S,
    path: Vec<usize>,
    upper: Bound,
}

// Priorité au plus grand potentiel puis au chemin lexicographiquement minimal.
impl<S> Ord for Pending<S> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.upper
            .cmp(&other.upper)
            .then_with(|| other.path.cmp(&self.path))
    }
}
impl<S> PartialOrd for Pending<S> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<S> PartialEq for Pending<S> {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.upper == other.upper
    }
}
impl<S> Eq for Pending<S> {}

#[derive(Default)]
struct Progress {
    best: Option<Candidate>,
    frontier: Vec<Candidate>,
    nodes: usize,
    unknown: usize,
    pruned: usize,
    unresolved: Option<Bound>,
}

impl Progress {
    fn observe(&mut self, candidate: Candidate, pareto: bool) {
        if self
            .best
            .as_ref()
            .is_none_or(|b| candidate.preference() < b.preference())
        {
            self.best = Some(candidate.clone());
        }
        if !pareto {
            return;
        }
        if self
            .frontier
            .iter()
            .any(|c| c.value.dominates(candidate.value))
        {
            return;
        }
        if let Some(eq) = self
            .frontier
            .iter_mut()
            .find(|c| c.value == candidate.value)
        {
            if candidate.preference() < eq.preference() {
                *eq = candidate;
            }
            return;
        }
        self.frontier
            .retain(|c| !candidate.value.dominates(c.value));
        self.frontier.push(candidate);
    }

    fn suspend(&mut self, bound: Bound) {
        self.unknown += 1;
        self.unresolved = self.unresolved.max(Some(bound));
    }

    fn inferior(&self, upper: Bound, pareto: bool) -> bool {
        !pareto
            && self
                .best
                .as_ref()
                .is_some_and(|b| upper < Bound::AtMost(b.value.gain))
    }

    fn evaluate<S>(
        &mut self,
        mut node: Pending<S>,
        a: Assessment,
        limits: Limits,
        heap: &mut BinaryHeap<Pending<S>>,
    ) -> Result<(), String> {
        self.nodes += 1;
        node.upper = node.upper.min(a.upper.into());
        match a.prefix {
            Check::Fail => {
                self.pruned += 1;
                return Ok(());
            }
            Check::Unknown => {
                self.suspend(node.upper);
                return Ok(());
            }
            Check::Pass => {}
        }
        match a.terminal {
            Check::Pass => {
                let value = a.value.ok_or("MISSING_VALUE")?;
                if Bound::AtMost(value.gain) > node.upper {
                    return Err("INVALID_UPPER_BOUND".into());
                }
                self.observe(
                    Candidate {
                        path: node.path.clone(),
                        value,
                    },
                    limits.pareto,
                );
            }
            Check::Unknown => self.suspend(node.upper),
            Check::Fail => {}
        }
        if node.path.len() < limits.max_depth {
            heap.push(node);
        }
        Ok(())
    }

    fn finish(
        mut self,
        stop: Stop,
        pending: Option<Bound>,
        pareto: bool,
    ) -> Result<Report, String> {
        let complete = stop == Stop::Exhausted && self.unknown == 0;
        let status = match (self.best.is_some(), complete) {
            (true, true) => Status::Optimal,
            (true, false) => Status::Feasible,
            (false, true) => Status::Infeasible,
            (false, false) => Status::Unknown,
        };
        let lower = self.best.as_ref().map(|b| b.value.gain);
        let global = pending.max(self.unresolved).max(lower.map(Bound::AtMost));
        let upper = match global {
            Some(Bound::AtMost(n)) => Some(n),
            _ => None,
        };
        let regret = match (lower, upper) {
            (Some(l), Some(u)) => Some(u.checked_sub(l).ok_or("NUMERIC_OVERFLOW")?),
            _ => None,
        };
        self.frontier
            .sort_by(|a, b| a.preference().cmp(&b.preference()));
        let alternatives = self
            .frontier
            .iter()
            .filter(|c| Some(*c) != self.best.as_ref())
            .cloned()
            .collect();
        Ok(Report {
            status,
            stop,
            best: self.best,
            lower,
            upper,
            regret,
            nodes: self.nodes,
            unknown: self.unknown,
            pruned: self.pruned,
            frontier: self.frontier,
            pareto_complete: pareto && complete,
            alternatives,
        })
    }
}

/// Recherche déterministe si les callbacks du modèle sont purs. Aucun état
/// identique en apparence n'est fusionné. Les erreurs techniques interrompent
/// le calcul et ne constituent jamais une preuve d'infaisabilité.
pub fn search<P: Problem>(
    problem: &P,
    limits: Limits,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Report, String> {
    let mut progress = Progress::default();
    let mut heap = BinaryHeap::new();
    let mut interruption = |n: usize| {
        if n >= limits.max_nodes {
            Some(Stop::NodeLimit)
        } else if cancelled() {
            Some(Stop::Cancelled)
        } else {
            None
        }
    };
    if let Some(stop) = interruption(0) {
        return progress.finish(stop, Some(Bound::Unbounded), limits.pareto);
    }
    let root = problem.root()?;
    let assessment = problem.assess(&root, &[])?;
    progress.evaluate(
        Pending {
            state: root,
            path: Vec::new(),
            upper: Bound::Unbounded,
        },
        assessment,
        limits,
        &mut heap,
    )?;
    while let Some(node) = heap.pop() {
        if progress.inferior(node.upper, limits.pareto) {
            progress.pruned += 1;
            continue;
        }
        let mut actions = problem.actions(&node.state, &node.path)?;
        actions.sort_unstable();
        actions.dedup();
        for action in actions {
            if progress.inferior(node.upper, limits.pareto) {
                progress.pruned += 1;
                break;
            }
            if let Some(stop) = interruption(progress.nodes) {
                // Il reste au moins un enfant non évalué du nœud courant.
                // Son majorant couvre aussi le reste de la file de priorité.
                return progress.finish(stop, Some(node.upper), limits.pareto);
            }
            let state = problem.apply(&node.state, &node.path, action)?;
            let mut path = node.path.clone();
            path.push(action);
            let assessment = problem.assess(&state, &path)?;
            progress.evaluate(
                Pending {
                    state,
                    path,
                    upper: node.upper,
                },
                assessment,
                limits,
                &mut heap,
            )?;
        }
    }
    progress.finish(Stop::Exhausted, None, limits.pareto)
}
