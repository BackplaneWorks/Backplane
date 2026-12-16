//! Admission weights for JSON caches. Charge the retained tree, including spare vector
//! capacity and keys, instead of input Markdown bytes. The allocator benchmark measures
//! actual allocations separately. The map allowance covers slots, indices and slack.
use serde_json::Value;
use std::mem::size_of;

pub fn weight(value: &Value) -> usize {
    size_of::<Value>() + children(value)
}

pub fn array_weight(items: &[Value]) -> usize {
    size_of::<Value>() * items.len() + items.iter().map(children).sum::<usize>()
}

fn children(value: &Value) -> usize {
    match value {
        Value::Array(items) => {
            array_weight(items) + size_of::<Value>() * (items.capacity() - items.len())
        }
        Value::Object(map) => map
            .iter()
            .map(|(key, child)| {
                // x86-64 calibration fixture below includes short nested
                // maps, retained capacity and keys. This is an admission
                // weight, never an allocator measurement.
                2 * (size_of::<Value>() + size_of::<String>())
                    + key.capacity()
                    + children(child)
            })
            .sum(),
        Value::String(s) => s.capacity(),
        Value::Number(_) => 8,
        _ => 0,
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub fn calibrate() {
    let start = crate::memory_meter::live();
    let tree = Value::Array((0..1024).map(|n| serde_json::json!({
        "id":format!("m{n}"),"at":n,"kind":"assistant","text":"x".repeat(128),
        "blocks":[{"tag":"p","kids":[{"text":"y".repeat(128)}]}]
    })).collect());
    let live = crate::memory_meter::live() - start;
    eprintln!("WEIGHT actual={live} charged={}", children(&tree)); // i18n-ok: counters
    drop(tree);
}
