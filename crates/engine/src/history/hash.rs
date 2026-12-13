use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;

fn quoted(text: &str, out: &mut String) {
    for c in serde_json::to_string(text).unwrap().chars() {
        if c <= '\u{7e}' {
            out.push(c);
        } else {
            for u in c.encode_utf16(&mut [0; 2]) {
                write!(out, "\\u{u:04x}").unwrap();
            }
        }
    }
}

fn encode(value: &Value, out: &mut String) {
    match value {
        Value::Array(values) => {
            out.push('[');
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                encode(v, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort_unstable();
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                quoted(k, out);
                out.push_str(": ");
                encode(&map[k], out);
            }
            out.push('}');
        }
        Value::String(s) => quoted(s, out),
        v => write!(out, "{v}").unwrap(),
    }
}

pub(super) fn digest(value: Value) -> String {
    let mut raw = String::new();
    encode(&value, &mut raw);
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}
