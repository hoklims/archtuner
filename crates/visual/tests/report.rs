use arch_visual::{render, render_pair, validate};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn graph(n: usize, arcs: &[(usize, usize)]) -> Value {
    let pairs: BTreeSet<_> = arcs.iter().copied().filter(|(u, v)| u != v).collect();
    let modules:Vec<_>=(0..n).map(|id|{
        let a=pairs.iter().filter(|p|p.1==id).count();
        let b=pairs.iter().filter(|p|p.0==id).count();
        json!({"id":id.to_string(),"label":format!("module {id}"),"path":format!("{id}.rs"),"files":1,"loc":10,"fanIn":a,"fanOut":b,
            "instability":if a+b==0{None}else{Some(b as f64/(a+b) as f64)},"entry":[format!("{id}.rs")]})
    }).collect();
    let edges:Vec<_>=arcs.iter().map(|(from,to)|json!({"from":from.to_string(),"to":to.to_string(),"weight":1,
        "kinds":{"import":1,"eager":0},"evidence":[{"file":format!("{from}.rs"),"to":format!("{to}.rs"),"line":1}]})).collect();
    json!({"schema_version":1,"repository":{"name":"Atlas","revision":"a123"},"grouping":{"depth":1,"groups":[],"packageBoundaries":true},
        "excluded":{"roles":[],"files":0},"unresolved":{},"modules":modules,"edges":edges})
}
fn data(html: &str) -> Value {
    serde_json::from_str(
        html.split_once(r#"<script id="facts" type="application/json">"#)
            .unwrap()
            .1
            .split_once("</script>")
            .unwrap()
            .0,
    )
    .unwrap()
}

#[test]
fn diamond_and_duplicate_do_not_inflate_impact() {
    let input = graph(5, &[(0, 1), (0, 2), (0, 3), (1, 4), (2, 4), (3, 4), (3, 4)]);
    let (a, page) = render(&input, None).unwrap();
    let d = data(&page);
    assert!(!page.contains("↓null"));
    assert!(page.contains("↓0 ↑3") && page.contains("↓3 ↑0"));
    assert_eq!(a["connections"].as_array().unwrap().len(), 6);
    assert_eq!(d["views"][0]["nodes"][4]["impact"], 4);
    assert_eq!(d["views"][0]["cycles"], 0);
    assert_eq!(d["views"][0]["diagram"], a);
    assert_eq!(a["components"][0]["id"], "m_0");
    assert_eq!(a["diagram_type"], "architecture");
    assert!(page.find("class=\"arc ").unwrap() < page.find("class=\"node ").unwrap());
    assert_eq!(page.matches("class=\"c-mask\"").count(), 5);
}
#[test]
fn self_loop_and_cycle_are_distinct_from_degrees() {
    let (_, page) = render(&graph(5, &[(0, 1), (1, 2), (2, 1), (2, 3), (4, 4)]), None).unwrap();
    let v = &data(&page)["views"][0];
    assert_eq!(v["cycles"], 3);
    assert_eq!(v["nodes"][4]["impact"], 0);
    assert_eq!(v["nodes"][1]["impact"], 2);
    assert_eq!(v["nodes"][3]["impact"], 3);
    assert_eq!(v["nodes"][3]["cycle"], false);
}
#[test]
fn dual_views_share_coordinates_and_track_deltas() {
    let g = graph(3, &[(0, 1), (1, 2)]);
    let mut target = graph(4, &[(0, 1), (1, 3)]);
    target["modules"][1]["path"] = json!("new.rs");
    target["edges"][0]["weight"] = json!(7);
    let (a, b, page) = render_pair(&g, &target).unwrap();
    let d = data(&page);
    assert!(!page.contains("↓null"));
    for i in 0..3 {
        assert_eq!(a["components"][i]["pos"], b["components"][i]["pos"])
    }
    for i in 0..2 {
        assert_eq!(d["views"][i]["deltaEdges"], 1);
        assert_eq!(d["views"][i]["changed"], 1);
        assert_eq!(d["views"][i]["moved"], 1);
    }
    assert_eq!(d["views"][1]["deltaNodes"], 1);
    assert_eq!(d["comparable"], true);
    target["grouping"]["depth"] = json!(3);
    assert_eq!(
        data(&render_pair(&g, &target).unwrap().2)["comparable"],
        false
    );
}
#[test]
fn invalid_shapes_and_inconsistent_facts_are_rejected() {
    let good = graph(2, &[(0, 1)]);
    validate(&good).unwrap();
    for (pointer, value) in [
        ("/schema_version", json!(2)),
        ("/modules/0/id", json!("1")),
        ("/modules/0/id", json!("0\"")),
        ("/modules/0/files", json!(0)),
        ("/modules/0/entry", json!([])),
        ("/modules/0/fanIn", json!(1)),
        ("/modules/0/instability", json!(0.77)),
        ("/grouping/depth", json!(0)),
        ("/edges/0/to", json!("unknown")),
        ("/edges/0/kinds", json!({"eager":1})),
        ("/edges/0/weight", json!(0)),
        ("/edges/0/evidence/0/line", json!(0)),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(validate(&bad).is_err(), "{pointer}");
        assert!(render(&good, Some(&bad)).is_err(), "{pointer}");
    }
    let mut bad = good.clone();
    bad["grouping"]["java"] = json!(null);
    assert!(validate(&bad).is_err());
    let mut bad = good.clone();
    bad["fileModules"] = json!({"orphan.rs":"none"});
    assert!(validate(&bad).is_err());
    let mut bad = good.clone();
    bad["surprise"] = json!(true);
    assert!(validate(&bad).is_err());
    let mut bad = good.clone();
    bad["edges"][0]["evidence"][0]["contexts"] = json!(["dup", "dup"]);
    assert!(validate(&bad).is_err());
    let mut bad = good.clone();
    bad["modules"][0]
        .as_object_mut()
        .unwrap()
        .remove("instability");
    assert!(validate(&bad).is_err());
    assert!(render(&graph(0, &[]), None).is_err());
}
#[test]
fn graph_strings_remain_text_only() {
    let mut g = graph(1, &[]);
    let payload = "</script><img src=x onerror=alert(1)>";
    for p in ["/modules/0/label", "/repository/name", "/modules/0/path"] {
        *g.pointer_mut(p).unwrap() = json!(payload);
    }
    let (_, html) = render(&g, None).unwrap();
    assert!(!html.contains("<img"));
    assert!(!html.contains("innerHTML"));
    assert!(!html.contains("https://"));
    assert!(html.contains("&lt;/script&gt;"));
    assert_eq!(data(&html)["views"][0]["name"], payload);
}
#[test]
fn dense_view_is_bounded_and_geometry_is_valid() {
    let arcs: Vec<_> = (0..34).flat_map(|u| (0..34).map(move |v| (u, v))).collect();
    let (a, page) = render(&graph(34, &arcs), None).unwrap();
    let nodes = a["components"].as_array().unwrap();
    assert_eq!(nodes.len(), 24);
    assert_eq!(a["connections"].as_array().unwrap().len(), 54);
    let d = data(&page);
    assert!(!page.contains("↓null"));
    assert_eq!(d["views"][0]["nodes"][0]["impact"], 33);
    let mut positions = vec![];
    for c in nodes {
        let xy = |i: usize| c["pos"][i].as_i64().unwrap();
        let (x, y) = (xy(0), xy(1));
        assert!(x >= 20 && y >= 20);
        assert!(
            x + 204 < a["meta"]["viewBox"][0].as_i64().unwrap()
                && y + 96 < a["meta"]["viewBox"][1].as_i64().unwrap()
        );
        for &(u, v) in &positions {
            assert!(i64::abs(x - u) > 192 || i64::abs(y - v) > 84);
        }
        positions.push((x, y));
    }
}
