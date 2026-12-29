use super::*;

pub fn check(log: &mut Log, o: &Value, c: &Value) -> Result<()> {
    let finding = digest(&json!([
        "check",
        c["scope"],
        c["check"],
        c["op"],
        c["source"],
        c["version"],
        o["versions"]["requirements"]
    ]));
    let claim = json!({"finding_id":finding,"rule":c["source"],"location":c["scope"],
        "mechanism":c["op"],"category":"check","evidence":c["record"],"severity":"blocker","position":"reported"});
    record(
        log,
        o,
        &json!({"check":c["check"],"record":c["record"],"consequence":c["consequence"]}),
        &json!([claim]),
    )
}

fn same(v: &Value, d: &Value) -> bool {
    v["origin"] == d["origin"] && v["finding_id"] == d["finding_id"]
}
fn find<'a>(log: &'a Log, d: &Value) -> Option<&'a Value> {
    log.events
        .iter()
        .find(|e| e["kind"] == "finding" && same(&e["data"], d))
        .map(|e| &e["data"])
}

pub fn record(log: &mut Log, o: &Value, a: &Value, claims: &Value) -> Result<()> {
    let mut ids = BTreeSet::new();
    for claim in claims.as_array().ok_or("expected findings")? {
        let origin = claim.get("origin").unwrap_or(&o["run_id"]);
        let full = claim.get("rule").is_some();
        let mut keys = String::from("finding_id evidence severity position");
        if full {
            keys.push_str(" rule location mechanism category");
            if a.get("check").is_none() {
                keys.push_str(" consequence");
            }
        }
        if claim.get("origin").is_some() {
            keys.push_str(" origin");
        }
        for value in fields(claim, &keys)?.values() {
            key(value)?;
        }
        require(
            ids.insert((key(origin)?, key(&claim["finding_id"])?))
                && matches!(key(&claim["severity"])?, "blocker" | "advisory")
                && matches!(key(&claim["position"])?, "reported" | "disputed"),
            "invalid finding",
        )?;
        let consequence = a.get("consequence").unwrap_or(&claim["consequence"]);
        let mut f = json!({"origin":origin,"change_id":o["change_id"],"comparison_id":o["comparison_id"],"author":o["author"],
            "consequence":consequence,"evidence":claim["evidence"]});
        for k in [
            "finding_id",
            "rule",
            "location",
            "mechanism",
            "category",
            "severity",
        ] {
            f[k] = claim[k].clone();
        }
        if let Some(old) = find(log, &f) {
            require(
                old["change_id"] == o["change_id"]
                    && (!full
                        || ["rule", "location", "mechanism", "category"]
                            .iter()
                            .all(|k| old[k] == f[k])),
                "conflicting finding identity",
            )?;
            f = old.clone();
        } else {
            require(
                full && *origin == o["run_id"]
                    && (claim["category"] != "check" || a.get("check").is_some()),
                "unknown finding origin",
            )?;
            log.add(o, "finding", f.clone());
        }
        require(
            claim["severity"] == "advisory"
                || f["category"] == "defect"
                || a.get("check").is_some(),
            "invalid blocker category",
        )?;
        require(
            f["category"] != "check" || !full || *consequence == f["consequence"],
            "conflicting check consequence",
        )?;
        // A delayed source (including dissent) must respect the same
        // separation as a verification recorded after the receipt.
        require(
            !log.events.iter().any(|row| {
                matches!(row["kind"].as_str(), Some("assessed" | "observed"))
                    && same(&row["data"], &f)
                    && row["data"]["evidence"] == claim["evidence"]
            }),
            "verification needs distinct evidence",
        )?;
        let mut source = json!({"origin":origin,"finding_id":claim["finding_id"],"severity":claim["severity"],"change_id":o["change_id"],
            "position":claim["position"],"evidence":claim["evidence"],"comparison_id":o["comparison_id"],
            "consequence":if full{consequence}else{&f["consequence"]}});
        for k in [
            "check",
            "record",
            "job",
            "execution",
            "assignment",
            "reviewer",
            "role",
            "artifacts",
        ] {
            if let Some(v) = a.get(k) {
                source[k] = v.clone();
            }
        }
        log.add(o, "source", source);
    }
    Ok(())
}

