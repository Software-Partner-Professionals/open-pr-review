//! Produce a branch diff in a private bare view. No Git command runs in
//! the source checkout or inherits its index, attributes, hooks or drivers.
use crate::{
    Checked,
    patch_inventory::{Pair, safe_path},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

const STORAGE: &str = "unsupported local Git storage";
const UNAVAILABLE: &str = "local Git input unavailable or unsupported";
const SYMBOLIC: &str = "symbolic branch refs are unsupported";
const CONFIG: [&str; 4] = [
    "-c",
    "core.commitGraph=false",
    "-c",
    "core.multiPackIndex=false",
];
pub type Context<'a> = BTreeMap<&'a str, &'a str>;

#[derive(Debug, PartialEq)]
pub struct Snapshot {
    pub patch: Vec<u8>,
    pub attachments: BTreeMap<String, Vec<u8>>,
    pub metadata: Value,
}

fn entry(path: &Path) -> Checked<Option<fs::FileType>> {
    match path.symlink_metadata() {
        Ok(info) => Ok(Some(info.file_type())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(STORAGE),
    }
}

fn storage(repo: &Path) -> Checked<PathBuf> {
    if !entry(repo)?.is_some_and(|e| e.is_dir()) {
        return Err("invalid local repository");
    }
    let mut source = std::path::absolute(repo).map_err(|_| STORAGE)?;
    if let Some(kind) = entry(&source.join(".git"))? {
        if !kind.is_dir() {
            return Err(STORAGE);
        }
        source.push(".git");
    }
    for name in ["HEAD", "config"] {
        if !entry(&source.join(name))?.is_some_and(|e| e.is_file()) {
            return Err(STORAGE);
        }
    }
    let objects = source.join("objects");
    if !entry(&objects)?.is_some_and(|e| e.is_dir()) || entry(&source.join("shallow"))?.is_some() {
        return Err(STORAGE);
    }
    // Ask the filesystem for the names Git opens. Directory listings may use
    // different Unicode spellings for the same entry on a folding filesystem.
    let fanout = (0..256).map(|byte| format!("{byte:02x}"));
    for name in [String::from("info"), String::from("pack")]
        .into_iter()
        .chain(fanout)
    {
        let dir = objects.join(&name);
        let Some(kind) = entry(&dir)? else {
            continue;
        };
        if !kind.is_dir() || (name == "info" && entry(&dir.join("alternates"))?.is_some()) {
            return Err(STORAGE);
        }
        for e in fs::read_dir(dir).map_err(|_| STORAGE)? {
            let e = e.map_err(|_| STORAGE)?;
            let kind = e.file_type().map_err(|_| STORAGE)?;
            if !(kind.is_dir() || kind.is_file()) {
                return Err(STORAGE);
            }
        }
    }
    Ok(source)
}

struct Git {
    view: TempDir,
    source: PathBuf,
    format: Option<String>,
}

impl Git {
    fn run(&self, args: &[&str], limit: usize, reason: &'static str) -> Checked<Vec<u8>> {
        let home = self.view.path();
        let git = if Path::new("/bin/git").is_file() {
            "/bin/git"
        } else {
            "/usr/bin/git"
        };
        let mut cmd = Command::new(git);
        cmd.current_dir(home)
            .env_clear()
            .env("PATH", "/bin:/usr/bin")
            .env("LC_ALL", "C")
            .env("HOME", home)
            .env("GIT_DIR", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "");
        if let Some(dir) = env::var_os("DEVELOPER_DIR") {
            cmd.env("DEVELOPER_DIR", dir);
        }
        if self.format.is_some() {
            cmd.env("GIT_OBJECT_DIRECTORY", self.source.join("objects"));
        }
        let mut child = cmd
            .args(CONFIG)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .unwrap()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(reason);
        }
        if !child.wait().map_err(|_| UNAVAILABLE)?.success() {
            return Err(reason);
        }
        Ok(bytes)
    }

    fn text(&self, args: &[&str], error: &'static str) -> Checked<String> {
        let out = self.run(args, 4096, error)?;
        Ok(std::str::from_utf8(&out)
            .map_err(|_| error)?
            .trim()
            .to_owned())
    }

    fn prepare(repo: &Path, refs: [&str; 2]) -> Checked<Self> {
        let mut git = Self {
            view: tempfile::tempdir().map_err(|_| UNAVAILABLE)?,
            source: PathBuf::new(),
            format: None,
        };
        for name in refs {
            if !name.starts_with("refs/heads/") || name.contains('\0') {
                return Err("expected a full local branch ref");
            }
            git.text(&["check-ref-format", name], "invalid branch ref")?;
        }
        git.source = storage(repo)?;
        let config = git.source.join("config");
        let fmt = git.text(
            &[
                "config",
                "--file",
                config.to_str().ok_or(STORAGE)?,
                "--no-includes",
                "--default",
                "sha1",
                "--get",
                "extensions.objectFormat",
            ],
            UNAVAILABLE,
        )?;
        if !matches!(fmt.as_str(), "sha1" | "sha256") {
            return Err("unsupported Git object format");
        }
        git.text(
            &[
                "init",
                "--quiet",
                "--bare",
                "--template=",
                &format!("--object-format={fmt}"),
            ],
            UNAVAILABLE,
        )?;
        git.format = Some(fmt);
        Ok(git)
    }

    fn tips(&self, refs: [&str; 2]) -> Checked<[String; 2]> {
        let mut entries = vec![];
        let error = "missing or invalid branch ref";
        for name in BTreeSet::from([refs[0], refs[1], "packed-refs"]) {
            let mut path = self.source.clone();
            for component in name.split('/') {
                path.push(component);
                if entry(&path)?.is_some_and(|e| e.is_symlink()) {
                    return Err(SYMBOLIC);
                }
            }
            let Some(kind) = entry(&path)? else { continue };
            if !kind.is_file() {
                return Err("unsupported branch ref");
            }
            let dest = self.view.path().join(name);
            fs::create_dir_all(dest.parent().unwrap()).map_err(|_| error)?;
            if name == "packed-refs" {
                symlink(path, &dest).map_err(|_| error)?;
            } else {
                // Never let an alias resolve to a stale packed destination.
                let mut bytes = Vec::new();
                File::open(path)
                    .map_err(|_| error)?
                    .take(67)
                    .read_to_end(&mut bytes)
                    .map_err(|_| error)?;
                if bytes.starts_with(b"ref:") {
                    return Err(SYMBOLIC);
                }
                let oid = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
                let oid = oid.strip_suffix(b"\r").unwrap_or(oid);
                let width = if self.format.as_deref() == Some("sha256") {
                    64
                } else {
                    40
                };
                if bytes.len() > 66 || oid.len() != width || !oid.iter().all(u8::is_ascii_hexdigit)
                {
                    return Err("invalid branch ref");
                }
                fs::write(&dest, bytes).map_err(|_| error)?;
            }
            entries.push(dest);
        }
        let output = self.text(&["show-ref", "--verify", "--hash", refs[0], refs[1]], error)?;
        for path in entries {
            fs::remove_file(path).map_err(|_| error)?;
        }
        let ids: Vec<_> = output.lines().collect();
        let [target, topic] = ids[..] else {
            return Err(error);
        };
        for oid in [target, topic] {
            if self.text(&["cat-file", "-t", oid], error)? != "commit" {
                return Err("expected two branch commits");
            }
        }
        Ok([target.to_owned(), topic.to_owned()])
    }

    fn diff(
        &self,
        options: &[&str],
        format: &[&str],
        revs: [&str; 2],
        limit: usize,
        error: &'static str,
    ) -> Checked<Vec<u8>> {
        let mut args = options.to_vec();
        args.extend_from_slice(format);
        args.extend(revs);
        args.push("--");
        self.run(&args, limit, error)
    }

    fn patch(
        &self,
        revs: [&str; 2],
        expected: &[Pair<'_>],
        limit: usize,
    ) -> Checked<(Vec<u8>, Vec<String>)> {
        let empty = self.text(&["hash-object", "-t", "tree", "--stdin"], UNAVAILABLE)?;
        let attr = format!("--attr-source={empty}");
        let mut options = vec![
            attr.as_str(),
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.quotePath=false",
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=none",
        ];
        // Check both path sets before rename detection can read file data.
        let (old, new) = sides(expected.iter().copied())?;
        let bound = old.union(&new).map(|p| 160 + p.len()).sum();
        let error = "branch inventory unavailable or exceeds permitted scope";
        let raw = self.diff(
            &options,
            &["--no-renames", "--raw", "--no-abbrev", "-z"],
            revs,
            bound,
            error,
        )?;
        if sides(inventory(&raw)?.into_iter())? != (old, new) {
            return Err("branch inventory differs from permitted scope");
        }
        options.extend(["-M50%", "-l0"]);
        let raw = self.diff(
            &options,
            &["--raw", "--no-abbrev", "-z"],
            revs,
            bound,
            error,
        )?;
        if inventory(&raw)? != expected.iter().copied().collect() {
            return Err("branch inventory differs from permitted pairs");
        }
        options.extend([
            "--patch",
            "--full-index",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=3",
            "--diff-algorithm=myers",
            "--indent-heuristic",
        ]);
        let bytes = self.diff(
            &options,
            &[],
            revs,
            limit,
            "required patch unavailable or exceeds byte limit",
        )?;
        if bytes.is_empty() {
            return Err("empty branch patch");
        }
        let recorded = CONFIG
            .into_iter()
            .chain(options)
            .map(str::to_owned)
            .collect();
        Ok((bytes, recorded))
    }

    fn context(
        &self,
        rev: &str,
        path: &str,
        remaining: usize,
        read: impl FnOnce(&str, usize) -> Checked<Vec<u8>>,
    ) -> Checked<Vec<u8>> {
        let error = "required context missing or unsupported";
        let record = self.run(
            &["ls-tree", "-zl", rev, "--", path],
            160 + path.len(),
            "required context unavailable",
        )?;
        let (header, name) = std::str::from_utf8(&record)
            .map_err(|_| error)?
            .split_once('\t')
            .ok_or(error)?;
        let parts: Vec<_> = header.split_ascii_whitespace().collect();
        let ["100644" | "100755", "blob", oid, length] = parts[..] else {
            return Err(error);
        };
        if name.strip_suffix('\0') != Some(path) {
            return Err(error);
        }
        let size = length.parse().map_err(|_| error)?;
        if size > remaining {
            return Err("required context exceeds byte limit");
        }
        let data = read(oid, size)?;
        if data.len() != size {
            return Err("incomplete required context");
        }
        Ok(data)
    }

    fn collect(
        &self,
        refs: [&str; 2],
        tips: [String; 2],
        expected: &[Pair<'_>],
        context: &Context<'_>,
        limit: usize,
    ) -> Checked<Snapshot> {
        let [target, topic] = &tips;
        let base = self.text(
            &["merge-base", "--all", target, topic],
            "missing or unavailable merge base",
        )?;
        if base.lines().count() != 1 {
            return Err("expected a unique merge base");
        }
        let (patch, options) = self.patch([&base, topic], expected, limit)?;
        let mut attachments = BTreeMap::new();
        let mut remaining = limit - patch.len();
        for (&path, &side) in context {
            let rev = if side == "base" { &base } else { topic };
            let bytes = self.context(rev, path, remaining, |oid, size| {
                self.run(
                    &["cat-file", "blob", oid],
                    size,
                    "required context unavailable",
                )
            })?;
            remaining -= bytes.len();
            attachments.insert(path.to_owned(), bytes);
        }
        if self.tips(refs)? != tips {
            return Err("branch tips changed during comparison");
        }
        let version = self.text(&["--version"], UNAVAILABLE)?;
        Ok(Snapshot {
            patch,
            attachments,
            metadata: json!({"target":target,"topic":topic,"merge_base":base,
            "rule":"merge-base-to-topic","options":options,"git_version":version}),
        })
    }
}

fn sides<'a>(
    pairs: impl Iterator<Item = Pair<'a>>,
) -> Checked<(BTreeSet<&'a str>, BTreeSet<&'a str>)> {
    let mut old = BTreeSet::new();
    let mut new = BTreeSet::new();
    for (a, b) in pairs {
        if (a, b) == (None, None)
            || a.is_some_and(|p| !safe_path(p) || !old.insert(p))
            || b.is_some_and(|p| !safe_path(p) || !new.insert(p))
        {
            return Err("invalid or duplicate inventory path");
        }
    }
    if old.is_empty() && new.is_empty() {
        return Err("empty or incomplete branch inventory");
    }
    Ok((old, new))
}

fn inventory(data: &[u8]) -> Checked<BTreeSet<Pair<'_>>> {
    let error = "unsupported branch inventory entry";
    let raw = data
        .strip_suffix(b"\0")
        .ok_or("empty or incomplete branch inventory")?;
    let mut fields = std::str::from_utf8(raw).map_err(|_| error)?.split('\0');
    let mut pairs = BTreeSet::new();
    while let Some(header) = fields.next() {
        let parts: Vec<_> = header.split_ascii_whitespace().collect();
        let [
            ":000000" | ":100644" | ":100755",
            "000000" | "100644" | "100755",
            _,
            _,
            status,
        ] = parts[..]
        else {
            return Err(error);
        };
        let name = fields.next().ok_or(error)?;
        let pair = match status {
            "A" => (None, Some(name)),
            "D" => (Some(name), None),
            "M" => (Some(name), Some(name)),
            s if s.starts_with('R')
                && s.len() == 4
                && s[1..].bytes().all(|c| c.is_ascii_digit()) =>
            {
                (Some(name), Some(fields.next().ok_or(error)?))
            }
            _ => return Err("unsupported branch inventory status"),
        };
        if pair.0 == Some("") || pair.1 == Some("") || !pairs.insert(pair) {
            return Err("ambiguous branch inventory");
        }
    }
    Ok(pairs)
}

pub fn freeze(
    repo: &Path,
    refs: [&str; 2],
    expected: &[Pair<'_>],
    context: &Context<'_>,
    limit: usize,
) -> Checked<Snapshot> {
    if limit == 0 {
        return Err("invalid snapshot byte limit");
    }
    if context
        .iter()
        .any(|(path, side)| !safe_path(path) || !matches!(*side, "base" | "head"))
    {
        return Err("invalid context revision or path");
    }
    sides(expected.iter().copied())?;
    let git = Git::prepare(repo, refs)?;
    git.collect(refs, git.tips(refs)?, expected, context, limit)
}

#[cfg(test)]
#[path = "../tests/units/branch_snapshot.rs"]
mod tests;
