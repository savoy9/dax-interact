mod common;

use common::*;
use dax_interact_core::resolve_project;
use serde_json::{Value, json};

const RANKED: &str = include_str!("fixtures/countries.dax.txt");

fn refused(result: &Value, part: &str) {
    assert_eq!(result["status"], "refused", "{result}");
    assert!(result.get("dax").is_none() && result.get("highlightDax").is_none());
    assert!(
        diagnostics(result)
            .iter()
            .any(|d| d["severity"] == "error" && d["message"].as_str().unwrap().contains(part)),
        "{result}"
    );
}

#[test]
fn table_var_and_literal_selectors_bind_at_preparation_without_routing_measures() {
    let dax = r#"DEFINE VAR Cards = ROW("Panel", "a""b", "Wide", TRUE(), "Part", -1, "Pad", BLANK(), "Value", [Amount], "Other", [Qty]) EVALUATE Cards"#;
    let request = account_request();
    for selector in [
        json!({"tableVar":"cards"}),
        json!({"discriminators":{"panel":"a\"b","Wide":true,"Part":-1,"Pad":null}}),
    ] {
        let query = json!({"config":{"targets":{"kpi":[selector]}}, "targets":{"kpi":request}});
        let result = run_rewrite(dax, &query, None);
        assert_eq!(
            result["dax"],
            run_rewrite(dax, &request, None)["dax"],
            "{result}"
        );
        let text = result["dax"].as_str().unwrap();
        assert!(text.contains("VAR Cards = CALCULATETABLE(ROW("), "{text}");
    }
    for selector in [
        json!({"tableVar":"Amount"}),
        json!({"discriminators":{"Panel":"a\"b","Part":1}}),
        json!({"discriminators":{"Value":"[Amount]"}}),
        json!({"discriminators":{"Part":"-1"}}),
    ] {
        let config = json!({"targets":{"missing":[selector]}});
        assert_eq!(
            run_analyze(dax, Some(&config), None)["tier"],
            "Incompatible"
        );
        refused(
            &run_rewrite(dax, &json!({"config":config}), None),
            "missing",
        );
    }
}

#[test]
fn ownership_is_exclusive_but_shared_evaluations_only_conflict_at_rewrite() {
    let header = json!({"discriminators":{"__slot":"map","__part":0}});
    let body = json!({"tableVar":"Totals"});
    let both = json!({"discriminators":{"__slot":"map"}});
    let filter = account_request();
    let config = json!({"targets":{"title":[header],"rows":[body]}});
    let prepared = run_prepare(RANKED, Some(&config), None);
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    let together = run_rewrite_prepared(handle, &json!({"targets":{"title":filter,"rows":filter}}));
    assert_eq!(
        together["appliedStrategy"]["injectedSites"], 2,
        "{together}"
    );
    assert_eq!(together["dax"], run_rewrite(RANKED, &filter, None)["dax"]);
    for selectors in [json!([both]), json!([header, body])] {
        let result = run_rewrite(
            RANKED,
            &json!({"config":{"targets":{"map":selectors}}, "targets":{"map":filter}}),
            None,
        );
        assert_eq!(together["dax"], result["dax"], "{result}");
    }
    let conflict = run_rewrite_prepared(handle, &json!({"targets":{"title":filter}}));
    for part in ["VAR Totals", "title", "rows"] {
        refused(&conflict, part);
    }
    let clear = run_rewrite_prepared(handle, &json!({"targets":{"rows":{"filters":[]}}}));
    assert_eq!(clear["dax"], RANKED);
    assert!(run_release(handle));
    let overlap = json!({"targets":{"map":[both],"rows":[body]}});
    refused(
        &run_rewrite(RANKED, &json!({"config":overlap}), None),
        "same table expression",
    );
}

#[test]
fn reject_invalid_or_unhandled_targets_before_emitting_either_query() {
    let config = json!({"targets":{"map":[{"discriminators":{"__slot":"map"}}]}});
    for effect in [
        json!({"filter":[]}),
        json!({"filters":null}),
        json!({"highlights":[null]}),
        json!({"filters":[{"kind":"set","column":account_type_field(),"values":["A"],"mode":"replace"}]}),
        json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Value"}]}),
    ] {
        refused(
            &run_rewrite(
                RANKED,
                &json!({"config":config, "filters":[date_filter()], "targets":{"map":effect}}),
                None,
            ),
            "map",
        );
    }
    refused(
        &run_rewrite(RANKED, &json!({"targets":{"unknown":{}}}), None),
        "unknown",
    );
    for selectors in [
        json!([]),
        json!([null]),
        json!([{"branch":0}]),
        json!([{"discriminators":{}}]),
        json!([{"discriminators":{"A":1,"a":2}}]),
        json!([{"tableVar":"Totals","discriminators":{"Tag":"a"}}]),
        json!([{"discriminators":{"Tag":{"expr":"[Name]"}}}]),
    ] {
        refused(
            &run_rewrite(
                RANKED,
                &json!({"config":{"targets":{"bad":selectors}}}),
                None,
            ),
            "bad",
        );
    }
}

#[test]
fn project_targets_require_an_exact_path_and_survive_resolution() {
    let config = json!({"targets":{"map":[{"discriminators":{"__slot":"map"}}]}});
    let resolve = |path: &str| {
        resolve_project(
            &json!({"queries":{(path):config}}).to_string(),
            &["packet.dax".into()],
            false,
            false,
        )
    };
    assert_eq!(
        parse_json(resolve("packet.dax").unwrap()[0].config.as_ref().unwrap()),
        config
    );
    assert!(resolve("*.dax").unwrap_err().contains("exact query path"));
}
