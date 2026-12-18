//! FCM HTTP v1, data-only so every delivery takes the same tap path.
use super::*;
pub(super) fn registered(d: &Device) -> bool {
    d.platform == "android" && d.kind == "alert"
}
fn message(d: &Device, f: &apns::Frame) -> Value {
    let mut p = f.payload.clone();
    let aps = p.as_object_mut().unwrap().remove("aps").unwrap_or_default();
    p["title"] = aps["alert"]["title"].clone();
    p["body"] = aps["alert"]["body"].clone();
    p["sound"] = json!(aps.get("sound").is_some());
    p["badge"] = aps["badge"].clone();
    p["threadId"] = p["thread"].clone();
    p["approvalId"] = p["ask"].clone();
    p["hubKey"] = json!(d.hub_key);
    let priority = if f.push_type == "alert" {
        "HIGH"
    } else {
        "NORMAL"
    };
    json!({"message":{"token":d.token,"android":{"priority":priority,"ttl":"3600s","restricted_package_name":d.bundle},"data":{"payload":p.to_string()}}})
}
fn outcome(code: u16, body: &str) -> Sent {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    if code == 200 {
        Sent::Ok
    } else if code == 410
        || v["error"]["details"].as_array().is_some_and(|ds| {
            ds.iter().any(|d| {
                d["errorCode"] == "UNREGISTERED"
                    || (code == 403 && d["errorCode"] == "SENDER_ID_MISMATCH")
                    || (code == 400
                        && d["errorCode"] == "INVALID_ARGUMENT"
                        && v["error"]["message"]
                            .as_str()
                            .is_some_and(|m| m.contains("registration token")))
            })
        })
    {
        Sent::Dead("FCM unregistered".into())
    } else {
        Sent::Later(format!("FCM HTTP {code}"))
    }
}
// Optional service-account flow. Sign with the private PEM kept alongside the
// account descriptor. Neither the JWT nor the OAuth token enters argv or logs.
fn bearer(home: &std::path::Path, cfg: &Value) -> Option<String> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as b64, Engine};
    use std::process::Stdio;
    if let Some(token) = cfg["access_token"].as_str() {
        return Some(token.to_owned());
    }
    let issuer = cfg["client_email"].as_str()?;
    let now = now_s();
    let endpoint = "https://oauth2.googleapis.com/token";
    let claims = json!({"iss":issuer,"scope":"https://www.googleapis.com/auth/firebase.messaging","aud":endpoint,"iat":now,"exp":now+3600});
    let input = format!(
        "{}.{}",
        b64.encode(br#"{"alg":"RS256","typ":"JWT"}"#),
        b64.encode(claims.to_string())
    );
    // Google service-account JSON uses an unencrypted PKCS#8 RSA key.
    let signature = if let Some(pem) = cfg["private_key"].as_str() {
        use base64::engine::general_purpose::STANDARD;
        let encoded: String = pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der =
            rustls::pki_types::PrivateKeyDer::try_from(STANDARD.decode(encoded).ok()?).ok()?;
        let key = rustls::crypto::ring::sign::any_supported_type(&der).ok()?;
        key.choose_scheme(&[rustls::SignatureScheme::RSA_PKCS1_SHA256])?
            .sign(input.as_bytes())
            .ok()?
    } else {
        let mut signer = crate::proc::std_cmd(crate::proc::Kind::Local, "openssl");
        signer
            .args(["dgst", "-sha256", "-sign"])
            .arg(home.join("secrets/fcm.pem"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        apns::pipe_and_wait(&mut signer, input.as_bytes(), "openssl", "FCM signing").ok()?
    };
    let body = format!(
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={input}.{}",
        b64.encode(signature)
    );
    let mut request = crate::proc::std_cmd(crate::proc::Kind::Net, "curl");
    request
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "8",
            "--proto",
            "=https",
            "--data-binary",
            "@-",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let reply = apns::pipe_and_wait(&mut request, body.as_bytes(), "curl", "FCM exchange").ok()?;
    Some(
        serde_json::from_slice::<Value>(&reply).ok()?["access_token"]
            .as_str()?
            .to_owned(),
    )
}
type Cached = (Vec<u8>, u64, String);
static OAUTH: std::sync::Mutex<Option<Cached>> = std::sync::Mutex::new(None);
fn cached_bearer(home: &std::path::Path, cfg: &Value) -> Option<String> {
    use sha2::{Digest, Sha256};
    if cfg["access_token"].is_string() {
        return bearer(home, cfg);
    }
    let mut hash = Sha256::new();
    hash.update(cfg.to_string());
    if !cfg["private_key"].is_string() {
        hash.update(std::fs::read(home.join("secrets/fcm.pem")).ok()?);
    }
    let key = hash.finalize().to_vec();
    let mut cache = OAUTH.lock().ok()?;
    if let Some((k, until, value)) = cache.as_ref() {
        if *k == key && *until > now_s() {
            return Some(value.clone());
        }
    }
    let value = bearer(home, cfg)?;
    *cache = Some((key, now_s() + 2700, value.clone()));
    Some(value)
}
fn distributor(url: &str, urgent: bool) -> Sent {
    use std::process::Stdio;
    if !crate::net::devices::safe_endpoint(url) {
        return Sent::Later("Distributor not allowed".into());
    }
    let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Net, "curl");
    let urgency = if urgent { "high" } else { "normal" };
    cmd.args([
        "-q",
        "--silent",
        "--globoff",
        "--max-time",
        "8",
        "--proto",
        "=https",
        "--header",
        "TTL: 3600",
        "--header",
        &format!("Urgency: {urgency}"),
        "--header",
        "Content-Type: application/octet-stream",
        "--data-binary",
        "wake",
        "--output",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        "--write-out",
        "%{http_code}",
        "--config",
        "-",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let config = format!("url = \"{url}\"\n");
    let code = apns::pipe_and_wait(&mut cmd, config.as_bytes(), "curl", "UnifiedPush")
        .ok()
        .and_then(|r| String::from_utf8(r).ok()?.parse::<u16>().ok())
        .unwrap_or(0);
    distributor_status(code)
}
fn distributor_status(code: u16) -> Sent {
    match code {
        200..=299 => Sent::Ok,
        404 | 410 => Sent::Dead("Distributor endpoint retired".into()),
        _ => Sent::Later(format!("Distributor HTTP {code}")),
    }
}
#[test]
fn endpoint_retirement() {
    assert!(matches!(distributor_status(201), Sent::Ok));
    assert!(matches!(distributor_status(404), Sent::Dead(_)));
    assert!(matches!(distributor_status(410), Sent::Dead(_)));
    assert!(matches!(distributor_status(429), Sent::Later(_)));
    assert!(matches!(
        outcome(
            403,
            r#"{"error":{"details":[{"errorCode":"SENDER_ID_MISMATCH"}]}}"#
        ),
        Sent::Dead(_)
    ));
    assert!(matches!(
        outcome(
            400,
            r#"{"error":{"details":[{"errorCode":"INVALID_ARGUMENT"}]}}"#
        ),
        Sent::Later(_)
    ));
}
pub(super) async fn send(hub: &Arc<Hub>, d: Device, f: apns::Frame) -> Sent {
    let home = hub.cfg.home.clone();
    tokio::task::spawn_blocking(move || {
        if d.token.starts_with("https://") {
            return distributor(&d.token, f.push_type == "alert");
        }
        // Re-read the short-lived OAuth bearer on every send for external rotation.
        let cfg: Value = std::fs::read(home.join("secrets/fcm.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let project = cfg["project_id"].as_str().unwrap_or_default();
        let token = cached_bearer(&home, &cfg).unwrap_or_default();
        if project.is_empty()
            || !project
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || token.is_empty()
            || token.chars().any(char::is_control)
        {
            return Sent::Later("FCM credentials unavailable".into());
        }
        let url = format!("https://fcm.googleapis.com/v1/projects/{project}/messages:send");
        match enterprise::bearer_post(&home, &url, &token, &message(&d, &f).to_string()) {
            Ok((401, _)) => {
                if let Ok(mut cache) = OAUTH.lock() {
                    *cache = None;
                }
                Sent::Later("FCM authorization expired".into())
            }
            Ok((code, body)) => outcome(code, &body),
            Err(_) => Sent::Later("FCM unavailable".into()),
        }
    })
    .await
    .unwrap_or_else(|_| Sent::Later("FCM interrupted".into()))
}
#[test]
fn routing_and_retirement() {
    let d = Device {
        token: "tok".into(),
        ..Default::default()
    };
    let mut f = apns::Frame::clear(&[], 0);
    f.payload = json!({"aps":{"alert":{"title":"Review"}},"thread":"t","ask":"a","botId":"b"});
    let m = message(&d, &f);
    let p: Value = serde_json::from_str(m["message"]["data"]["payload"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&p["threadId"], &p["approvalId"], &p["botId"]),
        (&json!("t"), &json!("a"), &json!("b"))
    );
    assert!(matches!(outcome(410, ""), Sent::Dead(_)));
    assert!(matches!(
        outcome(
            404,
            r#"{"error":{"details":[{"errorCode":"UNREGISTERED"}]}}"#
        ),
        Sent::Dead(_)
    ));
    assert!(matches!(outcome(404, ""), Sent::Later(_)));
}
