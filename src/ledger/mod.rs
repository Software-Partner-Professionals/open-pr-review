//! Offline coordination. The append-only log is the only source of projections.
mod accounting;
mod findings;
mod measurements;
pub mod store;
use crate::{Result, contract::*, plan, smoke};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use store::Log;

impl Log {
    // A follow-up involves both the change under observation and the
    // change where the finding originated, even across different runs.
    fn verified(&self, change: &Value, actor: &str) -> bool {
        self.events.iter().any(|e| {
            matches!(e["kind"].as_str(), Some("assessed" | "observed"))
                && e["data"]["verifier"] == actor
                && (e["data"]["change_id"] == *change
                    || self
                        .rounds(change)
                        .any(|start| start["run_id"] == e["data"]["origin"]))
        })
    }

    fn of<'a>(&'a self, round: &'a str, kind: &'a str) -> impl Iterator<Item = &'a Value> {
        self.events
            .iter()
            .filter(move |e| e["round_id"] == round && e["kind"] == kind)
            .map(|e| &e["data"])
    }
    fn opening(&self, round: &str) -> Result<&Value> {
        self.events
            .iter()
            .find(|e| e["round_id"] == round && e["kind"] == "opened")
            .map(|e| &e["data"])
            .ok_or_else(|| "unknown round".into())
    }
    fn rounds<'a>(&'a self, change: &'a Value) -> impl Iterator<Item = &'a Value> {
        self.events
            .iter()
            .filter(move |e| {
                e["kind"] == "opened"
                    && e["data"]["change_id"] == *change
                    && e["data"]["ledger"] == 1
            })
            .map(|e| &e["data"])
    }
    fn add(&mut self, o: &Value, kind: &str, data: Value) {
        self.push(
            o["round_id"].as_str().unwrap(),
            o["run_id"].as_str().unwrap(),
            kind,
            data,
        )
    }
    fn receipt(&self, execution: &Value) -> Option<&Value> {
        self.events
            .iter()
            .find(|e| e["kind"] == "finished" && e["data"]["execution"] == *execution)
            .map(|e| &e["data"])
    }
}

fn request(q: &Value, extra: &str) -> Result<()> {
    fields(
        q,
        &format!("schema op history_id event_id round_id {extra}"),
    )?;
    Ok(())
}
fn number(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|x| *x <= u32::MAX as u64)
        .ok_or_else(|| "invalid measurement".into())
}
fn optional_id(v: &Value) -> Result<()> {
    if !v.is_null() {
        key(v)?;
    }
    Ok(())
}
fn inventory_gap(o: &Value) -> Option<&str> {
    o["measurements"]["inventory"]
        .as_str()
        .filter(|v| matches!(*v, "partial" | "unknown"))
}

fn pins(policy: &Value, catalog: &Value) -> Result<Value> {
    Ok(json!(digest(&json!([policy, catalog, plan::roles()?]))))
}

fn open(log: &mut Log, q: &Value, catalog: &Value, policy: &Value) -> Result<()> {
    request(
        q,
        if q.get("workload").is_some() {
            "brief run_id author workload"
        } else {
            "brief run_id author"
        },
    )?;
    let run = key(&q["run_id"])?;
    let round = key(&q["round_id"])?;
    let author = key(&q["author"])?;
    let brief = &q["brief"];
    let plan = plan::plan(policy, catalog, brief)?;
    let (mut o, mut checks, _) =
        smoke::evaluate(plan.clone(), brief, &policy["sources"], run, round, true);
    measurements::describe(&mut o, &plan, brief, &checks);
    o["configuration"] = pins(policy, catalog)?;
    o["ledger"] = json!(1);
    o["author"] = json!(author);
    require(
        !log.verified(&o["change_id"], author),
        "author previously verified this change",
    )?;
    if let Some(work) = q.get("workload") {
        measurements::workload(&mut o, work)?;
    }
    if inventory_gap(&o).is_some() {
        o["jobs"] = json!({});
    }
    for e in log.events.iter().filter(|e| e["kind"] == "opened") {
        let prior = &e["data"];
        require(prior["round_id"] != round, "round ID already used")?;
        if prior["run_id"] == run {
            require(
                prior["ledger"] == 1
                    && prior["change_id"] == o["change_id"]
                    && prior["author"] == author,
                "conflicting run",
            )?;
        }
    }
    // A round must be closed before its successor can start. New settings
    // can tighten the remaining allowance, never replenish it.
    for prior in log.rounds(&o["change_id"]) {
        require(
            log.of(key(&prior["round_id"])?, "closed").next().is_some(),
            "close previous round first",
        )?;
    }
    let at = chrono::Utc::now().timestamp_millis();
    o["deadline_ms"] = json!(at + 1000 * positive(&o["limits"]["deadline_seconds"])? as i64);
    log.add(&o, "opened", o.clone());
    for (index, c) in checks.iter_mut().enumerate() {
        store::mask_extras(c);
        c["version"] = o["versions"]["policy"].clone();
        c["input"] = o["comparison_id"].clone();
        c["runner"] = o["versions"]["script"].clone();
        c["record"] = json!(digest(&json!([round, index, c])));
        log.add(&o, "checked", c.clone());
        if c["outcome"] == "failed" {
            findings::check(log, &o, c)?;
        }
    }
    Ok(())
}

