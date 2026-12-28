//! Strict LF-delimited Git records. Match rendered trusted names rather than
//! splitting untrusted headers on spaces. Counts delimit the hunk body.
use crate::Checked;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    iter::Peekable,
    str::Split,
};

pub type Pair<'a> = (Option<&'a str>, Option<&'a str>);
type Lines<'a> = Peekable<Split<'a, char>>;
const NO_NEWLINE: &str = "\\ No newline at end of file";
// Git object names for an empty blob in SHA-1 and SHA-256 repositories.
const EMPTY: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

pub fn safe_path(path: &str) -> bool {
    !path
        .chars()
        .any(|c| c.is_control() || (c.is_whitespace() && c != ' '))
        && !path.contains('\\')
        && path
            .split('/')
            .all(|c| !matches!(c, "" | "." | "..") && !c.eq_ignore_ascii_case(".git"))
}

fn rendered(path: &str, quote: bool) -> String {
    let escaped = path.replace('"', "\\\"");
    if quote && !escaped.is_ascii() {
        let mut result = String::from("\"");
        for byte in escaped.bytes() {
            if byte.is_ascii() {
                result.push(byte as char);
            } else {
                write!(result, "\\{byte:03o}").unwrap();
            }
        }
        result.push('"');
        result
    } else if escaped != path {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}
fn label(path: Option<&str>, side: &str, quote: bool) -> String {
    let Some(name) = path else {
        return "/dev/null".into();
    };
    let mut label = rendered(&format!("{side}/{name}"), quote);
    if name.contains(' ') {
        label.push('\t');
    }
    label
}

// Apply the same disjointness rules at authorization and patch validation.
pub fn paths<'a>(expected: &[Pair<'a>]) -> Checked<BTreeSet<&'a str>> {
    if expected.is_empty() {
        return Err("missing patch inventory");
    }
    let mut names = BTreeSet::new();
    for &(old, new) in expected {
        let left = old.or(new).ok_or("invalid patch inventory")?;
        let right = new.unwrap_or(left);
        for path in [left, right] {
            if !safe_path(path)
                || path.trim() != path
                || path.contains(" b/")
                || matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
            {
                return Err("unsafe or ambiguous patch path");
            }
            if names.contains(path) {
                return Err("overlapping patch inventory");
            }
        }
        names.extend([left, right]);
    }
    Ok(names)
}

fn headers<'a>(expected: &[Pair<'a>]) -> Checked<BTreeMap<String, (Pair<'a>, bool)>> {
    paths(expected)?;
    let mut headers = BTreeMap::new();
    for &(old, new) in expected {
        let left = old.or(new).ok_or("invalid patch inventory")?;
        let right = new.unwrap_or(left);
        for quote in [true, false] {
            let a = rendered(&format!("a/{left}"), quote);
            let b = rendered(&format!("b/{right}"), quote);
            headers.insert(format!("diff --git {a} {b}"), ((old, new), quote));
        }
    }
    Ok(headers)
}

fn take<'a>(lines: &mut Lines<'a>) -> Checked<&'a str> {
    lines.next().ok_or("truncated patch")
}
fn file_end(lines: &mut Lines<'_>) -> bool {
    lines.peek().is_none_or(|s| s.starts_with("diff --git "))
}

