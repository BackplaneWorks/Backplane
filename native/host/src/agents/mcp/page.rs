//! Bound list answers before masking and MCP encoding. Count UTF-8 bytes of
//! escaped JSON, not characters. Leave room for the envelope and cursor.
use serde_json::{json, Value};

const ROW_BYTES: usize = 12 * 1024 - 256;

pub(crate) struct Page {
    pub offset: usize,
    pub limit: usize,
}

impl Page {
    pub fn new(args: &Value) -> Self {
        let number = |key: &str| {
            args[key]
                .as_u64()
                .or_else(|| args[key].as_str()?.parse().ok())
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
        };
        Self {
            offset: number("offset").unwrap_or(0),
            limit: number("limit").unwrap_or(40).clamp(1, 100),
        }
    }

    // The caller selects candidates starting at offset. Only advance past
    // rows actually returned. A single enormous row must still make progress.
    pub fn answer(
        &self,
        key: &str,
        total: usize,
        rows: impl IntoIterator<Item = Value>,
        brief: impl Fn(&Value) -> Value,
    ) -> Value {
        let mut out = Vec::new();
        let mut left = ROW_BYTES;
        let mut buf = Vec::new();
        for row in rows.into_iter().take(self.limit) {
            buf.clear();
            serde_json::to_writer(&mut buf, &row).unwrap();
            if buf.len() + 1 > left {
                if out.is_empty() {
                    let short = brief(&row);
                    out.push(if short.to_string().len() <= left {
                        short
                    } else {
                        json!({"truncated":true})
                    });
                }
                break;
            }
            left -= buf.len() + 1;
            out.push(row);
        }
        let next = self.offset.saturating_add(out.len());
        let mut body = json!({"total":total});
        body[key] = Value::Array(out);
        if next < total {
            body["nextOffset"] = json!(next);
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_count_escaped_bytes_and_advance_even_for_one_oversized_row() {
        let rows = vec![
            json!("\n".repeat(4000)),
            json!("\n".repeat(4000)),
            json!("界".repeat(5000)),
        ];
        let mut args = json!({"limit":100});
        for index in 0..3 {
            let page = Page::new(&args);
            let body = page.answer(
                "items",
                rows.len(),
                rows.iter().skip(page.offset).cloned(),
                |_| json!({"truncated":true}),
            );
            assert!(body.to_string().len() <= 12 * 1024);
            assert_eq!(body["items"].as_array().unwrap().len(), 1);
            if index == 2 {
                assert_eq!(body["items"][0]["truncated"], true);
                assert!(body.get("nextOffset").is_none());
            } else {
                assert_eq!(body["items"][0], rows[index]);
                assert_eq!(body["nextOffset"], index + 1);
                args["offset"] = body["nextOffset"].clone();
            }
        }
    }
}