fn result(log: &Log, o: &Value) -> Result<Value> {
    let round = key(&o["round_id"])?;
    let checks: Vec<_> = log.of(round, "checked").collect();
    let required = mapping(&o["required"])?;
    let mut covered = BTreeMap::new();
    let mut gaps: BTreeMap<_, _> = required
        .keys()
        .map(|a| (a.as_str(), "not attempted"))
        .collect();
    let attempts: Vec<_> = log.of(round, "attempted").collect();
    for a in &attempts {
        let aid = key(&a["assignment"])?;
        if let Some(scope) = required.get(aid) {
            let receipt = log.receipt(&a["execution"]);
            if receipt.is_some_and(|f| f["valid_assessment"] == true) {
                covered.insert(aid, scope);
                gaps.remove(aid);
            } else if let Some(reason) = gaps.get_mut(aid) {
                *reason = receipt
                    .and_then(|f| f["outcome"].as_str())
                    .unwrap_or("missing receipt");
            }
        }
    }
    let mut blockers = vec![];
    let mut advisories = vec![];
    for f in findings::project(log, &o["change_id"])? {
        if f["status"] == "resolved" {
            continue;
        }
        if f["severity"] == "blocker" {
            blockers.push(f);
        } else {
            advisories.push(f);
        }
    }
    let mut actions = vec![];
    let verdict = if o["clarification"] != json!([]) {
        actions.push("Clarify requirements, then rerun all checks.");
        "clarification"
    } else if !blockers.is_empty() {
        "blocked"
    } else if inventory_gap(o).is_some()
        || !gaps.is_empty()
        || checks.iter().any(|c| c["outcome"] != "passed")
    {
        "incomplete"
    } else {
        "clean"
    };
    if !blockers.is_empty() {
        actions.push("Correct blockers and verify independently.");
    }
    if inventory_gap(o).is_some() {
        actions.push("Supply a complete inventory and start a fresh round.");
    }
    if !gaps.is_empty() {
        actions.push("Obtain missing assessments after required checks pass.");
    }
    let account = accounting::account(log, o)?;
    if account["cost"]["complete"] != true {
        actions.push("Reconcile outstanding charges.");
    }
    if actions.is_empty() {
        actions.push("Return to the human maintainer.");
    }
    let mut r = json!({"checks":checks,"covered":covered,"coverage":[covered.len(),required.len()],"gaps":gaps,
        "blockers":blockers,"advisories":advisories,"previews":[],"attempts":attempts.len(),"cost":account["cost"],"verdict":verdict,"next":actions,
        "inventory_gap":inventory_gap(o)});
    for k in [
        "schema",
        "repository",
        "change_id",
        "comparison_id",
        "versions",
        "trigger",
        "run_id",
        "round_id",
        "required",
        "clarification",
        "limits",
    ] {
        r[k] = o[k].clone();
    }
    Ok(r)
}

