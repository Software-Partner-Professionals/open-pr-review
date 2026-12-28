//! Frozen brief 1. Only static, non-disclosing reasons may escape this module.
use crate::{
    Checked,
    branch_snapshot::{self, Context, Snapshot},
    contract,
    patch_inventory::{self, Pair},
    plan,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use icu_normalizer::ComposingNormalizer;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const INVALID: &str = "invalid or unavailable operator input";
const DENIED: &str = "denied or unreadable input";
const LIMIT: &str = "input exceeds byte limit";
const PINS: &str = "missing or invalid baseline pins";

fn hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

// Resolve every component relative to an open directory. O_NONBLOCK prevents
// a named pipe from stalling the type check.
fn opened(path: &Path, directory: bool) -> io::Result<File> {
    let mut file = File::open("/")?;
    let mut parts = path.components().peekable();
    if parts.next() != Some(Component::RootDir) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
        if directory || parts.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        file = openat(&file, name, flags, Mode::empty())?.into();
    }
    Ok(file)
}

fn read(path: &Path, limit: usize, empty: bool) -> Checked<Vec<u8>> {
    let file = opened(path, false).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            "missing required input"
        } else {
            DENIED
        }
    })?;
    let meta = file.metadata().map_err(|_| DENIED)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err("denied input type");
    }
    if meta.len() > limit as u64 {
        return Err(LIMIT);
    }
    let mut data = vec![];
    file.take(meta.len() + 1)
        .read_to_end(&mut data)
        .map_err(|_| DENIED)?;
    if data.len() as u64 != meta.len() || (!empty && data.is_empty()) {
        return Err("empty or changing input");
    }
    Ok(data)
}

fn control(path: &Path) -> Checked<Value> {
    contract::parse(read(path, usize::MAX, false).map_err(|_| INVALID)?).map_err(|_| INVALID)
}

fn absolute(path: &Path) -> Checked<PathBuf> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(INVALID);
    }
    std::path::absolute(path).map_err(|_| INVALID)
}

fn comparable(path: &Path) -> Checked<PathBuf> {
    // Expand case pairs such as ẞ / ß / ss and avoid context-sensitive final
    // sigma. Dotless i stays distinct under default (non-Turkic) folding.
    let mut text = String::new();
    for ch in path.to_str().ok_or(INVALID)?.chars() {
        if ch == 'ı' {
            text.push(ch);
        } else {
            text.extend(
                ch.to_lowercase()
                    .flat_map(char::to_uppercase)
                    .flat_map(char::to_lowercase),
            );
        }
    }
    Ok(PathBuf::from(
        ComposingNormalizer::new_nfc().normalize(&text).as_ref(),
    ))
}

// Filesystem aliases need not match Unicode case rules. Check each operator
// ancestor by device and inode without opening INPUT or following links.
fn aliases_input(root: &Path, path: &Path) -> io::Result<bool> {
    let (Some(parent), Some(name)) = (root.parent(), root.file_name()) else {
        return Ok(true);
    };
    let parent = opened(parent, true)?;
    let input = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let mut dir = File::open("/")?;
    for part in path.components().skip(1) {
        let name = part.as_os_str();
        let entry = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if (input.st_dev, input.st_ino) == (entry.st_dev, entry.st_ino) {
            return Ok(true);
        }
        if FileType::from_raw_mode(entry.st_mode) != FileType::Directory {
            break;
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
        dir = openat(&dir, name, flags, Mode::empty())?.into();
    }
    Ok(false)
}

fn outside(root: &Path, path: &Path) -> Checked<PathBuf> {
    const INSIDE: &str = "operator files must be outside input";
    let path = absolute(path)?;
    if comparable(&path)?.starts_with(comparable(root)?) {
        return Err(INSIDE);
    }
    match aliases_input(root, &path) {
        Ok(true) => Err(INSIDE),
        Ok(false) => Ok(path),
        // A missing root or operator path is checked when its read is due.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(_) => Err(DENIED),
    }
}

#[test]
fn operator_ancestry_stops_at_the_input_directory() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let input = parent.join("proposal");
    let trusted = parent.join("trusted");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&trusted).unwrap();
    assert!(aliases_input(&input, &input.join("unread/policy.json")).unwrap());
    assert!(aliases_input(&input, &input).unwrap());
    assert!(!aliases_input(&input, &trusted).unwrap());
}

