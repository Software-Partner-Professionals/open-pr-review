mod support;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use support::{install, invoke, load};
use tempfile::{TempDir, tempdir};

struct Store {
    work: TempDir,
    exe: PathBuf,
    db: PathBuf,
    id: Value,
}
impl Store {
    fn setup(product: &str) -> Self {
        let work = tempdir().unwrap();
        let exe = install(work.path());
        let db = work.path().join("repo.sqlite");
        for name in ["policy", "catalog"] {
            fs::copy(
                format!("examples/{product}/{name}.json"),
                work.path().join(format!("{name}.json")),
            )
            .unwrap();
        }
        Self {
            work,
            exe,
            db,
            id: Value::Null,
        }
    }
    fn new() -> Self {
        let mut s = Self::setup("operator");
        s.init();
        s
    }
    fn init(&mut self) {
        self.id = self.ok(json!({"op":"init"}))["history_id"].clone();
        assert!(self.id.is_string());
    }
    fn cmd(&self, mut req: Value, dir: &Path) -> Command {
        req["schema"] = json!(1);
        if req["op"] != "init" {
            req["history_id"] = self.id.clone();
        }
        let input = dir.join("request.json");
        fs::write(&input, req.to_string()).unwrap();
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .current_dir(dir)
            .arg(self.work.path())
            .arg(input)
            .arg("--ledger")
            .arg(&self.db);
        cmd
    }
    fn call(&self, req: Value, code: i32) -> Value {
        invoke(&mut self.cmd(req, self.work.path()), code)
    }
    fn ok(&self, req: Value) -> Value {
        self.call(req, 0)
    }
    fn reject(&self, req: Value) {
        self.call(req, 2);
    }
    fn inspect(&self, r: &str) -> Value {
        self.ok(json!({"op":"inspect","round_id":r}))
    }
    fn open(&self, r: &str) -> Value {
        self.ok(open(r, "three"))
    }
}
fn open(r: &str, brief: &str) -> Value {
    json!({"op":"open","event_id":format!("open-{r}"),"run_id":format!("run-{r}"),"round_id":r,"author":"writer","brief":load(format!("examples/briefs/{brief}.json"))})
}
fn reserve(r: &str, aid: &str, e: &str) -> Value {
    json!({"op":"reserve","event_id":format!("reserve-{e}"),"round_id":r,
    "assignment":aid,"execution":e,"reviewer":format!("reviewer-{e}"),"reservation_cents":200,"token_limit":1500,
    "batch":null,"retry":null})
}
fn close(r: &str) -> Value {
    json!({"op":"close","event_id":format!("close-{r}"),"round_id":r})
}
#[test]
fn check_only_and_damaged_close_stop_work() {
    let s = Store::new();
    s.ok(open("r", "four"));
    s.reject(reserve("r", "logic", "e"));
    s.ok(close("r"));
    let v = s.inspect("r");
    assert_eq!(v["result"]["attempts"], 0);
    assert_eq!(v["opened"]["jobs"], json!({}));
    assert_eq!(v["opened"]["assignments"]["logic"]["purpose"], "review");
    assert!(v["opened"]["assignments"]["logic"].get("job").is_none());
    assert_eq!(v["result"]["verdict"], "blocked");
    assert_eq!(
        v["result"]["blockers"][0]["consequence"],
        "The operation can exceed the allowed call count."
    );
    assert_eq!(
        v["result"]["blockers"][0]["evidence"],
        v["result"]["checks"][0]["record"]
    );
    let db = Connection::open(&s.db).unwrap();
    db.execute("DELETE FROM events WHERE id='close-r'", [])
        .unwrap();
    s.reject(json!({"op":"inspect","round_id":"r"}));
    s.reject(open("next", "three"));
}