fn inspect(log: &Log, round: &str) -> Result<Value> {
    let o = log.opening(round)?;
    let result = log.of(round, "closed").next();
    let events: Vec<_> = log
        .events
        .iter()
        .filter(|e| e["round_id"] == round)
        .collect();
    let mut answer = json!({"schema":1,"history_id":log.id,"events":events,"opened":o,"result":result,
        "state":if result.is_some(){"closed"}else{"unverified"},"dispatch":false});
    if o["ledger"] == 1 {
        answer["account"] = accounting::account(log, o)?;
        let current = findings::project(log, &o["change_id"])?;
        // A late Batch finding cannot silently leave a clean handoff.
        // The original close remains available in the event sequence.
        if result.is_some_and(|r| r["verdict"] == "clean")
            && (findings::invalidated(log, o)?
                || current
                    .iter()
                    .any(|f| f["severity"] == "blocker" && f["status"] == "open"))
        {
            answer["state"] = json!("unverified");
            answer["result"] = Value::Null;
        }
        answer["findings"] = json!(current);
        answer["attempts"] = accounting::attempts(log, o)?;
    } else {
        // Old smoke binaries can still append unredacted item lists.
        // Keep their bytes intact and mask legacy data in the ledger view.
        let mut legacy_close = false;
        for event in answer["events"].as_array_mut().unwrap() {
            if event["masked"] != true && (event["kind"] == "checked" || event["kind"] == "closed")
            {
                legacy_close |= event["kind"] == "closed";
                store::mask_extras(&mut event["data"]);
            }
        }
        if legacy_close {
            store::mask_extras(&mut answer["result"]);
        }
    }
    Ok(answer)
}

// Reserve every delivered ID, even aliases. A redelivery never authorizes
// another send. Fingerprints exclude only the replaceable delivery ID.
fn apply(log: &mut Log, q: &Value, config: &Path, policy: &Value) -> Result<Value> {
    let round = key(&q["round_id"])?;
    let op = key(&q["op"])?;
    if op == "inspect" {
        fields(q, "schema op history_id round_id")?;
        return inspect(log, round);
    }
    let id = key(&q["event_id"])?;
    let mut content = q.clone();
    content.as_object_mut().unwrap().remove("event_id");
    let mut catalog = Value::Null;
    if op == "open" {
        catalog = read(&config.join("catalog.json"))?;
        content = json!([content, pins(policy, &catalog)?]);
    }
    let fingerprint = digest(&content);
    if let Some(e) = log.events.iter().find(|e| e["event_id"] == id) {
        require(e["command"] == fingerprint, "conflicting event ID")?;
        return inspect(log, round);
    }
    let start = log.events.len();
    if let Some(e) = log.events.iter().find(|e| e["command"] == fingerprint) {
        let original = e["event_id"].clone();
        let run = key(&e["run_id"])?.to_owned();
        log.push(round, &run, "replayed", json!({"original":original}));
    } else if op == "open" {
        open(log, q, &catalog, policy)?;
    } else {
        let o = log.opening(round)?.clone();
        require(o["ledger"] == 1, "isolated smoke round")?;
        let closed = log.of(round, "closed").next().is_some();
        require(
            !closed || matches!(op, "reconcile" | "finish"),
            "round already closed",
        )?;
        match op {
            "reserve" => {
                let catalog = read(&config.join("catalog.json"))?;
                require(
                    o["configuration"] == pins(policy, &catalog)?,
                    "configuration changed",
                )?;
                accounting::reserve(log, &o, q)?;
            }
            "finish" => accounting::finish(log, &o, q)?,
            "reconcile" => accounting::reconcile(log, &o, q)?,
            "assess" | "observe" => findings::review(log, &o, q)?,
            "close" => {
                request(q, "")?;
                let r = result(log, &o)?;
                log.add(&o, "closed", r);
            }
            _ => return Err("unknown ledger command".into()),
        }
    }
    log.events[start]["event_id"] = json!(id);
    log.events[start]["command"] = json!(fingerprint);
    inspect(log, round)
}

pub fn run(config: &Path, input: &Path, file: &Path) -> Result<Value> {
    let mut q = read(input)?;
    require(q["schema"] == 1, "incompatible request")?;
    let policy = read(&config.join("policy.json"))?;
    let repository = key(&policy["repository"])?;
    let init = q["op"] == "init";
    if init {
        fields(&q, "schema op")?;
    } else {
        key(&q["history_id"])?;
    }
    store::transaction(file, repository, init, |log| {
        if init {
            return Ok(json!({"schema":1,"history_id":log.id,"repository":repository}));
        }
        require(q["history_id"] == log.id, "wrong history ID")?;
        if q["op"] == "finish" && q["outcome"] == "assessed" {
            accounting::normalize_assessment(log, &mut q)?;
        }
        apply(log, &q, config, &policy)
    })
}
