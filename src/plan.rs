//! Resolve job settings from trusted inputs before processing observations.
use crate::{RELEASE, Result, contract::*, skill_root};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

pub(crate) fn roles() -> Result<Value> {
    let root = skill_root()?;
    let skill = fs::read_to_string(root.join("SKILL.md"))?;
    let metadata = skill
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .ok_or("invalid skill")?
        .0;
    require(
        metadata.lines().any(|s| s == "name: review-loop"),
        "invalid skill",
    )?;
    let version = format!("  version: \"{RELEASE}\"");
    require(
        metadata
            .lines()
            .filter(|s| s.trim_start().starts_with("version:"))
            .eq([version.as_str()]),
        "skill mismatch",
    )?;
    read(&root.join("references/roles.json"))
}

fn connection(model: &Value) -> Result<(&'static str, &'static str)> {
    match key(&model["connection"])? {
        "east" => Ok(("east-1", "reasoning")),
        "west" => Ok(("west-2", "temperature")),
        _ => Err("unknown connection".into()),
    }
}

fn validate_catalog(catalog: &Value) -> Result<()> {
    for (alias, m) in mapping(&catalog["models"])? {
        id(alias)?;
        fields(m, "version connection id enabled modes settings price")?;
        for field in ["version", "id", "price"] {
            key(&m[field])?;
        }
        let (_, setting) = connection(m)?;
        require(
            m["enabled"].is_boolean()
                && names(&m["modes"])?
                    .iter()
                    .all(|&mode| mode == "sync" || (mode == "batch" && m["connection"] == "east")),
            "invalid model or mode",
        )?;
        require(
            m["settings"] == json!([]) || names(&m["settings"])? == [setting],
            "unsupported capability",
        )?;
    }
    for (alias, p) in mapping(&catalog["profiles"])? {
        id(alias)?;
        fields(p, "version model settings")?;
        key(&p["version"])?;
        let model = &catalog["models"][key(&p["model"])?];
        let supported = model["settings"].as_array().ok_or("unknown model")?;
        let settings = mapping(&p["settings"])?;
        require(
            settings
                .keys()
                .all(|k| k == "max_output_tokens" || supported.iter().any(|s| s == k)),
            "unsupported setting",
        )?;
        require(
            positive(&p["settings"]["max_output_tokens"])? <= 8192,
            "invalid output limit",
        )?;
        if let Some(r) = settings.get("reasoning") {
            require(r == "low" || r == "high", "unsupported reasoning")?;
        }
        if let Some(t) = settings.get("temperature") {
            require(
                t.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)),
                "invalid temperature",
            )?;
        }
    }
    Ok(())
}

fn routes<'a>(
    policy: &'a Value,
    catalog: &Value,
    roles: &Value,
) -> Result<BTreeMap<&'a str, Value>> {
    validate_catalog(catalog)?;
    let mut resolved = BTreeMap::new();
    for (aid, a) in mapping(&policy["assignments"])? {
        id(aid)?;
        fields(a, "version role profile mode purpose")?;
        key(&a["version"])?;
        let instructions = roles.get(key(&a["role"])?).ok_or("unknown role")?;
        let p = catalog["profiles"]
            .get(key(&a["profile"])?)
            .ok_or("unknown profile")?;
        let m = &catalog["models"][key(&p["model"])?];
        require(
            m["enabled"] == true
                && m["modes"]
                    .as_array()
                    .is_some_and(|modes| modes.contains(&a["mode"])),
            "disabled model or unsupported mode",
        )?;
        require(
            a["purpose"] == "evaluation" || (a["purpose"] == "review" && a["mode"] == "sync"),
            "review requires sync",
        )?;
        require(
            positive(&p["settings"]["max_output_tokens"])?
                <= positive(&policy["limits"]["tokens"])?,
            "token limit exceeded",
        )?;
        let mut job = json!({
            "instruction_version":digest(instructions),"instructions":instructions,
            "connection":m["connection"],"connection_version":connection(m)?.0,
            "adapter":"fixture","adapter_version":"fixture-1","profile_version":p["version"],
            "model":p["model"],"model_id":m["id"],"model_version":m["version"],
            "price_version":m["price"],"settings":p["settings"],
            "scope":[],"sources":[],"artifacts":[]
        });
        job.as_object_mut()
            .unwrap()
            .extend(a.as_object().unwrap().clone());
        resolved.insert(aid.as_str(), job);
    }
    Ok(resolved)
}

fn validate_rule(path: &str, rule: &Value, sources: &Value) -> Result<()> {
    for part in path.split('/') {
        id(part)?;
    }
    fields(rule, "artifact check op source assignments")?;
    key(&rule["artifact"])?;
    key(&rule["check"])?;
    let source = &sources[key(&rule["source"])?];
    match key(&rule["op"])? {
        "at_most" => {
            positive(source)?;
        }
        "same_items" => {
            names(source)?;
        }
        "citation" => {
            key(source)?;
        }
        _ => return Err("unknown check operation".into()),
    }
    Ok(())
}