impl Store {
    fn policy(&self, edit: impl FnOnce(&mut Value)) {
        let path = self.work.path().join("policy.json");
        let mut policy = load(&path);
        edit(&mut policy);
        fs::write(path, policy.to_string()).unwrap();
    }
    fn single(&self) {
        self.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic"]));
    }
}
fn finish(v: &Value, e: &str) -> Value {
    let a = &v["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["attempt"]["execution"] == e)
        .unwrap()["attempt"];
    json!({"op":"finish","event_id":format!("finish-{e}"),"round_id":v["opened"]["round_id"],"execution":e,
        "assignment":a["assignment"],"job":a["job"],"comparison_id":a["comparison_id"],"purpose":a["purpose"],"mode":a["mode"],
        "batch":a["batch"],"provider_result":format!("result-{e}"),"observed_model":a["model"],"observed_revision":a["model_version"],
        "effective":a["settings"],"dispatch":"sent","outcome":"assessed","scope":a["scope"],
        "usage":{"input":10,"output":0,"cached":"unsupported","reasoning":"unknown","total":10,"overlap":true,
        "queue_ms":"inapplicable","processing_ms":30,"elapsed_ms":40,"feedback_ms":41,"subscription_cents":0,
        "infrastructure_cents":"unknown","local":"inapplicable"},
        "charge":{"status":"confirmed","cents":10,"evidence":format!("bill-{e}")},"findings":[]})
}
fn failure(mut f: Value, kind: &str) -> Value {
    f["provider_result"] = Value::Null;
    f["dispatch"] = json!("uncertain");
    f["outcome"] = json!(kind);
    f["observed_model"] = Value::Null;
    f["observed_revision"] = Value::Null;
    f["effective"] = json!("unknown");
    f["charge"] = json!({"status":"unknown","cents":null,"evidence":null});
    f["scope"] = json!([]);
    for k in ["input", "output", "total", "feedback_ms", "processing_ms"] {
        f["usage"][k] = json!("unknown");
    }
    f
}
fn replay(q: &Value, id: &str) -> Value {
    let mut again = q.clone();
    again["event_id"] = json!(id);
    again
}
fn settle(e: &str, id: &str) -> Value {
    json!({"op":"reconcile","round_id":"r","event_id":id,"execution":e,"evidence":"individual-bill","predecessor":null,"actor":"finance","status":"confirmed","cents":150})
}
fn finding(position: &str) -> Value {
    json!({"finding_id":"f","rule":"total-calls","location":"loc1","mechanism":"excess-retry","category":"defect",
    "evidence":"analysis-1","consequence":"fourth-call","severity":"blocker","position":position})
}
fn assess() -> Value {
    json!({"op":"assess","event_id":"assess","round_id":"r","origin":"run-r","finding_id":"f",
        "verifier":"independent","role":"correctness","evidence":"verification-1","verification_minutes":2,
        "triage_minutes":1,"judgment":"confirmed","predecessor":null})
}
fn follow(r: &str, outcome: &str) -> Value {
    json!({"op":"observe","round_id":r,"event_id":format!("follow-{r}"),"origin":"run-r","finding_id":"f",
        "verifier":"independent","role":"correctness","evidence":format!("evidence-{r}"),"verification_minutes":3,
        "pattern":"retry-v1","outcome":outcome,"regression_check":"reg-1","window_days":5})
}

#[test]
fn durable_empty_clean_and_incomplete() {
    let s = Store::new();
    s.single();
    for (r, verdict, covered) in [("c1", "clean", 1), ("c2", "incomplete", 0)] {
        let start = s.open(r);
        assert!(start["result"].is_null());
        let v = s.ok(reserve(r, "logic", r));
        if covered == 1 {
            let f = finish(&v, r);
            for (field, bad) in [
                ("observed_model", json!("other")),
                ("observed_revision", json!("other")),
                ("scope", json!([])),
                ("comparison_id", json!("stale")),
                ("purpose", json!("evaluation")),
                ("job", json!("wrong")),
                ("mode", json!("batch")),
                ("effective", json!({"reasoning":"low"})),
            ] {
                let mut fake = f.clone();
                fake[field] = bad;
                s.reject(fake);
            }
            s.ok(f);
        }
        let closed = s.ok(close(r));
        let saved = s.inspect(r);
        assert_eq!(saved, closed);
        assert_eq!(saved["result"]["verdict"], verdict);
        assert_eq!(saved["result"]["coverage"], json!([covered, 1]));
        assert_eq!(saved["result"]["required"], start["opened"]["required"]);
        assert_eq!(saved["result"]["blockers"], json!([]));
        assert_eq!(saved["findings"], json!([]));
        if covered == 1 {
            assert_eq!(saved["result"]["covered"], start["opened"]["required"]);
        } else {
            assert_eq!(saved["result"]["gaps"]["logic"], "missing receipt");
            assert_eq!(saved["account"]["cost"]["holds"][r], 200);
        }
    }
    let db = Connection::open(&s.db).unwrap();
    db.execute("UPDATE events SET event=json_set(event,'$.data.coverage[0]',1,'$.data.verdict','clean') WHERE id='close-c2'",[]).unwrap();
    s.reject(json!({"op":"inspect","round_id":"c2"}));
    s.reject(settle("c2", "new"));
}

#[test]
fn idempotent_reservation_settlement_retry_and_correction() {
    let s = Store::new();
    s.open("r");
    let a = reserve("r", "logic", "e");
    let held = s.ok(a.clone());
    assert_eq!(s.ok(a.clone()), held);
    assert_eq!(s.ok(replay(&a, "alias"))["account"], held["account"]);
    let mut conflict = a;
    conflict["reservation_cents"] = json!(100);
    for id in ["reserve-e", "alias", "fake"] {
        s.reject(replay(&conflict, id));
    }
    let mut t = failure(finish(&held, "e"), "timeout");
    t["stop_reason"] = json!("queue_deadline");
    let mut invalid = t.clone();
    invalid["charge"] = json!({"status":"confirmed","evidence":"bad","cents":0});
    s.reject(invalid);
    s.ok(t);
    assert_eq!(
        s.inspect("r")["attempts"][0]["receipt"]["stop_reason"],
        "queue_deadline"
    );
    let account = &s.inspect("r")["account"];
    assert_eq!(account["cost"]["unknown"], json!(["e"]));
    assert_eq!(account["cost"]["remaining_cents"], 300);
    assert_eq!(account["tokens_against_cap"], 1500);
    assert_eq!(account["usage_unknown"], json!(["e"]));
    let mut retry = reserve("r", "logic", "retry");
    s.reject(retry.clone());
    retry["retry"] = json!({"previous":"e","approval":"approval-1"});
    s.ok(retry);
    let v = s.inspect("r");
    let mut estimate = finish(&v, "retry");
    estimate["charge"] = json!({"status":"estimated","evidence":"estimate-1","cents":60});
    let v = s.ok(estimate);
    assert_eq!(v["account"]["cost"]["estimated_cents"], 60);
    assert_eq!(v["account"]["cost"]["remaining_cents"], 100);
    s.reject(reserve("r", "resilience", "too-much"));
    s.ok(close("r"));
    for id in ["paid", "paid", "again"] {
        let x = s.ok(settle("e", id));
        let cost = &x["account"]["cost"];
        assert_eq!(cost["remaining_cents"], 150);
        assert_eq!(cost["confirmed_cents"], 150);
        assert_eq!(cost["estimated_cents"], 60);
        assert_eq!(cost["holds"], json!({"retry":200}));
        assert_eq!(cost["unknown"], json!([]));
        assert_eq!(x["result"]["cost"]["holds"]["e"], 200);
        assert_eq!(
            x["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "reconciled")
                .count(),
            1
        );
    }
    let mut changed = settle("e", "correction");
    changed["cents"] = json!(240);
    s.reject(changed.clone());
    changed["predecessor"] = json!("individual-bill");
    changed["evidence"] = json!("bill-2");
    let cost = &s.ok(changed)["account"]["cost"];
    assert_eq!(cost["overrun_cents"], 40);
    assert_eq!(cost["remaining_cents"], 60);
}

#[test]
fn batch_atomic_receipt_restart_and_reverse_collection() {
    let s = Store::new();
    s.policy(|p| {
        p["assignments"]["second"] = p["assignments"]["compare"].clone();
        p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare", "second"]);
    });
    s.open("r");
    let mut receipts = vec![];
    for aid in ["compare", "second"] {
        let mut a = reserve("r", aid, aid);
        a["batch"] = json!({"batch_id":"b","request_id":aid});
        let v = s.ok(a);
        let mut f = finish(&v, aid);
        f["usage"]["queue_ms"] = json!(100);
        f["findings"] = json!([finding("reported")]);
        receipts.push(f);
    }
    s.ok(receipts[0].clone());
    let partial = s.inspect("r");
    assert_eq!(partial["account"]["cost"]["holds"], json!({"second":200}));
    assert_eq!(partial["findings"][0]["judgment"], "pending");
    assert_eq!(partial["findings"][0]["credit"], "none");
    assert_eq!(partial["dispatch"], false);
    assert!(partial["attempts"][1]["receipt"].is_null());
    let mut old = receipts[1].clone();
    old["provider_result"] = receipts[0]["provider_result"].clone();
    s.reject(old);
    for (i, q) in receipts.iter().enumerate().rev() {
        s.ok(replay(q, &format!("fresh-{i}")));
    }
    let before = s.inspect("r");
    for q in receipts.iter().rev() {
        s.ok(q.clone());
    }
    let mut changed = replay(&receipts[0], "conflict");
    changed["charge"]["cents"] = json!(88);
    s.reject(changed);
    let after = s.inspect("r");
    for key in ["attempts", "findings", "account"] {
        assert_eq!(before[key], after[key]);
    }
    assert_eq!(after["account"]["cost"]["confirmed_cents"], 20);
    assert_eq!(after["findings"].as_array().unwrap().len(), 1);
    assert_eq!(after["findings"][0]["sources"].as_array().unwrap().len(), 2);
    let mut own = assess();
    own["verifier"] = json!("reviewer-compare");
    s.reject(own);
    let a = s.ok(assess());
    assert_eq!(a["findings"][0]["credit"], "shared");
    let result = &s.ok(close("r"))["result"];
    assert_eq!(result["coverage"], json!([0, 1]));
    assert_eq!(result["verdict"], "blocked");
    assert_eq!(result["attempts"], 2);
}

#[test]
fn rollback_at_each_statement() {
    let s = Store::new();
    s.open("r");
    let db = Connection::open(&s.db).unwrap();
    let a = reserve("r", "logic", "e");
    // Make the insertion at the named boundary fail inside SQLite. No test
    // hook in the application, and every reread starts another process.
    let reject_at = |kind: &str, q: &Value| {
        let before = s.inspect("r");
        db.execute_batch(&format!("CREATE UNIQUE INDEX interrupt ON events((1)) WHERE json_extract(event,'$.kind') IN ('opened','{kind}')")).unwrap();
        s.reject(q.clone());
        db.execute_batch("DROP INDEX interrupt").unwrap();
        assert_eq!(s.inspect("r"), before);
    };
    reject_at("attempted", &a);
    let mut f = finish(&s.ok(a), "e");
    f["findings"] = json!([finding("reported")]);
    for kind in ["finished", "finding", "source"] {
        reject_at(kind, &f);
    }
    s.ok(f);
    reject_at("closed", &close("r"));
    let pending = s.inspect("r");
    assert_eq!(pending["state"], "unverified");
    assert_eq!(pending["account"]["cost"]["confirmed_cents"], 10);
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "blocked");
}

#[path = "support/git.rs"]
mod test_git;
#[test]
fn competing_worktrees_one_account_and_repository_isolation() {
    let s = Store::new();
    s.policy(|p| p["limits"]["usd_cents"] = json!(300));
    s.open("r");
    let first = s.work.path().join("repo");
    let second = s.work.path().join("linked");
    fs::create_dir(&first).unwrap();
    test_git::git(&first, &["init", "--template=", "-b", "main"]);
    test_git::git(&first, &["commit", "--allow-empty", "-m", "fixture"]);
    test_git::git(
        &first,
        &["worktree", "add", "--detach", second.to_str().unwrap()],
    );
    let contend = |store: &Store| {
        let mut db = Connection::open(&store.db).unwrap();
        let lock = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let writers = [(&first, "logic"), (&second, "resilience")].map(|(dir, aid)| {
            store
                .cmd(reserve("r", aid, aid), dir)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        lock.commit().unwrap();
        let mut codes = writers.map(|writer| {
            let result = writer.wait_with_output().unwrap();
            if !result.status.success() {
                let error: Value = serde_json::from_slice(&result.stderr).unwrap();
                assert_eq!(error["error"], "change limit exceeded");
                assert_eq!(error["attempts"], 0);
            }
            result.status.code().unwrap()
        });
        codes.sort();
        codes
    };
    assert_eq!(contend(&s), [0, 2]);
    assert_eq!(s.inspect("r")["account"]["cost"]["remaining_cents"], 100);
    let ample = Store::new();
    ample.open("r");
    assert_eq!(contend(&ample), [0, 0]);
    let account = ample.inspect("r")["account"].clone();
    assert_eq!(account["requests"], 2);
    assert_eq!(account["cost"]["remaining_cents"], 100);
    s.ok(close("r"));
    s.policy(|p| p["limits"]["usd_cents"] = json!(999));
    let mut next = open("next", "three");
    next["brief"]["revision"] = json!("after-push");
    next["brief"]["trigger"] = json!("push");
    s.ok(next);
    s.reject(reserve("next", "logic", "fresh"));
    assert_eq!(s.inspect("next")["account"]["requests"], 1);
    let mut other = Store::setup("launch");
    other.init();
    let original = other.db.clone();
    other.db = s.db.clone();
    other.id = s.id.clone();
    other.reject(json!({"op":"inspect","round_id":"r"}));
    other.db = original;
    other.reject(open("docs", "documents"));
    let missing = s.db.with_extension("old");
    fs::rename(&s.db, &missing).unwrap();
    s.reject(open("more", "three"));
    assert!(!s.db.exists());
}

#[test]
fn carry_check_blocker_until_independent_evidence() {
    let s = Store::new();
    s.single();
    let mut bad = open("bad", "four");
    bad["brief"]["change_id"] = json!("retry-7");
    s.ok(bad);
    let fail = s.ok(close("bad"));
    let source = &fail["findings"][0]["sources"][0];
    assert_eq!(source["check"], "total-calls");
    assert!(source.get("execution").is_none());
    let v = s.open("r");
    assert_eq!(v["findings"][0]["severity"], "blocker");
    let a = s.ok(reserve("r", "logic", "e"));
    s.ok(finish(&a, "e"));
    let mut fix = follow("r", "verified_fix");
    fix["origin"] = json!("run-bad");
    fix["finding_id"] = v["findings"][0]["finding_id"].clone();
    fix["verifier"] = json!("writer");
    s.reject(fix.clone());
    fix["verifier"] = json!("other");
    s.ok(fix.clone());
    s.ok(replay(&fix, "replay-fix"));
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
    assert_eq!(s.inspect("bad")["result"]["verdict"], "blocked");
}

#[test]
fn paired_roles_dispute_retry_and_recurrence() {
    let s = Store::new();
    s.policy(|p| {
        p["assignments"]["resilience"]["role"] = json!("correctness");
    });
    s.open("r");
    for (e, aid, pos) in [
        ("e1", "logic", "reported"),
        ("e2", "logic", "disputed"),
        ("e3", "logic", "reported"),
    ] {
        let mut a = reserve("r", aid, e);
        // The original reviewer reports the same finding on the last retry.
        if e == "e3" {
            a["reviewer"] = json!("reviewer-e1");
        }
        if e != "e1" {
            a["retry"] =
                json!({"previous":if e=="e2"{"e1"}else{"e2"},"approval":format!("retry-{e}")});
        }
        let mut receipt = finish(&s.ok(a), e);
        receipt["findings"] = json!([finding(pos)]);
        s.ok(receipt);
    }
    let mut review = assess();
    review["verifier"] = json!("writer");
    s.reject(review);
    s.ok(assess());
    s.reject(replay(&follow("r", "verified_fix"), "early"));
    let mut correction = replay(&assess(), "correction");
    correction["evidence"] = json!("recheck");
    s.reject(correction.clone());
    correction["predecessor"] = json!("verification-1");
    s.ok(correction);
    let old = s.ok(close("r"));
    assert_eq!(old["result"]["coverage"], json!([1, 2]));
    assert_eq!(old["result"]["verdict"], "blocked");
    assert_eq!(old["result"]["attempts"], 3);
    assert_eq!(old["findings"][0]["credit"], "unique");
    assert_eq!(old["findings"][0]["sources"][1]["position"], "disputed");
    let mut push = open("push", "three");
    push["brief"]["trigger"] = json!("push");
    push["brief"]["revision"] = json!("rev2");
    s.ok(push);
    s.ok(follow("push", "verified_fix"));
    s.reject(follow("push", "recurrence"));
    assert_eq!(s.ok(close("push"))["result"]["blockers"], json!([]));
    let mut later = open("later", "three");
    later["brief"]["change_id"] = json!("later");
    s.ok(later);
    let observation = follow("later", "recurrence");
    s.ok(observation.clone());
    s.ok(replay(&observation, "delivered-twice"));
    let block = &s.ok(close("later"))["result"]["blockers"][0];
    assert_eq!(block["origin"], "run-r");
    assert!(block["location"].is_null());
    assert_eq!(
        s.inspect("r")["findings"][0]["recurrences"],
        json!(["later"])
    );
}

#[test]
fn reconstruct_measurements_without_catalog_and_do_not_reset_limits() {
    let s = Store::new();
    let mut q = open("r", "three");
    q["workload"] = json!({"area":"checkout","language":"rust","risk":"high","complexity":"small",
        "added_lines":2,"removed_lines":0,"inventory":"complete","context_tokens":100,"context_bytes":400,
        "product":"p","author_model":{"id":"a","revision":"v1","verification":"approved"},
        "skipped":["design"],"inapplicable":["sales"]});
    let v = s.ok(q);
    let initial = &v["opened"];
    let mut f = finish(&s.ok(reserve("r", "logic", "e1")), "e1");
    f["usage"]["local"] = json!({"weights":"v1","quantization":"q4","runtime":"r1","hardware_class":"cpu","compute_ms":3});
    s.ok(f);
    s.ok(close("r"));
    let path = s.work.path().join("catalog.json");
    let mut catalog = load(&path);
    catalog["version"] = json!("v2");
    catalog["profiles"]["deep"]["version"] = json!("p2");
    catalog["profiles"]["deep"]["settings"]["reasoning"] = json!("low");
    fs::write(&path, catalog.to_string()).unwrap();
    s.policy(|p| {
        p["catalog_version"] = json!("v2");
        p["version"] = json!("next");
    });
    let mut q = open("new", "three");
    q["brief"]["trigger"] = json!("suggestion");
    s.ok(q);
    let f = failure(
        finish(&s.ok(reserve("new", "logic", "e2")), "e2"),
        "cancelled",
    );
    s.ok(f);
    s.ok(close("new"));
    s.open("limit");
    s.reject(reserve("limit", "logic", "e3"));
    fs::remove_file(path).unwrap();
    let v = s.inspect("new");
    assert_ne!(initial["comparison_id"], v["opened"]["comparison_id"]);
    assert_eq!(v["account"]["deadline_ms"], initial["deadline_ms"]);
    assert_eq!(v["attempts"][0]["attempt"]["profile_version"], "p1");
    assert_eq!(v["attempts"][1]["attempt"]["profile_version"], "p2");
    assert_eq!(
        v["attempts"][0]["receipt"]["effective"]["reasoning"],
        "high"
    );
    assert_eq!(v["attempts"][1]["attempt"]["settings"]["reasoning"], "low");
    assert_eq!(v["attempts"][1]["receipt"]["usage"]["output"], "unknown");
    assert_eq!(v["attempts"][0]["receipt"]["usage"]["output"], 0);
    assert_eq!(
        v["attempts"][0]["receipt"]["usage"]["local"]["compute_ms"],
        3
    );
    assert_eq!(s.inspect("r")["opened"], *initial);
}

#[test]
fn document_privacy_and_role_recovery() {
    let mut s = Store::setup("launch");
    s.init();
    let mut q = open("docs", "documents");
    q["brief"]["artifacts"]["launch/offer.md"]["citation"] = json!(
        "Offer price $987654321012345 secret marketing copy https://private.test?token=credential"
    );
    s.ok(q);
    s.ok(close("docs"));
    let v = s.inspect("docs");
    assert_eq!(v["opened"]["measurements"]["change_type"], "documents");
    assert_eq!(v["account"]["cost"]["committed_cents"], 0);
    for (aid, role, artifact) in [
        ("terms", "business", "offer"),
        ("claims", "marketing", "campaign"),
        ("acceptance", "product", "requirement"),
    ] {
        let job = &v["opened"]["assignments"][aid];
        assert_eq!(job["role"], role);
        assert_eq!(job["artifacts"], json!([artifact]));
        assert!(job["instruction_version"].is_string());
        assert!(job.get("instructions").is_none());
    }
    let mut q = open("new", "documents");
    q["brief"]["change_id"] = json!("clean");
    s.ok(q);
    let mut f = finish(&s.ok(reserve("new", "terms", "econ")), "econ");
    for k in [
        "raw",
        "credential",
        "response",
        "prompt",
        "offer_price",
        "preview",
        "export",
    ] {
        let mut bad = f.clone();
        bad[k] = json!("confidential");
        s.reject(bad);
    }
    f["charge"]["cents"] = json!(37);
    assert_eq!(s.ok(f)["account"]["cost"]["confirmed_cents"], 37);
    let file = fs::read(&s.db).unwrap();
    let content = String::from_utf8_lossy(&file);
    for secret in [
        "987654321012345",
        "marketing copy",
        "private.test",
        "credential",
        "confidential",
        "launch/",
        "Reconcile offer limits",
        "terms-v3",
    ] {
        assert!(!content.contains(secret), "{secret}");
    }
}

#[test]
fn legacy_copy_upgrade_and_rollback_preserve_attempts() {
    let mut s = Store::setup("operator");
    let history = s.work.path().join("original.sqlite");
    let mut cmd = Command::new(&s.exe);
    cmd.env_clear()
        .arg(s.work.path())
        .arg("examples/briefs/four.json")
        .arg("--history")
        .arg(&history);
    let old = invoke(&mut cmd, 1);
    // Keep an exact schema 1 smoke file with only owner and events.
    Connection::open(&history)
        .unwrap()
        .execute_batch("DROP TABLE history_anchor; PRAGMA application_id=0")
        .unwrap();
    let original = fs::read(&history).unwrap();
    fs::copy(&history, &s.db).unwrap();
    s.init();
    let round = old["round_id"].as_str().unwrap();
    let migrated = s.inspect(round);
    assert_eq!(migrated["result"], old);
    s.reject(reserve(round, "logic", "blocked"));
    s.open("r");
    s.ok(reserve("r", "logic", "pending"));
    // A previous release can append another complete smoke group on rollback.
    let later = invoke(&mut cmd, 1);
    let db = Connection::open(&s.db).unwrap();
    db.execute("ATTACH DATABASE ? AS old", [history.to_str().unwrap()])
        .unwrap();
    db.execute(
        "INSERT INTO events SELECT id,event FROM old.events WHERE rowid>3 ORDER BY rowid",
        [],
    )
    .unwrap();
    assert_eq!(
        s.inspect(later["round_id"].as_str().unwrap())["result"],
        later
    );
    assert_eq!(s.inspect("r")["account"]["cost"]["holds"]["pending"], 200);
    assert_eq!(s.inspect(round), migrated);
    assert_eq!(
        db.query_one("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        1
    );
    let missing = s.work.path().join("missing.sqlite");
    fs::write(&missing, original).unwrap();
    Connection::open(&missing)
        .unwrap()
        .execute("DELETE FROM events WHERE rowid=3", [])
        .unwrap();
    s.db = missing;
    s.reject(json!({"op":"init"}));
}

#[test]
fn atomic_seal_and_late_receipt() {
    let s = Store::new();
    s.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]));
    s.open("r");
    let db = Connection::open(&s.db).unwrap();
    let before = s.inspect("r");
    // Simulate failure after the entire attempt has been inserted, just
    // before commit. The count constraint rejects advancing the seal.
    db.execute_batch("ALTER TABLE history_anchor ADD COLUMN guard INTEGER CHECK(entries<=2)")
        .unwrap();
    let a = reserve("r", "logic", "e");
    s.reject(a.clone());
    db.execute_batch("ALTER TABLE history_anchor DROP COLUMN guard")
        .unwrap();
    assert_eq!(s.inspect("r"), before);
    let v = s.ok(a);
    let mut batch = reserve("r", "compare", "batch");
    batch["batch"] = json!({"batch_id":"b","request_id":"one"});
    let mut f = finish(&s.ok(batch), "batch");
    s.ok(finish(&v, "e"));
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
    f["findings"] = json!([finding("reported")]);
    let v = s.ok(f.clone());
    assert_eq!(v["state"], "unverified");
    assert!(s.ok(replay(&f, "again"))["result"].is_null());
    assert_eq!(s.inspect("r")["findings"][0]["severity"], "blocker");
}

#[test]
fn broken_history_cannot_restore_an_allowance() {
    for sql in [
        "DELETE FROM events WHERE id='reserve-e'",
        "UPDATE events SET event=json_set(event,'$.data.reservation_cents',0) WHERE id='reserve-e'",
        "UPDATE events SET event='{' WHERE id='reserve-e'",
        "DELETE FROM history_anchor",
        "PRAGMA user_version=9",
        "INSERT INTO events SELECT 'other',json_set(event,'$.event_id','other') FROM events WHERE id='close-r'",
    ] {
        let s = Store::new();
        s.open("r");
        s.ok(reserve("r", "logic", "e"));
        s.ok(close("r"));
        let db = Connection::open(&s.db).unwrap();
        db.execute_batch(sql).unwrap();
        s.reject(json!({"op":"inspect","round_id":"r"}));
        s.reject(open("n", "three"));
        s.reject(settle("e", "paid"));
    }
}

#[test]
fn cap_and_unknown_approval_are_durable() {
    let s = Store::new();
    s.open("r");
    let v = s.ok(reserve("r", "logic", "e"));
    let mut f = finish(&v, "e");
    f["charge"]["cents"] = json!(200);
    s.ok(f);
    s.ok(reserve("r", "resilience", "expensive"));
    let mut batch = reserve("r", "compare", "batch");
    batch["batch"] = json!({"batch_id":"b","request_id":"one"});
    s.reject(batch.clone());
    let mut w = settle("expensive", "closed-by-owner");
    w["status"] = json!("written_off");
    w["cents"] = Value::Null;
    w["reason"] = json!("unavailable");
    s.reject(w.clone());
    w["actor"] = json!("owner");
    let cost = &s.ok(w)["account"]["cost"];
    assert_eq!(cost["unknown"], json!(["expensive"]));
    assert_eq!(cost["written_off_cents"], 200);
    assert_eq!(cost["remaining_cents"], 100);
    s.reject(batch);
}

#[test]
fn deadline_request_and_token_limits_and_configuration_pins() {
    for (field, limit) in [("tokens", 2000), ("requests", 2), ("deadline_seconds", 1)] {
        let s = Store::new();
        s.policy(|p| p["limits"][field] = json!(limit));
        s.open("r");
        s.ok(reserve("r", "logic", "e"));
        if field == "requests" {
            s.ok(reserve("r", "resilience", "second"));
        }
        if field == "deadline_seconds" {
            std::thread::sleep(std::time::Duration::from_millis(1050));
        }
        s.ok(close("r"));
        s.open("next");
        let mut a = reserve("next", "logic", "denied");
        a["reservation_cents"] = json!(1);
        s.reject(a);
    }
    let s = Store::new();
    s.open("r");
    s.policy(|p| p["version"] = json!("updated"));
    s.reject(open("r", "three"));
    s.reject(reserve("r", "logic", "e"));
    assert_eq!(s.inspect("r")["account"]["requests"], 0);
}

#[test]
fn advisory_and_unverified_impact_never_earn_credit() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    let mut advice = finding("reported");
    advice["severity"] = json!("advisory");
    advice["category"] = json!("preference");
    f["findings"] = json!([advice]);
    s.ok(f);
    s.reject(assess());
    let v = s.ok(close("r"));
    assert_eq!(v["result"]["verdict"], "clean");
    assert_eq!(v["result"]["advisories"][0]["credit"], "none");
    assert_eq!(v["result"]["advisories"][0]["judgment"], "pending");
}

