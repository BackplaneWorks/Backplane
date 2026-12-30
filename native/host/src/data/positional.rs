//! Positional commands use the same machine mirrors, project keys, model rows and routed
//! writes as the project picker. Re-resolve on submit, including pasted drafts.
use super::{err, rpc, s, Conn, Hub};
use crate::agents::inputs::split_attachments;
use crate::files::{attach, waiting};
use crate::net::far;
use crate::session::{
    composer::mention::{score, slug, MAX},
    slash_args::{self, Kind},
};
use serde_json::{json, Value};
use std::sync::Arc;

struct Project {
    id: String,
    name: String,
    machine: String,
    key: String,
}

async fn projects(hub: &Hub) -> Vec<Project> {
    let local = {
        let m = hub.model().await;
        m.projects
            .iter()
            .filter(|(_, p)| !p.removed && !p.root.is_empty())
            .map(|(id, p)| (id.clone(), p.title.clone()))
            .collect::<Vec<_>>()
    };
    super::with_far(hub, "", |far, un, _| {
        let mut out = vec![];
        let mut add = |id: &str, name: &str, machine: &str| {
            if far::local(id) == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) {
                return;
            }
            let key = un.rows.get(id).map_or("", |r| s(r, "key"));
            out.push(Project {
                id: id.into(),
                name: name.into(),
                machine: machine.into(),
                key: key.into(),
            });
        };
        for (id, name) in local {
            add(&id, &name, "")
        }
        for (machine, st) in far {
            for (id, p) in &st.projects {
                if !p.removed && !p.root.is_empty() && far::is(id) {
                    add(id, &p.title, machine)
                }
            }
        }
        out
    })
}

impl Project {
    fn matches(&self, input: &str) -> bool {
        if self.id == input || (!self.key.is_empty() && self.key == input) {
            return true;
        }
        let q = if self.machine.is_empty() {
            input
        } else {
            let Some((host, name)) = input.split_once('~') else {
                return false;
            };
            if !crate::machine_label::answers_to(&self.machine, host)
                && ![slug(&self.machine), far::link(&self.id)]
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(host))
            {
                return false;
            }
            name
        };
        q == far::local(&self.id)
            || self.name.eq_ignore_ascii_case(q)
            || slug(&self.name).eq_ignore_ascii_case(q)
    }
    fn display(&self) -> String {
        if self.machine.is_empty() {
            self.name.clone()
        } else {
            format!("{}~{}", slug(&self.machine), self.name)
        }
    }
}

fn resolve<'a>(ps: &'a [Project], input: &str) -> Result<&'a Project, String> {
    if let Some(p) = ps.iter().find(|p| p.id == input) {
        return Ok(p);
    }
    let mut found = ps.iter().filter(|p| p.matches(input));
    let p = found
        .next()
        .ok_or_else(|| format!("Unknown project “{input}”. Choose a project or use its ID."))?;
    if found.next().is_some() {
        return Err(format!(
            "Several projects match “{input}”. Use a project ID."
        ));
    }
    Ok(p)
}

fn project_rows(ps: &[Project], q: &str) -> Vec<Value> {
    let q = q.trim_matches(['"', '\'']).to_lowercase();
    let mut hits = vec![];
    for p in ps {
        let name = p.display();
        let sc = if !q.is_empty() && p.matches(&q) {
            150
        } else {
            [name.as_str(), &p.name, &p.key, &p.id]
                .into_iter()
                .map(|n| score(&slug(n), n, &q).max(score(&n.to_lowercase(), n, &q)))
                .max()
                .unwrap_or(0)
        };
        if sc > 0 {
            hits.push((
                std::cmp::Reverse(sc),
                !p.machine.is_empty(),
                name,
                p.id.as_str(),
            ))
        }
    }
    hits.sort();
    hits.into_iter()
        .take(MAX)
        .map(|(_, _, name, id)| {
            let word = if name.is_empty()
                || name.contains(['"', '\''])
                || !resolve(ps, &name).is_ok_and(|p| p.id == id)
            {
                id.to_string()
            } else {
                name.clone()
            };
            json!({"word":word,"label":name,"desc":id})
        })
        .collect()
}