fn validate_observation(op: &Value, value: &Value) -> Result<()> {
    if op == "at_most" {
        positive(value)?;
    } else if op == "same_items" {
        for item in value.as_array().ok_or("expected an item list")? {
            key(item)?;
        }
    } else {
        fields(value, "section citation")?;
        require(
            value["section"].is_boolean() && value["citation"].is_string(),
            "expected a section flag and citation ID",
        )?;
    }
    Ok(())
}

pub fn resolve(
    policy: &Value,
    catalog: &Value,
    inventory: &BTreeSet<&str>,
    brief: Option<&Value>,
) -> Result<Value> {
    let roles = roles()?;
    fields(
        policy,
        "schema version release catalog_version repository requirements clarification limits sources assignments rules",
    )?;
    fields(catalog, "schema version models profiles")?;
    require(
        policy["schema"] == 1 && catalog["schema"] == 1,
        "unknown schema",
    )?;
    require(
        policy["release"] == RELEASE && policy["catalog_version"] == key(&catalog["version"])?,
        "release or catalog mismatch",
    )?;
    if policy["clarification"] != json!([]) {
        names(&policy["clarification"])?;
    }
    let limits = &policy["limits"];
    for n in fields(limits, "rounds requests tokens usd_cents deadline_seconds")?.values() {
        positive(n)?;
    }
    let resolved = routes(policy, catalog, &roles)?;
    let rules = mapping(&policy["rules"])?;
    mapping(&policy["sources"])?;
    require(
        inventory.iter().all(|p| rules.contains_key(*p)),
        "unapproved artifact",
    )?;
    let mut jobs = BTreeMap::new();
    let mut checks = vec![];
    for (path, rule) in rules {
        validate_rule(path, rule, &policy["sources"])?;
        let aids = names(&rule["assignments"])?;
        require(
            aids.iter().all(|a| resolved.contains_key(a))
                && aids.iter().any(|a| resolved[a]["purpose"] == "review"),
            "missing required reviewer",
        )?;
        if !inventory.contains(path.as_str()) {
            continue;
        }
        if let Some(b) = brief {
            validate_observation(&rule["op"], &b["artifacts"][path])?;
        }
        let scope = json!(digest(&json!(path)));
        let mut check = rule.clone();
        check["scope"] = scope.clone();
        check["path"] = json!(path);
        checks.push(check);
        for aid in aids {
            let job = jobs.entry(aid).or_insert_with(|| resolved[aid].clone());
            for (field, v) in [
                ("scope", &scope),
                ("sources", &rule["source"]),
                ("artifacts", &rule["artifact"]),
            ] {
                let values = job[field].as_array_mut().unwrap();
                if !values.contains(v) {
                    values.push(v.clone());
                }
            }
        }
    }
    let mut required = BTreeMap::new();
    let mut tokens = 0;
    for (aid, job) in &jobs {
        if job["purpose"] == "review" {
            required.insert(*aid, &job["scope"]);
            tokens += positive(&job["settings"]["max_output_tokens"])?;
        }
    }
    require(
        required.len() as u64 <= positive(&limits["requests"])?
            && tokens <= positive(&limits["tokens"])?,
        "required work exceeds request or token limit",
    )?;
    let versions = json!({"skill":RELEASE,"script":RELEASE,"policy":key(&policy["version"])?,
        "catalog":catalog["version"],"requirements":key(&policy["requirements"])?});
    let mut identity = vec![&versions, &roles, policy, catalog];
    let mut result = json!({"schema":1,"repository":key(&policy["repository"])?,"versions":versions,
        "limits":limits,"clarification":policy["clarification"],"required":required,"jobs":jobs,"checks":checks});
    if let Some(b) = brief {
        identity.extend([&b["revision"], &b["label"], &b["artifacts"]]);
        result["change_id"] = json!(key(&b["change_id"])?);
        result["trigger"] = b["trigger"].clone();
        result["comparison_id"] = json!(digest(&json!(identity)));
    } else {
        result["configuration_sha256"] = json!(digest(&json!(identity)));
    }
    Ok(result)
}

pub fn plan(policy: &Value, catalog: &Value, brief: &Value) -> Result<Value> {
    require(brief.get("label").is_some(), "missing required label")?;
    fields(brief, "schema change_id revision trigger artifacts label")?;
    key(&brief["label"])?;
    require(brief["schema"] == 1, "unknown schema")?;
    require(
        matches!(key(&brief["trigger"])?, "initial" | "push" | "suggestion"),
        "invalid trigger",
    )?;
    key(&brief["revision"])?;
    let inventory = mapping(&brief["artifacts"])?
        .keys()
        .map(String::as_str)
        .collect();
    resolve(policy, catalog, &inventory, Some(brief))
}