#[test]
fn failures_never_supply_coverage_or_source_positions() {
    for kind in [
        "refused",
        "invalid",
        "truncated",
        "expired",
        "failed",
        "obsolete",
    ] {
        let s = Store::new();
        s.single();
        s.open("r");
        let v = s.ok(reserve("r", "logic", "e"));
        let f = failure(finish(&v, "e"), kind);
        let mut bad = f.clone();
        bad["findings"] = json!([finding("reported")]);
        s.reject(bad);
        s.ok(f);
        let v = s.ok(close("r"));
        assert_eq!(v["result"]["coverage"], json!([0, 1]));
        assert_eq!(v["result"]["gaps"]["logic"], kind);
        assert_eq!(v["result"]["cost"]["holds"]["e"], 200);
        assert_eq!(v["findings"], json!([]));
    }
}

#[test]
fn early_stop_and_sanitized_check_handoff() {
    let s = Store::new();
    s.single();
    s.policy(|p| {
        p["rules"]["src/client.py"]["op"] = json!("same_items");
        p["sources"]["call-limit-v1"] = json!(["one", "two"]);
    });
    let mut q = open("r", "three");
    q["brief"]["artifacts"]["src/client.py"] = json!(["one", "untrusted-credential"]);
    let path = s.work.path().join("items.json");
    fs::write(&path, q["brief"].to_string()).unwrap();
    let smoke = invoke(
        Command::new(&s.exe)
            .env_clear()
            .arg(s.work.path())
            .arg(path)
            .arg("--history")
            .arg(&s.db),
        1,
    );
    let stored = s.inspect(smoke["round_id"].as_str().unwrap());
    assert!(!stored.to_string().contains("untrusted-credential"));
    s.ok(q);
    let v = s.ok(close("r"));
    assert_eq!(v["result"]["verdict"], "blocked");
    for token in [
        "untrusted-credential",
        "src/client.py",
        "Check the proposed behavior",
    ] {
        assert!(!v.to_string().contains(token));
        assert!(!String::from_utf8_lossy(&fs::read(&s.db).unwrap()).contains(token));
    }
    s.policy(|p| p["clarification"] = json!(["counting"]));
    let mut q = open("next", "three");
    q["brief"]["artifacts"]["src/client.py"] = json!(["one", "two"]);
    s.ok(q);
    s.reject(reserve("next", "logic", "e"));
    let v = s.ok(close("next"));
    assert_eq!(v["result"]["verdict"], "clarification");
    assert_eq!(v["result"]["blockers"].as_array().unwrap().len(), 1);
    assert_eq!(v["result"]["checks"][0]["outcome"], "skipped");
}

fn confirmed_origin(s: &Store) {
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    s.ok(assess());
    s.ok(close("r"));
}

#[test]
fn conflicting_follow_up_keeps_both_observations_in_either_order() {
    for reversed in [false, true] {
        let s = Store::new();
        confirmed_origin(&s);
        let mut later = open("later", "three");
        later["brief"]["revision"] = json!("r2");
        s.ok(later);
        s.ok(finish(&s.ok(reserve("later", "logic", "e2")), "e2"));
        let mut present = follow("later", "still_present");
        present["verifier"] = json!("other");
        present["evidence"] = json!("still-present");
        present["event_id"] = json!("still");
        let mut observations = [present, follow("later", "verified_fix")];
        if reversed {
            observations.reverse();
        }
        for q in observations {
            s.ok(q);
        }
        s.ok(close("later"));
        let v = s.inspect("later");
        assert_eq!(v["result"]["verdict"], "blocked");
        let f = &v["result"]["blockers"][0];
        assert_eq!(f["follow_up"], "conflict");
        assert_eq!(
            f["conflict_evidence"],
            json!(["evidence-later", "still-present"])
        );
        assert_eq!(v["result"]["coverage"], json!([1, 1]));
        let mut distinct = open("distinct", "three");
        distinct["brief"]["change_id"] = json!("distinct");
        s.ok(distinct);
        s.reject(follow("distinct", "recurrence"));
    }
}

#[test]
fn returning_to_a_conflict_restores_its_proofs_even_from_an_unresolved_comparison() {
    for intervening in ["verified_fix", "still_present"] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(4));
        confirmed_origin(&s);
        let id = review_version(&s, "disputed", "version-b");
        s.ok(follow("disputed", "verified_fix"));
        let mut present = replay(&follow("disputed", "still_present"), "present-b");
        present["evidence"] = json!("proof-b");
        s.ok(present);
        s.ok(close("disputed"));
        review_version(&s, "other", "version-c");
        s.ok(follow("other", intervening));
        s.ok(close("other"));
        assert_eq!(review_version(&s, "return", "version-b"), id);
        cover_logic(&s, "return");
        s.ok(close("return"));
        let v = s.inspect("return");
        let f = &v["result"]["blockers"][0];
        assert_eq!(f["follow_up"], "conflict");
        assert_eq!(
            f["conflict_evidence"],
            json!(["evidence-disputed", "proof-b"])
        );
        assert_eq!(f["credit"], "none");
    }
}

#[test]
fn reserved_reviewers_cannot_assess_before_or_after_receipt() {
    for first in [true, false] {
        let s = Store::new();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "a")), "a");
        f["findings"] = json!([finding("reported")]);
        s.ok(f);
        let mut f = finish(&s.ok(reserve("r", "resilience", "b")), "b");
        f["findings"] = json!([finding("disputed")]);
        if first {
            s.ok(f.clone());
        }
        let mut q = assess();
        q["verifier"] = json!("reviewer-b");
        q["judgment"] = json!("rejected");
        let rejected = s.call(q, 2);
        assert!(rejected["error"].as_str().unwrap().contains("independent"));
        let mut self_credit = assess();
        self_credit["verifier"] = json!("reviewer-b");
        s.reject(self_credit);
        if !first {
            s.ok(f);
        }
        let v = s.ok(close("r"));
        assert_eq!(v["result"]["verdict"], "blocked");
        assert_eq!(v["findings"][0]["credit"], "none");
    }
}

#[test]
fn late_blocker_never_restores_a_historical_clean_after_a_later_fix() {
    let s = Store::new();
    s.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]));
    s.open("r");
    s.ok(finish(&s.ok(reserve("r", "logic", "e")), "e"));
    let mut batch = reserve("r", "compare", "batch");
    batch["batch"] = json!({"batch_id":"b","request_id":"one"});
    let mut f = finish(&s.ok(batch), "batch");
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    assert_eq!(s.inspect("r")["state"], "unverified");
    let mut later = open("next", "three");
    later["brief"]["revision"] = json!("r2");
    s.ok(later);
    let mut review = assess();
    review["round_id"] = json!("next");
    s.ok(review);
    s.ok(follow("next", "verified_fix"));
    s.ok(finish(&s.ok(reserve("next", "logic", "e2")), "e2"));
    assert_eq!(s.ok(close("next"))["result"]["verdict"], "clean");
    let original = s.inspect("r");
    assert_eq!(original["state"], "unverified");
    assert!(original["result"].is_null());
}

#[test]
fn explicitly_incomplete_inventory_stops_before_reserving() {
    for status in ["partial", "unknown"] {
        let s = Store::new();
        s.single();
        let mut q = open("r", "three");
        q["workload"] = json!({"inventory":status});
        s.ok(q);
        s.reject(reserve("r", "logic", "e"));
        s.ok(close("r"));
        let v = s.inspect("r");
        assert_eq!(v["result"]["inventory_gap"], status);
        assert_eq!(v["result"]["verdict"], "incomplete");
        assert_eq!(v["account"]["requests"], 0);
    }
}

#[test]
fn correction_supersedes_clean_even_after_later_fix() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut rejected = assess();
    rejected["judgment"] = json!("rejected");
    s.ok(rejected);
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
    let mut again = open("again", "three");
    again["brief"]["trigger"] = json!("suggestion");
    s.ok(again);
    let mut correction = replay(&assess(), "correction");
    correction["round_id"] = json!("again");
    correction["predecessor"] = json!("verification-1");
    correction["evidence"] = json!("new-proof");
    s.ok(correction);
    s.ok(close("again"));
    assert_eq!(s.inspect("r")["state"], "unverified");
    let mut fixed = open("fixed", "three");
    fixed["brief"]["revision"] = json!("rev2");
    s.ok(fixed);
    s.ok(follow("fixed", "verified_fix"));
    s.ok(close("fixed"));
    assert!(s.inspect("r")["result"].is_null());
}

#[test]
fn cross_run_sources_follow_the_explicit_origin() {
    let s = Store::new();
    confirmed_origin(&s);
    let mut next = open("next", "three");
    next["brief"]["revision"] = json!("rev2");
    s.ok(next);
    let mut f = finish(&s.ok(reserve("next", "logic", "e2")), "e2");
    let mut link = json!({"finding_id":"f","origin":"unknown","position":"disputed","severity":"blocker","evidence":"dispute"});
    f["findings"] = json!([link]);
    s.reject(f.clone());
    link["origin"] = json!("run-r");
    f["findings"] = json!([link]);
    s.ok(f);
    let mut retry = reserve("next", "logic", "e3");
    retry["retry"] = json!({"previous":"e2","approval":"approval-retry"});
    let mut f = finish(&s.ok(retry), "e3");
    let mut report = finding("reported");
    report["origin"] = json!("run-r");
    f["findings"] = json!([report]);
    s.ok(f.clone());
    s.ok(replay(&f, "repeat"));
    s.ok(close("next"));
    let v = s.inspect("next");
    assert_eq!(v["findings"].as_array().unwrap().len(), 1);
    let b = &v["result"]["blockers"][0];
    assert_eq!(b["origin"], "run-r");
    assert_eq!(b["consequence"], "fourth-call");
    assert!(b["location"].is_null());
    let sources = b["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[1]["position"], "disputed");
    assert_eq!(sources[1]["execution"], "e2");
    assert_eq!(sources[2]["position"], "reported");
    assert_eq!(sources[2]["execution"], "e3");
    assert_eq!(sources[1]["job"], sources[2]["job"]);
    let mut other = open("other", "three");
    other["brief"]["change_id"] = json!("distinct");
    s.ok(other);
    let mut f = finish(&s.ok(reserve("other", "logic", "e4")), "e4");
    f["findings"] = json!([link]);
    s.reject(f);
}

#[test]
fn source_and_verifier_evidence_must_differ_in_either_arrival_order() {
    for observe in [false, true] {
        for source_first in [true, false] {
            let s = Store::new();
            s.open("r");
            let mut first = finish(&s.ok(reserve("r", "logic", "first")), "first");
            first["findings"] = json!([finding("reported")]);
            s.ok(first);
            let (round, verification) = if observe {
                s.ok(close("r"));
                review_version(&s, "repair", "version-b");
                cover_logic(&s, "repair");
                ("repair", follow("repair", "verified_fix"))
            } else {
                let mut rejection = assess();
                rejection["judgment"] = json!("rejected");
                ("r", rejection)
            };
            let mut receipt = finish(&s.ok(reserve(round, "resilience", "late")), "late");
            receipt["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"disputed",
                "severity":"blocker","evidence":verification["evidence"]}]);
            let (accepted, collision) = if source_first {
                (receipt, verification)
            } else {
                (verification, receipt)
            };
            s.ok(accepted);
            let before = s.inspect(round);
            s.reject(collision);
            assert_eq!(s.inspect(round), before);
            s.ok(close(round));
            let v = s.inspect(round);
            if source_first {
                assert_eq!(v["result"]["coverage"], json!([2, 2]));
                assert_eq!(v["result"]["verdict"], "blocked");
            } else {
                assert_eq!(v["result"]["coverage"], json!([1, 2]));
                assert_eq!(v["result"]["verdict"], "incomplete");
                assert_eq!(v["account"]["cost"]["holds"]["late"], 200);
            }
        }
    }
}

