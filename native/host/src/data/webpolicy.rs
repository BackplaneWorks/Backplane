//! Browser data/1 requests are authorized before dispatch, including forwarded requests.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy { Passive, Activity, Devices, MachineSetup, Denied }

/// None identifies an unclassified method in the coverage test. Dispatch denies it.
fn classify(method: &str, params: &Value) -> Option<Policy> {
    use Policy::*;
    Some(match method {
        "keybinds.list" | "keybinds.sync" => Passive,
        // Only the paired hub's read-only tabs. Credentials and all mutations stay off data/1.
        "enterprise" => match params["op"].as_str() {
            Some("teams.overview" | "libraries.get" | "orders.list" | "home.get")
                if params.as_object().is_some_and(|o| o.len() == 1) => Passive,
            _ => Denied,
        },
        "devices.page" => Devices,
        "blender.runtime" => Denied,
        "kicad.blood.install" => if params["consent"] == true && params["version"].as_str().is_some_and(|v| !v.trim().is_empty()) { Activity } else { Denied },
        "machines.setup.page" | "machines.setup.act" => MachineSetup,
        // a project's page asking for its first thread (`ensure`, data/ext.rs) makes one, as `thread.create` does
        "viewer.rail" if params["ensure"] == true => Activity,
        "thread.pick" => match params["action"].as_str() {
            Some("provider" | "model" | "effort" | "speed" | "runtime" | "interaction") => Activity,
            _ => Denied,
        },
        "composer.run" => {
            use crate::session::composer::{word_of, Word};
            match word_of(params["text"].as_str().unwrap_or("")) {
                Some(Word::Btw(_) | Word::Settle | Word::Intent(_) | Word::Project(_) | Word::Spawn | Word::Give) => Activity,
                _ => Denied,
            }
        }
        "ask.answer"
        | "bot.say"
        | "find"
        | "kicad.blood.edit" | "kicad.blood.takeover" | "kicad.blood.review_focus"
        | "kicad.checks.focus"
        | "kicad.checks.run"
        | "kicad.install.cancel"
        | "message.delete"
        | "message.send"
        | "mgmt.bom.edit"
        | "mgmt.panel"
        | "keybinds.set"
        | "models.favorite"
        | "project.act"
        | "project.add"
        | "project.move"
        | "push.ack"
        | "push.ack_all"
        | "push.clear"
        | "push.mark_all_read"
        | "push.test"
        | "outbox.remove"
        | "queue.act"
        | "review.comment"
        | "review.tick"
        | "room.keep"
        | "room.post"
        | "room.post.delete"
        | "search"
        | "sidebar.act"
        | "swarm.act"
        | "swarm.create"
        | "swarm.post"
        | "machine.term.new"
        | "machine.term.signin"
        | "term.new"
        | "term.resize"
        | "term.stop"
        | "term.write"
        | "thread.act"
        | "thread.budget"
        | "thread.quota"
        | "thread.context.mcp"
        | "thread.create"
        // the uberbot of a hub that has none (Create Uberbot): what it is then told goes as `bot.say` does
        | "bot.create"
        | "thread.model"
        | "thread.move_project"
        | "thread.move_machine"
        | "thread.planonce"
        | "thread.review"
        | "plan.approve"
        | "plan.enable"
        | "plan.focus"
        | "plan.seed"
        | "plan.stop"
        | "plan.resume"
        | "plan.update"
        | "plan.verify"
        | "turn.interrupt"
        | "viewer.compare"
        | "viewer.redline"
        | "viewer.optimize"
        | "viewer.follow"
        | "viewer.eda"
        | "viewer.layout.act"
        | "viewer.watch"
        | "voice.act"
        | "POST /voice/in"
        | "voice.start"
        | "voice.stop"
        | "work.act"
        | "clone.start"
        | "clone.cancel"
        | "clone.retry"
        | "clone.signin"
        | "home.move.dismiss"
        // presses a browser already makes in another form: an approval answered (`ask.answer`), a job stopped (`turn.interrupt`); taking a grant
        // back only narrows what a bot may do
        | "approval.cards.act"
        | "bot.tasks.act"
        | "approval.grants.revoke"
        | "focus.decision.act"
        | "focus.radar.act"
        | "focus.brief.generate"
        | "fleet.update.start"
        | "fleet.update.cancel"
        | "fleet.update.settings"
        | "focus.overnight.launch"
        | "focus.pillar.save"
        | "widgets.save"
        | "widgets.delete"
        | "widgets.act"
        | "focus.setting.set"
        | "limits.set"
        | "solidcraft.web.install"
        | "files.act"
        | "viewer.hunk"
        | "review.code"
        | "files.reveal" => Activity,
        "attachment.get"
        | "badge.list"
        | "bot.cat"
        | "bot.delete"
        | "bot.mode"
        | "bots.list"
        | "presence.get"
        | "bot.tasks.get"
        | "approval.cards.get"
        | "approval.grants.get"
        | "focus.get"
        | "glance.get"
        | "widgets.list"
        | "widgets.get"
        | "bot.memory.conflicts"
        | "prompt.second_machine.get"
        | "cat.rig"
        | "desk.look"
        | "dirs.list"
        | "clone.status"
        | "clone.repos"
        | "clone.dest"
        | "fab.profile"
        | "files.entries"
        | "files.load"
        | "files.find"
        | "files.git"
        | "chats.list"
        | "history.list"
        | "improvements.project"
        | "improvements.projects"
        | "kicad.checks.fix"
        | "kicad.blood.scene"
        | "kicad.checks.list"
        | "kicad.checks.watch"
        | "limits.get"
        | "link.resolve"
        | "locks.list"
        | "mech.list"
        | "composer.complete"
        | "mentions.list"
        | "mentions.resolve"
        | "message.image"
        | "mgmt.bom.alts"
        | "mgmt.bom.search"
        | "mgmt.bom.recheck"
        | "mgmt.life.part"
        | "mgmt.watch"
        | "models.list"
        | "plan.get"
        // the person's own identifiers, for the page's streamer mode to hide (settings/privacy.rs); no secret value is in it
        | "privacy.ids"
        | "project.card"
        | "project.home"
        | "projects.list"
        | "push.status"
        | "review.list"
        | "review.page"
        | "room.delete"
        | "room.posts"
        | "shell.sync"
        | "sidebar.sections"
        | "subscribe"
        | "swarm.get"
        | "swarm.list"
        | "term.list"
        | "term.read"
        | "term.unwatch"
        | "term.watch"
        | "thread.entries"
        | "thread.open"
        | "thread.order"
        | "thread.picker"
        | "thread.queue"
        | "thread.sub"
        | "thread.usage"
        | "thread.work"
        | "threads.list"
        | "unsubscribe"
        | "thread.context"
        // the OS sandbox a thread's agent runs in and what this machine can enforce: shown, never a secret
        | "sandbox.page"
        | "sandbox.thread"
        | "viewer.diff"
        | "viewer.review"
        | "viewer.files"
        | "viewer.resync" | "viewer.box_select" | "viewer.mech_select" | "viewer.refine" | "viewer.info"
        | "viewer.layers"
        | "viewer.layout"
        | "viewer.probe"
        | "viewer.rail"
        | "viewer.refs"
        | "voice.always"
        | "voice.page"
        | "voice.view"
        | "fleet.update.status"
        | "solidcraft.web.status" => Passive,
        // Signing this hub in (docs/web-pairing-threat-model.md, "Signing in from a paired browser"): the accounts and their state are read, and a
        // sign-in is started, answered, cancelled or checked. The browser is given a link, a device code and a box for the code or address the
        // provider's page ends on; the hub keeps the credential and no reply carries one. Removing an account, a bot's grant of a Google account
        // (`bot:<id>`), making a Claude sync token (it travels to every linked machine) and gateway keys stay native.
        "account.view"
        | "accounts.usage"
        | "accounts.page" => Passive,
        "sexcrandr.pane" => match params["action"].as_str() {
            Some("status" | "poll" | "revision" | "frame") => Passive,
            Some("start" | "cancel" | "live" | "input" | "png") => Activity,
            _ => Denied,
        },
        "account.act" => match params["action"].as_str() {
            Some("add") if params["provider"].as_str() == Some("claude-sync") => Denied,
            Some("signin" | "add" | "code" | "cancel" | "check") => Activity,
            _ => Denied,
        },
        // The hub's own update: what it is doing, and Check now, Cancel download, Restart & install and Later, as `fleet.update.start` already does for every
        // machine. The hub installs only what the release key signed, on the channel set natively: the channel stays native.
        "update.status" => Passive,
        "update.check"
        | "update.now"
        | "update.cancel"
        | "update.later" => Activity,
        "app.update"
        | "update.channel" => Denied,
        // Phone pane input. Native debugger attachment is outside this interface.
        "browser" => match params["op"].as_str() {
            Some("navigate" | "click" | "type" | "press" | "scroll" | "takeover" | "handback") => Activity,
            Some("toolbar") if params["command"] == "tabs" && super::ext::tab_action(params).is_some() => Activity,
            Some("toolbar") if matches!(params["command"].as_str(), Some("back" | "forward" | "reload")) => Activity,
            _ => Denied,
        },
        // Settings › Browser: the hub's start page, a setting of the hub machine's browser.
        "browser.page"
        | "browser.page.act" => Denied,
        // The web client masks locally. A browser session must not turn off phone privacy.
        "streamer.set" => Denied,
        // Settings › Sandbox from a browser: a session that may open a terminal on this machine (`term.new`) gains nothing by changing what
        // confines an agent, and the hub checks every value (agents/sandbox/policy.rs) whoever sends it.
        "sandbox.page.act" => Activity,
        // Requires a native push registration or changes its delivery settings.
        "device.drop"
        | "device.prefs"
        | "device.register"
        | "push.prefs"
        | "push.seen"
        | "push.state"
        | "push.mute"
        | "notify.page"
        | "notify.page.act" => Denied,
        // Native Devices can approve, revoke and change ingress; its page also renders pending comparison codes.
        "devices.page.act" | "tailscale.serve.fix" => Denied,
        // Controls host discovery, migration or ingress.
        "hub.offer.done"
        | "hub.offer.take"
        | "machines.page"
        | "machines.page.act"
        | "onboard.act"
        | "onboard.view" => Denied,
        // Displays or changes installed MCP service configuration and OAuth sign-in state (vault secrets remain Denied).
        "mcp.page" => Passive,
        "mcp.page.act" => Activity,
        // Displays or changes installed custom skill configuration.
        "skill.page"
        | "skill.page.act" => Denied,
        // Initiates or cancels an order or checkout.
        "order.buy"
        | "order.cancel"
        | "thread.buy" => Denied,
        // Commits and pushes the thread's work (the Diff header's Commit & push and PR): native apps only.
        "viewer.git" => Denied,
        "thread.restore" => Denied,
        // The ring's recordings: listed and found (their words, where each went, the link that plays one), and heard again.
        "ring.list" => Passive,
        "ring.hear" => Activity,
        // Native ring transport setup and delivery: the webhook's token (on `ring.page`), a note's raw form, sending to the bot, the desktop's own search.
        "ring.get"
        | "ring.page"
        | "ring.page.act"
        | "ring.search"
        | "ring.send"
        | "ring.setup" => Denied,
        // Vault or provider credential management.
        "secret.asks"
        | "secret.dismiss"
        | "secret.set"
        | "voice.key" => Denied,
        // Host-wide notification, telemetry or suggestion preferences.
        "star.nudge"
        | "star.offer"
        | "telemetry.notice"
        | "telemetry.notice.act" => Denied,
        // Native voice configuration, including model installation and settings writes.
        "voice.page.act" => Denied,
        // Where the bots live is the person's to move from a paired machine or phone: a browser reads the presence and dismisses a notice, no more.
        "presence.act" | "home.move" => Denied,
        // What a machine may run for a bot, and which of two edits of a bot's memory is kept: the Machines page and the bots' memory are not a
        // browser's to change today (`machines.page.act`), so neither are these; the page shows them read-only and says where to decide.
        "prompt.second_machine.act" | "bot.memory.resolve" => Denied,
        _ => return None,
    })
}

