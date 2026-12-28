use super::*;

// A reservation lives inside the attempt. Settlement replaces the current
// amount in a projection, never subtracts a refund from a mutable balance.
fn charge(log: &Log, a: &Value) -> Value {
    let execution = &a["execution"];
    let receipt = log.receipt(execution);
    let adjustment = log
        .events
        .iter()
        .rev()
        .find(|e| e["kind"] == "reconciled" && e["data"]["execution"] == *execution);
    let mut current = if let Some(e) = adjustment {
        e["data"]["charge"].clone()
    } else if let Some(f) = receipt {
        f["charge"].clone()
    } else {
        json!({"status":"unknown","cents":null,"evidence":null})
    };
    current["held_cents"] =
        if current["status"] == "confirmed" || current["status"] == "written_off" {
            json!(0)
        } else {
            a["reservation_cents"].clone()
        };
    current
}

pub fn attempts(log: &Log, o: &Value) -> Result<Value> {
    let mut records = vec![];
    for start in log.rounds(&o["change_id"]) {
        for a in log.of(key(&start["round_id"])?, "attempted") {
            let receipt = log.receipt(&a["execution"]);
            records.push(
                json!({"round_id":start["round_id"],"run_id":start["run_id"],"attempt":a,
                "receipt":receipt,"settlement":charge(log,a)}),
            );
        }
    }
    Ok(json!(records))
}

pub fn account(log: &Log, o: &Value) -> Result<Value> {
    let mut limits = o["limits"].clone();
    let mut deadline = i64::MAX;
    let mut rounds = 0;
    for prior in log.rounds(&o["change_id"]) {
        rounds += 1;
        deadline = deadline.min(prior["deadline_ms"].as_i64().ok_or("missing deadline")?);
        for (k, v) in limits.as_object_mut().unwrap() {
            *v = json!(positive(v)?.min(positive(&prior["limits"][k])?));
        }
    }
    let mut holds = BTreeMap::new();
    let mut unknown = vec![];
    let mut unmeasured = vec![];
    let (mut confirmed, mut estimated, mut overrun, mut written_off, mut tokens) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let records = attempts(log, o)?;
    let records = records.as_array().unwrap();
    for record in records {
        let a = &record["attempt"];
        let id = key(&a["execution"])?;
        let c = &record["settlement"];
        let hold = number(&c["held_cents"])?;
        if hold > 0 {
            holds.insert(id, hold);
        }
        match key(&c["status"])? {
            "confirmed" => {
                let cents = number(&c["cents"])?;
                confirmed += cents;
                overrun += cents.saturating_sub(number(&a["reservation_cents"])?);
            }
            "estimated" => estimated += number(&c["cents"])?,
            "written_off" => {
                written_off += number(&a["reservation_cents"])?;
                unknown.push(id);
            }
            _ => unknown.push(id),
        }
        let usage = &record["receipt"]["usage"];
        if let Some(total) = usage["total"].as_u64() {
            tokens += total;
        } else {
            unmeasured.push(id);
            let mut minimum = number(&a["token_limit"])?;
            let counters =
                ["input", "output", "cached", "reasoning"].map(|k| usage[k].as_u64().unwrap_or(0));
            minimum = minimum.max(counters.iter().sum());
            tokens += minimum;
        }
    }
    let committed = confirmed + written_off + holds.values().sum::<u64>();
    let cap = positive(&limits["usd_cents"])?;
    Ok(
        json!({"limits":limits,"deadline_ms":deadline,"rounds":rounds,"requests":records.len(),
        "tokens_against_cap":tokens,"usage_unknown":unmeasured,"cap_uncertain":!unmeasured.is_empty() || !unknown.is_empty() || !holds.is_empty(),
        "cost":{"confirmed_cents":confirmed,"estimated_cents":estimated,"unknown":unknown,"holds":holds,
        "written_off_cents":written_off,"overrun_cents":overrun,"currency":"USD","scale":2,
        "complete":unknown.is_empty() && holds.is_empty(),"committed_cents":committed,"remaining_cents":cap.saturating_sub(committed)}}),
    )
}