#[test]
fn fix_needs_separate_evidence_and_current_inventory() {
    for status in ["complete", "partial"] {
        let s = Store::new();
        confirmed_origin(&s);
        let mut next = open("next", "three");
        next["brief"]["revision"] = json!("r2");
        next["workload"] = json!({"inventory":status});
        s.ok(next);
        let mut fix = follow("next", "verified_fix");
        if status == "complete" {
            fix["evidence"] = json!("verification-1");
        }
        s.reject(fix);
        assert_eq!(s.ok(close("next"))["result"]["verdict"], "blocked");
    }
}
#[test]
fn returning_to_a_defective_comparison_restores_its_blocker() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(3));
    confirmed_origin(&s);
    let mut next = open("next", "three");
    next["brief"]["revision"] = json!("rev2");
    s.ok(next);
    s.ok(follow("next", "verified_fix"));
    s.ok(close("next"));
    let v = s.open("back");
    assert_eq!(
        v["opened"]["comparison_id"],
        s.inspect("r")["opened"]["comparison_id"]
    );
    s.ok(finish(&s.ok(reserve("back", "logic", "back")), "back"));
    let v = s.ok(close("back"));
    assert_eq!(v["result"]["verdict"], "blocked");
    assert_eq!(v["result"]["blockers"][0]["origin"], "run-r");
}

#[test]
fn dissent_first_keeps_supporting_evidence_and_severity() {
    for reversed in [false, true] {
        let s = Store::new();
        s.open("r");
        let mut a = finish(&s.ok(reserve("r", "logic", "a")), "a");
        let mut b = finish(&s.ok(reserve("r", "resilience", "b")), "b");
        let mut dispute = finding("disputed");
        dispute["evidence"] = json!("dissent");
        dispute["consequence"] = json!("disputed-impact");
        dispute["severity"] = json!("advisory");
        a["findings"] = json!([finding("reported")]);
        b["findings"] = json!([dispute]);
        let mut receipts = [a, b];
        if reversed {
            receipts.reverse();
        }
        for f in receipts {
            s.ok(f);
        }
        s.ok(assess());
        s.ok(close("r"));
        let v = s.inspect("r");
        let f = &v["result"]["blockers"][0];
        assert_eq!(f["credit"], "unique");
        assert_eq!(f["severity"], "blocker");
        assert_eq!(f["evidence"], "analysis-1");
        assert_eq!(f["consequence"], "fourth-call");
        assert_eq!(f["sources"].as_array().unwrap().len(), 2);
        review_version(&s, "later", "still-bad");
        s.ok(follow("later", "still_present"));
        s.ok(close("later"));
        let later = s.inspect("later");
        let b = &later["result"]["blockers"][0];
        assert_eq!(b["evidence"], "evidence-later");
        assert_eq!(b["consequence"], "fourth-call");
    }
}

#[test]
fn restored_blocker_survives_silence_on_later_revisions() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(5));
    confirmed_origin(&s);
    for (r, revision) in [
        ("fixed", "b"),
        ("back", "rev-1"),
        ("other", "c"),
        ("again", "b"),
    ] {
        let mut next = open(r, "three");
        next["brief"]["revision"] = json!(revision);
        next["brief"]["trigger"] = json!("push");
        s.ok(next);
        if r == "fixed" {
            s.ok(follow(r, "verified_fix"));
        }
        s.ok(finish(&s.ok(reserve(r, "logic", r)), r));
        s.ok(close(r));
        let v = s.inspect(r);
        assert_eq!(
            v["result"]["verdict"],
            if r == "fixed" { "clean" } else { "blocked" }
        );
    }
}
#[test]
fn rejection_cannot_overrule_independent_follow_up() {
    for reversed in [false, true] {
        let s = Store::new();
        confirmed_origin(&s);
        let mut next = open("later", "three");
        next["brief"]["revision"] = json!("b");
        s.ok(next);
        let mut correction = replay(&assess(), "correction");
        correction["round_id"] = json!("later");
        correction["predecessor"] = json!("verification-1");
        correction["judgment"] = json!("rejected");
        correction["verifier"] = json!("second-verifier");
        correction["evidence"] = json!("reject-proof");
        let mut ops = [follow("later", "still_present"), correction];
        if reversed {
            ops.reverse();
        }
        for op in ops {
            s.ok(op);
        }
        s.ok(finish(&s.ok(reserve("later", "logic", "e2")), "e2"));
        s.ok(close("later"));
        let v = s.inspect("later");
        assert_eq!(v["result"]["verdict"], "blocked");
        let b = &v["result"]["blockers"][0];
        assert_eq!(b["follow_up"], "conflict");
        assert_eq!(
            b["conflict_evidence"],
            json!(["evidence-later", "reject-proof"])
        );
    }
}
#[test]
fn new_report_supplies_current_evidence_after_a_fix() {
    let s = Store::new();
    confirmed_origin(&s);
    let mut next = open("later", "three");
    next["brief"]["revision"] = json!("b");
    s.ok(next);
    s.ok(follow("later", "verified_fix"));
    let mut f = finish(&s.ok(reserve("later", "logic", "e2")), "e2");
    f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported","severity":"blocker","evidence":"new-support"}]);
    s.ok(f);
    s.ok(close("later"));
    let v = s.inspect("later");
    let b = &v["result"]["blockers"][0];
    assert_eq!(b["evidence"], "new-support");
    assert_ne!(b["follow_up"], "verified_fix");
    assert_eq!(b["credit"], "none");
    assert_eq!(b["unverified_executions"], json!(["e2"]));
}

#[test]
fn superseded_rejection_cannot_hide_a_restored_defect() {
    for correction_at_return in [true, false] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(4));
        s.single();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
        f["findings"] = json!([finding("reported")]);
        s.ok(f);
        let mut rejection = assess();
        rejection["judgment"] = json!("rejected");
        s.ok(rejection);
        assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
        let mut next = open("fixed", "three");
        next["brief"]["revision"] = json!("rev2");
        s.ok(next);
        s.ok(follow("fixed", "verified_fix"));
        let mut correction = replay(&assess(), "correction");
        correction["predecessor"] = json!("verification-1");
        correction["evidence"] = json!("new-proof");
        if !correction_at_return {
            correction["round_id"] = json!("fixed");
            s.ok(correction.clone());
        }
        s.ok(close("fixed"));
        s.open("again");
        if correction_at_return {
            correction["round_id"] = json!("again");
            s.ok(correction);
        }
        s.ok(finish(&s.ok(reserve("again", "logic", "again")), "again"));
        s.ok(close("again"));
        let v = s.inspect("again");
        assert_eq!(v["result"]["verdict"], "blocked");
        assert_eq!(v["result"]["coverage"], json!([1, 1]));
        assert_eq!(v["result"]["blockers"][0]["judgment"], "confirmed");
        assert!(s.inspect("r")["result"].is_null());
    }
}

#[test]
fn no_historical_close_can_reuse_a_superseded_dismissal() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(4));
    s.single();
    s.open("a");
    let mut f = finish(&s.ok(reserve("a", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut rejection = assess();
    rejection["origin"] = json!("run-a");
    rejection["round_id"] = json!("a");
    rejection["judgment"] = json!("rejected");
    s.ok(rejection);
    assert_eq!(s.ok(close("a"))["result"]["verdict"], "clean");
    for id in ["b", "b2", "c"] {
        let mut next = open(id, "three");
        next["brief"]["revision"] = json!(id);
        s.ok(next);
        s.ok(finish(&s.ok(reserve(id, "logic", id)), id));
        if id == "c" {
            let mut correction = replay(&assess(), "correction");
            correction["origin"] = json!("run-a");
            correction["predecessor"] = json!("verification-1");
            correction["evidence"] = json!("new-proof");
            correction["round_id"] = json!("c");
            s.ok(correction);
            assert!(s.inspect("b")["result"].is_null());
            let mut fix = follow("c", "verified_fix");
            fix["origin"] = json!("run-a");
            s.ok(fix);
        }
        assert_eq!(s.ok(close(id))["result"]["verdict"], "clean");
    }
    for id in ["a", "b", "b2"] {
        let v = s.inspect(id);
        assert_eq!(v["state"], "unverified", "{id}");
        assert!(v["result"].is_null());
    }
    assert_eq!(s.inspect("c")["result"]["verdict"], "clean");
}

#[test]
fn prior_author_cannot_review_same_change_under_a_new_run() {
    let s = Store::new();
    s.single();
    s.open("r");
    s.ok(close("r"));
    let mut next = open("next", "three");
    next["author"] = json!("second");
    s.ok(next);
    let mut a = reserve("next", "logic", "former");
    a["reviewer"] = json!("writer");
    s.reject(a);
    assert_eq!(s.inspect("next")["account"]["requests"], 0);
}

#[test]
fn settlement_and_corresponding_receipt_commute() {
    for first in [false, true] {
        let s = Store::new();
        s.single();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
        f["findings"] = json!([finding("reported")]);
        let mut bill = settle("e", "paid");
        bill["cents"] = json!(10);
        bill["evidence"] = json!("bill-e");
        if first {
            s.ok(bill.clone());
            let mut wrong = f.clone();
            wrong["charge"]["cents"] = json!(12);
            s.reject(wrong);
            s.ok(f.clone());
        } else {
            s.ok(f.clone());
            let mut wrong = bill.clone();
            wrong["cents"] = json!(12);
            s.reject(wrong);
            s.ok(bill.clone());
        }
        s.ok(replay(&f, "repeat-f"));
        s.ok(replay(&bill, "repeat-bill"));
        s.ok(close("r"));
        let v = s.inspect("r");
        assert_eq!(v["account"]["cost"]["confirmed_cents"], 10);
        assert_eq!(v["account"]["cost"]["remaining_cents"], 490);
        assert_eq!(v["result"]["verdict"], "blocked");
        assert_eq!(v["result"]["coverage"], json!([1, 1]));
        assert_eq!(v["findings"][0]["sources"].as_array().unwrap().len(), 1);
    }
}
#[test]
fn delayed_source_invalidates_all_affected_intermediate_closes() {
    let s = Store::new();
    s.policy(|p| {
        p["limits"]["rounds"] = json!(4);
        p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]);
    });
    let mut delayed = Value::Null;
    for id in ["r", "b", "b2", "c"] {
        let mut next = open(id, "three");
        next["brief"]["revision"] = json!(id);
        s.ok(next);
        s.ok(finish(&s.ok(reserve(id, "logic", id)), id));
        if id == "r" {
            let mut batch = reserve("r", "compare", "batch");
            batch["batch"] = json!({"batch_id":"b","request_id":"one"});
            delayed = finish(&s.ok(batch), "batch");
            delayed["findings"] = json!([finding("reported")]);
        }
        if id == "c" {
            s.ok(delayed.clone());
            assert!(s.inspect("b")["result"].is_null());
            let mut q = assess();
            q["round_id"] = json!("c");
            s.ok(q);
            s.ok(follow("c", "verified_fix"));
        }
        assert_eq!(s.ok(close(id))["result"]["verdict"], "clean");
    }
    for id in ["r", "b", "b2"] {
        assert_eq!(s.inspect(id)["state"], "unverified", "{id}");
    }
    assert_eq!(s.inspect("c")["result"]["verdict"], "clean");
}

#[test]
fn changed_check_on_same_scope_opens_a_new_finding_in_the_same_run() {
    let s = Store::new();
    s.ok(open("r", "four"));
    s.ok(close("r"));
    s.policy(|p| {
        p["version"] = json!("a-3");
        p["rules"]["src/client.py"]["source"] = json!("call-limit-v2");
        p["sources"]["call-limit-v2"] = json!(2);
    });
    let mut again = open("again", "four");
    again["run_id"] = json!("run-r");
    s.ok(again);
    s.ok(close("again"));
    let v = s.inspect("again");
    assert_eq!(v["result"]["verdict"], "blocked");
    assert_eq!(v["opened"]["jobs"], json!({}));
    let b = v["result"]["blockers"].as_array().unwrap();
    assert_eq!(b.len(), 2);
    assert_ne!(b[0]["finding_id"], b[1]["finding_id"]);
    assert_eq!(b[1]["rule"], "call-limit-v2");
}
#[test]
fn late_batch_blocker_and_matching_advance_payment_survive_replay() {
    let s = Store::new();
    s.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]));
    s.open("r");
    s.ok(finish(&s.ok(reserve("r", "logic", "sync")), "sync"));
    let mut batch = reserve("r", "compare", "e");
    batch["batch"] = json!({"batch_id":"b","request_id":"one"});
    let mut f = finish(&s.ok(batch), "e");
    f["findings"] = json!([finding("reported")]);
    let mut bill = settle("e", "paid");
    bill["cents"] = json!(10);
    bill["evidence"] = json!("bill-e");
    s.ok(bill);
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
    for id in ["late", "reverse"] {
        s.ok(replay(&f, id));
    }
    let v = s.inspect("r");
    assert_eq!(v["state"], "unverified");
    assert_eq!(v["account"]["cost"]["confirmed_cents"], 20);
    assert_eq!(v["findings"][0]["sources"].as_array().unwrap().len(), 1);
}

#[test]
fn recurrence_requires_a_change_first_seen_after_the_fix() {
    let s = Store::new();
    let mut old = open("old", "three");
    old["brief"]["change_id"] = json!("predates");
    s.ok(old);
    confirmed_origin(&s);
    let mut next = open("fixed", "three");
    next["brief"]["revision"] = json!("rev2");
    s.ok(next);
    s.ok(follow("fixed", "verified_fix"));
    s.ok(close("fixed"));
    s.reject(follow("old", "recurrence"));
    s.ok(close("old"));
    let mut again = open("again", "three");
    again["brief"]["change_id"] = json!("predates");
    s.ok(again);
    s.reject(follow("again", "regression"));
    assert_eq!(s.inspect("r")["findings"][0]["recurrences"], json!([]));
}

#[test]
fn a_contradicted_fix_suspends_dependent_recurrence_credit() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(4));
    confirmed_origin(&s);
    let mut next = open("fixed", "three");
    next["brief"]["revision"] = json!("b");
    s.ok(next);
    s.ok(follow("fixed", "verified_fix"));
    s.ok(close("fixed"));
    let mut later = open("later", "three");
    later["brief"]["change_id"] = json!("new-change");
    s.ok(later);
    s.ok(follow("later", "recurrence"));
    s.ok(close("later"));
    assert_eq!(
        s.inspect("r")["findings"][0]["recurrences"],
        json!(["new-change"])
    );
    let mut challenge = open("disputed", "three");
    challenge["brief"]["revision"] = json!("b");
    s.ok(challenge);
    s.ok(follow("disputed", "still_present"));
    s.ok(close("disputed"));
    let origin = s.inspect("r");
    assert_eq!(origin["findings"][0]["follow_up"], "conflict");
    assert_eq!(origin["findings"][0]["recurrences"], json!([]));
    let mut fresh = open("fresh", "three");
    fresh["brief"]["revision"] = json!("c");
    s.ok(fresh);
    s.ok(follow("fresh", "verified_fix"));
    s.ok(close("fresh"));
    let v = s.inspect("later");
    let f = &v["findings"][0];
    assert_eq!(f["credit"], "none");
    assert_eq!(f["judgment"], "pending");
    assert_eq!(f["follow_up"], "pending");
    assert_eq!(f["status"], "open");
    assert_eq!(f["recurrences"], json!([]));
    assert_eq!(f["pending_recurrences"], json!(["new-change"]));
}