fn catalog_path(root: &Path, config: &Path) -> Checked<PathBuf> {
    let path = outside(root, &config.join("catalog.json"))?;
    if !path.is_symlink() {
        return Ok(path);
    }
    // A single trusted catalog link may refer to a sibling operator bundle.
    let link = fs::read_link(path).map_err(|_| INVALID)?;
    let mut dest = PathBuf::new();
    for part in absolute(config)?.join(link).components() {
        match part {
            Component::ParentDir => {
                dest.pop();
            }
            Component::CurDir => {}
            _ => dest.push(part),
        }
    }
    outside(root, &dest)
}

struct Authorized<'a> {
    plan: Value,
    expected: Vec<Pair<'a>>,
    context: Context<'a>,
    limit: usize,
    branch: Option<[&'a str; 2]>,
}

fn authorize<'a>(spec: &'a Value, policy: &Value, catalog: &Value) -> Checked<Authorized<'a>> {
    contract::fields(spec,"schema version change_id label mode target topic expected context read_change allow_read transmit max_bytes baselines").map_err(|_|INVALID)?;
    if spec["schema"] != 1 {
        return Err(INVALID);
    }
    for field in ["version", "change_id", "label"] {
        contract::key(&spec[field]).map_err(|_| INVALID)?;
    }
    let limit = contract::positive(&spec["max_bytes"]).map_err(|_| INVALID)? as usize;
    if spec["read_change"] != true || spec["transmit"] != false {
        return Err("denied permission");
    }
    let refs = [
        spec["target"].as_str().ok_or(INVALID)?,
        spec["topic"].as_str().ok_or(INVALID)?,
    ];
    let branch = match spec["mode"].as_str() {
        Some("branch")
            if refs
                .iter()
                .all(|r| r.starts_with("refs/heads/") && r.len() > 11 && !r.contains('\n')) =>
        {
            Some(refs)
        }
        Some("patch") => {
            for name in refs {
                contract::id(name).map_err(|_| INVALID)?;
            }
            None
        }
        _ => return Err(INVALID),
    };
    let expected = spec["expected"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or(INVALID)?;
    let mut pairs = Vec::new();
    for item in expected {
        let [a, b] = item.as_array().ok_or(INVALID)?.as_slice() else {
            return Err(INVALID);
        };
        if [a, b].iter().any(|v| !v.is_null() && !v.is_string()) {
            return Err(INVALID);
        }
        pairs.push((a.as_str(), b.as_str()));
    }
    let paths = patch_inventory::paths(&pairs)?;
    let mut context = BTreeMap::new();
    for (name, side) in spec["context"].as_object().ok_or(INVALID)? {
        context.insert(name.as_str(), side.as_str().ok_or(INVALID)?);
    }
    let required: BTreeSet<_> = paths.iter().chain(context.keys()).copied().collect();
    let grants = spec["allow_read"].as_array().ok_or(INVALID)?;
    if grants.len() != required.len()
        || grants
            .iter()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>()
            != required
    {
        return Err("denied required path");
    }
    for path in required {
        for part in path.split('/') {
            contract::id(part).map_err(|_| INVALID)?;
        }
    }
    if context.values().any(|&v| {
        if branch.is_some() {
            !matches!(v, "head" | "base")
        } else {
            v != "supplied"
        }
    }) {
        return Err(INVALID);
    }
    let mut plan = plan::resolve(policy, catalog, &paths, None).map_err(|_| INVALID)?;
    if plan["clarification"] != json!([]) {
        return Err("clarify requirements before freezing");
    }
    let mut selected = json!({});
    let mut citation_sources = BTreeSet::new();
    let mut docs = BTreeSet::new();
    for rule in plan["checks"].as_array().ok_or(INVALID)? {
        let source = rule["source"].as_str().ok_or(INVALID)?;
        let value = &policy["sources"][source];
        selected[source] = value.clone();
        if rule["op"] == "citation" {
            citation_sources.insert(source);
            docs.insert(value.as_str().ok_or(INVALID)?);
        }
    }
    let pins = spec["baselines"].as_object().ok_or(PINS)?;
    if pins.len() != citation_sources.len()
        || !pins.keys().map(String::as_str).eq(docs)
        || !pins.values().all(|v| v.as_str().is_some_and(hash))
    {
        return Err(PINS);
    }
    plan["versions"]["contract"] = json!(1);
    plan["versions"]["freeze"] = json!("freeze-1");
    plan["versions"]["scope"] = spec["version"].clone();
    plan["change_id"] = spec["change_id"].clone();
    plan["scope"] = spec.clone();
    plan["sources"] = selected;
    Ok(Authorized {
        plan,
        expected: pairs,
        context,
        limit,
        branch,
    })
}