// An independently discovered omission belongs to the reviewed round.
// The verifier supplies the evidence. Never fabricate a reporting source.
fn omission(log: &Log, o: &Value, q: &Value) -> Result<Option<(Value, Value)>> {
    let m = &q["omission"];
    let round = key(&m["round_id"])?;
    let original = log.opening(round)?;
    require(
        original["ledger"] == 1 && original["change_id"] == o["change_id"],
        "wrong omission origin",
    )?;
    for execution in names(&m["executions"])? {
        require(
            log.of(round, "finished")
                .any(|f| f["execution"] == execution && f["valid_assessment"] == true)
                && !log
                    .of(round, "source")
                    .any(|s| same(s, q) && s["execution"] == execution),
            "expected a completed review that missed the finding",
        )?;
    }
    if let Some(f) = find(log, q) {
        require(
            original["change_id"] == f["change_id"]
                && original["comparison_id"] == f["comparison_id"]
                && f["category"] == "defect",
            "expected a defect on the omitted comparison",
        )?;
        fields(m, "round_id executions")?;
        return Ok(None);
    }
    require(original["run_id"] == q["origin"], "wrong omission origin")?;
    fields(m, "round_id executions rule location mechanism consequence")?;
    let mut f = json!({"origin":q["origin"],"finding_id":q["finding_id"],
        "change_id":original["change_id"],"comparison_id":original["comparison_id"],
        "author":original["author"],"omitted_round":round,"evidence":q["evidence"],
        "category":"defect","severity":"blocker"});
    for k in ["rule", "location", "mechanism", "consequence"] {
        f[k] = json!(key(&m[k])?);
    }
    Ok(Some((original.clone(), f)))
}

fn blocker_report(row: &Value) -> bool {
    let d = &row["data"];
    (row["kind"] == "source" && d["position"] == "reported" && d["severity"] == "blocker")
        || (row["kind"] == "finding" && d.get("omitted_round").is_some())
}

