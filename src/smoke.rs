use crate::{Result, ledger};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

fn consequence(op: &str) -> &'static str {
    match op {
        "at_most" => "The operation can exceed the allowed call count.",
        "same_items" => "Required items may be skipped or unauthorized items processed.",
        "citation" => "The document lacks a required section or its approved reference.",
        _ => unreachable!("validated operation"),
    }
}

fn assertion(op: &str, value: &Value, source: &Value) -> (bool, Value) {
    match op {
        "at_most" => (
            value.as_u64() <= source.as_u64(),
            json!({"observed":value,"maximum":source}),
        ),
        "same_items" => {
            let mut missing: BTreeSet<_> = source
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item.as_str().unwrap())
                .collect();
            let items = value.as_array().unwrap();
            let count_matches = items.len() == missing.len();
            let mut extra = vec![];
            for item in items {
                let name = item.as_str().unwrap();
                if !missing.remove(name) {
                    extra.push(name);
                }
            }
            extra.sort_unstable();
            (
                extra.is_empty() && missing.is_empty(),
                json!({"count_matches":count_matches,"missing":missing,"extra":extra}),
            )
        }
        "citation" => {
            let current = value["citation"] == *source;
            (
                value["section"] == true && current,
                json!({"section_present":value["section"],"current_reference":current}),
            )
        }
        _ => unreachable!("validated operation"),
    }
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn evaluate(
    mut opened: Value,
    brief: &Value,
    sources: &Value,
    run: &str,
    round: &str,
    measure: bool,
) -> (Value, Vec<Value>, Value) {
    let rules = opened["checks"].take();
    opened.as_object_mut().unwrap().remove("jobs");
    opened["run_id"] = json!(run);
    opened["round_id"] = json!(round);
    let clarify = opened["clarification"] != json!([]);
    let mut checks = vec![];
    for rule in rules.as_array().unwrap() {
        let started = std::time::Instant::now();
        let mut check = json!({});
        for field in ["check", "scope", "source", "artifact", "op"] {
            check[field] = rule[field].clone();
        }
        if clarify {
            check["outcome"] = json!("skipped");
            check["reason"] = json!("clarification");
        } else {
            let value = &brief["artifacts"][rule["path"].as_str().unwrap()];
            let source = &sources[rule["source"].as_str().unwrap()];
            let op = rule["op"].as_str().unwrap();
            let (passed, reason) = assertion(op, value, source);
            if !passed && measure {
                check["consequence"] = json!(consequence(op));
            }
            check["outcome"] = json!(if passed { "passed" } else { "failed" });
            check["reason"] = reason;
        }
        if measure {
            check["duration_ms"] = if clarify {
                json!("inapplicable")
            } else {
                json!(started.elapsed().as_millis())
            };
        }
        checks.push(check);
    }
    let result = close(&opened, &checks);
    opened["checks"] = checks
        .iter()
        .map(|c| json!({"scope":c["scope"],"check":c["check"]}))
        .collect();
    (opened, checks, result)
}

// Both the writer and the legacy reader derive the entire close from
// validated check records. Missing blocker details cannot compare equal.
pub(crate) fn close(opened: &Value, checks: &[Value]) -> Value {
    let blockers: Vec<_> = checks
        .iter()
        .filter(|c| c["outcome"] == "failed")
        .map(|c| {
            json!({"origin":opened["run_id"],"finding_id":c["scope"],
            "check":c["check"],"severity":"blocker","evidence":c["reason"],
            "consequence":consequence(c["op"].as_str().unwrap())})
        })
        .collect();
    let mut actions = vec![];
    let verdict = if opened["clarification"] != json!([]) {
        actions.push("Clarify requirements, then rerun all checks.");
        "clarification"
    } else if !blockers.is_empty() {
        actions.push("Correct the failed assertion and independently verify the fix.");
        "blocked"
    } else {
        "incomplete"
    };
    actions.push("Obtain all missing independent assessments after required checks pass.");
    let gaps: BTreeMap<_, _> = opened["required"]
        .as_object()
        .unwrap()
        .keys()
        .map(|a| (a, "not attempted"))
        .collect();
    let mut result = json!({"covered":{},"coverage":[0,gaps.len()],"gaps":gaps,
        "blockers":blockers,"advisories":[],"previews":[],"attempts":0,
        "cost":{"confirmed_cents":0,"estimated_cents":0,"unknown":[],"holds":{}},
        "verdict":verdict,"next":actions});
    result
        .as_object_mut()
        .unwrap()
        .extend(opened.as_object().unwrap().clone());
    result["checks"] = json!(checks);
    result
}

pub fn run(plan: Value, brief: &Value, sources: &Value, history: &Path) -> Result<Value> {
    let (opened, checks, result) = evaluate(plan, brief, sources, &new_id(), &new_id(), false);
    ledger::store::smoke(history, &opened, &checks, &result)?;
    Ok(result)
}