pub fn reserve(log: &mut Log, o: &Value, q: &Value) -> Result<()> {
    request(
        q,
        "assignment execution reviewer reservation_cents token_limit batch retry",
    )?;
    let round = key(&q["round_id"])?;
    let aid = key(&q["assignment"])?;
    let reviewer = key(&q["reviewer"])?;
    let execution = key(&q["execution"])?;
    let job = o["jobs"].get(aid).ok_or("no eligible job")?;
    let assignment = o["assignments"].get(aid).unwrap_or(job);
    require(
        log.rounds(&o["change_id"])
            .all(|prior| prior["author"] != reviewer)
            && inventory_gap(o).is_none()
            && !log.events.iter().any(|e| {
                matches!(e["kind"].as_str(), Some("assessed" | "observed"))
                    && e["data"]["verifier"] == reviewer
                    && (e["data"]["change_id"] == o["change_id"]
                        || log
                            .rounds(&o["change_id"])
                            .any(|start| start["run_id"] == e["data"]["origin"]))
            })
            && o["clarification"] == json!([])
            && log.of(round, "checked").all(|c| c["outcome"] == "passed"),
        "not eligible for review",
    )?;
    if assignment["mode"] == "batch" {
        fields(&q["batch"], "batch_id request_id")?;
        key(&q["batch"]["batch_id"])?;
        key(&q["batch"]["request_id"])?;
    } else {
        require(q["batch"].is_null(), "unexpected batch")?;
    }
    let mut previous = None;
    for e in log.events.iter().filter(|e| e["kind"] == "attempted") {
        let a = &e["data"];
        require(
            a["execution"] != execution && (q["batch"].is_null() || q["batch"] != a["batch"]),
            "duplicate execution or batch mapping",
        )?;
        if a["job"] == job["job"] {
            previous = Some(a);
        }
        if !q["retry"].is_null() && !a["retry"].is_null() {
            require(
                a["retry"]["approval"] != q["retry"]["approval"],
                "reused approval",
            )?;
        }
    }
    if let Some(prior) = previous {
        fields(&q["retry"], "previous approval")?;
        key(&q["retry"]["approval"])?;
        require(q["retry"]["previous"] == prior["execution"], "wrong retry")?;
    } else {
        require(q["retry"].is_null(), "unexpected retry")?;
    }
    let state = account(log, o)?;
    let limits = &state["limits"];
    let tokens = positive(&q["token_limit"])?;
    let hold = positive(&q["reservation_cents"])?;
    require(
        tokens
            >= positive(&assignment["settings"]["max_output_tokens"])?
                + o["measurements"]["context_tokens"].as_u64().unwrap_or(0)
            && state["rounds"].as_u64().unwrap() <= positive(&limits["rounds"])?
            && state["requests"].as_u64().unwrap() < positive(&limits["requests"])?
            && state["tokens_against_cap"].as_u64().unwrap() + tokens
                <= positive(&limits["tokens"])?
            && hold <= number(&state["cost"]["remaining_cents"])?
            && chrono::Utc::now().timestamp_millis() < state["deadline_ms"].as_i64().unwrap(),
        "change limit exceeded",
    )?;
    let mut a = assignment.clone();
    a["job"] = job["job"].clone();
    for k in [
        "assignment",
        "execution",
        "reviewer",
        "reservation_cents",
        "token_limit",
        "batch",
        "retry",
    ] {
        a[k] = q[k].clone();
    }
    a["model_alias"] = assignment["model"].clone();
    a["model"] = assignment["model_id"].clone();
    a["comparison_id"] = o["comparison_id"].clone();
    a["catalog"] = o["versions"]["catalog"].clone();
    a["deadline_ms"] = state["deadline_ms"].clone();
    a["limits"] = limits.clone();
    a["source"] = json!("fixture");
    a["provider"] = assignment["connection"].clone();
    a["currency"] = json!("USD");
    a["scale"] = json!(2);
    log.add(o, "attempted", a);
    Ok(())
}

