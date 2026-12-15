use arch_search::assign_json;
use serde_json::{Value, json};

const EXAMPLE: &str = include_str!("../examples/assignment.json");
fn run(input: &Value) -> Value {
    serde_json::from_str(&assign_json(&input.to_string()).unwrap()).unwrap()
}

#[test]
fn published_example_and_limits() {
    let mut input: Value = serde_json::from_str(EXAMPLE).unwrap();
    let result = run(&input);
    assert_eq!(result["status"], "OPTIMAL");
    assert_eq!(result["best"]["total_cost"], "8");
    assert_eq!(result["best"]["migration_cost"], "5");
    assert_eq!(result["best"]["crossing_cost"], "3");
    assert_eq!(
        result["best"]["assignment"],
        json!({"http":"api","pricing":"core","round":"core","tax":"core"})
    );
    assert_eq!(result["regret"], "0");
    input["components"].as_array_mut().unwrap().reverse();
    input["modules"].as_array_mut().unwrap().reverse();
    input["dependencies"].as_array_mut().unwrap().reverse();
    assert_eq!(run(&input), result);
    input["max_nodes"] = json!(1);
    let interrupted = run(&input);
    assert_eq!(interrupted["status"], "UNKNOWN");
    assert_eq!(interrupted["lower_cost"], "0");
    assert!(interrupted["upper_cost"].is_null());
    input["max_nodes"] = json!(100);
    input["budget"] = json!(4);
    assert_eq!(run(&input)["status"], "INFEASIBLE");
}

#[test]
fn isolated_constraints_and_opening_once() {
    let mut input = json!({
        "modules":[{"id":"a","min_size":2,"max_size":3,"opening_cost":9}],
        "components":[{"id":"x","size":1,"move_cost":2},{"id":"y","size":1,"move_cost":4}],
        "dependencies":[{"from":"x","to":"y","cost":1},{"from":"y","to":"x","cost":3}],
        "acyclic":true,"max_nodes":10,"budget":15
    });
    let r = run(&input);
    assert_eq!(r["best"]["total_cost"], "15");
    assert_eq!(r["best"]["crossing_edges"], "0");
    input["modules"][0]["min_size"] = json!(3);
    assert_eq!(run(&input)["status"], "INFEASIBLE");
    input["modules"][0]["min_size"] = json!(1);
    input["components"][0]["allowed_modules"] = json!([]);
    assert_eq!(run(&input)["status"], "INFEASIBLE");
}

#[test]
fn invalid_json_and_references() {
    let mut input: Value = serde_json::from_str(EXAMPLE).unwrap();
    input["typo"] = json!(true);
    assert!(
        assign_json(&input.to_string())
            .unwrap_err()
            .starts_with("INVALID_JSON")
    );
    input.as_object_mut().unwrap().remove("typo");
    input["components"][0]["id"] = json!("round");
    assert!(
        assign_json(&input.to_string())
            .unwrap_err()
            .starts_with("INVALID_ID")
    );
    input["components"][0]["id"] = json!("http");
    input["components"][0]["current"] = json!("unknown");
    assert!(
        assign_json(&input.to_string())
            .unwrap_err()
            .starts_with("UNKNOWN_MODULE")
    );
}

#[test]
fn oracle_for_all_placements_in_128_models() {
    let modules = ["a", "b", "z"];
    for config in 0u32..128 {
        let cap = if config & 1 != 0 { 2 } else { 3 };
        let freeze = config & 2 != 0;
        let dag = config & 4 != 0;
        let forbid = config & 8 != 0;
        let budget = if config & 16 != 0 { 2 } else { 7 };
        let min = if config & 32 != 0 { 2 } else { 0 };
        let restrict = config & 64 != 0;
        let input = json!({
            "modules":[{"id":"a","max_size":cap},{"id":"b","max_size":cap},
                {"id":"z","min_size":min,"max_size":3,"opening_cost":1}],
            "components":[{"id":"u","current":"a","size":1,"move_cost":2,"frozen":freeze},
                {"id":"v","current":"b","size":1,"move_cost":1},
                {"id":"w","current":"a","size":1,"move_cost":1,
                 "allowed_modules":if restrict {vec!["b","z"]}else{modules.to_vec()}}],
            "dependencies":[{"from":"u","to":"v","cost":7},{"from":"v","to":"w","cost":5},
                {"from":"w","to":"u","cost":2}],
            "acyclic":dag,
            "forbidden_edges":if forbid {vec![["a","b"]]} else {vec![]},
            "budget":budget, "max_nodes":100, "pareto":config%3==0
        });
        // Les trois dépendances forment un anneau. Sa projection est acyclique
        // exactement lorsque les trois composants sont dans le même module.
        let oracle = (0usize..27)
            .filter_map(|n| {
                let (u, v, w) = (n / 9, (n / 3) % 3, n % 3);
                let placement = [u, v, w];
                let arcs = [(u, v), (v, w), (w, u)];
                let count = |id| placement.iter().filter(|&&m| m == id).count();
                if count(0) > cap
                    || count(1) > cap
                    || (count(2) != 0 && count(2) < min)
                    || (freeze && u != 0)
                    || (restrict && w == 0)
                    || (forbid && arcs.contains(&(0, 1)))
                    || (dag && !(u == v && v == w))
                {
                    return None;
                }
                let migration = 2 * usize::from(u != 0)
                    + usize::from(v != 1)
                    + usize::from(w != 0)
                    + usize::from(count(2) > 0);
                let cut =
                    7 * usize::from(u != v) + 5 * usize::from(v != w) + 2 * usize::from(w != u);
                (migration <= budget).then_some((migration + cut, migration, placement))
            })
            .min();
        let r = run(&input);
        if let Some((cost, mig, [u, v, w])) = oracle {
            assert_eq!(r["status"], "OPTIMAL");
            assert_eq!(
                r["best"]["assignment"],
                json!({"u":modules[u],"v":modules[v],"w":modules[w]}),
                "config={config}"
            );
            assert_eq!(r["best"]["migration_cost"], mig.to_string());
            assert_eq!(r["lower_cost"], cost.to_string());
            assert_eq!(r["upper_cost"], cost.to_string());
        } else {
            assert_eq!(r["status"], "INFEASIBLE", "config={config}");
        }
    }
}