fn encode(data: &[u8]) -> Value {
    json!({"bytes":data.len(),"sha256":contract::sha256(data),"base64":STANDARD.encode(data)})
}

fn snapshot(root: &Path, scope: &Authorized<'_>, limit: usize) -> Checked<Snapshot> {
    let raw = if let Some(refs) = scope.branch {
        let _dir = opened(root, true).map_err(|_| "missing or denied local repository")?;
        branch_snapshot::freeze(root, refs, &scope.expected, &scope.context, limit)?
    } else {
        let patch = read(&root.join("change.patch"), limit, false)?;
        let mut left = limit - patch.len();
        let mut attachments = BTreeMap::new();
        for path in scope.context.keys() {
            let bytes = read(&root.join(path), left, true)?;
            left -= bytes.len();
            attachments.insert((*path).to_owned(), bytes);
        }
        Snapshot {
            patch,
            attachments,
            metadata: json!({"rule":"supplied"}),
        }
    };
    patch_inventory::validate(&raw.patch, &scope.expected)?;
    Ok(raw)
}

fn freeze(config: &Path, root: &Path, spec_path: &Path, resume: Option<&str>) -> Checked<Value> {
    if resume.is_some_and(|id| !hash(id)) {
        return Err(INVALID);
    }
    let root = absolute(root)?;
    let policy = outside(&root, &config.join("policy.json"))?;
    outside(&root, &config.join("catalog.json"))?;
    let spec_path = outside(&root, spec_path)?;
    let approved = outside(&root, &spec_path.parent().ok_or(INVALID)?.join("approved"))?;
    let spec = control(&spec_path)?;
    let policy = control(&policy)?;
    let catalog = control(&catalog_path(&root, config)?)?;
    let scope = authorize(&spec, &policy, &catalog)?;
    let mut remaining = scope.limit;
    let mut baselines = json!({});
    for (source, pin) in spec["baselines"].as_object().ok_or(PINS)? {
        let data = read(&approved.join(format!("{source}.md")), remaining, false)?;
        let item = encode(&data);
        if &item["sha256"] != pin {
            return Err("approved baseline changed");
        }
        baselines[source] = item;
        remaining -= data.len();
    }
    if remaining == 0 {
        return Err(LIMIT);
    }
    let raw = snapshot(&root, &scope, remaining)?;
    let attachments: Value = raw
        .attachments
        .iter()
        .map(|(path, data)| (path.clone(), encode(data)))
        .collect();
    let mut plan = scope.plan;
    plan["snapshot"] = json!({"metadata":raw.metadata,"patch":encode(&raw.patch),
        "attachments":attachments,"baselines":baselines});
    let comparison = contract::digest(&plan);
    if let Some(old) = resume
        && old != comparison
    {
        return Ok(
            json!({"schema":1,"attempts":0,"status":"stale","stale":old,"comparison_id":comparison,
            "gaps":["Inputs changed. Freeze again and obtain fresh evidence."]}),
        );
    }
    plan["comparison_id"] = json!(comparison);
    plan["attempts"] = json!(0);
    plan["status"] = json!(if resume.is_some() {
        "unchanged"
    } else {
        "frozen"
    });
    Ok(plan)
}

pub fn run(config: &Path, input: &Path, spec: &Path, resume: Option<&str>) -> (Value, u8) {
    match freeze(config, input, spec, resume) {
        Ok(plan) => {
            let code = u8::from(plan["status"] == "stale");
            (plan, code)
        }
        Err(reason) => {
            let mut gap = json!({"schema":1,"attempts":0,"status":"gap","gaps":[reason]});
            if let Some(old) = resume.filter(|id| hash(id)) {
                gap["stale"] = json!(old);
            }
            (gap, 2)
        }
    }
}