pub fn review(log: &mut Log, o: &Value, q: &Value) -> Result<()> {
    let assessing = q["op"] == "assess";
    let common = "origin finding_id verifier role evidence verification_minutes";
    let extra = if assessing {
        "judgment predecessor triage_minutes"
    } else {
        "outcome pattern regression_check window_days"
    };
    let missed = assessing && q["judgment"] == "omission";
    let attribution = (!assessing || missed) && q.get("attribution").is_some();
    let mut keys = format!("{common} {extra}");
    if missed {
        keys.push_str(" omission");
    }
    if attribution {
        keys.push_str(" attribution");
        let link = &q["attribution"];
        fields(link, "category reference approval")?;
        key(&link["reference"])?;
        key(&link["approval"])?;
        require(
            matches!(
                key(&link["category"])?,
                "defect" | "incident" | "complaint" | "rework"
            ) && q["outcome"] != "unknown",
            "unverified attribution",
        )?;
    }
    request(q, &keys)?;
    for k in ["origin", "finding_id", "verifier", "role", "evidence"] {
        key(&q[k])?;
    }
    measurements::count(&q["verification_minutes"])?;
    let discovery = if missed { omission(log, o, q)? } else { None };
    let f = find(log, q)
        .or_else(|| discovery.as_ref().map(|(_, f)| f))
        .ok_or("unknown finding")?;
    let relevant = |e: &&Value| same(&e["data"], q);
    require(
        !log.events
            .iter()
            .filter(relevant)
            .any(|e| e["data"]["evidence"] == q["evidence"]),
        "verification needs distinct evidence",
    )?;
    require(
        inventory_gap(o).is_none()
            || (q["judgment"] != "rejected" && q["outcome"] != "verified_fix"),
        "incomplete inventory cannot resolve a blocker",
    )?;
    let sources: Vec<_> = log
        .events
        .iter()
        .filter(relevant)
        .filter(|e| e["kind"] == "source")
        .collect();
    // Identity is known at reservation time, even if a participant's
    // delayed receipt has not linked that reviewer to the finding yet.
    for change in [&o["change_id"], &f["change_id"]] {
        for start in log.rounds(change) {
            require(
                start["author"] != q["verifier"]
                    && log
                        .of(key(&start["round_id"])?, "attempted")
                        .all(|a| a["reviewer"] != q["verifier"]),
                "independent verifier required",
            )?;
        }
    }
    require(
        q["verifier"] != o["author"]
            && q["verifier"] != f["author"]
            && sources
                .iter()
                .all(|e| e["data"]["reviewer"] != q["verifier"]),
        "independent verifier required",
    )?;
    let mut d =
        json!({"change_id":o["change_id"],"comparison_id":o["comparison_id"],"run_id":o["run_id"]});
    for k in keys.split_whitespace() {
        d[k] = q[k].clone();
    }
    let assessments: Vec<_> = log
        .events
        .iter()
        .filter(relevant)
        .filter(|e| e["kind"] == "assessed")
        .collect();
    if assessing {
        let previous = assessments
            .last()
            .map(|e| &e["data"]["evidence"])
            .unwrap_or(&Value::Null);
        require(
            o["change_id"] == f["change_id"] && q["predecessor"] == *previous,
            "invalid assessment chain",
        )?;
        measurements::count(&q["triage_minutes"])?;
        require(
            matches!(
                key(&q["judgment"])?,
                "confirmed" | "rejected" | "omission" | "pending"
            ),
            "invalid judgment",
        )?;
        if q["judgment"] == "confirmed" {
            let mut active = Assessments::for_finding(&log.events, f);
            active.withdraw_rejections(&d, f);
            require(
                active.supported(&log.events, f, None),
                "cannot confirm advisory",
            )?;
        }
        d["version"] = json!(assessments.len() + 1);
        log.add(o, "assessed", d);
        if let Some((original, f)) = discovery {
            log.add(&original, "finding", f);
        }
    } else {
        // Independent observations can dispute a dismissal. Keep them
        // even when attribution has to wait for a supported judgment.
        require(
            Assessments::default().supported(&log.events, f, None),
            "advisory cannot establish a defect",
        )?;
        let outcome = key(&q["outcome"])?;
        let pattern = key(&q["pattern"])?;
        optional_id(&q["regression_check"])?;
        measurements::count(&q["window_days"])?;
        let prior: Vec<_> = log
            .events
            .iter()
            .filter(relevant)
            .filter(|e| e["kind"] == "observed")
            .collect();
        require(
            prior.iter().all(|e| e["data"]["pattern"] == pattern),
            "conflicting observation",
        )?;
        let origin = o["change_id"] == f["change_id"];
        match outcome {
            "recurrence" | "regression" => {
                // Require a current resolution, then bind the attribution to
                // a proof that already existed when this change first opened.
                project(log, &f["change_id"])?
                    .into_iter()
                    .find(|finding| {
                        same(finding, f)
                            && finding["follow_up"] == "verified_fix"
                            && finding["status"] == "resolved"
                            && finding["judgment"] != "rejected"
                    })
                    .ok_or("missing verified fix")?;
                let first_open = log
                    .events
                    .iter()
                    .position(|e| {
                        e["kind"] == "opened"
                            && e["data"]["ledger"] == 1
                            && e["data"]["change_id"] == o["change_id"]
                    })
                    .ok_or("missing change")?;
                let assessments = Assessments::for_finding(&log.events, f);
                let proof = log.events[..first_open]
                    .iter()
                    .rev()
                    .find(|e| {
                        e["kind"] == "observed"
                            && e["data"]["change_id"] == f["change_id"]
                            && e["data"]["outcome"] == "verified_fix"
                            && same(&e["data"], f)
                            && valid_fix(&log.events, f, &e["event_id"], &assessments)
                    })
                    .ok_or("need fix and distinct later change")?;
                require(
                    !origin
                        && !prior.iter().any(|e| {
                            e["data"]["change_id"] == o["change_id"]
                                && matches!(
                                    e["data"]["outcome"].as_str(),
                                    Some("recurrence" | "regression")
                                )
                        }),
                    "need fix and distinct later change",
                )?;
                d["fix_event"] = proof["event_id"].clone();
            }
            "verified_fix" | "still_present" => require(
                (origin && o["comparison_id"] != f["comparison_id"])
                    || (!origin
                        && prior.iter().any(|e| {
                            e["data"]["change_id"] == o["change_id"]
                                && matches!(
                                    e["data"]["outcome"].as_str(),
                                    Some("recurrence" | "regression")
                                )
                                && e["data"]["comparison_id"] != o["comparison_id"]
                        })),
                "need later comparison",
            )?,
            "unknown" => {}
            _ => return Err("unknown follow-up".into()),
        }
        log.add(o, "observed", d);
    }
    Ok(())
}

