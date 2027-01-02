//! Member-owned agent homes. The server chooses the machine from the signed-in
//! identity. Never take a VM or owner id from a client for these operations.
use super::client::{self, Answer, State};
use super::policy::{self, Capability, PolicyState};
use super::Enterprise;
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn op(ent: &Arc<Enterprise>, verb: &str, _p: &Value) -> Answer {
    let capability = match verb {
        "get" | "start" | "request" => Capability::ComputeVmUse,
        "requests" => Capability::ComputeVmManage,
        _ => return Answer::error("Unknown agent home action."),
    };
    let policy = policy::state_for(&ent.hub.cfg.home);
    if let Err(denial) = policy.check_capability(capability) {
        let state = match policy {
            PolicyState::Revoked { .. } => State::SignedOut,
            PolicyState::Unverified { .. } => State::Offline,
            _ => State::NotAllowed,
        };
        return Answer::of(state, denial.message);
    }
    let answer = match verb {
        "get" => client::get(ent, "/v1/home").await,
        // The queue includes member emails. Never serve a cached admin list.
        "requests" => return client::item(ent, "/v1/home/requests").await,
        "start" => client::send(ent, "POST", "/v1/home", None).await,
        "request" => client::send(ent, "POST", "/v1/home/request", None).await,
        _ => unreachable!(),
    };
    if answer.is_ok() && verb == "start" {
        // Surface the assigned VM in Machines even if it is still starting.
        crate::net::enterprise_hub::refresh_soon_with(&ent.hub, &ent.net_shared);
    }
    present(answer)
}

// A cached snapshot can describe where work last ran, but cannot attest
// that a machine is still online or that starting one is still allowed.
fn present(mut answer: Answer) -> Answer {
    if answer.state == State::Offline && answer.data.is_object() {
        for key in ["canCreate", "canRequest"] {
            answer.data[key] = false.into();
        }
        if let Some(vm) = answer.data["home"].as_object_mut() {
            vm.insert("canStart".into(), false.into());
            vm.insert("canStop".into(), false.into());
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offline_home_is_read_only_and_keeps_last_observation() {
        let live = Answer::ok(json!({
            "home":{"state":"online","name":"Bot Home","canStart":false,"canStop":true},
            "canCreate":false,"canRequest":false
        }));
        assert_eq!(present(live.clone()).data["home"]["canStop"], true);
        let stale = present(Answer { state: State::Offline, ..live.clone() });
        assert_eq!(stale.fetched_at, live.fetched_at);
        assert_eq!(stale.data["home"]["name"], "Bot Home");
        assert_eq!(stale.data["home"]["canStop"], false);
        let empty = present(Answer {
            state: State::Offline,
            ..Answer::ok(json!({"home":null,"canCreate":true,"canRequest":true}))
        });
        assert_eq!(empty.data, json!({"home":null,"canCreate":false,"canRequest":false}));
        assert!(present(Answer::of(State::SignedOut, "")).data.is_null());
    }
}
