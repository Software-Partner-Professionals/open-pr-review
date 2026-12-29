//! Schema 1 remains readable on rollback. Seal the ordered prefix, including
//! smoke rows. Only a complete legacy smoke transaction may extend it unsealed.
use crate::{Result, contract::*};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;

fn unique() -> String {
    Uuid::new_v4().simple().to_string()
}
fn schema(tx: &Transaction, repository: &str, create: bool) -> Result<()> {
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        0 if create => {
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
           AND EXISTS (SELECT 1 FROM pragma_index_list('events') idx, pragma_index_xinfo(idx.name) col
                       WHERE idx.origin='pk' AND col.name='id' AND col.coll='BINARY' AND col.[key]=1)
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
    require(
        tx.query_one("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))? == "ok",
        "corrupt history",
    )?;
    Ok(())
}

pub struct Log {
    pub id: String,
    pub events: Vec<Value>,
}
impl Log {
    pub fn push(&mut self, round: &str, run: &str, kind: &str, data: Value) {
        self.events.push(json!({"schema":1,"event_id":unique(),"at":Utc::now().to_rfc3339_opts(SecondsFormat::Micros,false),
           "run_id":run,"round_id":round,"kind":kind,"data":data}));
    }
}

fn digest_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn smoke_uuid(value: &Value) -> Result<()> {
    let raw = key(value)?;
    let uuid = Uuid::parse_str(raw)?;
    require(
        uuid.get_version_num() == 4
            && uuid.get_variant() == uuid::Variant::RFC4122
            && uuid.simple().to_string() == raw,
        "invalid smoke UUID",
    )
}

// A legacy writer did not seal its rows. Check both the structure and the
// internal evidence before adopting the group. No current policy is needed.
fn legacy_open(o: &Value, repository: &str) -> Result<()> {
    fields(
        o,
        "schema repository change_id comparison_id versions limits trigger run_id round_id checks clarification required",
    )?;
    require(
        o["schema"] == 1
            && o["repository"] == repository
            && matches!(key(&o["trigger"])?, "initial" | "push" | "suggestion"),
        "invalid smoke identity",
    )?;
    key(&o["change_id"])?;
    let comparison = key(&o["comparison_id"])?;
    for v in fields(&o["versions"], "skill script policy catalog requirements")?.values() {
        key(v)?;
    }
    require(
        o["versions"]["skill"] == o["versions"]["script"]
            && matches!(
                o["versions"]["script"].as_str(),
                Some("0.1.0-smoke.1" | "0.1.0-smoke.2")
            ),
        "unknown smoke release",
    )?;
    let smoke_two = o["versions"]["script"] == "0.1.0-smoke.2";
    if smoke_two {
        require(digest_id(comparison), "invalid smoke comparison")?;
        smoke_uuid(&o["run_id"])?;
        smoke_uuid(&o["round_id"])?;
    }
    for v in fields(
        &o["limits"],
        "rounds requests tokens usd_cents deadline_seconds",
    )?
    .values()
    {
        positive(v)?;
    }
    if o["clarification"] != json!([]) {
        names(&o["clarification"])?;
    }
    let mut scopes = BTreeSet::new();
    let required = mapping(&o["required"])?;
    require(
        required.len() as u64 <= positive(&o["limits"]["requests"])?,
        "invalid smoke limits",
    )?;
    for (aid, list) in required {
        id(aid)?;
        scopes.extend(names(list)?);
    }
    for pin in o["checks"].as_array().ok_or("missing smoke checks")? {
        fields(pin, "check scope")?;
        key(&pin["check"])?;
        let scope = key(&pin["scope"])?;
        require(
            (!smoke_two || digest_id(scope)) && scopes.remove(scope),
            "unexpected smoke scope",
        )?;
    }
    require(scopes.is_empty(), "missing required scope")
}

fn legacy_check(d: &Value, clarify: bool, masked: bool) -> Result<()> {
    fields(d, "check scope source artifact op outcome reason")?;
    key(&d["source"])?;
    key(&d["artifact"])?;
    let op = key(&d["op"])?;
    let r = &d["reason"];
    if clarify {
        return require(
            matches!(op, "at_most" | "same_items" | "citation")
                && d["outcome"] == "skipped"
                && r == "clarification",
            "invalid skipped check",
        );
    }
    let passed = match op {
        "at_most" => {
            fields(r, "observed maximum")?;
            positive(&r["observed"])? <= positive(&r["maximum"])?
        }
        "same_items" => {
            fields(r, "count_matches missing extra")?;
            let missing = if r["missing"] == json!([]) {
                vec![]
            } else {
                names(&r["missing"])?
            };
            let extra = r["extra"].as_array().ok_or("missing extras")?;
            // Smoke consumes a required item on its first appearance.
            // Duplicates may be extra, but a missing item never can.
            let absent: BTreeSet<_> = missing
                .iter()
                .map(|id| {
                    if masked {
                        digest(&json!(id))
                    } else {
                        id.to_string()
                    }
                })
                .collect();
            let mut previous = None;
            for item in extra {
                let id = key(item)?;
                require(!absent.contains(id), "missing item also recorded as extra")?;
                // Masking preserves the order of the original IDs.
                require(
                    masked || previous <= Some(id),
                    "unexpected extra item order",
                )?;
                previous = Some(id);
            }
            require(
                missing.is_sorted() && r["count_matches"] == (missing.len() == extra.len()),
                "conflicting item counts",
            )?;
            missing.is_empty() && extra.is_empty()
        }
        "citation" => {
            fields(r, "section_present current_reference")?;
            require(
                r["section_present"].is_boolean() && r["current_reference"].is_boolean(),
                "invalid citation",
            )?;
            r["section_present"] == true && r["current_reference"] == true
        }
        _ => return Err("invalid smoke operation".into()),
    };
    require(
        d["outcome"] == if passed { "passed" } else { "failed" },
        "conflicting check evidence",
    )
}

fn legacy(rows: &[Value], repository: &str) -> Result<()> {
    let mut tail = rows;
    while let Some(first) = tail.first() {
        let o = &first["data"];
        legacy_open(o, repository)?;
        let pins = o["checks"].as_array().ok_or("missing smoke evidence")?;
        require(
            first["kind"] == "opened" && tail.len() >= pins.len() + 2,
            "missing smoke history",
        )?;
        let (group, rest) = tail.split_at(pins.len() + 2);
        tail = rest;
        for e in group {
            let envelope = "schema event_id at run_id round_id kind data";
            if e.get("masked").is_some() {
                fields(e, &format!("{envelope} masked"))?;
                require(
                    e["masked"] == true && matches!(e["kind"].as_str(), Some("checked" | "closed")),
                    "invalid mask",
                )?;
            } else {
                fields(e, envelope)?;
            }
            if o["versions"]["script"] == "0.1.0-smoke.2" {
                smoke_uuid(&e["event_id"])?;
            } else {
                key(&e["event_id"])?;
            }
            let at =
                chrono::DateTime::parse_from_rfc3339(e["at"].as_str().ok_or("missing timestamp")?)?;
            require(
                at.offset().local_minus_utc() == 0
                    && e["run_id"] == o["run_id"]
                    && e["round_id"] == o["round_id"],
                "invalid smoke event",
            )?;
        }
        let last = group.last().unwrap();
        let mut checks = vec![];
        let mut masked = false;
        for (event, pin) in group[1..].iter().zip(pins) {
            let d = &event["data"];
            require(
                event["kind"] == "checked"
                    && d["scope"] == pin["scope"]
                    && d["check"] == pin["check"],
                "missing check",
            )?;
            legacy_check(d, o["clarification"] != json!([]), event["masked"] == true)?;
            if d["reason"]["extra"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty())
            {
                require(
                    event["masked"] == last["masked"],
                    "inconsistent smoke masks",
                )?;
            }
            if event["masked"] == true {
                let extra = d["reason"]["extra"]
                    .as_array()
                    .ok_or("missing masked IDs")?;
                require(
                    !extra.is_empty() && extra.iter().all(|v| v.as_str().is_some_and(digest_id)),
                    "invalid masked IDs",
                )?;
                masked = true;
            }
            checks.push(d.clone());
        }
        require(
            last["kind"] == "closed"
                && (last["masked"] == true) == masked
                && last["data"] == crate::smoke::close(o, &checks),
            "conflicting smoke close",
        )?;
    }
    Ok(())
}

fn read_log(tx: &Transaction, repository: &str, create: bool) -> Result<(Log, String, usize)> {
    let app: u32 = tx.query_one("PRAGMA application_id", [], |r| r.get(0))?;
    let (history_id, n, seal): (String, usize, String) = match app {
        0 if create => {
            tx.execute_batch("CREATE TABLE history_anchor(history_id TEXT PRIMARY KEY, entries INTEGER NOT NULL, seal TEXT NOT NULL);
                PRAGMA application_id=1380731953;")?;
            let id = unique();
            let seal = digest(&json!([repository, id]));
            tx.execute(
                "INSERT INTO history_anchor VALUES(?,0,?)",
                params![id, seal],
            )?;
            (id, 0, seal)
        }
        1380731953 => {
            require(tx.query_one("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND tbl_name='history_anchor')",[],|r|r.get(0))?,"invalid anchor")?;
            tx.query_one(
                "SELECT history_id,entries,seal FROM history_anchor",
                [],
                |r| Ok((r.get(0)?, r.get::<_, u32>(1)? as usize, r.get(2)?)),
            )?
        }
        _ => return Err("missing or incompatible history anchor".into()),
    };
    id(&history_id)?;
    let mut sum = digest(&json!([repository, history_id]));
    let mut events = vec![];
    let mut ids = BTreeSet::new();
    let mut rounds = BTreeSet::new();
    let mut statement = tx.prepare("SELECT id,event FROM events ORDER BY rowid")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let raw: String = row.get(1)?;
        let event = parse(raw.as_bytes().to_vec())?;
        require(
            event["schema"] == 1
                && event["event_id"] == name
                && ids.insert(name)
                && event["at"].is_string(),
            "corrupt event",
        )?;
        let round = key(&event["round_id"])?;
        if event["kind"] == "opened" {
            require(rounds.insert(round.to_owned()), "duplicate round")?;
        }
        key(&event["run_id"])?;
        if events.len() == n {
            require(sum == seal, "corrupt history")?;
        }
        sum = digest(&json!([sum, raw]));
        events.push(event);
    }
    require(
        events.len() > n || (events.len() == n && sum == seal),
        "missing or corrupt history",
    )?;
    legacy(&events[n..], repository)?;
    Ok((
        Log {
            id: history_id,
            events,
        },
        sum,
        n,
    ))
}

pub fn transaction(
    path: &Path,
    repository: &str,
    create: bool,
    action: impl FnOnce(&mut Log) -> Result<Value>,
) -> Result<Value> {
    require(
        !path.as_os_str().is_empty()
            && path != Path::new(":memory:")
            && !path.as_os_str().as_encoded_bytes().starts_with(b"file:"),
        "history requires a plain file",
    )?;
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let absolute = std::path::absolute(path)?;
    // POSIX temporary directories can have a symlinked prefix.
    let directory = absolute
        .parent()
        .ok_or("missing history directory")?
        .canonicalize()?;
    let mut db = Connection::open_with_flags(
        directory.join(absolute.file_name().ok_or("missing history filename")?),
        flags,
    )?;
    db.execute_batch("PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    schema(&tx, repository, create)?;
    let (mut log, mut sum, sealed) = read_log(&tx, repository, create)?;
    let start = log.events.len();
    let answer = action(&mut log)?;
    for e in &log.events[start..] {
        let raw = e.to_string();
        require(
            tx.execute(
                "INSERT OR ABORT INTO events(id,event) VALUES(?,?)",
                params![key(&e["event_id"])?, raw],
            )? == 1,
            "failed history write",
        )?;
        sum = digest(&json!([sum, raw]));
    }
    if sealed != log.events.len() {
        require(
            tx.execute(
                "UPDATE OR ABORT history_anchor SET entries=?,seal=? WHERE history_id=?",
                params![u32::try_from(log.events.len())?, sum, log.id],
            )? == 1,
            "failed history seal",
        )?;
        // Verify the exact ordered prefix before exposing a close. A
        // legacy schema must never silently replace an earlier event.
        let (_, readback, count) = read_log(&tx, repository, false)?;
        require(
            count == log.events.len() && readback == sum,
            "incomplete history commit",
        )?;
    }
    tx.commit()?;
    Ok(answer)
}

// A same_items mismatch contains untrusted identifiers in both the
// assertion and its blocker. Keep multiplicity without storing the names.
pub fn mask_extras(data: &mut Value) -> bool {
    let mut masked = false;
    for path in ["/reason/extra", "/evidence/extra"] {
        if let Some(items) = data.pointer_mut(path).and_then(Value::as_array_mut) {
            for item in items {
                *item = json!(digest(item));
                masked = true;
            }
        }
    }
    for collection in ["checks", "blockers"] {
        if let Some(rows) = data.get_mut(collection).and_then(Value::as_array_mut) {
            for row in rows {
                masked |= mask_extras(row);
            }
        }
    }
    masked
}

pub fn smoke(path: &Path, opened: &Value, checks: &[Value], result: &Value) -> Result<()> {
    transaction(path, key(&opened["repository"])?, true, |log| {
        let run = key(&opened["run_id"])?;
        let round = key(&opened["round_id"])?;
        log.push(round, run, "opened", opened.clone());
        for (kind, data) in checks
            .iter()
            .map(|c| ("checked", c))
            .chain([("closed", result)])
        {
            let mut stored = data.clone();
            let masked = mask_extras(&mut stored);
            log.push(round, run, kind, stored);
            if masked {
                log.events.last_mut().unwrap()["masked"] = json!(true);
            }
        }
        Ok(Value::Null)
    })?;
    Ok(())
}
