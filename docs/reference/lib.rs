//! Référence exécutable. Aucun service, aucune écriture sur le projet étudié.
#![forbid(unsafe_code)]
pub mod archify_port;
pub mod decision;
pub mod graph_core;

#[cfg(test)]
mod fixtures;