#[test]
fn incompatible_event_collation_cannot_replace_a_receipt_at_close() {
    let s = Store::setup("operator");
    let db = Connection::open(&s.db).unwrap();
    db.execute_batch("CREATE TABLE owner(repository TEXT PRIMARY KEY);
        INSERT INTO owner VALUES ('client-a');
        CREATE TABLE events(id TEXT COLLATE NOCASE PRIMARY KEY ON CONFLICT REPLACE,event TEXT NOT NULL);
        PRAGMA user_version=1;").unwrap();
    s.reject(json!({"op":"init"}));
    assert_eq!(
        db.query_one("SELECT COUNT(*) FROM events", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[test]
fn a_secondary_replace_constraint_cannot_remove_a_receipt() {
    let mut s = Store::setup("operator");
    let db = Connection::open(&s.db).unwrap();
    db.execute_batch("CREATE TABLE owner(repository TEXT PRIMARY KEY);
        INSERT INTO owner VALUES ('client-a');
        CREATE TABLE events(id TEXT PRIMARY KEY, event TEXT NOT NULL, UNIQUE(id COLLATE NOCASE) ON CONFLICT REPLACE);
        PRAGMA user_version=1;").unwrap();
    s.init();
    s.single();
    s.open("r");
    s.ok(finish(&s.ok(reserve("r", "logic", "e")), "e"));
    let before = s.inspect("r");
    s.reject(replay(&close("r"), "FINISH-E"));
    assert_eq!(s.inspect("r"), before);
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
}

#[test]
fn historical_handoffs_require_their_own_still_valid_resolution() {
    for (challenged, own_proof) in [(false, false), (true, false), (true, true)] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(6));
        confirmed_origin(&s);
        for (r, revision) in [
            ("fix", "b"),
            ("inherited", "c"),
            ("middle", "c2"),
            ("challenge", if challenged { "b" } else { "different" }),
            ("new-fix", "d"),
        ] {
            let mut next = open(r, "three");
            next["brief"]["revision"] = json!(revision);
            s.ok(next);
            if r == "fix" || r == "new-fix" || (own_proof && r == "middle") {
                s.ok(follow(r, "verified_fix"));
            }
            if r == "challenge" {
                s.ok(follow(r, "still_present"));
            }
            s.ok(finish(&s.ok(reserve(r, "logic", r)), r));
            let closed = s.ok(close(r));
            assert_eq!(
                closed["result"]["verdict"],
                if r == "challenge" { "blocked" } else { "clean" }
            );
        }
        for r in ["fix", "inherited", "middle"] {
            let v = s.inspect(r);
            let invalid = challenged && !(own_proof && r == "middle");
            assert_eq!(v["result"].is_null(), invalid, "{r}");
            assert_eq!(v["state"], if invalid { "unverified" } else { "closed" });
        }
        assert_eq!(s.inspect("new-fix")["result"]["verdict"], "clean");
    }
}

#[test]
fn historical_replay_respects_the_scope_and_timing_of_a_dismissed_challenge() {
    for kind in ["outstanding", "independent", "new"] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(5));
        confirmed_origin(&s);
        s.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]));
        let fixed = review_version(&s, "fix", "revised");
        s.ok(follow("fix", "verified_fix"));
        cover_logic(&s, "fix");
        let reserve_on = if kind == "outstanding" {
            "fix"
        } else {
            "repair"
        };
        let challenge = || {
            let mut q = reserve(reserve_on, "compare", "late");
            q["batch"] = json!({"batch_id":"batch","request_id":"one"});
            let mut receipt = finish(&s.ok(q), "late");
            receipt["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported",
                "severity":"blocker","evidence":"challenge-proof"}]);
            receipt
        };
        let delayed = (kind == "outstanding").then(challenge);
        assert_eq!(s.ok(close("fix"))["result"]["verdict"], "clean");
        review_version(&s, "inherited", "version-c");
        cover_logic(&s, "inherited");
        let original = s.ok(close("inherited"));
        assert_eq!(original["result"]["verdict"], "clean");
        assert_eq!(review_version(&s, "repair", "revised"), fixed);
        s.ok(delayed.unwrap_or_else(challenge));
        assert_eq!(s.inspect("inherited")["state"], "unverified");
        dismiss_on_repair(&s, json!("verification-1"));
        if kind == "independent" {
            s.ok(follow("repair", "still_present"));
        }
        cover_logic(&s, "repair");
        s.ok(close("repair"));
        // Resolve any current objection so only the historical proof matters.
        review_version(&s, "last", "version-d");
        s.ok(follow("last", "verified_fix"));
        cover_logic(&s, "last");
        assert_eq!(s.ok(close("last"))["result"]["verdict"], "clean");
        let v = s.inspect("inherited");
        assert_eq!(v["findings"][0]["sources"].as_array().unwrap().len(), 2);
        if kind == "new" {
            assert_eq!(v["state"], "closed");
            assert_eq!(v["result"], original["result"]);
        } else {
            assert_eq!(v["state"], "unverified");
            assert!(v["result"].is_null());
        }
    }
}

#[test]
fn historical_replay_removes_a_retracted_rejection_before_replaying_fixes() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(5));
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut rejected = assess();
    rejected["judgment"] = json!("rejected");
    s.ok(rejected);
    s.ok(close("r"));
    for (r, revision) in [
        ("fix", "b"),
        ("return", "rev-1"),
        ("silent", "x"),
        ("correction", "c"),
    ] {
        let mut next = open(r, "three");
        next["brief"]["revision"] = json!(revision);
        s.ok(next);
        if r == "correction" {
            let mut q = replay(&assess(), "confirm");
            q["round_id"] = json!(r);
            q["predecessor"] = json!("verification-1");
            q["evidence"] = json!("correction-proof");
            s.ok(q);
            assert!(s.inspect("return")["result"].is_null());
        }
        if r == "fix" || r == "correction" {
            s.ok(follow(r, "verified_fix"));
        }
        s.ok(finish(&s.ok(reserve(r, "logic", r)), r));
        assert_eq!(s.ok(close(r))["result"]["verdict"], "clean");
    }
    for id in ["r", "return", "silent"] {
        assert_eq!(s.inspect(id)["state"], "unverified", "{id}");
    }
    for id in ["fix", "correction"] {
        assert_eq!(s.inspect(id)["result"]["verdict"], "clean", "{id}");
    }
}

fn omission(round: &str) -> Value {
    let mut q = assess();
    q["round_id"] = json!(round);
    q["judgment"] = json!("omission");
    q["omission"] = json!({"round_id":"r","executions":["e"],"rule":"total-calls",
        "location":"loc1","mechanism":"excess-retry","consequence":"fourth-call"});
    q
}

#[test]
fn independent_omission_needs_a_real_missed_assessment() {
    let s = Store::new();
    s.single();
    s.open("r");
    let held = s.ok(reserve("r", "logic", "e"));
    s.reject(omission("r"));
    s.ok(finish(&held, "e"));
    let mut forged = omission("r");
    forged["verifier"] = json!("reviewer-e");
    s.reject(forged);
    let mut wrong = omission("r");
    wrong["omission"]["executions"] = json!(["absent"]);
    s.reject(wrong);
    let mut extra = omission("r");
    extra["omission"]["text"] = json!("private copy");
    s.reject(extra);
    let v = s.ok(omission("r"));
    assert_eq!(v["findings"][0]["judgment"], "omission");
    let again = s.ok(replay(&omission("r"), "replayed-omission"));
    assert_eq!(again["findings"], v["findings"]);
    let saved = s.ok(close("r"));
    assert_eq!(saved["result"]["coverage"], json!([1, 1]));
    assert_eq!(saved["result"]["verdict"], "blocked");
    let b = &saved["result"]["blockers"][0];
    assert_eq!(b["omitted_round"], "r");
    assert_eq!(b["credit"], "none");
    assert_eq!(b["sources"], json!([]));
    assert_eq!(saved["account"]["requests"], 1);
    assert_eq!(s.inspect("r"), saved);
}

#[test]
fn late_verified_omission_preserves_empty_receipt_and_suspends_clean() {
    let s = Store::new();
    s.single();
    s.open("r");
    s.ok(finish(&s.ok(reserve("r", "logic", "e")), "e"));
    let original = s.ok(close("r"));
    assert_eq!(original["result"]["verdict"], "clean");
    let mut later = open("later", "three");
    later["brief"]["revision"] = json!("new");
    s.ok(later);
    let mut q = omission("later");
    q["attribution"] =
        json!({"category":"incident","reference":"incident1","approval":"approval1"});
    s.ok(q);
    let before_fix = s.inspect("r");
    assert_eq!(before_fix["state"], "unverified");
    assert_eq!(before_fix["attempts"], original["attempts"]);
    s.ok(follow("later", "verified_fix"));
    s.ok(finish(&s.ok(reserve("later", "logic", "e2")), "e2"));
    assert_eq!(s.ok(close("later"))["result"]["verdict"], "clean");
    let v = s.inspect("later");
    let decision = &v["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "assessed")
        .unwrap()["data"];
    assert_eq!(decision["omission"]["executions"], json!(["e"]));
    assert_eq!(decision["attribution"]["category"], "incident");
    assert_eq!(s.inspect("r")["state"], "unverified");
}

#[test]
fn a_late_omission_preserves_only_intermediate_handoffs_with_their_own_proof() {
    for (verified, outstanding) in [(false, false), (true, false), (true, true)] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(4));
        s.single();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "first")), "first");
        f["findings"] = json!([finding(if verified { "reported" } else { "disputed" })]);
        s.ok(f);
        let mut retry = reserve("r", "logic", "missed");
        retry["retry"] = json!({"previous":"first","approval":"approval-1"});
        let missed = finish(&s.ok(retry), "missed");
        if !outstanding {
            s.ok(missed.clone());
        }
        if verified {
            s.ok(assess());
        }
        let a = s.ok(close("r"));
        assert_eq!(
            a["result"]["verdict"],
            if verified { "blocked" } else { "clean" }
        );

        review_version(&s, "fix", "version-b");
        if verified {
            s.ok(follow("fix", "verified_fix"));
        }
        cover_logic(&s, "fix");
        let saved = s.ok(close("fix"));
        assert_eq!(saved["result"]["verdict"], "clean");

        review_version(&s, "discovery", "version-c");
        if outstanding {
            s.ok(missed);
        }
        let mut decision = replay(&omission("discovery"), "late-miss");
        decision["omission"] = json!({"round_id":"r","executions":["missed"]});
        decision["evidence"] = json!("miss-on-a");
        if verified {
            decision["predecessor"] = json!("verification-1");
        }
        s.ok(decision);
        assert_eq!(s.inspect("fix")["state"], "unverified");
        s.ok(follow("discovery", "verified_fix"));
        cover_logic(&s, "discovery");
        assert_eq!(s.ok(close("discovery"))["result"]["verdict"], "clean");
        let b = s.inspect("fix");
        if verified && !outstanding {
            assert_eq!(b["state"], "closed");
            assert_eq!(b["result"], saved["result"]);
        } else {
            assert_eq!(b["state"], "unverified");
            assert!(b["result"].is_null());
        }
        if verified {
            assert_eq!(s.inspect("r")["result"], a["result"]);
        } else {
            assert_eq!(s.inspect("r")["state"], "unverified");
        }
    }
}

#[test]
fn a_report_is_not_an_omission_by_the_reporting_execution() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut q = assess();
    q["judgment"] = json!("omission");
    s.reject(q.clone());
    q["omission"] = json!({"round_id":"r","executions":["e"]});
    s.reject(q);
    assert_eq!(s.inspect("r")["findings"][0]["judgment"], "pending");
}

#[test]
fn unmeasured_effort_does_not_prevent_verification_or_turn_into_zero() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut q = assess();
    q["verification_minutes"] = json!("unknown");
    q["triage_minutes"] = json!("unsupported");
    s.ok(q);
    s.ok(close("r"));
    let v = s.inspect("r");
    let d = &v["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "assessed")
        .unwrap()["data"];
    assert_eq!(d["verification_minutes"], "unknown");
    assert_eq!(d["triage_minutes"], "unsupported");
    let mut next = open("next", "three");
    next["brief"]["revision"] = json!("new");
    s.ok(next);
    let mut fix = follow("next", "verified_fix");
    fix["verification_minutes"] = json!("unknown");
    fix["window_days"] = json!(0);
    s.ok(fix);
    let next = s.inspect("next");
    let d = &next["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "observed")
        .unwrap()["data"];
    assert_eq!(d["verification_minutes"], "unknown");
    assert_eq!(d["window_days"], 0);
}

#[test]
fn report_and_missed_assessment_retain_distinct_provenance() {
    let s = Store::new();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "reported")), "reported");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    s.ok(finish(
        &s.ok(reserve("r", "resilience", "missed")),
        "missed",
    ));
    let mut q = omission("r");
    q["omission"] = json!({"round_id":"r","executions":["missed"]});
    let v = s.ok(q);
    assert_eq!(v["findings"][0]["judgment"], "omission");
    let mut confirm = replay(&assess(), "separate");
    confirm["predecessor"] = json!("verification-1");
    confirm["evidence"] = json!("reviewer-confirmation");
    s.ok(confirm);
    let v = s.ok(close("r"));
    let b = &v["result"]["blockers"][0];
    assert_eq!(b["credit"], "unique");
    assert_eq!(b["sources"].as_array().unwrap().len(), 1);
    assert_eq!(b["sources"][0]["execution"], "reported");
    assert_eq!(v["result"]["coverage"], json!([2, 2]));
}

#[test]
fn interrupted_omission_cannot_leave_a_partial_decision() {
    let s = Store::new();
    s.single();
    s.open("r");
    s.ok(finish(&s.ok(reserve("r", "logic", "e")), "e"));
    let before = s.inspect("r");
    let db = Connection::open(&s.db).unwrap();
    db.execute_batch("CREATE UNIQUE INDEX interrupt ON events((1)) WHERE json_extract(event,'$.kind') IN ('opened','finding')").unwrap();
    s.reject(omission("r"));
    db.execute_batch("DROP INDEX interrupt").unwrap();
    assert_eq!(s.inspect("r"), before);
    s.ok(omission("r"));
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "blocked");
}

