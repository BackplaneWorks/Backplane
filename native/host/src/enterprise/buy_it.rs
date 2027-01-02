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
    let total = q["quote"]["total"].as_f64()?;
    if !(0.0..=1e10).contains(&total) {
        return None;
    }
    body["totalCents"] = json!((total * 100.0).round() as i64);
    body["currency"] = json!(q["quote"]["currency"].as_str().unwrap_or("USD"));
    body["quoteId"] = json!(id);
    body["status"] = json!(stage);
    body["tracking"] = json!(q["order"]["tracking"].as_str());
    Some(body)
}

pub async fn sync(
    home: &Path,
    ledger: &mut Value,
    id: &str,
    q: &Value,
    stage: &str,
) -> Option<bool> {
    let body = request(ledger, id, q, stage)?;
    let s = read_secrets(home)?;
    if s.email.is_empty() || s.org_slug.is_empty() || identity(&s) != ledger["account"] {
        return None;
    }
    let home = home.to_owned();
    let url = format!("{}/v1/orders/buy-it", s.url);
    let (code, response) = tokio::task::spawn_blocking(move || {
        curl_request(&home, "POST", &url, Some(&s.token), Some(&body.to_string()))
    })
    .await
    .ok()?
    .ok()?;
    if code != 200 {
        return None;
    }
    let result: Value = serde_json::from_str(&response).ok()?;
    let allowed = result["canPay"].as_bool()?;
    ledger["request"]["files"] = json!([]);
    Some(allowed)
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
