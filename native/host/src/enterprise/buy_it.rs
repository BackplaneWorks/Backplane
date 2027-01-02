//! Only the account present when Send was approved may receive this quote.
//! Never send quote tokens, delivery addresses or the raw service response.
use super::{curl_request, read_secrets, Secrets};
use base64::Engine;
use serde_json::{json, Value};
use std::path::Path;

fn identity(s: &Secrets) -> Value {
    json!({"url":s.url,"org":s.org_slug,"email":s.email})
}

pub fn account(home: &Path) -> Value {
    read_secrets(home)
        .as_ref()
        .map(identity)
        .unwrap_or(Value::Null)
}

pub fn prepare(
    account: &Value,
    dir: &Path,
    files: &[String],
    manifest: &Value,
) -> Result<Value, String> {
    if account.is_null() {
        return Ok(Value::Null);
    }
    let mut docs = vec![];
    let mut size = 0;
    for file in files {
        let bytes =
            std::fs::read(dir.join(file)).map_err(|_| "Cannot read the approved file copy.")?;
        size += bytes.len();
        if bytes.is_empty() || bytes.len() > 5 * 1024 * 1024 || size > 5800000 || files.len() > 200
        {
            return Err(
                "Enterprise accepts up to 200 non-empty files, 5 MB each and 5.8 MB combined."
                    .into(),
            );
        }
        docs.push(json!({"fileName":file,"kind":"other","contentBase64":base64::engine::general_purpose::STANDARD.encode(bytes)}));
    }
    let parts = manifest["parts"].as_array().ok_or("Missing parts")?;
    let quantity: u64 = parts
        .iter()
        .map(|p| {
            p["qty"]
                .as_u64()
                .or_else(|| p["qty"].as_str()?.parse().ok())
                .unwrap_or(1)
        })
        .sum();
    let title = parts
        .first()
        .and_then(|p| p["name"].as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Buy it");
    Ok(json!({"account":account,"request":{"title":title,"quantity":quantity,"files":docs}}))
}

fn request(ledger: &Value, id: &str, q: &Value, stage: &str) -> Option<Value> {
    let mut body = ledger["request"].clone();
    let total = q["quote"]["total"]
        .as_f64()
        .or_else(|| ledger["terms"]["totalCents"].as_f64().map(|n| n / 100.0))?;
    if !(0.0..=1e10).contains(&total) {
        return None;
    }
    body["totalCents"] = json!((total * 100.0).round() as i64);
    body["currency"] = json!(q["quote"]["currency"]
        .as_str()
        .or_else(|| ledger["terms"]["currency"].as_str())
        .unwrap_or("USD"));
    body["quoteId"] = json!(id);
    body["status"] = json!(stage);
    body["tracking"] = json!(q["order"]["tracking"].as_str());
    Some(body)
}

pub(crate) const OFFLINE: &str = "Enterprise is unavailable. Backplane will retry the order update.";
pub(crate) const SIGN_IN: &str = "Sign in to the original Enterprise account to sync this order.";

/// Queue only commercial terms and tracking. The raw quote includes the
/// checkout credential and must never enter this queue.
pub fn enqueue(ledger: &mut Value, id: &str, q: &Value, stage: &str) {
    if ledger.is_null() {
        return;
    }
    let Some(mut body) = request(ledger, id, q, stage) else {
        return;
    };
    body.as_object_mut().unwrap().remove("files");
    ledger["terms"] = json!({"totalCents":body["totalCents"],"currency":body["currency"]});
    if !ledger["pending"].is_array() {
        ledger["pending"] = json!([]);
    }
    let queue = ledger["pending"].as_array_mut().unwrap();
    if let Some(last) = queue.last_mut().filter(|v| v["status"] == stage) {
        *last = body;
    } else {
        queue.push(body);
    }
}

pub async fn flush(home: &Path, ledger: &mut Value) -> Result<bool, &'static str> {
    let mut allowed = false;
    while let Some(mut body) = ledger["pending"].get(0).cloned() {
        let s = read_secrets(home).ok_or(SIGN_IN)?;
        if s.email.is_empty() || s.org_slug.is_empty() || identity(&s) != ledger["account"] {
            return Err(SIGN_IN);
        }
        if body["status"] == "quoted" {
            body["files"] = ledger["request"]["files"].clone();
        }
        let cancelling = body["status"] == "cancelled";
        let home = home.to_owned();
        let url = format!("{}/v1/orders/buy-it", s.url);
        let (code, response) = tokio::task::spawn_blocking(move || {
            curl_request(&home, "POST", &url, Some(&s.token), Some(&body.to_string()))
        })
        .await
        .map_err(|_| OFFLINE)?
        .map_err(|_| OFFLINE)?;
        match code {
            200 => (),
            401 => return Err(SIGN_IN),
            403 => return Err("Your Enterprise account needs permission to write orders."),
            404 => return Err("Enterprise could not find the order or the Buy it service. Ask your administrator to check the server version."),
            409 => return Err("Enterprise declined the order update. Check approval and request a fresh quote if the terms changed."),
            400 | 413 | 422 => return Err("Enterprise rejected this order. Check the quote and file sizes."),
            _ => return Err(OFFLINE),
        }
        let result: Value = serde_json::from_str(&response).map_err(|_| OFFLINE)?;
        allowed = result["canPay"].as_bool().ok_or(OFFLINE)?;
        ledger["state"] = result["state"].clone();
        if matches!(result["state"].as_str(), Some("cancelled" | "rejected" | "declined")) {
            allowed = false;
        }
        // A receipt can be acknowledged without changing a paid order.
        // Never infer cancellation from HTTP success or canPay alone.
        if cancelling {
            match result["state"].as_str() {
                Some("cancelled") => allowed = false,
                Some(_) => return Err("Enterprise kept this order active. Check its payment status in Orders."),
                None => return Err(OFFLINE),
            }
        }
        ledger["request"]["files"] = json!([]);
        ledger["pending"].as_array_mut().unwrap().remove(0);
    }
    Ok(allowed)
}

#[cfg(test)]
pub async fn sync(
    home: &Path,
    ledger: &mut Value,
    id: &str,
    q: &Value,
    stage: &str,
) -> Result<bool, &'static str> {
    enqueue(ledger, id, q, stage);
    flush(home, ledger).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sends_only_receipt_fields() {
        let q = json!({"quote":{"total":112.4},"token":"private","order":{"status":"shipped","tracking":"ABC","address":"private"}});
        let body = request(
            &json!({"request":{"title":"Board","quantity":5},"account":{"email":"private"}}),
            "q_mock",
            &q,
            "shipped",
        )
        .unwrap();
        assert_eq!(body["totalCents"], 11240);
        assert_eq!(body["tracking"], "ABC");
        assert!(!body.to_string().contains("private"));
    }
}