pub fn policy(method: &str, params: &Value) -> Policy {
    classify(method, params).unwrap_or(Policy::Denied)
}

/// Whether a paired browser may run this composer word (`/settle`); true for what is no word of the composer.
fn may_run(word: &str) -> bool {
    crate::session::slash_args::lookup(word).is_none() || policy("composer.run", &serde_json::json!({"text": word})) != Policy::Denied
}

/// `hello.commands` for a paired browser: a word it may not run is marked `refused`. The page offers none of those, and still knows each for a
/// command: typed by hand it is refused in words, never taken for a message.
pub fn browser_words(mut words: Value) -> Value {
    for w in words.as_array_mut().into_iter().flatten() {
        if !may_run(w["word"].as_str().unwrap_or("")) { w["refused"] = Value::Bool(true) }
    }
    words
}

/// `composer.complete` for a paired browser: without the words it may not run.
pub fn browser_complete(mut reply: Value) -> Value {
    if let Some(items) = reply["items"].as_array_mut() { items.retain(|i| may_run(i["word"].as_str().unwrap_or(""))) }
    reply
}

/// Authorize a data/1 client request (browser or native) against both the browser
/// allow-list (when `is_browser` is true) and the active Backplane Enterprise policy
/// (44 capabilities, seat-tier ceiling, org hard-denies, effort caps, provider/model rules,
/// and fail-closed session/policy state).
pub fn authorize_with_enterprise(
    is_browser: bool,
    method: &str,
    params: &Value,
    ent: &crate::enterprise::policy::PolicyState,
) -> Result<Policy, crate::enterprise::policy::PolicyDenial> {
    let base = if is_browser {
        policy(method, params)
    } else {
        Policy::Activity
    };
    if base == Policy::Denied {
        return Ok(Policy::Denied);
    }
    // Check remote /far access when a data/1 request targets another machine (`<link>~<id>`).
    if ent.is_enforced() {
        let th = params["thread"].as_str().unwrap_or("");
        let pr = params["project"].as_str().unwrap_or("");
        if matches!(method, "machine.term.new" | "machine.term.signin") || crate::data::machines::is_far(params["key"].as_str().unwrap_or("")) || crate::data::machines::is_far(th) || crate::data::machines::is_far(pr) {
            ent.check_capability(crate::enterprise::policy::Capability::MachinesRemoteFar)?;
        }
        ent.check_rpc(method, params)?;
    }
    Ok(base)
}

