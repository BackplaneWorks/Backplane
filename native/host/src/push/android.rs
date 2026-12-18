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
        || v["error"]["details"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["errorCode"] == "UNREGISTERED"))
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
    let mut signer = crate::proc::std_cmd(crate::proc::Kind::Local, "openssl");
    signer
        .args(["dgst", "-sha256", "-sign"])
        .arg(home.join("secrets/fcm.pem"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let signature =
        apns::pipe_and_wait(&mut signer, input.as_bytes(), "openssl", "FCM signing").ok()?;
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
pub(super) async fn send(hub: &Arc<Hub>, d: Device, f: apns::Frame) -> Sent {
    let home = hub.cfg.home.clone();
    tokio::task::spawn_blocking(move || {
        // Re-read the short-lived OAuth bearer on every send for external rotation.
        let cfg: Value = std::fs::read(home.join("secrets/fcm.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let project = cfg["project_id"].as_str().unwrap_or_default();
        let token = bearer(&home, &cfg).unwrap_or_default();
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