fn range(text: &str) -> Option<(u64, u64)> {
    fn number(s: &str) -> Option<u64> {
        if s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    Some((number(start)?, number(count)?))
}

fn hunk_header(header: &str) -> Option<[(u64, u64); 2]> {
    let (ranges, heading) = header.strip_prefix("@@ -")?.split_once(" @@")?;
    if !heading.is_empty() && !heading.starts_with(' ') {
        return None;
    }
    let (left, right) = ranges.split_once(" +")?;
    Some([range(left)?, range(right)?])
}
fn hunks(lines: &mut Lines<'_>, pair: Pair<'_>) -> Checked<()> {
    let (mut old_end, mut new_end) = (0, 0);
    loop {
        let [(start, mut left), (target, mut right)] =
            hunk_header(take(lines)?).ok_or("invalid or missing hunk header")?;
        // A zero length range begins after the numbered line.
        let error = "inconsistent hunk positions";
        let before = start.checked_sub(u64::from(left > 0)).ok_or(error)?;
        let after = target.checked_sub(u64::from(right > 0)).ok_or(error)?;
        if before < old_end || after < new_end || before - old_end != after - new_end {
            return Err(error);
        }
        old_end = before + left;
        new_end = after + right;
        if (pair.0.is_none() && old_end != 0) || (pair.1.is_none() && new_end != 0) {
            return Err("invalid absent side");
        }
        let (mut changed, mut ended) = (false, false);
        while left != 0 || right != 0 {
            let prefix = match take(lines)?.as_bytes().first() {
                Some(c @ (b' ' | b'+' | b'-')) => *c,
                _ => return Err("invalid hunk line"),
            };
            changed |= prefix != b' ';
            left = left
                .checked_sub(u64::from(prefix != b'+'))
                .ok_or("incorrect hunk counts")?;
            right = right
                .checked_sub(u64::from(prefix != b'-'))
                .ok_or("incorrect hunk counts")?;
            if lines.next_if_eq(&NO_NEWLINE).is_some() {
                if (prefix != b'+' && left != 0) || (prefix != b'-' && right != 0) {
                    return Err("misplaced end of file marker");
                }
                ended = true;
            }
        }
        if !changed {
            return Err("hunk contains no changes");
        }
        if !lines.peek().is_some_and(|s| s.starts_with("@@")) {
            return Ok(());
        }
        if ended || pair.0.is_none() || pair.1.is_none() {
            return Err("unexpected continuation of patch");
        }
    }
}

fn index<'a>(line: &'a str, pair: Pair<'_>, allow_mode: bool) -> Checked<&'a str> {
    let error = "unsupported patch index";
    let value = line.strip_prefix("index ").ok_or(error)?;
    let ids = match value.split_once(' ') {
        Some((ids, "100644" | "100755")) if allow_mode => ids,
        Some(_) => return Err(error),
        None => value,
    };
    let (a, b) = ids.split_once("..").ok_or(error)?;
    for s in [a, b] {
        if !(4..=64).contains(&s.len()) || !s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f')) {
            return Err(error);
        }
    }
    if a == b
        || a.trim_matches('0').is_empty() != pair.0.is_none()
        || b.trim_matches('0').is_empty() != pair.1.is_none()
    {
        return Err("inconsistent patch index");
    }
    Ok(if pair.0.is_none() { b } else { a })
}

fn file(lines: &mut Lines<'_>, pair: Pair<'_>, quote: bool) -> Checked<()> {
    let (old, new) = pair;
    let absent = old.is_none() || new.is_none();
    let (mut file_mode, mut mode_change) = (false, false);
    if absent {
        let mode = if old.is_none() {
            "new file mode "
        } else {
            "deleted file mode "
        };
        if let Some(line) = lines.next_if(|s| s.starts_with(mode)) {
            if !matches!(&line[mode.len()..], "100644" | "100755") {
                return Err("unsupported file mode");
            }
            file_mode = true;
        }
    } else if lines.peek().is_some_and(|s| s.starts_with("old mode ")) {
        if !matches!(
            (take(lines)?, take(lines)?),
            ("old mode 100644", "new mode 100755") | ("old mode 100755", "new mode 100644")
        ) {
            return Err("unsupported mode change");
        }
        mode_change = true;
    }
    if let (Some(a), Some(b)) = (old, new)
        && a != b
    {
        let score = take(lines)?
            .strip_prefix("similarity index ")
            .and_then(|s| s.strip_suffix('%'))
            .and_then(|s| {
                s.parse::<u8>()
                    .ok()
                    .filter(|n| *n <= 100 && n.to_string() == s)
            })
            .ok_or("invalid rename")?;
        if take(lines)? != format!("rename from {}", rendered(a, quote))
            || take(lines)? != format!("rename to {}", rendered(b, quote))
        {
            return Err("invalid rename");
        }
        if score == 100 && file_end(lines) {
            return Ok(());
        }
    } else if mode_change && file_end(lines) {
        return Ok(());
    }
    if let Some(line) = lines.next_if(|s| s.starts_with("index ")) {
        let blob = index(line, pair, !absent && !mode_change)?;
        if file_mode && file_end(lines) {
            if blob.len() < 7 || !EMPTY.iter().any(|id| id.starts_with(blob)) {
                return Err("missing file contents");
            }
            return Ok(());
        }
    }
    if take(lines)? != format!("--- {}", label(old, "a", quote))
        || take(lines)? != format!("+++ {}", label(new, "b", quote))
    {
        return Err("opaque patch or inconsistent file labels");
    }
    hunks(lines, pair)
}

pub fn validate(patch: &[u8], expected: &[Pair<'_>]) -> Checked<()> {
    let allowed = headers(expected)?;
    let raw = patch
        .strip_suffix(b"\n")
        .ok_or("missing or truncated patch")?;
    let text = std::str::from_utf8(raw).map_err(|_| "non-UTF-8 patch")?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\x0c' | '\r'))
    {
        return Err("non-text patch");
    }
    let mut lines = text.split('\n').peekable();
    let mut remaining: BTreeSet<_> = expected.iter().copied().collect();
    while let Some(header) = lines.next() {
        let &(pair, quote) = allowed
            .get(header)
            .ok_or("unexpected file or malformed patch")?;
        if !remaining.remove(&pair) {
            return Err("duplicate patch file");
        }
        file(&mut lines, pair, quote)?;
    }
    if !remaining.is_empty() {
        return Err("missing required patch file");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/units/patch_inventory.rs"]
mod tests;
