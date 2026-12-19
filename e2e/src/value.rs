//! JSON values the way a probe reads them: equality (numbers by value, `1 ==
//! 1.0`), truthiness, a reply cut for a message, and JSON with every
//! non-ASCII character escaped (the form a header carries).

use serde_json::Value;

/// Equality of two decoded JSON values: numbers compare by value; maps by
/// their keys and values, in any order; lists in order.
#[must_use]
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(i), Some(j)) => i == j,
            _ => x.as_f64() == y.as_f64() && x.as_f64().is_some(),
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

/// The value as JSON text with every map's keys sorted (sorted-key
/// order): two replies are byte-equal when these are — `1` and `1.0` differ here.
#[must_use]
pub fn sorted_json(v: &Value) -> String {
    fn sort(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sort(&m[k]))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    sort(v).to_string()
}

/// Truthiness: `null`, `false`, `0`, `""`, `[]`, `{}` are false.
#[must_use]
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// `v or {}`: the value when truthy, else an empty map.
#[must_use]
pub fn or_empty(v: &Value) -> Value {
    if truthy(v) {
        v.clone()
    } else {
        Value::Object(serde_json::Map::new())
    }
}

/// The value as compact JSON, cut to `n` characters — a reply quoted in a message.
#[must_use]
pub fn short(v: &Value, n: usize) -> String {
    cut(&v.to_string(), n)
}

/// `s` cut to `n` characters.
#[must_use]
pub fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// JSON with every non-ASCII character as a `\uXXXX` escape:
/// a header value carries ASCII only. Only a string can hold a
/// non-ASCII character, so escaping each one in the output is still valid JSON.
#[must_use]
pub fn json_ascii(v: &Value) -> String {
    let mut out = String::new();
    for c in v.to_string().chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

/// Seconds since the epoch, as a kernel's `ts` field holds them.
#[must_use]
pub fn now_ts() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A bool spelled `True` / `False` (a verdict note spells it so).
#[must_use]
pub fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

/// `(?<!\d)N(?!\d)` somewhere in `s`: the number `n` as a whole number, not a digit run's part.
#[must_use]
pub fn has_num(s: &str, n: &str) -> bool {
    let b = s.as_bytes();
    s.match_indices(n).any(|(i, _)| {
        (i == 0 || !b[i - 1].is_ascii_digit())
            && b.get(i + n.len()).is_none_or(|c| !c.is_ascii_digit())
    })
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64, padded (one owner: the harness has no base64 crate).
#[must_use]
pub fn b64_encode(b: &[u8]) -> String {
    let mut out = String::new();
    for ch in b.chunks(3) {
        let n = (u32::from(ch[0]) << 16)
            | (u32::from(*ch.get(1).unwrap_or(&0)) << 8)
            | u32::from(*ch.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= ch.len() {
                out.push(char::from(B64[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 back to bytes; `None` for a character outside the alphabet.
#[must_use]
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = B64.iter().position(|&x| x == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_round_trips() {
        for b in [&b""[..], b"a", b"ab", b"abc", &[0u8, 255, 128, 7]] {
            assert_eq!(super::b64_decode(&super::b64_encode(b)).unwrap(), b);
        }
        assert_eq!(super::b64_encode(b"Ma"), "TWE=");
        assert!(super::b64_decode("a*b").is_none());
    }

    #[test]
    fn whole_numbers_and_capitalized_bools() {
        assert!(
            super::has_num("slide 5 is gone", "5")
                && !super::has_num("slide 15", "5")
                && super::has_num("5", "5")
        );
        assert_eq!(
            (super::py_bool(true), super::py_bool(false)),
            ("True", "False")
        );
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn equality_compares_numbers_by_value() {
        assert!(same(
            &json!({"a": 1, "b": [1, 2.0]}),
            &json!({"b": [1.0, 2], "a": 1.0})
        ));
        assert!(!same(&json!({"a": 1}), &json!({"a": 1, "b": null})));
        assert!(!same(&json!("1"), &json!(1)));
    }

    #[test]
    fn key_sorted_text() {
        assert_eq!(
            sorted_json(&json!({"b": {"d": 1, "c": [2]}, "a": 1})),
            r#"{"a":1,"b":{"c":[2],"d":1}}"#
        );
        assert_ne!(
            sorted_json(&json!({"a": 1})),
            sorted_json(&json!({"a": 1.0}))
        );
    }

    #[test]
    fn truthiness() {
        for v in [
            json!(null),
            json!(false),
            json!(0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&v), "{v}");
        }
        assert!(truthy(&json!({"a": 0})) && truthy(&json!(0.5)));
        assert_eq!(or_empty(&json!(null)), json!({}));
    }

    #[test]
    fn ascii_json() {
        let v = json!({"note": "a·b 😀"});
        let s = json_ascii(&v);
        assert!(s.is_ascii());
        assert_eq!(serde_json::from_str::<Value>(&s).unwrap(), v);
        assert_eq!(cut("äbc", 2), "äb");
    }
}