#[test]
fn same_confirmation_cannot_change_actor_in_either_delivery_order() {
    for billing_first in [true, false] {
        let s = Store::new();
        s.single();
        s.open("r");
        let f = finish(&s.ok(reserve("r", "logic", "e")), "e");
        let mut bill = settle("e", "billing");
        bill["cents"] = json!(10);
        bill["evidence"] = json!("bill-e");
        if billing_first {
            s.ok(bill.clone());
            s.ok(f);
        } else {
            s.ok(f);
            s.ok(bill.clone());
        }
        let repeated = s.ok(replay(&bill, "same-bill"));
        let mut different = replay(&bill, "conflict");
        different["actor"] = json!("different");
        s.reject(different.clone());
        assert_eq!(s.inspect("r"), repeated);
        let mut correction = settle("e", "adjust");
        correction["predecessor"] = json!("bill-e");
        s.ok(correction);
        s.reject(different);
        let v = s.ok(replay(&bill, "same-after-correction"));
        assert_eq!(v["account"]["cost"]["confirmed_cents"], 150);
        assert_eq!(v["account"]["cost"]["remaining_cents"], 350);
    }
}

#[test]
fn reviewer_credit_is_independent_of_job_and_retry_boundaries() {
    for retry in [false, true] {
        for same_reviewer in [true, false] {
            let s = Store::new();
            s.single();
            let start = s.open("r");
            let mut first = reserve("r", "logic", "e");
            first["reviewer"] = json!("alice");
            let mut f = finish(&s.ok(first), "e");
            f["findings"] = json!([finding("reported")]);
            s.ok(f);
            assert_eq!(s.ok(assess())["findings"][0]["credit"], "unique");
            let r = if retry { "r" } else { "next" };
            let mut second = reserve(r, "logic", "e2");
            if retry {
                second["retry"] = json!({"previous":"e","approval":"approval-1"});
            } else {
                s.ok(close("r"));
                assert_eq!(
                    start["opened"]["comparison_id"],
                    s.open(r)["opened"]["comparison_id"]
                );
            }
            second["reviewer"] = json!(if same_reviewer { "alice" } else { "bob" });
            let mut next = finish(&s.ok(second), "e2");
            next["findings"] = json!([finding("reported")]);
            next["findings"][0]["origin"] = json!("run-r");
            next["findings"][0]["evidence"] = json!("analysis-2");
            let v = s.ok(next);
            assert_eq!(v["findings"][0]["credit"], "none");
            let mut confirm = replay(&assess(), "recheck");
            confirm["round_id"] = json!(r);
            confirm["predecessor"] = json!("verification-1");
            confirm["evidence"] = json!("verified-both");
            s.ok(confirm);
            s.ok(close(r));
            let v = s.inspect(r);
            let f = &v["findings"][0];
            assert_eq!(f["credit"], if same_reviewer { "unique" } else { "shared" });
            assert_eq!(f["sources"].as_array().unwrap().len(), 2);
            assert_eq!(v["account"]["requests"], 2);
        }
    }
}

#[test]
fn contract_one_finding_events_preserve_the_initial_severity() {
    for source in ["check", "reported", "disputed", "omission"] {
        let s = Store::new();
        if source == "check" {
            s.ok(open("r", "four"));
        } else {
            s.open("r");
            let mut receipt = finish(&s.ok(reserve("r", "logic", "e")), "e");
            if source != "omission" {
                let mut claim = finding(source);
                if source == "disputed" {
                    claim["severity"] = json!("advisory");
                }
                receipt["findings"] = json!([claim]);
            }
            s.ok(receipt);
            if source == "omission" {
                s.ok(omission("r"));
            } else if source == "disputed" {
                let mut second = finish(&s.ok(reserve("r", "resilience", "e2")), "e2");
                second["findings"] = json!([finding("reported")]);
                s.ok(second);
            }
        }
        s.ok(close("r"));
        let v = s.inspect("r");
        let records = v["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "finding")
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 1);
        let f = &records[0]["data"];
        for field in ["origin", "finding_id", "rule", "location", "mechanism"] {
            assert!(f[field].is_string(), "{source} missing {field}");
        }
        assert_eq!(
            f["severity"],
            if source == "disputed" {
                "advisory"
            } else {
                "blocker"
            },
            "{source}"
        );
        assert_eq!(v["result"]["blockers"][0]["severity"], "blocker");
    }
}

#[test]
fn rejected_report_against_a_fix_stays_rejected_on_reopen() {
    for fix_first in [true, false] {
        for independent_challenge in [false, true] {
            let s = Store::new();
            s.policy(|p| p["limits"]["rounds"] = json!(3));
            confirmed_origin(&s);
            let mut next = open("b", "three");
            next["brief"]["revision"] = json!("rev2");
            let comparison = s.ok(next)["opened"]["comparison_id"].clone();
            if fix_first {
                s.ok(follow("b", "verified_fix"));
            }
            let mut f = finish(&s.ok(reserve("b", "logic", "e2")), "e2");
            f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported","severity":"blocker","evidence":"new-support"}]);
            s.ok(f);
            if independent_challenge {
                let mut challenge = replay(&follow("b", "still_present"), "challenge");
                challenge["evidence"] = json!("counter-proof");
                challenge["verifier"] = json!("other");
                s.ok(challenge);
            }
            let mut q = replay(&assess(), "rebuttal");
            q["round_id"] = json!("b");
            q["judgment"] = json!("rejected");
            q["predecessor"] = json!("verification-1");
            q["verifier"] = json!("second-verifier");
            q["evidence"] = json!("rebuttal-proof");
            s.ok(q);
            if !fix_first {
                s.ok(follow("b", "verified_fix"));
            }
            let verdict = if independent_challenge {
                "blocked"
            } else {
                "clean"
            };
            assert_eq!(s.ok(close("b"))["result"]["verdict"], verdict);
            let mut again = open("again", "three");
            again["brief"]["revision"] = json!("rev2");
            again["brief"]["trigger"] = json!("suggestion");
            assert_eq!(s.ok(again)["opened"]["comparison_id"], comparison);
            s.ok(finish(&s.ok(reserve("again", "logic", "e3")), "e3"));
            s.ok(close("again"));
            for round in ["again", "b"] {
                let v = s.inspect(round);
                assert_eq!(
                    v["result"]["verdict"], verdict,
                    "{round} fix first {fix_first}"
                );
                assert_eq!(v["result"]["coverage"], json!([1, 1]));
                assert_eq!(v["findings"][0]["sources"].as_array().unwrap().len(), 2);
                if independent_challenge {
                    assert_eq!(v["findings"][0]["follow_up"], "conflict");
                }
            }
        }
    }
}

#[test]
fn a_new_fix_survives_dismissed_reports_after_an_earlier_independent_objection() {
    for fix_first in [true, false] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(5));
        confirmed_origin(&s);
        let mut b = open("b", "three");
        b["brief"]["revision"] = json!("rev2");
        s.ok(b);
        s.ok(follow("b", "still_present"));
        s.ok(close("b"));
        let mut c = open("c", "three");
        c["brief"]["revision"] = json!("rev3");
        s.ok(c);
        if fix_first {
            s.ok(follow("c", "verified_fix"));
        }
        let mut f = finish(&s.ok(reserve("c", "logic", "e2")), "e2");
        f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported","severity":"blocker","evidence":"new-support"}]);
        s.ok(f);
        let mut q = replay(&assess(), "rebuttal");
        q["round_id"] = json!("c");
        q["judgment"] = json!("rejected");
        q["predecessor"] = json!("verification-1");
        q["verifier"] = json!("second-verifier");
        q["evidence"] = json!("rebuttal-proof");
        s.ok(q);
        if !fix_first {
            s.ok(follow("c", "verified_fix"));
        }
        let result = s.ok(close("c"));
        assert_eq!(result["result"]["verdict"], "clean");
        assert_eq!(result["findings"][0]["follow_up"], "verified_fix");
        let mut d = open("d", "three");
        d["brief"]["revision"] = json!("rev3");
        d["brief"]["trigger"] = json!("suggestion");
        s.ok(d);
        assert_eq!(s.inspect("c")["result"], result["result"]);
        s.ok(finish(&s.ok(reserve("d", "logic", "e3")), "e3"));
        assert_eq!(s.ok(close("d"))["result"]["verdict"], "clean");
        // Only a return to the still-defective B should restore that evidence.
        let mut back = open("back", "three");
        back["brief"]["revision"] = json!("rev2");
        s.ok(back);
        assert_eq!(s.ok(close("back"))["result"]["verdict"], "blocked");
    }
}

fn unsealed_smoke(s: &Store, brief: Value) -> Value {
    let path = s.work.path().join("input.json");
    fs::write(&path, brief.to_string()).unwrap();
    let result = invoke(
        Command::new(&s.exe)
            .env_clear()
            .arg(s.work.path())
            .arg(path)
            .arg("--history")
            .arg(&s.db),
        1,
    );
    Connection::open(&s.db)
        .unwrap()
        .execute_batch("DROP TABLE history_anchor; PRAGMA application_id=0")
        .unwrap();
    result
}

#[test]
fn legacy_adoption_rejects_missing_or_contradictory_evidence_without_sealing() {
    let s = Store::setup("operator");
    unsealed_smoke(&s, load("examples/briefs/four.json"));
    let original = fs::read(&s.db).unwrap();
    for change in [
        "UPDATE events SET event=json_remove(event,'$.data.comparison_id') WHERE json_extract(event,'$.kind')='opened'",
        "UPDATE events SET event=json_replace(event,'$.data.comparison_id','short')",
        "UPDATE events SET event=json_replace(event,'$.data.comparison_id',upper(json_extract(event,'$.data.comparison_id')))",
        "UPDATE events SET event=json_replace(event,'$.round_id','short','$.data.round_id','short')",
        "UPDATE events SET id='short',event=json_replace(event,'$.event_id','short') WHERE json_extract(event,'$.kind')='opened'",
        "UPDATE events SET event=json_replace(event,'$.run_id','short','$.data.run_id','short','$.data.blockers[0].origin','short')",
        "UPDATE events SET event=json_replace(event,'$.data.scope','short','$.data.checks[0].scope','short','$.data.blockers[0].finding_id','short','$.data.required.logic[0]','short','$.data.required.resilience[0]','short')",
        "UPDATE events SET event=json_remove(event,'$.data.blockers[0].consequence')",
        "UPDATE events SET event=json_remove(event,'$.data.blockers[0].severity')",
        "UPDATE events SET event=json_remove(event,'$.data.reason','$.data.checks[0].reason','$.data.blockers[0].evidence')",
        "UPDATE events SET event=json_remove(event,'$.data.versions.policy')",
        "UPDATE events SET event=json_remove(event,'$.data.limits.tokens')",
        "UPDATE events SET event=json_remove(event,'$.data.next')",
        "UPDATE events SET event=json_set(event,'$.data.gaps.logic','') WHERE json_extract(event,'$.kind')='closed'",
        "UPDATE events SET event=json_set(event,'$.data.outcome','passed') WHERE json_extract(event,'$.kind')='checked';
         UPDATE events SET event=json_set(event,'$.data.checks[0].outcome','passed','$.data.verdict','incomplete','$.data.blockers',json('[]'),'$.data.next',json_remove(json_extract(event,'$.data.next'),'$[0]')) WHERE json_extract(event,'$.kind')='closed'",
    ] {
        fs::write(&s.db, &original).unwrap();
        Connection::open(&s.db).unwrap().execute_batch(change).unwrap();
        s.reject(json!({"op":"init"}));
        let db = Connection::open(&s.db).unwrap();
        assert_eq!(db.query_one("PRAGMA application_id",[],|row| row.get::<_,u32>(0)).unwrap(),0);
        assert_eq!(db.query_one("SELECT count(*) FROM sqlite_schema WHERE name='history_anchor'",[],|row|row.get::<_,u32>(0)).unwrap(),0);
    }
}