#[cfg(test)]
#[path = "webpolicy_web_tests.rs"]
mod web_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn allowed(m: &str, p: &Value) -> bool { matches!(policy(m, p), Policy::Passive | Policy::Activity) }

    #[test]
    fn enterprise_tabs_only_read_the_paired_account() {
        use serde_json::json;
        for op in ["teams.overview", "libraries.get", "orders.list", "home.get"] {
            assert_eq!(policy("enterprise", &json!({"op":op})), Policy::Passive);
            assert_eq!(policy("enterprise", &json!({"op":op,"on":"other"})), Policy::Denied);
        }
        for op in ["", "status", "begin", "set_token", "home.start", "home.requests", "orders.approve", "libraries.sync"] {
            assert_eq!(policy("enterprise", &json!({"op":op})), Policy::Denied);
        }
    }

    #[test]
    fn blood_install_requires_consent_and_a_version() {
        use serde_json::json;
        let method = "kicad.blood.install";
        for p in [json!({}), json!({"consent":true}), json!({"version":"18"}), json!({"version":"18","consent":false})] {
            assert_eq!(policy(method, &p), Policy::Denied);
        }
        assert_eq!(policy(method, &json!({"version":"18","consent":true})), Policy::Activity);
        assert_eq!(policy("kicad.install.cancel", &json!({})), Policy::Activity);
    }

    #[test]
    fn browser_captures_without_launching_a_window() {
        use serde_json::json;
        for action in ["status", "poll", "revision", "start", "cancel", "frame", "live", "input", "png"] {
            assert!(allowed("sexcrandr.pane", &json!({"action":action})));
        }
        for action in ["scene", "open", ""] {
            assert!(!allowed("sexcrandr.pane", &json!({"action":action})));
        }
    }

    #[test]
    fn browser_signs_this_hub_in_and_administers_nothing_else_of_its_accounts() {
        use serde_json::json;
        assert_eq!(policy("accounts.page", &Value::Null), Policy::Passive);
        assert_eq!(policy("accounts.usage", &json!({"frame":"7d"})), Policy::Passive);
        assert_eq!(policy("account.view", &json!({"profile":"p1"})), Policy::Passive);
        for action in ["signin", "add", "code", "cancel", "check"] {
            assert_eq!(policy("account.act", &json!({"profile":"p1","action":action})), Policy::Activity, "{action}");
        }
        assert_eq!(policy("account.act", &json!({"provider":"google","action":"add","redirect":"http://127.0.0.1:1/oauth/google"})), Policy::Activity);
        assert_eq!(policy("account.act", &json!({"profile":"google:new","provider":"google","action":"code","code":"http://127.0.0.1:1/oauth/google?code=c&state=s"})), Policy::Activity);
        // what ends access, hands a Google account to a bot, or mints a credential that travels stays native
        for action in ["remove", "bot:b1", "disconnect", "select", ""] {
            assert_eq!(policy("account.act", &json!({"profile":"p1","action":action})), Policy::Denied, "{action:?}");
        }
        assert_eq!(policy("account.act", &json!({"provider":"claude-sync","action":"add"})), Policy::Denied);
        assert_eq!(policy("account.act", &Value::Null), Policy::Denied);
        // the hub's own account requests, the vault and the machines page are not reachable from a browser at all
        for m in ["accounts", "google", "secret.set", "machines.page", "machines.page.act", "onboard.act"] { assert_eq!(policy(m, &json!({"op":"login"})), Policy::Denied, "{m}"); }
    }

    #[test]
    fn browser_can_manage_threads_without_changing_the_account_a_thread_runs_on() {
        use serde_json::json;
        assert_eq!(policy("thread.act", &json!({"action":"fork"})), Policy::Activity);
        assert!(allowed("thread.act", &json!({"action":"rename"})));
        assert!(allowed("thread.pick", &json!({"action":"model"})));
        assert!(!allowed("thread.pick", &json!({"action":"account"})));
        assert_eq!(policy("models.favorite", &json!({"provider":"claude","model":"opus"})), Policy::Activity);
        assert!(!allowed("composer.run", &json!({"text":"/secret example"})));
        assert!(allowed("composer.run", &json!({"text":"/settle"})));
        assert!(allowed("composer.run", &json!({"text":"/spawn demo opus work"})));
        assert_eq!(policy("composer.complete", &json!({})),Policy::Passive);
        assert_eq!(policy("privacy.ids", &Value::Null), Policy::Passive);
        assert_eq!(policy("thread.usage", &json!({"thread":"t1"})), Policy::Passive);
        // the ring's recordings are read and heard again; its webhook, token and delivery stay native
        assert_eq!(policy("ring.list", &json!({"q":"sam"})), Policy::Passive);
        assert_eq!(policy("ring.hear", &json!({"note":"n1","engine":"local"})), Policy::Activity);
        for m in ["ring.page", "ring.page.act", "ring.setup", "ring.send", "ring.get", "ring.search"] { assert_eq!(policy(m, &Value::Null), Policy::Denied, "{m}"); }
        assert_eq!(policy("project.home", &json!({"project":"p1"})), Policy::Passive);
        assert_eq!(policy("home.move.dismiss", &Value::Null), Policy::Activity);
        assert_eq!(policy("presence.get", &Value::Null), Policy::Passive);
        for m in ["bot.tasks.get", "approval.cards.get", "approval.grants.get", "bot.memory.conflicts", "prompt.second_machine.get"] { assert_eq!(policy(m, &Value::Null), Policy::Passive, "{m}"); }
        for m in ["approval.cards.act", "bot.tasks.act", "approval.grants.revoke"] { assert_eq!(policy(m, &Value::Null), Policy::Activity, "{m}: as a browser answers an approval and stops a turn today"); }
        for m in ["prompt.second_machine.act", "bot.memory.resolve"] { assert_eq!(policy(m, &Value::Null), Policy::Denied, "{m}"); }
        for m in ["presence.act", "home.move"] { assert_eq!(policy(m, &Value::Null), Policy::Denied, "{m}: a browser reads the presence and moves nothing"); }
        assert_eq!(policy("devices.page", &Value::Null), Policy::Devices);
        assert_eq!(policy("devices.page.act", &Value::Null), Policy::Denied);
    }

    #[test]
    fn every_dispatched_method_has_a_browser_policy() {
        for (source, signature) in [
            (include_str!("mod.rs"), "async fn call("),
            (include_str!("mod.rs"), "async fn handle_for("),
            (include_str!("ext.rs"), "pub async fn call("),
            (include_str!("term.rs"), "pub async fn call("),
        ] {
            let body = source.split_once(signature).unwrap().1.split_once("\n}").unwrap().0;
            check_dispatch(body);
        }
        assert!(!allowed("unregistered", &Value::Null));
        assert!(!allowed("streamer.set", &serde_json::json!({"on":false})));
    }

    fn check_dispatch(body: &str) {
        for line in body.lines().filter_map(|s| s.strip_prefix("        \"")) {
            let Some((patterns, _)) = line.split_once("=>") else { continue };
            let patterns = patterns.split(" if ").next().unwrap();
            for part in patterns.split('|') {
                let method = part.trim().trim_matches('"');
                assert!(classify(method, &Value::Null).is_some(), "unclassified method {method}");
            }
        }
    }

    #[test]
    #[should_panic(expected = "unclassified method example.new")]
    fn adding_an_unclassified_rpc_fails_the_check() {
        check_dispatch(r#"        "example.new" => Ok(json!({}))"#);
    }

    #[test]
    fn authorize_with_enterprise_enforces_seat_tier_hard_denies_effort_far_and_revocation() {
        use crate::enterprise::policy::{self, PolicyState};
        use serde_json::json;

        // Unenrolled: preserves browser policy & native access.
        assert_eq!(
            authorize_with_enterprise(true, "message.send", &json!({"thread":"t1"}), &PolicyState::Unenrolled).unwrap(),
            Policy::Activity
        );
        assert_eq!(
            authorize_with_enterprise(true, "viewer.git", &json!({"thread":"t1"}), &PolicyState::Unenrolled).unwrap(),
            Policy::Denied
        );
        assert_eq!(
            authorize_with_enterprise(false, "term.new", &json!({"thread":"t1"}), &PolicyState::Unenrolled).unwrap(),
            Policy::Activity
        );

        // Bot-Only seat tier: allows bot.say, room.post, viewer.watch; blocks term.new, viewer.git, far threads.
        let bot_only_resp = policy::parse_policy_response(
            &json!({
                "seatTier": "bot_only",
                "governancePolicy": {"maxEffort": "medium"},
                "llmPolicy": {
                    "providers": [{"provider": "anthropic", "models": ["*"], "zdr": true}],
                    "zdrRequired": true
                }
            })
            .to_string(),
        )
        .unwrap();
        let me = policy::MePolicyHints {
            role: "engineer".into(),
            seat_tier: Some(policy::SeatTier::BotOnly),
            ..Default::default()
        };
        let bot_only = PolicyState::Active(policy::resolve_policy(Some(&me), Some(&bot_only_resp), 100));

        assert!(authorize_with_enterprise(true, "bot.say", &json!({"bot":"b1"}), &bot_only).is_ok());
        assert!(authorize_with_enterprise(true, "room.post", &json!({"room":"r1"}), &bot_only).is_ok());
        assert!(authorize_with_enterprise(true, "viewer.watch", &json!({"thread":"t1"}), &bot_only).is_ok());
        assert_eq!(
            authorize_with_enterprise(true, "term.new", &json!({"thread":"t1"}), &bot_only)
                .unwrap_err()
                .code,
            "enterprise_seat_tier_blocked"
        );
        assert_eq!(
            authorize_with_enterprise(false, "viewer.git", &json!({"thread":"t1","action":"commit_push"}), &bot_only)
                .unwrap_err()
                .code,
            "enterprise_seat_tier_blocked"
        );
        assert_eq!(
            authorize_with_enterprise(true, "thread.pick", &json!({"thread":"t1","action":"effort","value":"high"}), &bot_only)
                .unwrap_err()
                .code,
            "enterprise_effort_capped"
        );
        assert_eq!(
            authorize_with_enterprise(true, "message.send", &json!({"thread":"L1~t1"}), &bot_only)
                .unwrap_err()
                .code,
            "enterprise_seat_tier_blocked"
        );

        // Revoked session fails closed on governed actions for both browser and native clients.
        let revoked = PolicyState::Revoked { reason: "HTTP 401".into() };
        assert_eq!(
            authorize_with_enterprise(true, "message.send", &json!({"thread":"t1"}), &revoked)
                .unwrap_err()
                .code,
            "enterprise_session_revoked"
        );
        assert_eq!(
            authorize_with_enterprise(false, "term.new", &json!({"thread":"t1"}), &revoked)
                .unwrap_err()
                .code,
            "enterprise_session_revoked"
        );
    }

}

#[test] fn r153_move_is_an_explicit_local_activity() {
    assert_eq!(classify("project.move", &serde_json::json!({"project":"p7","path":"/projects/new"})), Some(Policy::Activity));
}