fn catalog(hub: &Hub, p: &Project) -> Arc<Value> {
    let link = far::link(&p.id);
    if link.is_empty() {
        crate::settings::models::all_value()
    } else {
        Arc::new(crate::settings::models::all_value_of(
            &super::ext::models_info_for(hub, &link),
        ))
    }
}

struct Model<'a> {
    provider: &'a str,
    id: &'a str,
    label: &'a str,
    ok: bool,
}

fn models(all: &Value) -> impl Iterator<Item = Model<'_>> {
    all.as_object()
        .into_iter()
        .flatten()
        .flat_map(|(provider, rows)| {
            rows.as_array().into_iter().flatten().filter_map(move |r| {
                Some(Model {
                    provider,
                    id: r["value"].as_str()?,
                    label: s(r, "label"),
                    ok: r["ok"] == true,
                })
            })
        })
}

fn model<'a>(all: &'a Value, q: &str) -> Result<Model<'a>, String> {
    let mut hits = vec![];
    for m in models(all) {
        let cost = if format!("{}/{}", m.provider, m.id).eq_ignore_ascii_case(q) {
            0
        } else if m.id.eq_ignore_ascii_case(q) {
            1
        } else {
            let loose = match q.split_once('/') {
                Some((prov, n)) if m.provider.eq_ignore_ascii_case(prov) => n,
                Some(_) => continue,
                None => q,
            };
            let Some(extra) = crate::settings::model_find::alias_cost(m.id, m.label, loose) else {
                continue;
            };
            extra + 2
        };
        hits.push((cost, m));
    }
    hits.sort_by_key(|(cost, m)| (*cost, !m.ok));
    let mut it = hits.into_iter();
    let Some((cost, m)) = it.next() else {
        return Err(format!(
            "Unknown model “{q}”. Choose a model from the list."
        ));
    };
    if !m.ok {
        return Err(format!("Model “{q}” is unavailable on that machine."));
    }
    if it.next().is_some_and(|(n, other)| n == cost && other.ok) {
        return Err(format!("Several models match “{q}”. Use provider/model."));
    }
    Ok(m)
}

fn model_rows(all: &Value, q: &str) -> Vec<Value> {
    let q = q.to_lowercase();
    let best = model(all, &q).ok();
    let mut hits = vec![];
    for m in models(all).filter(|m| m.ok) {
        let word = format!("{}/{}", m.provider, m.id);
        let sc = if best
            .as_ref()
            .is_some_and(|b| b.id == m.id && b.provider == m.provider)
        {
            150
        } else {
            score(&word.to_lowercase(), m.label, &q).max(score(&m.id.to_lowercase(), m.label, &q))
        };
        if sc > 0 {
            hits.push((
                std::cmp::Reverse(sc),
                json!({"word":word,"label":word,"desc":m.label}),
            ))
        }
    }
    hits.sort_by_key(|h| h.0);
    hits.into_iter().take(MAX).map(|h| h.1).collect()
}