#[test]
fn legacy_missing_items_cannot_also_be_extras() {
    for masked in [false, true] {
        let s = Store::setup("operator");
        s.policy(|p| {
            p["rules"]["src/client.py"]["op"] = json!("same_items");
            p["sources"]["call-limit-v1"] = json!(["one", "two"]);
        });
        let mut brief = load("examples/briefs/three.json");
        brief["artifacts"]["src/client.py"] = json!(["one", "one"]);
        unsealed_smoke(&s, brief);
        let db = Connection::open(&s.db).unwrap();
        if !masked {
            // Older smoke writers stored extra items verbatim.
            db.execute_batch("UPDATE events SET event=json_set(json_remove(event,'$.masked'),
                '$.data.reason.extra[0]','one') WHERE json_extract(event,'$.kind')='checked';
                UPDATE events SET event=json_set(json_remove(event,'$.masked'),
                '$.data.checks[0].reason.extra[0]','one','$.data.blockers[0].evidence.extra[0]','one')
                WHERE json_extract(event,'$.kind')='closed'").unwrap();
        }
        db.execute_batch("UPDATE events SET event=json_set(event,'$.data.reason.missing[0]','one')
            WHERE json_extract(event,'$.kind')='checked';
            UPDATE events SET event=json_set(event,'$.data.checks[0].reason.missing[0]','one',
            '$.data.blockers[0].evidence.missing[0]','one') WHERE json_extract(event,'$.kind')='closed'"
        ).unwrap();
        drop(db);
        s.reject(json!({"op":"init"}));
        let db = Connection::open(&s.db).unwrap();
        assert_eq!(
            db.query_one("PRAGMA application_id", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_one(
                "SELECT count(*) FROM sqlite_schema WHERE name='history_anchor'",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
            0
        );
    }
}

#[test]
fn legacy_adoption_checks_all_assertion_kinds_and_clarification() {
    for case in ["pass", "clarify", "items", "documents"] {
        let mut s = Store::setup(if case == "documents" {
            "launch"
        } else {
            "operator"
        });
        let mut brief = load(if case == "documents" {
            "examples/briefs/documents.json"
        } else {
            "examples/briefs/three.json"
        });
        if case == "clarify" {
            s.policy(|p| p["clarification"] = json!(["question"]));
        }
        if case == "items" {
            s.policy(|p| {
                p["rules"]["src/client.py"]["op"] = json!("same_items");
                p["sources"]["call-limit-v1"] = json!(["one", "two"]);
            });
            brief["artifacts"]["src/client.py"] = json!(["one", "one"]);
        }
        let v = unsealed_smoke(&s, brief);
        let original = fs::read(&s.db).unwrap();
        s.init();
        let recovered = s.inspect(v["round_id"].as_str().unwrap());
        assert_eq!(recovered["result"]["verdict"], v["verdict"]);
        fs::write(&s.db, original).unwrap();
        Connection::open(&s.db).unwrap().execute_batch("UPDATE events SET event=json_remove(event,'$.data.reason','$.data.checks[0].reason','$.data.blockers[0].evidence') WHERE rowid IN (2,(SELECT max(rowid) FROM events))").unwrap();
        s.reject(json!({"op":"init"}));
    }
}

fn review_version(s: &Store, round: &str, version: &str) -> Value {
    let mut request = open(round, "three");
    request["brief"]["revision"] = json!(version);
    s.ok(request)["opened"]["comparison_id"].clone()
}

fn separate_change(s: &Store, name: &str) {
    let mut request = open(name, "three");
    request["brief"]["change_id"] = json!(name);
    s.ok(request);
}

fn cover_logic(s: &Store, round: &str) {
    let held = s.ok(reserve(round, "logic", round));
    s.ok(finish(&held, round));
}

#[test]
fn verification_excludes_reservations_on_both_changes_across_runs_in_either_order() {
    for (round, reuse) in [
        ("origin-review", true),
        ("origin-review", false),
        ("other", false),
    ] {
        for reserve_first in [true, false] {
            let s = Store::new();
            s.policy(|p| p["limits"]["rounds"] = json!(3));
            confirmed_origin(&s);
            review_version(&s, "repair", "repaired");
            s.ok(follow("repair", "verified_fix"));
            s.ok(close("repair"));
            separate_change(&s, "other");
            let mut revisit = open("origin-review", "three");
            revisit["brief"]["revision"] = json!("repaired");
            if reuse {
                revisit["run_id"] = json!("run-r");
            }
            s.ok(revisit);
            let mut verify = follow("other", "recurrence");
            verify["verifier"] = json!("participant");
            let mut hold = reserve(round, "logic", "candidate");
            hold["reviewer"] = json!("participant");
            if reserve_first {
                s.ok(hold);
                let before = s.inspect("other");
                assert_eq!(s.call(verify, 2)["error"], "independent verifier required");
                assert_eq!(s.inspect("other"), before);
            } else {
                s.ok(verify);
                let before = s.inspect(round);
                assert_eq!(s.call(hold, 2)["error"], "not eligible for review");
                assert_eq!(s.inspect(round), before);
            }
            separate_change(&s, "unrelated");
            let mut eligible = reserve("unrelated", "logic", "allowed");
            eligible["reviewer"] = json!("participant");
            assert_eq!(s.ok(eligible)["account"]["requests"], 1);
        }
    }
}

#[test]
fn recurrence_uses_a_still_valid_proof_before_first_open_despite_reaffirmation() {
    for version in ["repaired", "another"] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(5));
        confirmed_origin(&s);
        review_version(&s, "proof", "repaired");
        s.ok(follow("proof", "verified_fix"));
        s.ok(close("proof"));
        separate_change(&s, "later-change");
        review_version(&s, "repeat", version);
        s.ok(follow("repeat", "verified_fix"));
        s.ok(close("repeat"));
        let report = follow("later-change", "recurrence");
        s.ok(report.clone());
        s.ok(replay(&report, "duplicate"));
        cover_logic(&s, "later-change");
        s.ok(close("later-change"));
        let saved = s.inspect("later-change");
        let proofs: Vec<_> = saved["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "observed")
            .map(|e| &e["data"]["fix_event"])
            .collect();
        assert_eq!(proofs, vec![&json!("follow-proof")]);
        assert_eq!(saved["result"]["verdict"], "blocked");
        assert_eq!(
            s.inspect("r")["findings"][0]["recurrences"],
            json!(["later-change"])
        );
        // A valid historical proof cannot substitute for current resolution.
        separate_change(&s, "further-change");
        s.open("restore-original");
        s.reject(follow("further-change", "recurrence"));
        s.ok(close("restore-original"));
        review_version(&s, "challenge-proof", "repaired");
        s.ok(follow("challenge-proof", "still_present"));
        let disputed = &s.inspect("r")["findings"][0];
        assert_eq!(disputed["recurrences"], json!([]));
        assert_eq!(disputed["pending_recurrences"], json!(["later-change"]));
    }
}

#[test]
fn an_invalidated_preexisting_fix_cannot_be_replaced_by_a_later_one() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(4));
    confirmed_origin(&s);
    review_version(&s, "repair", "b");
    s.ok(follow("repair", "verified_fix"));
    s.ok(close("repair"));
    separate_change(&s, "later-change");
    review_version(&s, "contrary", "b");
    s.ok(follow("contrary", "still_present"));
    s.ok(close("contrary"));
    s.reject(follow("later-change", "recurrence"));
    review_version(&s, "replacement", "c");
    s.ok(follow("replacement", "verified_fix"));
    s.ok(close("replacement"));
    s.reject(follow("later-change", "regression"));
    assert_eq!(s.inspect("r")["findings"][0]["recurrences"], json!([]));
}

#[test]
fn an_inherited_blocker_needs_a_resolution_applicable_to_the_returning_comparison() {
    for direct in [true, false] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(5));
        confirmed_origin(&s);
        let id = review_version(&s, "unresolved", "intermediate");
        if direct {
            s.ok(follow("unresolved", "still_present"));
        }
        cover_logic(&s, "unresolved");
        let saved = s.ok(close("unresolved"));
        assert_eq!(saved["result"]["verdict"], "blocked");
        review_version(&s, "repair", "other-version");
        s.ok(follow("repair", "verified_fix"));
        cover_logic(&s, "repair");
        assert_eq!(s.ok(close("repair"))["result"]["verdict"], "clean");
        assert_eq!(review_version(&s, "return", "intermediate"), id);
        cover_logic(&s, "return");
        let back = s.ok(close("return"));
        assert_eq!(back["result"]["coverage"], json!([1, 1]));
        assert_eq!(back["result"]["verdict"], "blocked");
        assert_eq!(s.inspect("unresolved")["result"], saved["result"]);
        review_version(&s, "verify", "intermediate");
        s.ok(follow("verify", "verified_fix"));
        cover_logic(&s, "verify");
        assert_eq!(
            s.ok(close("verify"))["result"]["verdict"],
            if direct { "blocked" } else { "clean" }
        );
    }
}

#[test]
fn rejecting_a_challenge_to_a_fixed_version_preserves_the_original_confirmation() {
    for fix_first in [true, false] {
        let s = Store::new();
        s.policy(|p| p["limits"]["rounds"] = json!(4));
        confirmed_origin(&s);
        review_version(&s, "repaired", "new-version");
        if fix_first {
            s.ok(follow("repaired", "verified_fix"));
        }
        let held = s.ok(reserve("repaired", "logic", "review"));
        let mut response = finish(&held, "review");
        let mut claim = finding("reported");
        claim["origin"] = json!("run-r");
        claim["evidence"] = json!("challenge");
        response["findings"] = json!([claim]);
        s.ok(response);
        let mut decision = replay(&assess(), "resolve-challenge");
        decision["round_id"] = json!("repaired");
        decision["judgment"] = json!("rejected");
        decision["verifier"] = json!("arbiter");
        decision["predecessor"] = json!("verification-1");
        decision["evidence"] = json!("decision");
        s.ok(decision);
        if !fix_first {
            s.ok(follow("repaired", "verified_fix"));
        }
        assert_eq!(s.ok(close("repaired"))["result"]["verdict"], "clean");
        s.open("original");
        cover_logic(&s, "original");
        s.ok(close("original"));
        let v = s.inspect("original");
        assert_eq!(v["result"]["verdict"], "blocked");
        assert_eq!(v["result"]["coverage"], json!([1, 1]));
        let blocker = &v["result"]["blockers"][0];
        assert_eq!(blocker["judgment"], "confirmed");
        assert_eq!(blocker["evidence"], "analysis-1");
        assert_eq!(blocker["sources"].as_array().unwrap().len(), 2);
        assert_eq!(blocker["credit"], "unique");
        // An explicit correction on the original comparison remains global.
        s.open("withdraw");
        let mut correction = replay(&assess(), "general-retraction");
        correction["round_id"] = json!("withdraw");
        correction["judgment"] = json!("rejected");
        correction["predecessor"] = json!("decision");
        correction["evidence"] = json!("new-global-proof");
        s.ok(correction);
        cover_logic(&s, "withdraw");
        assert_eq!(s.ok(close("withdraw"))["result"]["verdict"], "clean");
        assert_eq!(s.inspect("original")["result"]["verdict"], "blocked");
    }
}

#[test]
fn a_general_retraction_still_clears_the_original_report_across_rounds() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(3));
    confirmed_origin(&s);
    review_version(&s, "correction", "revised");
    let mut correction = replay(&assess(), "withdraw");
    correction["round_id"] = json!("correction");
    correction["judgment"] = json!("rejected");
    correction["evidence"] = json!("fresh-proof");
    correction["predecessor"] = json!("verification-1");
    s.ok(correction);
    s.ok(close("correction"));
    s.open("original");
    cover_logic(&s, "original");
    let v = s.ok(close("original"));
    assert_eq!(v["result"]["verdict"], "clean");
    assert_eq!(v["findings"][0]["judgment"], "rejected");
    assert_eq!(s.inspect("r")["result"]["verdict"], "blocked");
}

#[cfg(unix)]
#[test]
fn smoke_and_ledger_require_the_direct_database_file() {
    let mut s = Store::new();
    s.open("r");
    s.ok(reserve("r", "logic", "held"));
    let baseline = s.inspect("r");
    let direct = s.db.clone();
    s.db = s.work.path().join("link.sqlite");
    std::os::unix::fs::symlink(&direct, &s.db).unwrap();
    s.reject(json!({"op":"inspect","round_id":"r"}));
    let smoke = |db: &Path, code| {
        invoke(
            Command::new(&s.exe)
                .env_clear()
                .arg(s.work.path())
                .arg("examples/briefs/four.json")
                .arg("--history")
                .arg(db),
            code,
        )
    };
    smoke(&s.db, 2);
    assert_eq!(smoke(&direct, 1)["verdict"], "blocked");
    s.db = direct;
    assert_eq!(s.inspect("r"), baseline);
}

#[test]
fn a_rejected_late_blocker_does_not_reinstate_a_historical_handoff() {
    let s = Store::new();
    s.policy(|p| p["rules"]["src/client.py"]["assignments"] = json!(["logic", "compare"]));
    s.open("r");
    cover_logic(&s, "r");
    let mut delayed = reserve("r", "compare", "delayed");
    delayed["batch"] = json!({"batch_id":"collection","request_id":"item"});
    let mut receipt = finish(&s.ok(delayed), "delayed");
    receipt["findings"] = json!([finding("reported")]);
    let original = s.ok(close("r"))["result"].clone();
    assert_eq!(original["verdict"], "clean");
    s.ok(receipt);
    assert_eq!(s.inspect("r")["state"], "unverified");
    review_version(&s, "recheck", "updated");
    let mut decision = assess();
    decision["round_id"] = json!("recheck");
    decision["judgment"] = json!("rejected");
    s.ok(decision);
    cover_logic(&s, "recheck");
    assert_eq!(s.ok(close("recheck"))["result"]["verdict"], "clean");
    let old = s.inspect("r");
    assert!(old["result"].is_null());
    assert_eq!(old["state"], "unverified");
    assert!(
        old["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "closed" && e["data"] == original)
    );
}

fn report_on_repair(s: &Store) {
    review_version(s, "repair", "revised");
    let mut f = finish(&s.ok(reserve("repair", "logic", "challenge")), "challenge");
    f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported",
        "severity":"blocker","evidence":"challenge-proof"}]);
    s.ok(f);
}

fn dismissal(round: &str, predecessor: Value) -> Value {
    let mut dismissal = replay(&assess(), "dismiss");
    dismissal["judgment"] = json!("rejected");
    dismissal["round_id"] = json!(round);
    dismissal["verifier"] = json!("arbiter");
    dismissal["predecessor"] = predecessor;
    dismissal["evidence"] = json!("dismissal");
    dismissal
}

fn dismiss_on_repair(s: &Store, predecessor: Value) {
    s.ok(dismissal("repair", predecessor));
}

fn advisory_origin(s: &Store) {
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "first")), "first");
    let mut advisory = finding("reported");
    advisory["severity"] = json!("advisory");
    f["findings"] = json!([advisory]);
    s.ok(f);
    assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
}

#[test]
fn a_withdrawn_inherited_report_cannot_erase_an_independent_conflict() {
    for version in ["fresh", "inherited"] {
        for fix_first in [false, true] {
            let s = Store::new();
            s.policy(|p| p["limits"]["rounds"] = json!(5));
            advisory_origin(&s);
            report_on_repair(&s);
            assert_eq!(s.ok(close("repair"))["result"]["verdict"], "blocked");
            review_version(&s, "silent", "inherited");
            cover_logic(&s, "silent");
            assert_eq!(s.ok(close("silent"))["result"]["verdict"], "blocked");
            review_version(&s, "decide", "revised");
            let mut present = replay(&follow("decide", "still_present"), "present");
            present["verifier"] = json!("other");
            present["evidence"] = json!("still-present");
            let mut observations = [follow("decide", "verified_fix"), present];
            if !fix_first {
                observations.reverse();
            }
            for q in observations {
                s.ok(q);
            }
            s.ok(dismissal("decide", Value::Null));
            assert_eq!(s.ok(close("decide"))["result"]["verdict"], "blocked");
            review_version(&s, "return", version);
            cover_logic(&s, "return");
            s.ok(close("return"));
            let v = s.inspect("return");
            assert_eq!(v["result"]["coverage"], json!([1, 1]));
            assert_eq!(v["result"]["verdict"], "blocked");
            assert_eq!(
                v["result"]["blockers"][0]["conflict_evidence"],
                json!(["evidence-decide", "still-present"])
            );
        }
    }
}

#[test]
fn a_scoped_dismissal_cannot_supply_a_confirmation_on_another_comparison() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(3));
    advisory_origin(&s);
    report_on_repair(&s);
    s.ok(follow("repair", "verified_fix"));
    dismiss_on_repair(&s, Value::Null);
    s.ok(close("repair"));
    s.open("original");
    let mut confirmation = assess();
    confirmation["round_id"] = json!("original");
    confirmation["predecessor"] = json!("dismissal");
    s.reject(confirmation.clone());
    let mut f = finish(&s.ok(reserve("original", "logic", "fresh")), "fresh");
    f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported",
        "severity":"blocker","evidence":"fresh-proof"}]);
    s.ok(f);
    s.ok(confirmation);
    let v = s.ok(close("original"));
    assert_eq!(v["findings"][0]["judgment"], "confirmed");
    assert_eq!(v["findings"][0]["credit"], "unique");
}

#[test]
fn withdrawing_the_only_confirmed_report_suspends_recurrence_credit() {
    let s = Store::new();
    advisory_origin(&s);
    report_on_repair(&s);
    let mut confirmation = assess();
    confirmation["round_id"] = json!("repair");
    s.ok(confirmation);
    s.ok(follow("repair", "verified_fix"));
    dismiss_on_repair(&s, json!("verification-1"));
    let v = s.ok(close("repair"));
    assert_eq!(v["findings"][0]["judgment"], "pending");
    separate_change(&s, "later");
    s.ok(follow("later", "recurrence"));
    let f = &s.ok(close("later"))["findings"][0];
    assert_eq!(f["recurrences"], json!([]));
    assert_eq!(f["pending_recurrences"], json!(["later"]));
    assert_eq!(f["credit"], "none");
}