// Validate the historical handoff against the evidence available at its
// own close. Later corrections can invalidate a premise of that close.
// Later fixes cannot supply missing proof to any intermediate revision.
pub fn invalidated(log: &Log, o: &Value) -> Result<bool> {
    let end = log
        .events
        .iter()
        .position(|e| e["kind"] == "closed" && e["round_id"] == o["round_id"])
        .ok_or("missing close")?;
    let (prefix, tail) = log.events.split_at(end + 1);
    let later: Vec<_> = tail
        .iter()
        .filter(|e| e["data"]["change_id"] == o["change_id"])
        .collect();
    let mut omissions = vec![];
    for e in &later {
        let d = &e["data"];
        // A known finding has no second finding event. An omission is
        // evidence against the reviewed round, not the discovery round.
        if e["kind"] == "assessed" && d["judgment"] == "omission" {
            let missed = log.opening(key(&d["omission"]["round_id"])?)?;
            if missed["comparison_id"] == o["comparison_id"] {
                return Ok(true);
            }
            if let Some(start) = prefix
                .iter()
                .position(|row| row["round_id"] == missed["round_id"])
            {
                let reviewed = &prefix[start..];
                for execution in names(&d["omission"]["executions"])? {
                    if !reviewed.iter().any(|row| {
                        row["kind"] == "finished"
                            && row["round_id"] == missed["round_id"]
                            && row["data"]["execution"] == execution
                    }) {
                        return Ok(true);
                    }
                }
                omissions.push((d, reviewed));
            }
        }
    }
    if later.iter().any(|e| {
        let d = &e["data"];
        // A delayed result belongs to the round that reserved it. All
        // subsequent closes before collection lacked this evidence too.
        (d["comparison_id"] == o["comparison_id"]
            || prefix
                .iter()
                .any(|entry| entry["kind"] == "opened" && entry["round_id"] == e["round_id"]))
            && (blocker_report(e)
                || (e["kind"] == "observed"
                    && matches!(
                        d["outcome"].as_str(),
                        Some("still_present" | "recurrence" | "regression")
                    )))
    }) {
        return Ok(true);
    }
    if later.is_empty() {
        return Ok(false);
    }
    // Replay the original prefix with withdrawals and counterevidence.
    // Only the projection knows which reports were independently dismissed.
    let projected = project_at(
        &log.events,
        &o["change_id"],
        &o["comparison_id"],
        prefix.len(),
    )?;
    // A missed report can concern a defect another reviewer already
    // identified. Retain the intermediate handoff only if its own replay
    // still resolves that exact defect with proof after the missed round.
    for (decision, reviewed) in omissions {
        if !projected.iter().any(|f| {
            same(f, decision)
                && f["follow_up"] == "verified_fix"
                && reviewed
                    .iter()
                    .any(|row| row["event_id"] == f["observation_id"])
        }) {
            return Ok(true);
        }
    }
    Ok(projected
        .iter()
        .any(|f| f["severity"] == "blocker" && f["status"] != "resolved"))
}