fn attempt<'a>(log: &'a Log, q: &Value) -> Result<&'a Value> {
    let id = key(&q["execution"])?;
    log.events
        .iter()
        .find(|e| {
            e["kind"] == "attempted"
                && e["round_id"] == q["round_id"]
                && e["data"]["execution"] == id
        })
        .map(|e| &e["data"])
        .ok_or_else(|| "unknown attempt".into())
}
pub fn finish(log: &mut Log, o: &Value, q: &Value) -> Result<()> {
    let keys = "execution assignment comparison_id job purpose mode batch provider_result observed_model observed_revision effective dispatch outcome scope usage charge findings";
    if let Some(reason) = q.get("stop_reason") {
        key(reason)?;
        request(q, &format!("{keys} stop_reason"))?;
    } else {
        request(q, keys)?;
    }
    let a = attempt(log, q)?.clone();
    require(
        log.receipt(&q["execution"]).is_none(),
        "conflicting receipt",
    )?;
    for k in [
        "assignment",
        "comparison_id",
        "job",
        "purpose",
        "mode",
        "batch",
    ] {
        require(q[k] == a[k], "receipt for another job")?;
    }
    for k in ["observed_model", "observed_revision", "provider_result"] {
        optional_id(&q[k])?;
    }
    if !q["provider_result"].is_null() {
        require(
            !log.events.iter().any(|e| {
                e["kind"] == "finished" && e["data"]["provider_result"] == q["provider_result"]
            }),
            "reused provider result",
        )?;
    }
    measurements::usage(&q["usage"])?;
    measurements::settings(&q["effective"])?;
    require(
        matches!(key(&q["dispatch"])?, "sent" | "uncertain" | "not_sent"),
        "unknown dispatch state",
    )?;
    let outcome = key(&q["outcome"])?;
    let assessed = outcome == "assessed";
    require(
        matches!(
            outcome,
            "assessed"
                | "refused"
                | "truncated"
                | "timeout"
                | "cancelled"
                | "failed"
                | "expired"
                | "obsolete"
                | "invalid"
        ),
        "invalid completion",
    )?;
    if assessed {
        require(
            q["dispatch"] == "sent"
                && !q["provider_result"].is_null()
                && q["observed_model"] == a["model"]
                && q["scope"] == a["scope"]
                && (q["observed_revision"].is_null()
                    || q["observed_revision"] == a["model_version"])
                && (!q["effective"].is_object() || q["effective"] == a["settings"]),
            "assessment mismatch",
        )?;
    } else {
        require(
            q["findings"] == json!([]),
            "failure cannot report a finding",
        )?;
        if q["scope"] != json!([]) {
            names(&q["scope"])?;
        }
    }
    let c = &q["charge"];
    fields(c, "status cents evidence")?;
    match key(&c["status"])? {
        "unknown" => require(
            c["cents"].is_null() && c["evidence"].is_null(),
            "unknown charge",
        )?,
        "estimated" | "confirmed" => {
            number(&c["cents"])?;
            key(&c["evidence"])?;
            let settled = log.events.iter().find(|e| {
                matches!(e["kind"].as_str(), Some("finished" | "reconciled"))
                    && e["data"]["charge"]["evidence"] == c["evidence"]
            });
            if let Some(bill) = settled {
                // Billing may precede the result. Preserve the normalized
                // receipt and sources without applying its charge again.
                require(
                    bill["kind"] == "reconciled"
                        && bill["data"]["execution"] == q["execution"]
                        && bill["data"]["charge"] == *c,
                    "conflicting billing evidence",
                )?;
            } else {
                require(
                    c["status"] == "estimated"
                        || (assessed && charge(log, &a)["evidence"].is_null()),
                    "require separate reconciliation",
                )?;
            }
        }
        _ => return Err("invalid charge".into()),
    }
    let mut f = json!({});
    f["stop_reason"] = q
        .get("stop_reason")
        .cloned()
        .unwrap_or_else(|| json!(if assessed { "inapplicable" } else { "unknown" }));
    for k in keys.split_whitespace().filter(|k| *k != "findings") {
        f[k] = q[k].clone();
    }
    f["valid_assessment"] = json!(assessed && a["purpose"] == "review" && a["mode"] == "sync");
    f["held_cents"] = if c["status"] == "confirmed" {
        json!(0)
    } else {
        charge(log, &a)["held_cents"].clone()
    };
    f["confirmed_cents"] = if c["status"] == "confirmed" {
        c["cents"].clone()
    } else {
        Value::Null
    };
    log.add(o, "finished", f);
    findings::record(log, o, &a, &q["findings"])
}

