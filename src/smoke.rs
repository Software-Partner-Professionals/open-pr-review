use crate::{Result, contract::require};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

fn assertion(op: &str, value: &Value, source: &Value) -> (bool, Value, &'static str) {
    match op {
        "at_most" => (
            value.as_u64() <= source.as_u64(),
            json!({"observed":value,"maximum":source}),
            "The operation can exceed the allowed call count.",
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
                "Required items may be skipped or unauthorized items processed.",
            )
        }
        "citation" => {
            let current = value["citation"] == *source;
            (
                value["section"] == true && current,
                json!({"section_present":value["section"],"current_reference":current}),
                "The document lacks a required section or its approved reference.",
            )
        }
        _ => unreachable!("validated operation"),
    }
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn run(mut opened: Value, brief: &Value, sources: &Value, history: &Path) -> Result<Value> {
    let rules = opened["checks"].take();
    opened.as_object_mut().unwrap().remove("jobs");
    opened["run_id"] = json!(new_id());
    opened["round_id"] = json!(new_id());
    let clarify = opened["clarification"] != json!([]);
    let mut checks = vec![];
    let mut blockers = vec![];
    let mut actions = vec![];
    for rule in rules.as_array().unwrap() {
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
            let (passed, reason, consequence) =
                assertion(rule["op"].as_str().unwrap(), value, source);
            if !passed {
                blockers.push(json!({"origin":opened["run_id"],"finding_id":rule["scope"],
                    "check":rule["check"],"severity":"blocker","evidence":reason,"consequence":consequence}));
            }
            check["outcome"] = json!(if passed { "passed" } else { "failed" });
            check["reason"] = reason;
        }
        checks.push(check);
    }
    let verdict = if clarify {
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
    opened["checks"] = checks
        .iter()
        .map(|c| json!({"scope":c["scope"],"check":c["check"]}))
        .collect();
    record(history, &opened, &checks, &result)?;
    Ok(result)
}

fn record(path: &Path, opened: &Value, checks: &[Value], result: &Value) -> Result<()> {
    require(
        !path.as_os_str().is_empty()
            && path != Path::new(":memory:")
            && !path.as_os_str().as_encoded_bytes().starts_with(b"file:"),
        "history requires a file path, not a SQLite URI or memory database",
    )?;
    let mut db = Connection::open(std::path::absolute(path)?)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let repository = opened["repository"].as_str().unwrap();
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        0 => {
            let empty: bool = tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master)",
                [],
                |row| row.get(0),
            )?;
            require(empty, "unknown history")?;
            tx.execute_batch(
                "CREATE TABLE owner(repository TEXT PRIMARY KEY);
                CREATE TABLE events(id TEXT PRIMARY KEY, event TEXT NOT NULL);
                PRAGMA user_version=1;",
            )?;
            tx.execute("INSERT INTO owner VALUES (?)", [repository])?;
        }
        1 => {}
        _ => return Err("incompatible history".into()),
    }
    // A version marker alone cannot establish that a history can store the
    // complete round. Both releases use the same two ordinary tables.
    let compatible: bool = tx.query_row(
        "SELECT
           (SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('owner','events'))=2
           AND NOT EXISTS (SELECT 1 FROM sqlite_schema WHERE type='trigger' AND tbl_name IN ('owner','events'))
           AND (SELECT count(*)=1 AND min(name='repository' AND upper(type)='TEXT' AND pk=1)
                FROM pragma_table_xinfo('owner'))
           AND (SELECT count(*)=2 AND min(upper(type)='TEXT' AND hidden=0 AND
                  ((cid=0 AND name='id' AND pk=1) OR
                   (cid=1 AND name='event' AND pk=0 AND [notnull]=1)))
                FROM pragma_table_xinfo('events'))",
        [],
        |row| row.get(0),
    )?;
    require(compatible, "incompatible history")?;
    // Compare the opaque ID exactly, independent of any database collation.
    let owner: String = tx.query_one("SELECT repository FROM owner", [], |row| row.get(0))?;
    require(owner == repository, "wrong repository history")?;
    let events = std::iter::once(("opened", opened))
        .chain(checks.iter().map(|c| ("checked", c)))
        .chain([("closed", result)]);
    for (kind, data) in events {
        let id = new_id();
        let event = json!({"schema":1,"event_id":id,"at":Utc::now().to_rfc3339_opts(SecondsFormat::Micros,false),
            "run_id":opened["run_id"],"round_id":opened["round_id"],"kind":kind,"data":data});
        let written = tx.execute(
            "INSERT INTO events(id,event) VALUES (?,?)",
            params![id, event.to_string()],
        )?;
        require(written == 1, "incomplete history write")?;
    }
    tx.commit()?;
    Ok(())
}