// Replay openings as well as evidence. Returning to a known defective
// comparison reopens the objection at that point in the timeline. From then
// on it survives every silent push, including another visit to a former fix.
#[derive(Clone, Default)]
enum Decision<'a> {
    #[default]
    Pending,
    Report(&'a Value),
    Rejected,
    Observation(&'a Value),
    Conflict(BTreeSet<&'a str>, Option<&'a Value>),
}

impl Decision<'_> {
    fn adverse(&self) -> bool {
        !matches!(self, Self::Pending) && !self.resolved()
    }

    fn resolved(&self) -> bool {
        match self {
            Self::Rejected => true,
            Self::Observation(row) => row["data"]["outcome"] == "verified_fix",
            _ => false,
        }
    }
    fn describe(&self, f: &mut Value) {
        f["status"] = json!(if self.resolved() { "resolved" } else { "open" });
        f["follow_up"] = json!("unknown");
        let source = match self {
            Self::Report(d) => Some(*d),
            Self::Observation(row) => {
                f["observation_id"] = row["event_id"].clone();
                f["follow_up"] = row["data"]["outcome"].clone();
                f["evidence"] = row["data"]["evidence"].clone();
                None
            }
            Self::Conflict(proofs, support) => {
                f["follow_up"] = json!("conflict");
                f["conflict_evidence"] = json!(proofs);
                f["evidence"] = Value::Null;
                *support
            }
            _ => None,
        };
        if let Some(d) = source {
            f["evidence"] = d["evidence"].clone();
            if let Some(consequence) = d.get("consequence") {
                f["consequence"] = consequence.clone();
            }
        }
    }
}

#[derive(Default)]
struct Timeline<'a> {
    decision: Decision<'a>,
    adverse: BTreeMap<&'a str, Decision<'a>>,
    observations: BTreeMap<&'a str, Vec<&'a Value>>,
    reports: BTreeMap<&'a str, &'a Value>,
    rejection: Option<&'a Value>,
}
impl<'a> Timeline<'a> {
    fn open(&mut self, comparison: &str) {
        // Restore this comparison's objection and all its proofs even
        // when the comparison we just left also had an open blocker.
        if let Some(prior) = self.adverse.get(comparison) {
            self.decision = prior.clone();
        }
    }

    fn report(&mut self, d: &'a Value) -> Result<()> {
        self.report_on(key(&d["comparison_id"])?, d)
    }

    fn report_on(&mut self, comparison: &'a str, d: &'a Value) -> Result<()> {
        self.reports.insert(comparison, d);
        self.rejection = None;
        self.decide(comparison)
    }

    fn observe(&mut self, row: &'a Value) -> Result<()> {
        let d = &row["data"];
        if d["outcome"] == "unknown" {
            return Ok(());
        }
        let comparison = key(&d["comparison_id"])?;
        self.observations.entry(comparison).or_default().push(row);
        self.decide(comparison)
    }

    // Only a new comparison with independent evidence can supersede a
    // contradiction. Never choose between incompatible proofs by arrival.
    fn decide(&mut self, comparison: &'a str) -> Result<()> {
        let rows = self
            .observations
            .get(comparison)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let fixed = rows.iter().any(|r| r["data"]["outcome"] == "verified_fix");
        let present = rows.iter().any(|r| r["data"]["outcome"] != "verified_fix");
        let report = self.reports.get(comparison).copied();
        let conflict =
            (present && (fixed || self.rejection.is_some())) || (fixed && report.is_some());
        self.decision = if conflict {
            let mut proofs = BTreeSet::new();
            for row in rows {
                proofs.insert(key(&row["data"]["evidence"])?);
            }
            if let Some(d) = self.rejection {
                proofs.insert(key(&d["evidence"])?);
            }
            if let Some(d) = report {
                proofs.insert(key(&d["evidence"])?);
            }
            Decision::Conflict(proofs, report)
        } else if let Some(row) = rows.last() {
            Decision::Observation(row)
        } else {
            Decision::Report(report.ok_or("missing source")?)
        };
        if self.decision.resolved() {
            // Direct proof on this comparison supersedes an inherited blocker.
            self.adverse.remove(comparison);
        } else {
            self.adverse.insert(comparison, self.decision.clone());
        }
        Ok(())
    }
}