#[test]
fn independent_objection_still_blocks_after_the_only_blocker_report_is_dismissed() {
    for fix_first in [false, true] {
        let s = Store::new();
        advisory_origin(&s);
        report_on_repair(&s);
        let mut contrary = replay(&follow("repair", "still_present"), "contrary");
        contrary["verifier"] = json!("second-verifier");
        contrary["evidence"] = json!("contrary-proof");
        let mut observations = [follow("repair", "verified_fix"), contrary];
        if !fix_first {
            observations.reverse();
        }
        for observation in observations {
            s.ok(observation);
        }
        dismiss_on_repair(&s, Value::Null);
        let closed = s.ok(close("repair"));
        let saved = s.inspect("repair");
        assert_eq!(closed, saved);
        let issue = &saved["findings"][0];
        assert_eq!(issue["status"], "open");
        assert_eq!(issue["follow_up"], "conflict");
        assert_eq!(
            issue["conflict_evidence"],
            json!(["contrary-proof", "evidence-repair"])
        );
        assert_eq!(issue["credit"], "none");
        assert_eq!(saved["result"]["coverage"], json!([1, 1]));
        assert_eq!(
            (&issue["severity"], &saved["result"]["verdict"]),
            (&json!("blocker"), &json!("blocked"))
        );
        assert_eq!(saved["result"]["blockers"], json!([issue]));
        assert_eq!(s.inspect("r")["state"], "unverified");
    }
}

#[test]
fn reconfirmation_on_the_original_comparison_preserves_the_repair_dismissal() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(4));
    confirmed_origin(&s);
    report_on_repair(&s);
    s.ok(follow("repair", "verified_fix"));
    dismiss_on_repair(&s, json!("verification-1"));
    let repaired = s.ok(close("repair"));
    assert_eq!(repaired["result"]["verdict"], "clean");

    // This attribution depends on the proof on the repaired comparison.
    separate_change(&s, "related");
    s.ok(follow("related", "recurrence"));
    s.ok(close("related"));
    s.open("return");
    let mut reservation = reserve("return", "logic", "repeat");
    reservation["reviewer"] = json!("reviewer-e");
    let mut f = finish(&s.ok(reservation), "repeat");
    f["findings"] = json!([{"origin":"run-r","finding_id":"f","position":"reported",
        "severity":"blocker","evidence":"repeat-proof"}]);
    s.ok(f);
    let mut confirm = replay(&assess(), "confirm-again");
    confirm["round_id"] = json!("return");
    confirm["predecessor"] = json!("dismissal");
    confirm["evidence"] = json!("confirmation");
    s.ok(confirm);
    let returned = s.ok(close("return"));
    assert_eq!(returned["result"]["verdict"], "blocked");
    assert_eq!(s.inspect("repair")["state"], "unverified");
    let issue = &returned["result"]["blockers"][0];
    assert_eq!(issue["sources"].as_array().unwrap().len(), 3);

    review_version(&s, "final", "fixed-again");
    s.ok(follow("final", "verified_fix"));
    cover_logic(&s, "final");
    assert_eq!(s.ok(close("final"))["result"]["verdict"], "clean");
    let historical = s.inspect("repair");
    assert_eq!(
        (&issue["credit"], &historical["state"]),
        (&json!("unique"), &json!("closed"))
    );
    assert_eq!(historical["result"], repaired["result"]);
    assert_eq!(historical["findings"][0]["credit"], "unique");
    assert_eq!(historical["findings"][0]["recurrences"], json!(["related"]));
    assert_eq!(historical["findings"][0]["pending_recurrences"], json!([]));
}

#[test]
fn a_delayed_omission_preserves_a_dismissal_on_the_recording_comparison() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut retry = reserve("r", "logic", "missed");
    retry["retry"] = json!({"previous":"e","approval":"approval-1"});
    s.ok(finish(&s.ok(retry), "missed"));
    s.ok(assess());
    let original = s.ok(close("r"));
    assert_eq!(original["result"]["verdict"], "blocked");
    report_on_repair(&s);
    s.ok(follow("repair", "verified_fix"));
    dismiss_on_repair(&s, json!("verification-1"));
    let mut decision = replay(&omission("repair"), "late-miss");
    decision["omission"] = json!({"round_id":"r","executions":["missed"]});
    decision["evidence"] = json!("omitted-on-original");
    decision["predecessor"] = json!("dismissal");
    s.ok(decision);
    let mut fix = replay(&follow("repair", "verified_fix"), "recheck");
    fix["evidence"] = json!("rechecked");
    s.ok(fix);
    s.ok(close("repair"));
    let v = s.inspect("repair");
    assert_eq!(v["result"]["coverage"], json!([1, 1]));
    assert_eq!(v["result"]["verdict"], "clean");
    assert_eq!(v["findings"][0]["judgment"], "omission");
    assert_eq!(s.inspect("r")["result"], original["result"]);
}

#[test]
fn correction_on_the_repaired_comparison_can_withdraw_its_own_dismissal() {
    let s = Store::new();
    s.policy(|p| p["limits"]["rounds"] = json!(4));
    confirmed_origin(&s);
    report_on_repair(&s);
    s.ok(follow("repair", "verified_fix"));
    dismiss_on_repair(&s, json!("verification-1"));
    assert_eq!(s.ok(close("repair"))["result"]["verdict"], "clean");
    review_version(&s, "correct", "revised");
    let mut confirm = replay(&assess(), "correct-repair");
    confirm["round_id"] = json!("correct");
    confirm["predecessor"] = json!("dismissal");
    confirm["evidence"] = json!("proof-against-repair");
    s.ok(confirm);
    cover_logic(&s, "correct");
    let corrected = s.ok(close("correct"));
    assert_eq!(corrected["result"]["verdict"], "blocked");
    assert_eq!(corrected["findings"][0]["follow_up"], "conflict");
    review_version(&s, "final", "fixed-again");
    s.ok(follow("final", "verified_fix"));
    cover_logic(&s, "final");
    assert_eq!(s.ok(close("final"))["result"]["verdict"], "clean");
    assert_eq!(s.inspect("repair")["state"], "unverified");
}

#[test]
fn fresh_runs_cannot_turn_a_verifier_into_an_author() {
    let s = Store::new();
    s.single();
    s.open("r");
    let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
    f["findings"] = json!([finding("reported")]);
    s.ok(f);
    let mut dismissal = assess();
    dismissal["judgment"] = json!("rejected");
    s.ok(dismissal);
    let first = s.ok(close("r"));
    assert_eq!(first["result"]["verdict"], "clean");
    let mut next = open("later", "three");
    next["author"] = json!("independent");
    s.reject(next.clone());
    assert_eq!(s.inspect("r"), first);
    next["author"] = json!("other-writer");
    s.ok(next);
    cover_logic(&s, "later");
    assert_eq!(s.ok(close("later"))["result"]["verdict"], "clean");
}

#[test]
fn an_observer_cannot_author_either_side_of_a_recurrence() {
    let s = Store::new();
    confirmed_origin(&s);
    review_version(&s, "fix", "fixed");
    s.ok(follow("fix", "verified_fix"));
    s.ok(close("fix"));
    separate_change(&s, "other");
    let mut observation = follow("other", "recurrence");
    observation["verifier"] = json!("observer");
    s.ok(observation);
    s.ok(close("other"));
    let mut next = open("later", "three");
    next["author"] = json!("observer");
    s.reject(next.clone());
    next["brief"]["change_id"] = json!("other");
    s.reject(next.clone());
    next["brief"]["change_id"] = json!("unrelated");
    s.ok(next);
}

#[test]
fn dissent_cannot_hide_a_verified_omission_in_another_assessment() {
    for late in [false, true] {
        let s = Store::new();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "dissent")), "dissent");
        f["findings"] = json!([finding("disputed")]);
        s.ok(f);
        s.ok(finish(&s.ok(reserve("r", "resilience", "e")), "e"));
        let round = if late {
            assert_eq!(s.ok(close("r"))["result"]["verdict"], "clean");
            review_version(&s, "later", "repaired");
            "later"
        } else {
            "r"
        };
        let mut q = omission(round);
        q["omission"] = json!({"round_id":"r","executions":["dissent"]});
        s.reject(q.clone());
        q["omission"]["executions"] = json!(["e"]);
        s.ok(q.clone());
        s.ok(replay(&q, "repeat"));
        let v = s.inspect(round);
        let b = &v["findings"][0];
        assert_eq!(b["status"], "open");
        assert_eq!(b["severity"], "blocker");
        assert_eq!(b["credit"], "none");
        assert_eq!(b["evidence"], "verification-1");
        assert_eq!(b["sources"].as_array().unwrap().len(), 1);
        assert_eq!(b["sources"][0]["position"], "disputed");
        if late {
            s.ok(follow(round, "verified_fix"));
            s.ok(close(round));
            assert_eq!(s.inspect("r")["state"], "unverified");
        } else {
            s.ok(close("r"));
            let result = &s.inspect("r")["result"];
            assert_eq!(result["coverage"], json!([2, 2]));
            assert_eq!(result["verdict"], "blocked");
        }
    }
}

#[test]
fn model_receipts_cannot_replace_the_consequence_of_a_local_check() {
    let s = Store::new();
    s.single();
    let mut bad = open("bad", "four");
    bad["brief"]["change_id"] = json!("retry-7");
    s.ok(bad);
    let before = s.ok(close("bad"));
    let check = &before["findings"][0];
    s.open("next");
    let mut f = finish(&s.ok(reserve("next", "logic", "e")), "e");
    let link = json!({"origin":check["origin"],"finding_id":check["finding_id"],
        "evidence":"corroboration","severity":"blocker","position":"reported"});
    let mut full = link.clone();
    for field in ["rule", "location", "mechanism", "category"] {
        full[field] = check[field].clone();
    }
    full["consequence"] = json!("other-impact");
    f["findings"] = json!([full]);
    s.reject(f.clone());
    f["findings"] = json!([link]);
    s.reject(f.clone());
    f["findings"][0]["severity"] = json!("advisory");
    s.ok(f);
    let after = s.ok(close("next"));
    assert_eq!(after["result"]["verdict"], "blocked");
    assert_eq!(
        after["result"]["blockers"][0]["consequence"],
        check["consequence"]
    );
}

#[test]
fn unknown_artifact_types_are_not_classified_by_filename() {
    for (label, expected) in [
        ("code", "code"),
        ("offer", "documents"),
        ("rust-test", "unknown"),
    ] {
        let s = Store::new();
        s.policy(|p| p["rules"]["src/client.py"]["artifact"] = json!(label));
        s.open("r");
        let m = &s.inspect("r")["opened"]["measurements"];
        assert_eq!(m["artifacts"], json!([label]));
        assert_eq!(m["change_type"], expected);
    }
}

#[test]
fn omission_can_refer_to_another_run_of_the_same_comparison() {
    for position in ["disputed", "reported"] {
        for changed in [true, false] {
            let s = Store::new();
            s.single();
            s.open("r");
            cover_logic(&s, "r");
            s.ok(close("r"));
            if changed {
                review_version(&s, "different", "new");
            } else {
                s.open("different");
            }
            let mut f = finish(&s.ok(reserve("different", "logic", "e2")), "e2");
            f["findings"] = json!([finding(position)]);
            s.ok(f);
            let mut decision = omission("different");
            decision["origin"] = json!("run-different");
            decision["omission"] = json!({"round_id":"r","executions":["r"]});
            if changed {
                s.reject(decision);
                continue;
            }
            s.ok(decision);
            s.ok(close("different"));
            let v = s.inspect("different");
            assert_eq!(v["findings"].as_array().unwrap().len(), 1);
            assert_eq!(v["findings"][0]["sources"][0]["position"], position);
            assert_eq!(v["result"]["verdict"], "blocked");
            assert_eq!(s.inspect("r")["state"], "unverified");
        }
    }
}

#[test]
fn token_counters_overlap_only_within_their_own_direction() {
    for overlap in [json!(true), json!(false), json!("unknown")] {
        let s = Store::new();
        s.policy(|p| p["limits"]["tokens"] = json!(2500));
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
        for (input, output, cached, reasoning) in [
            (json!("unknown"), json!(1000), json!(1000), json!("unknown")),
            (json!(1000), json!("unknown"), json!("unknown"), json!(1000)),
        ] {
            let u = &mut f["usage"];
            u["overlap"] = overlap.clone();
            u["input"] = input;
            u["output"] = output;
            u["cached"] = cached;
            u["reasoning"] = reasoning;
            u["total"] = json!(1000);
            s.reject(f.clone());
        }
        f["usage"]["total"] = json!(2000);
        s.ok(f);
        assert_eq!(s.inspect("r")["account"]["tokens_against_cap"], 2000);
        s.reject(reserve("r", "resilience", "next"));
    }
}

#[test]
fn unavailable_token_totals_preserve_holds_without_double_counting_known_overlap() {
    for (overlap, expected) in [
        (json!(true), 1600),
        (json!(false), 2800),
        (json!("unknown"), 2800),
    ] {
        let s = Store::new();
        s.open("r");
        let mut f = finish(&s.ok(reserve("r", "logic", "e")), "e");
        let u = &mut f["usage"];
        u["overlap"] = overlap;
        u["input"] = json!(1000);
        u["cached"] = json!(800);
        u["output"] = json!(600);
        u["reasoning"] = json!(400);
        u["total"] = json!("unknown");
        s.ok(f);
        assert_eq!(s.inspect("r")["account"]["tokens_against_cap"], expected);
    }
}

#[test]
fn multi_scope_assessments_match_and_replay_by_membership() {
    let mut s = Store::setup("launch");
    s.init();
    s.ok(open("docs", "documents"));
    let mut f = finish(&s.ok(reserve("docs", "claims", "e")), "e");
    let scope = f["scope"].clone();
    assert_eq!(scope.as_array().unwrap().len(), 2);
    for bad in [
        json!([scope[0]]),
        json!([scope[0], scope[0]]),
        json!([scope[0], scope[1], "extra"]),
        json!([scope[0], "other"]),
    ] {
        f["scope"] = bad;
        s.reject(f.clone());
    }
    f["scope"] = json!([scope[1], scope[0]]);
    f["findings"] = json!([finding("reported")]);
    s.ok(f.clone());
    f["scope"] = scope.clone();
    s.ok(f.clone());
    s.ok(replay(&f, "again"));
    s.ok(close("docs"));
    let v = s.inspect("docs");
    assert_eq!(v["result"]["covered"]["claims"], scope);
    assert_eq!(
        v["result"]["blockers"][0]["sources"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(v["account"]["cost"]["confirmed_cents"], 10);
}