/// `p`: `{thread, text, attachments?}`. `attachments` are pictures as `message.send` takes them; one named by its key waits under `thread`, the
/// composer it was attached in. Uploaded files are the `[attachment: <path>]` lines at the end of `text`, as in any message. Both go to the new thread.
pub(super) async fn run(
    hub: &Arc<Hub>,
    c: &mut Conn,
    p: &Value,
    runtime: Option<&str>,
) -> Result<Value, Value> {
    let (text, source, pictures) = (s(p, "text"), s(p, "thread"), &p["attachments"]);
    let pics = pictures.as_array().map_or(&[][..], Vec::as_slice);
    let spec = slash_args::lookup(text)
        .filter(|s| s.launch == Some("composer.spawn"))
        .ok_or_else(|| err("Expected /spawn"))?;
    let a = slash_args::parse(spec, text, text.len());
    // pictures alone are a request too, as they are a message
    if !pics.is_empty() && a.tokens[2].value.trim().is_empty() {
        if let Some(e) = a.tokens[..2].iter().find_map(|t| t.error.as_ref()) {
            return Err(err(e));
        }
    } else {
        a.validate().map_err(err)?;
    }
    let prompt = a.tokens[2].value.trim_end();
    let (body, files) = split_attachments(prompt);
    let ps = projects(hub).await;
    let p = resolve(&ps, a.tokens[0].value).map_err(err)?;
    let all = catalog(hub, p);
    let m = model(&all, a.tokens[1].value).map_err(err)?;
    if !far::link(&p.id).is_empty() && !(pics.is_empty() && files.is_empty()) {
        return Err(err("Images go to threads on this machine only."));
    }
    // Refuse what can be refused before there is a thread.
    super::attachments_ok(hub, source, pics)?;
    let create = json!({"project":p.id,"provider":m.provider,"model":m.id,"preflightSend":true});
    // The caller supplied a draft. Recheck the resolved provider, model and
    // machine before routing, just as for an explicit thread.create.
    let policy = crate::enterprise::policy::state_for(&hub.cfg.home);
    super::webpolicy::authorize_with_enterprise(false, "thread.create", &create, &policy)
        .map_err(|d| json!({"message":d.message,"errorCode":d.code}))?;
    let r = rpc(hub, c, "thread.create", create).await?;
    let th = s(&r, "thread");
    if th.is_empty() || far::link(th) != far::link(&p.id) {
        return Err(err("No thread was created."));
    }
    // Match thread.create on data/1. Never start a turn if setting its policy failed.
    if let Some(runtime) = runtime {
        rpc(
            hub,
            c,
            "thread.modes",
            json!({"thread":th,"runtime":runtime}),
        )
        .await?;
    }
    let moved = {
        let (home, from, to, named) = (
            hub.cfg.home.clone(),
            source.to_string(),
            th.to_string(),
            files.clone(),
        );
        // a file can be large, and a copy of it slow
        tokio::task::spawn_blocking(move || {
            named
                .iter()
                .map(|f| attach::rehome(&home, &from, &to, f))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_else(|_| files.clone())
    };
    let sent = match first_turn(hub, source, th, prompt, body, &moved, pictures) {
        Ok(turn) => rpc(hub, c, "turn.start", turn).await.map(|_| ()),
        Err(e) => Err(e),
    };
    let mut out = json!({"kind":"made","thread":th,"note":""});
    if !files.is_empty() {
        out["took"] = json!(files);
    }
    if let Err(e) = sent {
        let why = e.as_str().unwrap_or_else(|| s(&e, "message"));
        // Retrying the whole command would create a second thread.
        out["unsent"] = json!(body);
        out["note"] = json!(format!("Created {th}, but could not send the request. {why}"));
        if !moved.is_empty() {
            out["files"] = json!(moved);
        }
    }
    Ok(out)
}

/// The new thread's `turn.start`, its pictures stored as `message.send` stores them.
fn first_turn(
    hub: &Hub,
    source: &str,
    th: &str,
    prompt: &str,
    body: &str,
    files: &[String],
    pictures: &Value,
) -> Result<Value, Value> {
    let home = &hub.cfg.home;
    for x in pictures.as_array().into_iter().flatten() {
        if let Some(file) = x["key"].as_str().and_then(|_| waiting::whole(home, source, x)) {
            waiting::rehome(home, source, th, &file).map_err(|_| err("cannot store the image"))?;
        }
    }
    let (meta, paths, _) = super::store_attachments(hub, th, pictures)?;
    let text = if files.is_empty() {
        prompt.to_string()
    } else {
        super::with_image_lines(body, files)
    };
    let msg = format!("m{}-{}", super::now_ms(), hub.fresh_client());
    let mut turn = json!({"thread":th,"text":text,"msg":msg});
    if !meta.is_empty() {
        turn["attachments"] = json!(meta);
        turn["agentText"] = json!(super::with_image_lines(&text, &paths));
    }
    Ok(turn)
}

// A remote create or first turn can take seconds. Keep the view socket responsive.
pub(crate) fn desktop(hub: Arc<Hub>, who: &crate::api::Caller, id: Value, p: Value) {
    let mut c = Conn {
        local_view_socket: false,
        sent: vec![],
        client: who.client,
        gen: who.gen.clone(),
        view_id: String::new(),
        target: Value::Null,
        cbor: false,
        lastrev: 0,
    };
    let who = c.client;
    tokio::spawn(async move {
        let out = crate::wire::beside::answered(id.clone(), async {
            vec![match run(&hub, &mut c, &p, None).await {
                Ok(r) => json!({"t":"reply","id":id,"ok":true,"result":r}),
                Err(e) => super::err_reply(id, e),
            }]
        });
        for reply in out.await {
            hub.push(who, reply);
        }
    });
}

fn choices(xs: &[&str], query: &str) -> Vec<Value> {
    xs.iter()
        .filter(|x| score(&x.to_lowercase(), x, &query.to_lowercase()) > 0)
        .map(|x| json!({"word":x,"label":x,"desc":""}))
        .collect()
}

// Each candidate carries the exact insertion, including quotes and separator.
// Consumption of existing whitespace keeps the next slot under the caret.
fn edits(items: &mut [Value], advance: bool) {
    for item in items {
        let w = s(item, "word");
        let quote = w.contains(char::is_whitespace);
        let mut insert = if quote {
            format!("\"{w}\"")
        } else {
            w.to_owned()
        };
        if advance {
            insert.push(' ')
        }
        item["insert"] = json!(insert);
        item["quote"] = json!(quote);
        item["advance"] = json!(advance);
    }
}

/// GPUI offsets are bytes. data/1 converts both ends to UTF-16 at its boundary.
pub(crate) async fn popup(hub: &Arc<Hub>, thread: &str, text: &str, caret: usize) -> Option<Value> {
    let spec = slash_args::lookup(text)?;
    let a = slash_args::parse(spec, text, caret);
    let i = a.active?;
    let arg = &spec.args[i];
    let token = &a.tokens[i];
    let mut items = vec![];
    let mut error = token.error.clone();
    let mut prior_invalid = false;
    let mut target = None;
    for (j, param) in spec.args.iter().enumerate().take(i) {
        let t = &a.tokens[j];
        prior_invalid = true;
        if t.error.is_some() {
            error = t.error.clone();
            break;
        }
        if t.value.is_empty() {
            prior_invalid = false;
            continue;
        }
        match param.kind {
            Kind::Project => {
                let ps = projects(hub).await;
                match resolve(&ps, t.value) {
                    Ok(p) => target = Some(catalog(hub, p)),
                    Err(e) => {
                        error = Some(e);
                        break;
                    }
                }
            }
            Kind::Model => {
                let all = target.get_or_insert_with(crate::settings::models::all_value);
                if let Err(e) = model(all, t.value) {
                    error = Some(e);
                    break;
                }
            }
            _ => {}
        }
        prior_invalid = false;
    }
    let q = a.query;
    if !prior_invalid {
        match arg.kind {
            Kind::Project => items = project_rows(&projects(hub).await, q),
            Kind::Model => {
                items = model_rows(
                    &target.unwrap_or_else(crate::settings::models::all_value),
                    q,
                )
            }
            Kind::Choices(xs) => items = choices(xs, q),
            Kind::Target => {
                for sigil in [">", "%", "@"] {
                    if q.starts_with(['>', '%', '@']) && !q.starts_with(sigil) {
                        continue;
                    }
                    let params = json!({"thread":thread,"kind":sigil,"q":q.strip_prefix(sigil).unwrap_or(q),"limit":MAX});
                    if let Ok(v) = super::ext::mentions(hub, &params).await {
                        for r in v["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(if q.is_empty() { 2 } else { MAX })
                        {
                            items.push(
                                json!({"word":r["word"],"label":r["word"],"desc":r["label"]}),
                            );
                        }
                    }
                }
            }
            Kind::GreedyText | Kind::Word => {}
        }
    }
    if error.is_none() && items.is_empty() && matches!(arg.kind, Kind::Project | Kind::Model) {
        error = Some(format!("No matching {}.", arg.name));
    }
    let advance = i + 1 < spec.args.len();
    edits(&mut items, advance);
    let end = if advance {
        text.len() - text[token.range.end..].trim_start().len()
    } else {
        token.range.end
    };
    // Empty required slots are normal during entry. The ghost prompts for them.
    let show_error = error.is_some() && (prior_invalid || !token.range.is_empty());
    Some(
        json!({"hint":a.ghost(),"usage":spec.usage(0),"active":i,"parameter":arg.name,"error":error,
        "showError":show_error,"items":items,"start":token.range.start,"end":end,
        "mentions":matches!(arg.kind,Kind::GreedyText|Kind::Word)}),
    )
}

fn byte_at_utf16(text: &str, mut n: u64) -> usize {
    for (i, c) in text.char_indices() {
        if n < c.len_utf16() as u64 {
            return i;
        }
        n -= c.len_utf16() as u64
    }
    text.len()
}

pub(super) async fn complete(hub: &Arc<Hub>, p: &Value) -> Value {
    let text = s(p, "text");
    let caret = byte_at_utf16(text, p["caret"].as_u64().unwrap_or(u64::MAX));
    let mut out = if crate::session::slash::typing_at(text, caret) {
        let mut items = crate::session::slash::cmds(false, &text[1..caret])
            .into_iter()
            .map(|(word, desc)| json!({"word":word,"label":word,"desc":desc}))
            .collect::<Vec<_>>();
        edits(&mut items, true);
        json!({"items":items,"hint":"","start":0,"end":text.len()-text[caret..].trim_start().len()})
    } else {
        popup(hub, s(p, "thread"), text, caret)
            .await
            .unwrap_or_else(|| json!({"items":[],"hint":"","start":0,"end":0,"mentions":true}))
    };
    for k in ["start", "end"] {
        let n = out[k].as_u64().unwrap_or(0) as usize;
        out[k] = json!(text[..n].encode_utf16().count())
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positional_models() {
        let all = json!({"claude":[{"value":"opus","ok":true}],"codex":[{"value":"gpt-6.3-astra","ok":true}],
        "antigravity":[{"value":"gemini-4-neon","ok":true},{"value":"claude-opus-5","ok":true}],"other":[{"value":"unavailable","ok":false}]});
        for (q, p, id) in [
            ("opus", "claude", "opus"),
            ("claude/opus", "claude", "opus"),
            ("neon", "antigravity", "gemini-4-neon"),
            ("gpt-6.3-astra", "codex", "gpt-6.3-astra"),
            ("codex/astra", "codex", "gpt-6.3-astra"),
        ] {
            let m = model(&all, q).unwrap();
            assert_eq!((m.provider, m.id), (p, id));
            assert_eq!(model_rows(&all, q)[0]["word"], format!("{p}/{id}"))
        }
        for bad in ["absent", "bad/opus", "unavailable"] {
            assert!(model(&all, bad).is_err())
        }
        let dup = json!({"a":[{"value":"id","ok":true}],"b":[{"value":"id","ok":true}]});
        assert!(model(&dup, "id").is_err());
    }
    #[test]
    fn positional_projects() {
        let p = |id: &str, m: &str, key: &str| Project {
            id: id.into(),
            name: "Open 3D Scanner".into(),
            machine: m.into(),
            key: key.into(),
        };
        let mut ps = vec![p("p1", "", "org/scanner"), p("L~p2", "Lab Box", "")];
        for q in ["Open 3D Scanner", "open-3d-scanner", "org/scanner", "p1"] {
            assert_eq!(resolve(&ps, q).unwrap().id, "p1")
        }
        for q in ["L~p2", "lab-box~open-3d-scanner", "Lab Box~p2"] {
            assert_eq!(resolve(&ps, q).unwrap().id, "L~p2")
        }
        // a machine answers to its host name and to the label the sidebar gives it
        let fleet = [p("M~p4", "alex-cloud-hub.tail.ts.net", "")];
        for q in ["alex-cloud-hub~p4", "cloud-hub~open-3d-scanner", "M~p4"] {
            assert_eq!(resolve(&fleet, q).unwrap().id, "M~p4")
        }
        assert!(resolve(&fleet, "A~p4").is_err(), "an initial names no machine");
        let mut rows = project_rows(&ps, "o3s");
        edits(&mut rows, true);
        assert_eq!(rows[0]["insert"], "\"Open 3D Scanner\" ");
        ps.push(p("p3", "", ""));
        assert!(resolve(&ps, "open-3d-scanner").is_err());
        assert_eq!(project_rows(&ps, "o3s")[0]["word"], "p1");
    }
    #[test]
    fn positional_choices_and_unicode() {
        assert_eq!(choices(&["fast", "slow"], "sl")[0]["word"], "slow");
        assert_eq!(byte_at_utf16("a🚀b", 3), 5);
        assert_eq!(byte_at_utf16("a🚀b", 0), 0);
    }
}