pub fn project(log: &Log, change: &Value) -> Result<Vec<Value>> {
    let current = &log.rounds(change).last().ok_or("missing change")?["comparison_id"];
    project_at(&log.events, change, current, log.events.len())
}

// A rejection of a challenge on an independently fixed comparison settles
// that comparison's reports only. Keep the preceding overall judgment.
// The fix can arrive in either order within the deciding round. A later
// round cannot retroactively narrow an ordinary correction.
#[derive(Default)]
struct Assessments<'a> {
    overall: Option<&'a Value>,
    rejected_through: BTreeMap<&'a str, usize>,
}

impl<'a> Assessments<'a> {
    fn for_finding(events: &'a [Value], f: &Value) -> Self {
        let mut result = Self::default();
        // The latest overall judgment and each comparison's dismissal have
        // separate lifetimes. Replay them in assessment order.
        for (index, row) in events.iter().enumerate() {
            let d = &row["data"];
            if row["kind"] != "assessed" || !same(d, f) {
                continue;
            }
            let here = |e: &Value| {
                same(&e["data"], f)
                    && e["data"]["change_id"] == d["change_id"]
                    && e["data"]["comparison_id"] == d["comparison_id"]
            };
            if d["judgment"] == "rejected"
                && d["comparison_id"] != f["comparison_id"]
                && let Some(id) = d["comparison_id"].as_str()
                && events[..index].iter().any(|e| blocker_report(e) && here(e))
                && events.iter().enumerate().any(|(i, e)| {
                    (i < index || e["round_id"] == row["round_id"])
                        && e["kind"] == "observed"
                        && e["data"]["outcome"] == "verified_fix"
                        && here(e)
                })
            {
                result.rejected_through.insert(id, index);
            } else {
                result.withdraw_rejections(d, f);
                result.overall = Some(row);
            }
        }
        result
    }

    fn withdraw_rejections(&mut self, correction: &Value, finding: &Value) {
        if correction["judgment"] != "rejected" {
            // A correction can retract a general dismissal anywhere, but
            // can only reopen a scoped challenge on its own comparison.
            if self
                .overall
                .is_some_and(|row| row["data"]["judgment"] == "rejected")
            {
                self.overall = None;
            }
            // An omission is recorded in the open round, but concerns
            // the missed comparison, validated against the finding.
            let subject = if correction["judgment"] == "omission" {
                finding
            } else {
                correction
            };
            if let Some(id) = subject["comparison_id"].as_str() {
                self.rejected_through.remove(id);
            }
        }
    }

    fn rejected_challenge(&self, index: usize, d: &Value) -> bool {
        d["comparison_id"]
            .as_str()
            .and_then(|id| self.rejected_through.get(id))
            .is_some_and(|end| index < *end)
    }

    // A prior confirmation must still have a supporting report or verified
    // omission from before it was made. Later reports need their own review.
    fn supported(&self, events: &[Value], f: &Value, before: Option<&Value>) -> bool {
        events
            .iter()
            .enumerate()
            .take_while(|(_, row)| before.is_none_or(|end| end["event_id"] != row["event_id"]))
            .any(|(index, row)| {
                let d = &row["data"];
                same(d, f)
                    && ((row["kind"] == "assessed" && d["judgment"] == "omission")
                        || (blocker_report(row) && !self.rejected_challenge(index, d)))
            })
    }
}

