//! `orders.*` of the `enterprise` RPC (see `client.rs`).
use super::client::Answer;
use super::Enterprise;
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn op(_ent: &Arc<Enterprise>, verb: &str, _p: &Value) -> Answer {
    Answer::error(format!("unknown enterprise op \"orders.{verb}\""))
}
