//! Test the union of built-ins. No single thread can list all of these at
//! once (private coordinator, front office, room member, buy thread, etc.).
use super::{bloodroute, kicad_code, pilot, tscircuit_def, ToolSet, IMPLEMENTED};
use crate::{
    agents::{blender, discovery, sexcrandr, solidcad, wake},
    bots::{focus_tools, ledger, mail, recall, swarm, tools},
    fab, files, google, mcpx, plan, push::widgets, review, settings, skillx, solidcraft, term,
};
use serde_json::Value;
use std::collections::BTreeSet;

// In test builds Agents::add_tools requires this trait. A new production
// ToolSet must join the audit here. Test doubles implement it locally.
pub trait Registered: ToolSet {}

macro_rules! tool_sets {
    ($($set:ty => $definitions:expr),+ $(,)?) => {
        $(impl Registered for $set {})+
        fn extensions() -> Vec<Value> {
            let mut all = Vec::new();
            $(
                let defs: Vec<Value> = $definitions;
                assert!(!defs.is_empty(), "empty tool set: {}", stringify!($set));
                all.extend(defs);
            )+
            all
        }
    };
}

fn checked(names: &[&str], defs: Vec<Value>) -> Vec<Value> {
    let listed: BTreeSet<_> = defs.iter().map(name).collect();
    assert_eq!(
        listed,
        names.iter().copied().collect(),
        "schemas and dispatch disagree"
    );
    defs
}

fn name(def: &Value) -> &str {
    def["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .expect("missing tool name")
}

tool_sets! {
    tools::BotToolSet => [
        checked(tools::NAMES, tools::defs()),
        checked(ledger::NAMES, ledger::defs()),
        checked(&swarm::NAMES, swarm::defs()),
        swarm::room_defs(),
    ].concat(),
    focus_tools::FocusTools => checked(&focus_tools::TOOL_NAMES, focus_tools::tool_defs()),
    widgets::Tools => checked(widgets::NAMES, widgets::defs()),
    mail::tools::MailTools => checked(&mail::tools::OWN, mail::tools::OWN.map(mail::tools::tool).into()),
    recall::Tools => recall::defs(),
    google::tools::GoogleTools => checked(&google::tools::NAMES, google::tools::defs()),
    wake::WakeTools => checked(&wake::NAMES, wake::defs(&wake::NAMES)),
    files::tools::Tools => checked(files::tools::NAMES, files::tools::defs()),
    files::share::Tool => files::share::defs(),
    files::openlink::Tools => vec![files::openlink::def()],
    solidcraft::mechtab::Tools => vec![solidcraft::mechtab::def()],
    fab::Tools => vec![fab::tool_def()],
    plan::Tools => checked(plan::NAMES, plan::defs()),
    review::Tools => vec![review::tool_def(), review::judged_def(), review::gerber_verify_def()],
    mcpx::tools::McpTools => checked(mcpx::tools::NAMES, mcpx::tools::McpTools.list("")),
    skillx::tools::SkillTools => checked(skillx::tools::NAMES, skillx::tools::SkillTools.list("")),
    // Only the harness tools are built in. Names learned from an installed
    // SolidCraft server require their own explicit policy rules.
    solidcad::Cad => checked(solidcad::harness::OWN, solidcad::own_defs()),
}

pub(crate) fn builtin_names() -> BTreeSet<String> {
    let mut defs = extensions();
    defs.extend(settings::order::defs(true, true));
    defs.extend(term::teach::replay_tools());
    defs.extend(blender::tools());
    defs.extend(sexcrandr::tools());
    defs.extend([
        tscircuit_def(),
        files::kicad::ksim_tool::def(),
        pilot::definition(),
        kicad_code::definition(),
        bloodroute::definition(),
    ]);
    discovery::add(&mut defs); // also adds harness_guide

    // Include dispatch names even if hidden from tools/list (task_delete).
    defs.iter()
        .map(name)
        .chain(IMPLEMENTED.iter().copied())
        .chain(term::tools::NAMES.iter().copied())
        .map(str::to_owned)
        .collect()
}
