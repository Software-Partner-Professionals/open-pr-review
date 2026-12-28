mod support;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use support::{install, invoke, load};
use tempfile::{TempDir, tempdir};

struct Smoke {
    work: TempDir,
    exe: PathBuf,
    history: PathBuf,
    policy: Value,
    catalog: Value,
    brief: Value,
}

impl Smoke {
    fn new() -> Self {
        let work = tempdir().unwrap();
        let exe = install(work.path());
        let history = work.path().join("a.sqlite");
        Self {
            work,
            exe,
            history,
            policy: load("examples/operator/policy.json"),
            catalog: load("examples/operator/catalog.json"),
            brief: load("examples/briefs/three.json"),
        }
    }
    fn call(&self, plan: bool, invalid: bool) -> Value {
        let root = self.work.path();
        for (name, data) in [
            ("policy", &self.policy),
            ("catalog", &self.catalog),
            ("candidate", &self.brief),
        ] {
            fs::write(root.join(format!("{name}.json")), data.to_string()).unwrap();
        }
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .current_dir(root)
            .args([".", "candidate.json"]);
        if plan {
            cmd.arg("--plan");
        } else {
            cmd.arg("--history").arg(&self.history);
        }
        invoke(
            &mut cmd,
            if invalid {
                2
            } else if plan {
                0
            } else {
                1
            },
        )
    }
    fn run(&self) -> Value {
        self.call(false, false)
    }
    fn plan(&self) -> Value {
        self.call(true, false)
    }
    fn reject(&self) {
        self.call(false, true);
    }
    fn events(&self) -> Vec<Value> {
        let db = Connection::open(&self.history).unwrap();
        db.prepare("SELECT event FROM events ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
            .collect()
    }
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn resume_cannot_run_a_smoke_command_or_touch_history() {
    let s = Smoke::new();
    s.plan();
    let id = "a".repeat(64);
    for existing in [false, true] {
        if existing {
            s.run();
        }
        let before = existing.then(|| fs::read(&s.history).unwrap());
        for mode in [&["--plan"][..], &["--history", "a.sqlite"][..]] {
            for resume_first in [false, true] {
                let mut cmd = Command::new(&s.exe);
                cmd.env_clear()
                    .current_dir(s.work.path())
                    .args([".", "candidate.json"]);
                if resume_first {
                    cmd.args(["--resume", "other"]).args(mode);
                } else {
                    cmd.args(mode).args(["--resume", &id]);
                }
                let output = cmd.output().unwrap();
                assert_eq!(output.status.code(), Some(2), "{cmd:?}");
                assert!(output.stdout.is_empty());
                assert!(String::from_utf8_lossy(&output.stderr).contains("--resume"));
                assert_eq!(s.history.exists(), existing);
                assert_eq!(fs::read(&s.history).ok(), before);
            }
        }
    }
}

#[test]
fn limit_and_durable_close() {
    let mut s = Smoke::new();
    for calls in [2, 3, 4] {
        s.brief["artifacts"]["src/client.py"] = json!(calls);
        let r = s.run();
        assert_eq!(
            r["verdict"],
            if calls > 3 { "blocked" } else { "incomplete" }
        );
        assert_eq!(
            r["blockers"].as_array().unwrap().len(),
            usize::from(calls > 3)
        );
        assert_eq!(
            r["checks"][0]["reason"],
            json!({"observed":calls,"maximum":3})
        );
        assert_eq!(r["coverage"], json!([0, 2]));
        assert_eq!(r["attempts"], 0);
        assert_eq!(keys(&r["gaps"]), ["logic", "resilience"]);
        assert!(!r["next"].as_array().unwrap().is_empty());
        let events = s.events();
        let tail = &events[events.len() - 3..];
        assert_eq!(
            tail.iter()
                .map(|e| e["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["opened", "checked", "closed"]
        );
        assert_eq!(tail[2]["data"], r);
        assert!(!json!(tail).to_string().contains("src/client.py"));
    }
    assert_eq!(s.events().len(), 9);
}

#[test]
fn ambiguity_is_not_a_failure() {
    let mut s = Smoke::new();
    s.policy["clarification"] = json!(["does-first-call-count"]);
    let r = s.run();
    assert_eq!(r["verdict"], "clarification");
    assert_eq!(r["checks"][0]["outcome"], "skipped");
    assert_eq!(r["blockers"], json!([]));
    assert!(r["next"][0].as_str().unwrap().starts_with("Clarify"));
    assert_eq!(r["attempts"], 0);
}

#[test]
fn identity_across_reruns() {
    let mut s = Smoke::new();
    let first = s.run();
    s.brief["trigger"] = json!("suggestion");
    let again = s.run();
    assert_eq!(again["comparison_id"], first["comparison_id"]);
    s.brief["trigger"] = json!("push");
    s.brief["revision"] = json!("new");
    let pushed = s.run();
    assert_ne!(again["comparison_id"], pushed["comparison_id"]);
    for field in ["run_id", "round_id"] {
        assert_eq!(
            [&first, &again, &pushed]
                .into_iter()
                .map(|r| r[field].as_str().unwrap())
                .collect::<BTreeSet<_>>()
                .len(),
            3
        );
    }
    assert_eq!(first["change_id"], pushed["change_id"]);
    s.policy["sources"]["call-limit-v1"] = json!(2);
    assert_ne!(pushed["comparison_id"], s.run()["comparison_id"]);
}

#[test]
fn config_and_candidate_errors_precede_history() {
    let mut s = Smoke::new();
    let mut cases = vec![
        ("policy", "/schema", json!(9)),
        ("catalog", "/schema", json!(true)),
        ("brief", "/schema", json!(1.0)),
        ("policy", "/release", json!("old")),
        ("policy", "/catalog_version", json!("other")),
        ("policy", "/sources", json!({})),
        ("policy", "/assignments", json!({})),
        ("policy", "/assignments/logic/mode", json!("stream")),
        ("policy", "/assignments/logic/mode", json!("batch")),
        ("policy", "/assignments/logic/role", json!("absent")),
        ("policy", "/assignments/logic/profile", json!("unknown")),
        ("catalog", "/profiles/deep/model", json!("unknown")),
        (
            "catalog",
            "/profiles/deep/settings",
            json!({"max_output_tokens":700,"temperature":0.1}),
        ),
        (
            "catalog",
            "/profiles/deep/settings/reasoning",
            json!("impossible"),
        ),
        ("catalog", "/models/alpha/enabled", json!(false)),
        ("catalog", "/models/alpha/connection", json!("internet")),
        ("catalog", "/models/alpha/modes", json!(["sync"])),
        ("catalog", "/models/alpha/settings", json!(["temperature"])),
        ("brief", "/artifacts", json!({"new.md":1})),
        ("policy", "/limits/requests", json!(1)),
        ("policy", "/limits/tokens", json!(1024)),
    ];
    let paths: Vec<_> = keys(&s.policy["limits"])
        .iter()
        .map(|k| format!("/limits/{k}"))
        .collect();
    for path in &paths {
        for bad in [json!(0), json!(-1), json!(true), json!(1.2), json!("50")] {
            cases.push(("policy", path, bad));
        }
    }
    for (name, pointer, value) in cases {
        let saved = (s.policy.clone(), s.catalog.clone(), s.brief.clone());
        let target = match name {
            "policy" => &mut s.policy,
            "catalog" => &mut s.catalog,
            _ => &mut s.brief,
        };
        *target.pointer_mut(pointer).unwrap() = value;
        s.reject();
        (s.policy, s.catalog, s.brief) = saved;
    }
    s.brief = load("examples/briefs/invalid.json");
    s.reject();
    assert!(!s.history.exists());
}

#[test]
fn skill_and_executable_must_both_match() {
    let mut s = Smoke::new();
    let path = s.work.path().join("review-loop/SKILL.md");
    let release = env!("CARGO_PKG_VERSION");
    assert_eq!(s.policy["release"], release);
    fs::write(
        &path,
        fs::read_to_string(&path).unwrap().replace(release, "other"),
    )
    .unwrap();
    s.reject();
    s.policy["release"] = json!("other");
    s.reject();
    assert!(!s.history.exists());
}

#[test]
fn profile_change_is_local_and_reversible() {
    let mut s = Smoke::new();
    let saved = (s.catalog.clone(), s.policy.clone());
    let before = s.plan();
    assert!(!s.history.exists());
    s.catalog["version"] = json!("catalog-2");
    s.policy["version"] = json!("a-3");
    s.policy["catalog_version"] = json!("catalog-2");
    s.catalog["models"]["gamma"] = s.catalog["models"]["alpha"].clone();
    s.catalog["models"]["gamma"]["id"] = json!("new-reader-v3");
    s.catalog["models"]["gamma"]["version"] = json!("m3");
    s.catalog["profiles"]["quick"] = json!({"version":"p3","model":"gamma","settings":{"max_output_tokens":512,"reasoning":"low"}});
    let after = s.plan();
    let old = &before["jobs"]["resilience"];
    let new = &after["jobs"]["resilience"];
    assert_eq!(old["connection"], "west");
    assert_eq!(new["connection"], "east");
    assert_eq!(new["model_id"], "new-reader-v3");
    assert_eq!(old["instructions"], new["instructions"]);
    for name in ["logic", "compare"] {
        assert_eq!(before["jobs"][name], after["jobs"][name]);
    }
    assert_eq!(after["jobs"]["compare"]["mode"], "batch");
    assert!(after["required"].get("compare").is_none());
    assert_ne!(before["comparison_id"], after["comparison_id"]);
    (s.catalog, s.policy) = saved;
    assert_eq!(s.plan(), before);
}

#[test]
fn repository_and_history_version() {
    let mut s = Smoke::new();
    s.run();
    let prior = s.events();
    s.policy["repository"] = json!("unrelated");
    s.reject();
    s.policy["repository"] = json!("client-a");
    Connection::open(&s.history)
        .unwrap()
        .execute_batch("PRAGMA user_version=9")
        .unwrap();
    s.reject();
    assert_eq!(s.events(), prior);
}

#[test]
fn document_and_mixed_scopes() {
    let mut s = Smoke::new();
    s.policy = load("examples/launch/policy.json");
    s.brief = load("examples/briefs/documents.json");
    let doc = s.plan();
    assert_eq!(keys(&doc["required"]), ["acceptance", "claims", "terms"]);
    assert_eq!(doc["required"]["claims"].as_array().unwrap().len(), 2);
    for (aid, role, source) in [
        ("claims", "marketing", "campaign"),
        ("terms", "business", "offer"),
        ("acceptance", "product", "activation"),
    ] {
        assert_eq!(doc["jobs"][aid]["role"], role);
        assert_eq!(doc["jobs"][aid]["sources"], json!([source]));
    }
    assert_eq!(s.run()["coverage"], json!([0, 3]));
    s.brief["artifacts"]["launch/post.md"]["citation"] = json!("terms-v3");
    assert_eq!(s.run()["verdict"], "blocked");
    s.brief["artifacts"] = json!({"untrusted.md":{"section":true,"citation":"terms-v3"}});
    s.reject();
    s.brief = load("examples/briefs/mixed.json");
    let mixed = s.run();
    assert_eq!(
        keys(&mixed["required"]),
        ["acceptance", "claims", "engineering", "terms"]
    );
    assert_eq!(mixed["checks"].as_array().unwrap().len(), 5);
    assert_eq!(mixed["coverage"], json!([0, 4]));
}

#[test]
fn item_identity_includes_multiplicity() {
    let mut s = Smoke::new();
    s.policy["sources"] = json!({"list-v1":["one","two","three"]});
    s.policy["rules"]["src/client.py"]["op"] = json!("same_items");
    s.policy["rules"]["src/client.py"]["source"] = json!("list-v1");
    for last in ["one", "other", "three"] {
        s.brief["artifacts"]["src/client.py"] = json!(["two", "one", last]);
        let r = s.run();
        assert_eq!(r["checks"][0]["reason"]["count_matches"], true);
        assert_eq!(
            r["checks"][0]["outcome"],
            if last == "three" { "passed" } else { "failed" }
        );
        assert_eq!(r["attempts"], 0);
    }
}

#[test]
fn bad_observations_and_unlabelled_control() {
    let mut s = Smoke::new();
    s.brief["artifacts"]["src/client.py"] = json!({"role":"correctness"});
    s.call(true, true);
    s.brief = load("examples/briefs/unlabelled.json");
    s.reject();
    assert!(!s.history.exists());
}

#[test]
fn history_requires_a_file() {
    let mut s = Smoke::new();
    for path in [
        ":memory:",
        "file::memory:?cache=shared",
        "file:test?mode=memory",
    ] {
        s.history = Path::new(path).to_owned();
        s.reject();
    }
}

#[test]
fn incompatible_tables_and_suppressed_writes_stop_the_round() {
    for schema in [
        "CREATE TABLE events(event TEXT NOT NULL, id TEXT PRIMARY KEY);",
        "CREATE TABLE events(id TEXT PRIMARY KEY, event TEXT NOT NULL);
         CREATE TRIGGER skip_close BEFORE INSERT ON events
         WHEN json_extract(NEW.event, '$.kind')='closed' BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TABLE events(id TEXT PRIMARY KEY, event TEXT NOT NULL CHECK(json_extract(event, '$.kind')!='closed'));",
    ] {
        let s = Smoke::new();
        let db = Connection::open(&s.history).unwrap();
        db.execute_batch(
            "PRAGMA user_version=1;
            CREATE TABLE owner(repository TEXT PRIMARY KEY);
            INSERT INTO owner VALUES ('client-a');",
        )
        .unwrap();
        db.execute_batch(schema).unwrap();
        s.reject();
        assert_eq!(
            db.query_row("SELECT count(*) FROM events", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn repository_identity_does_not_inherit_sqlite_collation() {
    for (collation, owner) in [
        ("NOCASE", "CLIENT-A"),
        ("RTRIM", "client-a "),
        ("BINARY", "CLIENT-A"),
    ] {
        let s = Smoke::new();
        let db = Connection::open(&s.history).unwrap();
        db.execute_batch(&format!(
            "PRAGMA user_version=1;
            CREATE TABLE owner(repository TEXT PRIMARY KEY COLLATE {collation});
            CREATE TABLE events(id TEXT PRIMARY KEY, event TEXT NOT NULL);"
        ))
        .unwrap();
        db.execute("INSERT INTO owner VALUES (?)", [owner]).unwrap();
        let before = fs::read(&s.history).unwrap();
        s.reject();
        assert_eq!(fs::read(&s.history).unwrap(), before);
    }
}
