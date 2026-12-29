use super::*;

// Keep identifiers and the resolved settings, never instructions, source
// contents, candidate labels, filenames or the operator's complete catalog.
pub fn describe(o: &mut Value, plan: &Value, brief: &Value, checks: &[Value]) {
    let mut artifacts = BTreeSet::new();
    let mut assignments = plan["jobs"].clone();
    let mut jobs = json!({});
    let eligible = checks.iter().all(|c| c["outcome"] == "passed");
    let rules = plan["checks"].as_array().unwrap();
    for (aid, job) in assignments.as_object_mut().unwrap() {
        job.as_object_mut().unwrap().remove("instructions");
        if eligible {
            jobs[aid] = json!({"job":digest(&json!([o["round_id"], aid])),"assignment":aid});
        }
        job["required"] = json!(job["purpose"] == "review");
        job["tools"] = json!([]);
        job["selection"] = json!("exact-policy-path");
        job["evidence"] = json!("complete-assessment");
        job["trigger"] = o["trigger"].clone();
        job["rules"] = rules
            .iter()
            .filter(|rule| {
                rule["assignments"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(aid))
            })
            .map(|r| {
                artifacts.insert(r["artifact"].as_str().unwrap());
                json!({"check":r["check"],"artifact":r["artifact"],"scope":r["scope"],
                    "source":r["source"],"version":o["versions"]["policy"]})
            })
            .collect();
    }
    let change_type = if artifacts
        .iter()
        .any(|id| !matches!(*id, "code" | "offer" | "campaign" | "requirement"))
    {
        "unknown"
    } else {
        match (artifacts.contains("code"), artifacts.len()) {
            (false, _) => "documents",
            (true, 1) => "code",
            _ => "mixed",
        }
    };
    o["measurements"] = json!({"source":"synthetic","product":o["repository"],"revision":brief["revision"],
        "change_type":change_type,"artifacts":artifacts,"files":rules.len(),"inventory":"declared",
        "area":"unknown","language":"unknown","risk":"unknown","complexity":"unknown",
        "added_lines":"unknown","removed_lines":"unknown","context_tokens":"unknown","context_bytes":"unknown",
        "author_model":"unknown","skipped":[],"inapplicable":[]});
    o["assignments"] = assignments;
    o["jobs"] = jobs;
}

fn missing(v: &Value) -> bool {
    matches!(v.as_str(), Some("unknown" | "unsupported" | "inapplicable"))
}
pub(super) fn count(v: &Value) -> Result<()> {
    if !missing(v) {
        number(v)?;
    }
    Ok(())
}
pub fn workload(o: &mut Value, work: &Value) -> Result<()> {
    let mut classified = BTreeSet::new();
    for (k, v) in mapping(work)? {
        match k.as_str() {
            "product" | "area" | "language" | "risk" | "complexity" => {
                key(v)?;
            }
            "author_model" => {
                fields(v, "id revision verification")?;
                for part in v.as_object().unwrap().values() {
                    key(part)?;
                }
            }
            "inventory" => require(
                matches!(v.as_str(), Some("complete" | "partial" | "unknown")),
                "invalid inventory",
            )?,
            "added_lines" | "removed_lines" | "context_tokens" | "context_bytes" => count(v)?,
            "skipped" | "inapplicable" => {
                if *v != json!([]) {
                    for role in names(v)? {
                        require(
                            classified.insert(role)
                                && !o["assignments"]
                                    .as_object()
                                    .unwrap()
                                    .values()
                                    .any(|j| j["role"] == role),
                            "conflicting role classification",
                        )?;
                    }
                }
            }
            _ => return Err("unknown workload field".into()),
        }
        o["measurements"][k] = v.clone();
    }
    Ok(())
}

// Input and output never overlap. A reported total must cover at least
// the larger counter in each pair. With unknown overlap and no total,
// reserve conservatively as though the counters were disjoint.
fn token_bound(v: &Value, overlap: bool) -> u64 {
    let pair = |primary: &str, detail: &str| {
        let a = v[primary].as_u64().unwrap_or(0);
        let b = v[detail].as_u64().unwrap_or(0);
        if overlap { a.max(b) } else { a + b }
    };
    pair("input", "cached") + pair("output", "reasoning")
}

pub fn unmeasured_tokens(v: &Value) -> u64 {
    token_bound(v, v["overlap"] == true)
}

pub fn usage(v: &Value) -> Result<()> {
    for (k, n) in fields(
        v,
        "input output cached reasoning total overlap queue_ms processing_ms elapsed_ms feedback_ms subscription_cents infrastructure_cents local",
    )? {
        match k.as_str() {
            "overlap" => require(n.is_boolean() || missing(n), "invalid overlap")?,
            "local" if !missing(n) => {
                fields(n, "weights quantization runtime hardware_class compute_ms")?;
                for label in ["weights", "quantization", "runtime"] {
                    key(&n[label])?;
                }
                require(
                    matches!(
                        n["hardware_class"].as_str(),
                        Some("cpu" | "gpu" | "accelerator" | "unknown")
                    ),
                    "invalid hardware class",
                )?;
                count(&n["compute_ms"])?;
            }
            _ => count(n)?,
        }
    }
    if let Some(total) = v["total"].as_u64() {
        let minimum = token_bound(v, v["overlap"] != false);
        require(total >= minimum, "inconsistent token total")?;
    }
    Ok(())
}

pub fn settings(v: &Value) -> Result<()> {
    if missing(v) {
        return Ok(());
    }
    for (k, n) in mapping(v)? {
        match k.as_str() {
            "max_output_tokens" => {
                positive(n)?;
            }
            "temperature" => require(
                n.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)),
                "invalid temperature",
            )?,
            "reasoning" => require(n == "low" || n == "high", "invalid reasoning")?,
            _ => return Err("invalid effective setting".into()),
        }
    }
    Ok(())
}