pub fn reconcile(log: &mut Log, o: &Value, q: &Value) -> Result<()> {
    let mut fields = "execution evidence predecessor actor status cents".to_owned();
    if q["status"] == "written_off" {
        fields.push_str(" reason");
        key(&q["reason"])?;
    }
    request(q, &fields)?;
    let a = attempt(log, q)?;
    let current = charge(log, a);
    let evidence = key(&q["evidence"])?;
    let actor = key(&q["actor"])?;
    // Exact redeliveries already matched the command fingerprint in apply.
    // A receipt-first confirmation still binds the actor to this evidence,
    // even though it does not change the balance.
    require(
        !log.events
            .iter()
            .any(|e| e["kind"] == "replayed" && e["data"]["evidence"] == evidence),
        "conflicting settlement",
    )?;
    // The other delivery order is a duplicate confirmation of the
    // receipt's own bill. This must not supersede a later correction.
    if let Some(receipt) = log.events.iter().find(|e| {
        e["kind"] == "finished"
            && e["data"]["execution"] == q["execution"]
            && e["data"]["charge"]["evidence"] == evidence
    }) && !log
        .events
        .iter()
        .any(|e| e["kind"] == "reconciled" && e["data"]["charge"]["evidence"] == evidence)
    {
        let c = &receipt["data"]["charge"];
        require(
            q["status"] == "confirmed"
                && c["status"] == q["status"]
                && c["cents"] == q["cents"]
                && q["predecessor"].is_null(),
            "conflicting settlement",
        )?;
        log.add(o,"replayed",json!({"original":receipt["event_id"],"execution":q["execution"],"evidence":evidence,"actor":actor}));
        return Ok(());
    }
    require(
        q["predecessor"] == current["evidence"]
            && !log.events.iter().any(|e| {
                matches!(e["kind"].as_str(), Some("finished" | "reconciled"))
                    && e["data"]["charge"]["evidence"] == evidence
            }),
        "stale or conflicting settlement",
    )?;
    match key(&q["status"])? {
        "confirmed" => {
            number(&q["cents"])?;
        }
        "written_off" => require(
            actor == "owner" && q["cents"].is_null() && number(&current["held_cents"])? > 0,
            "owner approval required",
        )?,
        _ => return Err("expected individual settlement".into()),
    }
    let prior = number(&current["held_cents"])?
        + current["cents"]
            .as_u64()
            .filter(|_| current["status"] == "confirmed")
            .unwrap_or(0);
    let reserved = number(&a["reservation_cents"])?;
    let before = if current["status"] == "written_off" {
        reserved
    } else {
        prior
    };
    let after = q["cents"].as_u64().unwrap_or(reserved);
    log.add(o,"reconciled",json!({"execution":q["execution"],"predecessor":q["predecessor"],"actor":actor,"reason":q["reason"],
        "charge":{"status":q["status"],"evidence":evidence,"cents":q["cents"]},"released_cents":before as i64-after as i64}));
    Ok(())
}
