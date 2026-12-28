//! Strict input and canonical JSON for Contract 1.
use crate::Result;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, ser::Formatter};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    io::{self, Write},
    path::Path,
};

// Detect duplicate names before a map (including a nested map) can lose them.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_any(Strict).map(Unique)
    }
}
struct Strict;
impl<'de> Visitor<'de> for Strict {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON with unique keys")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut obj = Map::new();
        while let Some((key, Unique(value))) = map.next_entry()? {
            if obj.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate key"));
            }
        }
        Ok(Value::Object(obj))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut list = Vec::new();
        while let Some(Unique(v)) = seq.next_element()? {
            list.push(v);
        }
        Ok(Value::Array(list))
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
}

pub fn read(path: &Path) -> Result<Value> {
    parse(fs::read(path)?)
}

pub fn parse(mut input: Vec<u8>) -> Result<Value> {
    // Contract 1 canonicalizes the integer token -0 to 0. serde_json would
    // parse it as a negative float. Leave strings, fractions and exponents alone.
    let mut quoted = false;
    let mut escaped = false;
    for i in 0..input.len() {
        match input[i] {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'-' if !quoted
                && (i == 0
                    || matches!(
                        input[i - 1],
                        b':' | b',' | b'[' | b' ' | b'\t' | b'\r' | b'\n'
                    ))
                && input.get(i + 1) == Some(&b'0')
                && matches!(
                    input.get(i + 2),
                    None | Some(b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
                ) =>
            {
                input[i] = b' '
            }
            _ => {}
        }
    }
    Ok(serde_json::from_slice::<Unique>(&input)?.0)
}

pub fn require(ok: bool, message: &'static str) -> Result<()> {
    if !ok {
        return Err(message.into());
    }
    Ok(())
}

pub fn id(s: &str) -> Result<()> {
    require(
        s.len() <= 96
            && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "expected opaque ID",
    )
}

pub fn key(value: &Value) -> Result<&str> {
    let s = value.as_str().ok_or("expected opaque ID")?;
    id(s)?;
    Ok(s)
}

// Maps use serde_json's sorted keys. Escape UTF-16 units and normalize short
// exponents so existing identifiers survive non-ASCII text and small settings.
struct Canonical;
impl Formatter for Canonical {
    fn write_string_fragment<W: Write + ?Sized>(&mut self, w: &mut W, s: &str) -> io::Result<()> {
        for unit in s.encode_utf16() {
            if unit < 127 {
                w.write_all(&[unit as u8])?
            } else {
                write!(w, "\\u{unit:04x}")?
            }
        }
        Ok(())
    }
    fn write_f64<W: Write + ?Sized>(&mut self, w: &mut W, n: f64) -> io::Result<()> {
        if n != 0.0 && !(1e-4..1e16).contains(&n.abs()) {
            let mut buf = ryu::Buffer::new();
            let short = buf.format_finite(n);
            let sci;
            let (mantissa, exponent) = if let Some(parts) = short.split_once('e') {
                parts
            } else {
                sci = format!("{n:e}");
                sci.split_once('e').unwrap()
            };
            write!(w, "{mantissa}e{:+03}", exponent.parse::<i32>().unwrap())
        } else {
            w.write_all(ryu::Buffer::new().format_finite(n).as_bytes())
        }
    }
}
pub fn digest(value: &Value) -> String {
    let mut serializer = serde_json::Serializer::with_formatter(Vec::new(), Canonical);
    value
        .serialize(&mut serializer)
        .expect("serializing JSON to memory");
    sha256(&serializer.into_inner())
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn fields<'a>(obj: &'a Value, names: &str) -> Result<&'a Map<String, Value>> {
    let map = obj.as_object().ok_or("expected an object")?;
    let keys = names.split_ascii_whitespace();
    if keys.clone().count() != map.len() || !keys.into_iter().all(|k| map.contains_key(k)) {
        return Err(format!("expected fields {names}").into());
    }
    Ok(map)
}

pub fn mapping(value: &Value) -> Result<&Map<String, Value>> {
    value
        .as_object()
        .filter(|o| !o.is_empty())
        .ok_or_else(|| "expected a nonempty mapping".into())
}

pub fn positive(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| (1..=i32::MAX as u64).contains(n))
        .ok_or_else(|| "invalid limit".into())
}

pub fn names(list: &Value) -> Result<Vec<&str>> {
    let ids = list
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("expected a nonempty ID list")?;
    let mut seen = std::collections::BTreeSet::new();
    ids.iter()
        .map(|v| {
            let name = key(v)?;
            require(seen.insert(name), "duplicate ID")?;
            Ok(name)
        })
        .collect()
}

#[test]
fn canonical_integer_zero_preserves_float_and_string_tokens() {
    let input = br#"{"v":[-0, -0.0, -0e10,1e-0,"\" -0,","-0"]}"#;
    let value = parse(input.to_vec()).unwrap();
    assert_eq!(
        value.to_string(),
        r#"{"v":[0,-0.0,-0.0,1.0,"\" -0,","-0"]}"#
    );
    assert!(parse(br#"{"x":{"a":1,"\u0061":2}}"#.to_vec()).is_err());
    assert!(parse(b"[1-0]".to_vec()).is_err());
}
