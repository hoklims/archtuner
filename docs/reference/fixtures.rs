//! Projections typées des deux fixtures JSON jointes. Aucun parseur JSON dans ce noyau.
//! Les positions de rendu restent indépendantes des faits architecturaux.
use super::{archify_port::*, decision, graph_core};

#[test]
fn moteur_architecture_archify_260() {
    let d = Diagram {
        view_box: Some([1010.0, 605.0]),
        components: vec![
            Component {
                id: "source".into(),
                label: "Dépôt Rust".into(),
                pos: [40.0, 90.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "extract".into(),
                label: "Extraction".into(),
                pos: [285.0, 90.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "graph".into(),
                label: "Graphe typé".into(),
                pos: [530.0, 90.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "search".into(),
                label: "Solveur".into(),
                pos: [775.0, 90.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "tickets".into(),
                label: "Intentions".into(),
                pos: [40.0, 256.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "service".into(),
                label: "Orchestration".into(),
                pos: [285.0, 256.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "policy".into(),
                label: "Politique".into(),
                pos: [530.0, 256.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "math".into(),
                label: "Évaluation".into(),
                pos: [775.0, 256.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "client".into(),
                label: "Agent IA".into(),
                pos: [40.0, 425.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "mcp".into(),
                label: "Serveur MCP".into(),
                pos: [285.0, 425.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "log".into(),
                label: "Journal local".into(),
                pos: [530.0, 425.0],
                size: Some([146.0, 64.0]),
            },
            Component {
                id: "check".into(),
                label: "Vérification".into(),
                pos: [775.0, 425.0],
                size: Some([146.0, 64.0]),
            },
        ],
        boundaries: vec![Boundary {
            label: "MOTEUR RUST  /  traitement local".into(),
            wraps: vec![
                "extract".into(),
                "graph".into(),
                "search".into(),
                "service".into(),
                "policy".into(),
                "math".into(),
                "mcp".into(),
                "log".into(),
                "check".into(),
            ],
            pad: Some(30.0),
        }],
        connections: vec![
            Connection {
                from: "source".into(),
                to: "extract".into(),
                label: "révision".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "extract".into(),
                to: "graph".into(),
                label: "relations".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "graph".into(),
                to: "search".into(),
                label: "cibles".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "tickets".into(),
                to: "service".into(),
                label: "objectif".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "service".into(),
                to: "policy".into(),
                label: "règles".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "policy".into(),
                to: "math".into(),
                label: "mesures".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "math".into(),
                to: "search".into(),
                label: "".into(),
                from_side: Some(Side::Right),
                to_side: Some(Side::Right),
                via: Some(vec![[975.0, 288.0], [975.0, 122.0]]),
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "search".into(),
                to: "service".into(),
                label: "plans".into(),
                from_side: Some(Side::Bottom),
                to_side: Some(Side::Top),
                via: Some(vec![[848.0, 208.0], [358.0, 208.0]]),
                label_at: Some([599.0, 199.0]),
                ..Default::default()
            },
            Connection {
                from: "service".into(),
                to: "log".into(),
                label: "".into(),
                from_side: Some(Side::Bottom),
                to_side: Some(Side::Top),
                via: Some(vec![[358.0, 374.0], [603.0, 374.0]]),
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "log".into(),
                to: "mcp".into(),
                label: "événements".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "mcp".into(),
                to: "client".into(),
                label: "mission".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
            Connection {
                from: "client".into(),
                to: "mcp".into(),
                label: "candidat".into(),
                from_side: Some(Side::Top),
                to_side: Some(Side::Top),
                via: Some(vec![[113.0, 396.0], [358.0, 396.0]]),
                label_at: Some([193.0, 390.0]),
                ..Default::default()
            },
            Connection {
                from: "mcp".into(),
                to: "check".into(),
                label: "contrôle indépendant".into(),
                from_side: Some(Side::Bottom),
                to_side: Some(Side::Bottom),
                via: Some(vec![[358.0, 545.0], [848.0, 545.0]]),
                label_at: Some([620.0, 539.0]),
                ..Default::default()
            },
            Connection {
                from: "check".into(),
                to: "log".into(),
                label: "verdict".into(),
                from_side: None,
                to_side: None,
                via: None,
                label_at: None,
                ..Default::default()
            },
        ],
    };
    let layout = validate(&d).unwrap();
    assert_eq!(layout.view_box, [1010.0, 605.0]);
    assert_eq!(
        layout.boundaries,
        vec![Rect {
            x: 255.,
            y: 60.,
            width: 696.,
            height: 449.
        }]
    );
}
#[test]
fn graph_after_discount_extraction() {
    let nodes = ["shop", "cart", "order", "invoice", "discount"];
    let edges = [
        ("shop", "cart"),
        ("shop", "order"),
        ("shop", "invoice"),
        ("cart", "discount"),
        ("order", "discount"),
        ("invoice", "discount"),
    ];
    let stats = graph_core::analyze(&nodes, &edges).unwrap();
    let expected = [
        (0, 3, 1.0),
        (1, 1, 0.5),
        (1, 1, 0.5),
        (1, 1, 0.5),
        (3, 0, 0.0),
    ];
    for (row, (in_degree, out_degree, instability)) in stats.iter().zip(expected) {
        assert!(!row.cycle);
        assert_eq!((row.fan_in, row.fan_out), (in_degree, out_degree));
        let (n, d) = row.instability().unwrap();
        assert_eq!((n as f64) / (d as f64), instability);
    }
    assert_eq!(stats[4].consumers, 4);
    let propagation = stats.iter().map(|m| m.consumers).sum::<usize>();
    assert_eq!(propagation, 7);
    let projected = decision::score(&[decision::Metric {
        weight: 10000,
        good: 0,
        bad: 20,
        actual: Some(propagation as i64),
    }])
    .unwrap();
    assert_eq!(projected.low, 35000000);
}