// A new fix on another comparison cannot replace the proof on which an
// older attribution depended. Keep disputed observations for inspection.
fn valid_fix(
    events: &[Value],
    finding: &Value,
    event_id: &Value,
    assessments: &Assessments<'_>,
) -> bool {
    let Some(fix) = events
        .iter()
        .find(|row| row["event_id"] == *event_id && row["kind"] == "observed")
        .map(|row| &row["data"])
    else {
        return false;
    };
    fix["outcome"] == "verified_fix"
        && same(fix, finding)
        && fix["change_id"] == finding["change_id"]
        && !events.iter().enumerate().any(|(index, row)| {
            let d = &row["data"];
            same(fix, d)
                && d["change_id"] == fix["change_id"]
                && d["comparison_id"] == fix["comparison_id"]
                && ((row["kind"] == "observed" && d["outcome"] == "still_present")
                    || (blocker_report(row) && !assessments.rejected_challenge(index, d)))
        })
}

fn project_at(
    history: &[Value],
    change: &Value,
    current: &Value,
    end: usize,
) -> Result<Vec<Value>> {
    let (events, tail) = history.split_at(end);
    // Keep absolute positions when testing which later reports a scoped
    // dismissal covered, even with other changes interleaved in the log.
    let later = tail
        .iter()
        .enumerate()
        .filter(|(_, row)| row["data"]["change_id"] == *change)
        .map(|(i, row)| (end + i, row));
    let mut projected = vec![];
    for e in events.iter().filter(|e| e["kind"] == "finding") {
        let mut f = e["data"].clone();
        let mut active = f["change_id"] == *change;
        let mut blocker = false;
        let mut sources = vec![];
        let mut reported = BTreeSet::new();
        let mut unverified = BTreeSet::new();
        // Apply withdrawals to the original prefix without importing later
        // judgments or dropping dismissals on other comparisons.
        let mut assessments = Assessments::for_finding(events, &f);
        let mut later_assessments = None;
        for (_, row) in later.clone() {
            if row["kind"] == "assessed" && same(&f, &row["data"]) {
                assessments.withdraw_rejections(&row["data"], &f);
            }
        }
        let assessment = assessments.overall.filter(|row| {
            row["data"]["judgment"] != "confirmed" || assessments.supported(events, &f, Some(row))
        });
        let mut recurrences = BTreeSet::new();
        let mut pending = BTreeSet::new();
        let judgment = assessment
            .map(|e| e["data"]["judgment"].clone())
            .unwrap_or(json!("pending"));
        // A rejection covers reports through that assessment only. Filter
        // those inputs before replay so they cannot overwrite an independent
        // observation or make a prior comparison's objection current again.
        // The audit trail retains all reports, even the dismissed ones.
        let mut timeline = Timeline::default();
        let mut dismissed = false;
        if let Some(rejection) = assessment
            .filter(|e| e["data"]["change_id"] == *change && e["data"]["judgment"] == "rejected")
        {
            dismissed = true;
            timeline.rejection = Some(&rejection["data"]);
            timeline.decision = Decision::Rejected;
        }
        for (index, row) in events.iter().enumerate() {
            let d = &row["data"];
            if row["kind"] == "opened" && d["ledger"] == 1 && d["change_id"] == *change {
                timeline.open(key(&d["comparison_id"])?);
            }
            // A close also binds inherited objections to this comparison.
            // Replay the active decision so a withdrawn claim stays withdrawn.
            if row["kind"] == "closed"
                && d["change_id"] == *change
                && timeline.decision.adverse()
                && d["blockers"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|b| same(&f, b)))
            {
                timeline
                    .adverse
                    .entry(key(&d["comparison_id"])?)
                    .or_insert_with(|| timeline.decision.clone());
            }
            if !same(&f, d) {
                continue;
            }
            match row["kind"].as_str() {
                Some("finding") if blocker_report(row) => {
                    blocker = true;
                    if !dismissed && d["change_id"] == *change {
                        timeline.report(d)?;
                    }
                }
                Some("source") => {
                    sources.push(d);
                    if blocker_report(row) && !assessments.rejected_challenge(index, d) {
                        blocker = true;
                        if let Some(reviewer) = d["reviewer"].as_str() {
                            reported.insert(reviewer);
                            unverified.insert(key(&d["execution"])?);
                        }
                        if !dismissed && d["change_id"] == *change {
                            // Keep the supporting impact when later independent
                            // observations replace the evidence, even if a
                            // dissent created the initial finding event.
                            f["consequence"] = d["consequence"].clone();
                            timeline.report(d)?;
                        }
                    }
                }
                Some("assessed") => {
                    if d["judgment"] == "omission"
                        && f["evidence"] != d["evidence"]
                        && d["change_id"] == *change
                        && !dismissed
                    {
                        // Preserve the original finding and dissent. The
                        // verifier is evidence, never a reporting reviewer.
                        blocker = true;
                        timeline.report_on(key(&e["data"]["comparison_id"])?, d)?;
                    }
                    if assessment.is_some_and(|last| last["event_id"] == row["event_id"]) {
                        if d["judgment"] == "confirmed" || d["judgment"] == "rejected" {
                            unverified.clear();
                        }
                        dismissed = false;
                    }
                }
                Some("observed") => {
                    if matches!(d["outcome"].as_str(), Some("recurrence" | "regression")) {
                        if matches!(judgment.as_str(), Some("confirmed" | "omission"))
                            && valid_fix(events, &f, &d["fix_event"], &assessments)
                        {
                            recurrences.insert(key(&d["change_id"])?);
                        } else {
                            pending.insert(key(&d["change_id"])?);
                        }
                        active |= d["change_id"] == *change;
                    }
                    if d["change_id"] == *change {
                        timeline.observe(row)?;
                        // Counterevidence against this proof must also be
                        // present on any subsequent revisit to its revision.
                        // Never import a later resolution into the prefix.
                        if d["outcome"] == "verified_fix" {
                            for (i, proof) in later.clone().filter(|(_, e)| {
                                same(d, &e["data"])
                                    && e["data"]["comparison_id"] == d["comparison_id"]
                            }) {
                                let evidence = &proof["data"];
                                if proof["kind"] == "observed"
                                    && evidence["outcome"] == "still_present"
                                {
                                    timeline.observe(proof)?;
                                } else if blocker_report(proof)
                                    && !later_assessments
                                        .get_or_insert_with(|| {
                                            Assessments::for_finding(history, &f)
                                        })
                                        .rejected_challenge(i, evidence)
                                {
                                    timeline.report(evidence)?;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !active {
            continue;
        }
        if *current != f["comparison_id"] || f["change_id"] != *change {
            f["location"] = Value::Null;
        }
        timeline.decision.describe(&mut f);
        // A dismissed source cannot downgrade surviving independent
        // counterevidence. An advisory alone has no timeline decision.
        if timeline.decision.adverse() {
            blocker = true;
        }
        f["severity"] = json!(if blocker { "blocker" } else { "advisory" });
        f["sources"] = json!(sources);
        f["judgment"] = judgment;
        if pending.contains(key(change)?) {
            f["judgment"] = json!("pending");
            if matches!(f["follow_up"].as_str(), Some("recurrence" | "regression")) {
                f["follow_up"] = json!("pending");
            }
        }
        f["recurrences"] = json!(recurrences);
        f["pending_recurrences"] = json!(pending);
        f["unverified_executions"] = json!(unverified);
        f["credit"] = json!(if f["judgment"] != "confirmed"
            || reported.is_empty()
            || !unverified.is_empty()
            || f["follow_up"] == "conflict"
        {
            "none"
        } else if reported.len() == 1 {
            "unique"
        } else {
            "shared"
        });
        projected.push(f);
    }
    Ok(projected)
}
