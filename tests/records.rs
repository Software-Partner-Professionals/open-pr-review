//! Exercise the published examples independently of the smoke writer.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

fn stream(name: &str) -> Vec<Value> {
    fs::read_to_string(format!("examples/records/{name}.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn data<'a>(rows: &'a [Value], kind: &str) -> Vec<&'a Value> {
    rows.iter()
        .filter(|e| e["kind"] == kind)
        .map(|e| &e["data"])
        .collect()
}
fn consistent(r: &Value) -> bool {
    let required = r["required"].as_object().unwrap();
    let covered = r["covered"].as_object().unwrap();
    let checks = r["checks"].as_array().unwrap();
    r["coverage"] == json!([covered.len(), required.len()])
        && r["gaps"]
            .as_object()
            .unwrap()
            .keys()
            .eq(required.keys().filter(|a| !covered.contains_key(*a)))
        && covered
            .iter()
            .all(|(aid, scope)| required.get(aid) == Some(scope))
        && (r["verdict"] != "clean"
            || (required == covered
                && !checks.is_empty()
                && r["blockers"] == json!([])
                && r["clarification"] == json!([])
                && checks.iter().all(|c| c["outcome"] == "passed")))
}

// Traverse rounds in opening order. A later push or suggestion keeps the
// unresolved reservations for its repository and change.
fn verify(stream: &[Value]) -> Option<()> {
    let mut ids = BTreeSet::new();
    let mut rounds = vec![];
    let mut holds = BTreeMap::new();
    for e in stream {
        if !ids.insert(e["event_id"].as_str()?) {
            return None;
        }
        let rid = e["round_id"].as_str()?;
        if !rounds.contains(&rid) {
            rounds.push(rid);
        }
    }
    for rid in rounds {
        let rows: Vec<_> = stream.iter().filter(|e| e["round_id"] == rid).collect();
        let opened = &rows.first()?["data"];
        let result = &rows.last()?["data"];
        if rows.first()?["kind"] != "opened"
            || rows.last()?["kind"] != "closed"
            || ["opened", "closed"]
                .iter()
                .any(|k| rows.iter().filter(|e| e["kind"] == *k).count() != 1)
            || !consistent(result)
            || result["round_id"] != rid
            || rows.iter().any(|r| r["run_id"] != result["run_id"])
            || opened
                .as_object()?
                .iter()
                .any(|(k, v)| k != "checks" && result[k] != *v)
        {
            return None;
        }
        let checks: Vec<_> = rows
            .iter()
            .filter(|e| e["kind"] == "checked")
            .map(|e| &e["data"])
            .collect();
        let selected: Value = checks
            .iter()
            .map(|c| json!({"check":c["check"],"scope":c["scope"]}))
            .collect();
        if result["checks"] != json!(checks) || opened["checks"] != selected {
            return None;
        }
        let active = holds
            .entry((
                opened["repository"].as_str()?,
                opened["change_id"].as_str()?,
            ))
            .or_insert_with(|| json!({}));
        let mut attempts = BTreeMap::new();
        let mut credited = json!({});
        for e in rows {
            let d = &e["data"];
            match e["kind"].as_str()? {
                "attempted" => {
                    if attempts.insert(d["execution"].as_str()?, d).is_some() {
                        return None;
                    }
                }
                "finished" => {
                    let execution = d["execution"].as_str()?;
                    let request = attempts.get(execution)?;
                    if d["confirmed_cents"].is_null() {
                        if d["held_cents"] != request["reservation_cents"] {
                            return None;
                        }
                        active[execution] = d["held_cents"].clone();
                    }
                    if d["outcome"] == "assessed" {
                        let aid = request["assignment"].as_str()?;
                        if request["purpose"] != "review"
                            || request["mode"] != "sync"
                            || d["observed_model"] != request["model"]
                            || d["scope"] != opened["required"].get(aid)?.clone()
                        {
                            return None;
                        }
                        credited[aid] = d["scope"].clone();
                    }
                }
                "source" if d["job"] != attempts.get(d["execution"].as_str()?)?["job"] => {
                    return None;
                }
                _ => {}
            }
        }
        let unknown: BTreeSet<_> = result["cost"]["unknown"]
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()?;
        if result["attempts"] != attempts.len()
            || result["covered"] != credited
            || result["cost"]["holds"] != *active
            || !unknown.into_iter().eq(active.as_object()?.keys())
        {
            return None;
        }
    }
    Some(())
}

#[test]
fn round_evidence() {
    for name in ["coverage", "lifecycle"] {
        assert_eq!(verify(&stream(name)), Some(()));
    }
}

#[test]
fn mismatched_round_evidence() {
    for (kind, field, value) in [
        ("closed", "comparison_id", json!("stale")),
        (
            "opened",
            "checks",
            json!([{"check":"absent","scope":"full"}]),
        ),
        ("attempted", "mode", json!("batch")),
        ("finished", "scope", json!(["partial"])),
        ("attempted", "purpose", json!("evaluation")),
        ("finished", "observed_model", json!("wrong")),
        ("closed", "attempts", json!(2)),
        ("closed", "coverage", json!([0, 1])),
        ("closed", "covered", json!({})),
        ("closed", "gaps", json!({"logic":"missing"})),
        ("closed", "blockers", json!([{"finding_id":"f"}])),
        ("closed", "clarification", json!(["ask"])),
        ("closed", "checks", json!([])),
        ("checked", "outcome", json!("failed")),
    ] {
        let mut rows = stream("coverage");
        rows.iter_mut().find(|e| e["kind"] == kind).unwrap()["data"][field] = value;
        assert_eq!(verify(&rows), None, "{kind} {field}");
    }
    let mut rows = stream("lifecycle");
    let fix = &mut rows
        .iter_mut()
        .find(|e| e["kind"] == "closed" && e["run_id"] == "R4")
        .unwrap()["data"];
    fix["cost"]["holds"] = json!({});
    fix["cost"]["unknown"] = json!([]);
    assert_eq!(verify(&rows), None);
}

#[test]
fn coverage_with_zero_defects() {
    let rows = stream("coverage");
    let [good, gap] = data(&rows, "closed")[..] else {
        panic!("expected two closes")
    };
    assert_eq!(good["coverage"], json!([1, 1]));
    assert_eq!(good["verdict"], "clean");
    assert_eq!(gap["coverage"], json!([0, 1]));
    assert_eq!(gap["verdict"], "incomplete");
    for r in [good, gap] {
        assert_eq!(r["blockers"], json!([]));
    }
    assert!(!good["advisories"].as_array().unwrap().is_empty());
    let invalid: Value =
        serde_json::from_slice(&fs::read("examples/records/invalid.json").unwrap()).unwrap();
    assert!(!consistent(&invalid["data"]));
}

#[test]
fn dissent_timeout_and_later_evidence() {
    let rows = stream("lifecycle");
    let positions: Value = data(&rows, "source")
        .iter()
        .map(|s| (s["execution"].as_str().unwrap(), s["position"].clone()))
        .collect();
    assert_eq!(
        positions,
        json!({"E1":"reported","E3":"disputed","E4":"reported"})
    );
    assert_eq!(data(&rows, "assessed")[0]["judgment"], "confirmed");
    let [initial, push, suggestion, fix, recurrence] = data(&rows, "closed")[..] else {
        panic!("expected five closes")
    };
    for r in [initial, push] {
        assert_eq!(r["coverage"], json!([1, 2]));
    }
    assert_ne!(initial["comparison_id"], push["comparison_id"]);
    assert_eq!(push["comparison_id"], suggestion["comparison_id"]);
    for r in [initial, push, suggestion] {
        assert_eq!(r["blockers"][0]["origin"], "R1");
        assert_eq!(r["verdict"], "blocked");
        assert_eq!(r["change_id"], initial["change_id"]);
        assert_eq!(r["cost"]["holds"], json!({"E2":20}));
        assert_eq!(r["cost"]["unknown"], json!(["E2"]));
    }
    assert_eq!(fix["blockers"], json!([]));
    assert_ne!(fix["change_id"], recurrence["change_id"]);
    let blocker = &recurrence["blockers"][0];
    let obs = rows
        .iter()
        .find(|e| e["event_id"] == blocker["observation_id"])
        .unwrap();
    assert_eq!(obs["kind"], "observed");
    assert_eq!(obs["data"]["comparison_id"], recurrence["comparison_id"]);
    assert_eq!(obs["data"]["evidence"], blocker["evidence"]);
    assert!(blocker["location"].is_null());
    let observations: Value = data(&rows, "observed")
        .iter()
        .map(|o| json!([o["origin"], o["finding_id"], o["outcome"]]))
        .collect();
    assert_eq!(
        observations,
        json!([["R1", "F1", "verified_fix"], ["R1", "F1", "recurrence"]])
    );
}
