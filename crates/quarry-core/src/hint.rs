//! What a value may mean: the moment behind a Unix time, the text behind
//! base64 or bytes, what a token says. Worked out here, sent nowhere.

use chrono::{DateTime, Local, Utc};

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub label: &'static str,
    pub text: String,
}

pub fn hints(value: &str) -> Vec<Hint> {
    let v = value.trim();
    let mut out = vec![];
    if let Some(at) = unix_time(v).or_else(|| uuid_time(v)) {
        let local = at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S %:z");
        let label = if v.contains('-') && v.len() == 36 { "Made at" } else { "As a Unix time" };
        out.push(Hint { label, text: format!("{} UTC, here {local}", at.format("%Y-%m-%d %H:%M:%S")) });
    }
    if let Some(text) = token(v) {
        out.push(Hint { label: "The token says", text });
    } else if let Some(hex) = v.strip_prefix("0x").filter(|h| h.len() >= 2) {
        if let Some(text) = bytes_of_hex(hex).and_then(readable) {
            out.push(Hint { label: "Bytes as text", text });
        }
    } else if v.len() >= 12 && v.len() % 4 == 0 && looks_encoded(v) {
        if let Some(text) = base64(v).and_then(readable) {
            out.push(Hint { label: "From base64", text });
        }
    }
    out
}

/// Seconds, milliseconds or microseconds from 2001 to 2100.
fn unix_time(v: &str) -> Option<DateTime<Utc>> {
    if !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = v.parse().ok()?;
    let micros = match v.len() {
        10 => n.checked_mul(1_000_000)?,
        13 => n.checked_mul(1000)?,
        16 => n,
        _ => return None,
    };
    DateTime::from_timestamp_micros(micros).filter(|t| (1_000_000_000..4_102_444_800).contains(&t.timestamp()))
}

/// A version 7 UUID starts with the milliseconds it was made at.
fn uuid_time(v: &str) -> Option<DateTime<Utc>> {
    let id = uuid::Uuid::parse_str(v).ok().filter(|_| v.len() == 36)?;
    if id.get_version_num() != 7 {
        return None;
    }
    let millis = id.as_bytes()[..6].iter().fold(0i64, |n, b| n << 8 | *b as i64);
    DateTime::from_timestamp_millis(millis).filter(|t| (1_000_000_000..4_102_444_800).contains(&t.timestamp()))
}

/// The two readable parts of a JSON web token. Its signature is not checked.
fn token(v: &str) -> Option<String> {
    let parts: Vec<&str> = v.split('.').collect();
    let [head, body, _] = parts[..] else { return None };
    if !v.starts_with("ey") {
        return None;
    }
    let json = |p: &str| serde_json::from_slice::<serde_json::Value>(&base64(p)?).ok();
    let (head, body) = (json(head)?, json(body)?);
    Some(format!("{}\n{}", serde_json::to_string_pretty(&head).ok()?, serde_json::to_string_pretty(&body).ok()?))
}

/// Plain words are valid base64 too, so ask for a mix that words don't have.
fn looks_encoded(v: &str) -> bool {
    let has = |f: fn(&char) -> bool| v.chars().any(|c| f(&c));
    v.ends_with('=') || (has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase) && has(char::is_ascii_digit))
}

/// Both alphabets, with or without the padding.
fn base64(v: &str) -> Option<Vec<u8>> {
    let v = v.trim_end_matches('=');
    let (mut out, mut bits, mut have) = (Vec::with_capacity(v.len() * 3 / 4), 0u32, 0);
    for b in v.bytes() {
        let n = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | n as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    Some(out)
}

fn bytes_of_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

fn readable(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes).ok().filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(v: &str) -> Option<(&'static str, String)> {
        hints(v).into_iter().next().map(|h| (h.label, h.text))
    }

    #[test]
    fn times() {
        assert!(first("1735689600").unwrap().1.starts_with("2025-01-01 00:00:00 UTC"));
        assert!(first("1735689600123").unwrap().1.starts_with("2025-01-01 00:00:00 UTC"));
        let (label, text) = first("01941f29-7c00-7000-8000-000000000000").unwrap();
        assert_eq!((label, &text[..19]), ("Made at", "2025-01-01 00:00:00"));
        for v in ["9999999999", "0123456789", "42", "12345678901", "550e8400-e29b-41d4-a716-446655440000"] {
            assert_eq!(first(v), None, "{v}");
        }
    }

    #[test]
    fn encoded() {
        assert_eq!(first("SGVsbG8gd29ybGQ="), Some(("From base64", "Hello world".into())));
        assert_eq!(first("0x48656C6C6F"), Some(("Bytes as text", "Hello".into())));
        assert_eq!(first("0xFFFE"), None);
        for v in ["international", "customer_id12", "deadbeefcafe", "Hello world!"] {
            assert_eq!(first(v), None, "{v}");
        }
        let (label, text) = first("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI0MiIsIm5hbWUiOiJBbWEifQ.c2ln").unwrap();
        assert_eq!(label, "The token says");
        assert!(text.contains("\"alg\": \"HS256\"") && text.contains("\"name\": \"Ama\""));
    }
}
