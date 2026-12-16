use super::{brief, json, reload_library_msg, Call, Value, C};

// Empty success replies omit the code. Every explicit refusal must fail the op,
// including the last nickname in a mixed project/global request.
fn checked(msg: &Value, reply: &Value) -> Result<(), String> {
    let code = &reply["code"];
    if code.is_null() || code == "LCS_OK" || code == 1 { return Ok(()) }
    Err(format!("KiCad returned {code} reloading {} from {}. {}",
        msg.get("nickname").unwrap_or(&msg["type"]), msg["scope"], reply["error_message"].as_str().unwrap_or("")))
}

pub(super) async fn execute(c: &dyn Call, spec: &Value, board: bool) -> Result<Value, String> {
    let (ty, msg) = reload_library_msg(spec, board)?;
    // KiCad checks the entire list before reloading any entry. A mixed
    // project/global list must therefore be retried one nickname at a time.
    let missing = |r: &Value| {
        (r["code"] == "LCS_NOT_FOUND" || r["code"] == 2)
            && !r["error_message"]
                .as_str()
                .unwrap_or("")
                .contains("not enabled")
    };
    let mut msg = msg;
    let mut r = brief(match c.call(&ty, msg.clone()).await {
        // Cold headless servers register the library adapter when its KIFACE loads.
        Err(e)
            if ty.ends_with("ReloadLibrary")
                && c.served() != Some(super::super::ipc::EMBEDDED)
                && (e.contains("AS_UNHANDLED") || e.contains("no handler available")) =>
        {
            c.call(
                &format!("{C}LoadAllLibraries"),
                json!({"type":[msg["type"]]}),
            )
            .await?;
            c.call(&ty, msg.clone()).await?
        }
        other => other?,
    });
    if spec.get("scope").is_none() && missing(&r) && msg["nickname"].is_array() {
        let names = msg["nickname"].as_array().unwrap();
        if names.len() == 1 {
            msg["scope"] = json!("LTS_GLOBAL");
            r = brief(c.call(&ty, msg.clone()).await?);
        } else {
            let mut results = vec![];
            for name in names {
                let mut one = json!({"type":msg["type"], "scope":"LTS_PROJECT", "nickname":[name]});
                let mut status = brief(c.call(&ty, one.clone()).await?);
                if missing(&status) {
                    one["scope"] = json!("LTS_GLOBAL");
                    status = brief(c.call(&ty, one.clone()).await?);
                }
                checked(&one, &status)?;
                results.push(json!({"nickname":name,"scope":one["scope"],"status":status}));
            }
            return Ok(json!({"type":msg["type"],"results":results}));
        }
    }
    checked(&msg, &r)?;
    let mut out = json!({"reloaded":msg.get("nickname").cloned().unwrap_or(json!("all"))});
    for key in ["type", "scope"] {
        if let Some(v) = msg.get(key) {
            out[key] = v.clone();
        }
    }
    if let Some(m) = r.as_object() {
        for (k, v) in m {
            out[k.as_str()] = v.clone();
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::Fut;
    use super::*;
    use std::sync::Mutex;

    struct Cold(Mutex<Vec<(String, Value)>>);
    impl Call for Cold {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
            Box::pin(async move {
                let mut calls = self.0.lock().unwrap();
                calls.push((ty.to_owned(), msg.clone()));
                match calls.len() {
                    1 => Err("KiCad answered AS_UNHANDLED: no handler available".into()),
                    2 => {
                        assert_eq!(ty, format!("{C}LoadAllLibraries"));
                        assert_eq!(msg, json!({"type":["LT_SYMBOL"]}));
                        Ok(json!({}))
                    }
                    3 => {
                        assert_eq!(calls[0], calls[2]);
                        Ok(json!({"code":"LCS_NOT_FOUND"}))
                    }
                    4 => {
                        assert_eq!(msg["scope"], "LTS_GLOBAL");
                        Ok(json!({"code":"LCS_OK"}))
                    }
                    _ => panic!("unexpected retry"),
                }
            })
        }
    }
    #[tokio::test]
    async fn cold_adapter_loads_once_then_retries_project_before_global() {
        let c = Cold(Mutex::new(vec![]));
        let out = execute(&c, &json!("Device"), false).await.unwrap();
        assert_eq!(out["code"], "LCS_OK");
        assert_eq!(out["scope"], "LTS_GLOBAL");
    }
}
