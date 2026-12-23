//! Personal widgets: a person or any agent describes a phone widget as data (a tree of a few known blocks) and pushes numbers to it; the phone draws it with its own
//! controls. Nothing here is code. A blueprint is checked before it is stored, and the refusal says which block is wrong and what is allowed, so an agent can fix it.
//!
//! Stored one setting each (`widget.<id>`), the hub's own (`push::reserved`): `{id,title,blueprint,data,how,by,project,created,updated}`. Text may name data with
//! `{{path}}`; `{{glance.…}}` is the live picture (`glance.rs`). Under Streamer Mode a widget leaves the hub as its id and `private: true`, and nothing else.
use super::*;
use std::sync::Weak;

pub const KEY: &str = "widget.";
pub const NAMES: &[&str] = &["widget_set", "widget_list", "widget_delete"];
const MAX_WIDGETS: usize = 32;
const MAX_BYTES: usize = 16 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_NODES: usize = 120;
const MAX_SERIES: usize = 60;
const TELL_S: u64 = 60;
const FAMILIES: &[&str] = &["body", "small", "medium", "large", "rectangular", "circular"];
const COLORS: &[&str] = &["primary", "secondary", "accent", "red", "orange", "yellow", "green", "mint", "teal", "cyan", "blue", "indigo", "purple", "pink", "brown", "gray", "white", "black", "clear"];

/// The blocks and what each may carry, beside `if`, `padding` and `background`, which all take.
const BLOCKS: &[(&str, &[&str])] = &[
    ("vstack", &["children", "spacing", "align"]), ("hstack", &["children", "spacing", "align"]), ("zstack", &["children", "align"]),
    ("text", &["text", "size", "weight", "color", "lines", "mono", "align"]),
    ("metric", &["label", "value", "unit", "delta", "trend", "color", "icon"]), ("kpi", &["label", "value", "unit", "delta", "trend", "color", "icon"]),
    ("progress", &["value", "max", "label", "color"]), ("gauge", &["value", "max", "label", "text", "color"]),
    ("sparkline", &["values", "color", "fill"]), ("bar_chart", &["values", "labels", "color"]),
    ("checklist", &["items", "key", "max", "color"]), ("list", &["items", "max"]),
    ("badge", &["text", "color", "icon"]), ("icon", &["name", "color", "size"]),
    ("timer", &["at", "style", "color", "size"]), ("countdown", &["at", "color", "size"]),
    ("divider", &[]), ("spacer", &[]), ("button", &["label", "icon", "color", "style", "action"]),
    ("asks", &["max"]), ("threads", &["max"]),
];
/// What a button may do, and what it needs.
const ACTIONS: &[(&str, &[&str])] = &[("toggle", &["key"]), ("set", &["key", "value"]), ("prompt", &["text"]), ("refresh", &[]), ("open", &["url"]), ("approve", &["ask"]), ("deny", &["ask"]), ("stop", &["thread"]), ("talk", &[])];

pub fn id_ok(id: &str) -> bool { !id.is_empty() && id.len() <= 48 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') }
fn slug(t: &str) -> String {
    let s: String = t.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s: String = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-").chars().take(40).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "widget".into() } else { s }
}
fn color_ok(c: &str) -> bool { COLORS.contains(&c) || (matches!(c.len(), 7 | 9) && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())) || c.starts_with("{{") }
/// The `{{path}}`s in a text, or why one is broken.
fn paths(t: &str) -> Result<Vec<&str>, String> {
    let (mut out, mut rest) = (Vec::new(), t);
    while let Some(i) = rest.find("{{") {
        let Some(j) = rest[i..].find("}}") else { return Err("a {{ without its }}".into()) };
        let p = rest[i + 2..i + j].trim();
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) { return Err(format!("`{{{{{p}}}}}` is not a path: use names, dots and list positions")) }
        out.push(p); rest = &rest[i + j + 2..];
    }
    Ok(out)
}

struct Check<'a> { data: &'a Value, nodes: usize }
impl Check<'_> {
    /// Every text in `v`: its bindings name data that exists.
    fn bound(&self, v: &Value, at: &str) -> Result<(), String> {
        match v {
            Value::String(t) => {
                if t.len() > 2000 { return Err(format!("{at}: text over 2000 bytes")) }
                for p in paths(t).map_err(|e| format!("{at}: {e}"))? {
                    let head = p.split('.').next().unwrap_or("");
                    if head != "glance" && self.data.get(head).is_none() { return Err(format!("{at}: `{{{{{p}}}}}` names no data; add `{head}` to `data`, or use glance.running, glance.pending, glance.threads.0.title")) }
                }
                Ok(())
            }
            Value::Array(a) => a.iter().enumerate().try_for_each(|(i, x)| self.bound(x, &format!("{at}[{i}]"))),
            Value::Object(o) => o.iter().try_for_each(|(k, x)| self.bound(x, &format!("{at}.{k}"))),
            _ => Ok(()),
        }
    }
    fn list(&self, n: &Value, k: &str, at: &str, max: usize, item: fn(&Value) -> bool, what: &str) -> Result<(), String> {
        match &n[k] {
            Value::Array(a) if a.len() <= max => a.iter().position(|x| !item(x)).map_or(Ok(()), |i| Err(format!("{at}.{k}[{i}] is not {what}"))),
            Value::Array(_) => Err(format!("{at}.{k} has more than {max} entries")),
            Value::String(t) if t.starts_with("{{") && t.ends_with("}}") => Ok(()),
            _ => Err(format!("{at}.{k} must be a list of {what}, or a \"{{{{path}}}}\" to one in data")),
        }
    }
    fn node(&mut self, n: &Value, at: &str, depth: usize) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES { return Err(format!("more than {MAX_NODES} blocks")) }
        if depth > MAX_DEPTH { return Err(format!("{at}: nested deeper than {MAX_DEPTH}")) }
        let o = n.as_object().ok_or_else(|| format!("{at} must be an object with a `type`"))?;
        let ty = n["type"].as_str().unwrap_or("");
        let Some((_, props)) = BLOCKS.iter().find(|(b, _)| *b == ty) else {
            return Err(format!("{at}: no block `{ty}`; use one of {}", BLOCKS.iter().map(|b| b.0).collect::<Vec<_>>().join(", ")));
        };
        for (k, v) in o.iter().filter(|(k, _)| *k != "type") {
            if !props.contains(&k.as_str()) && !["if", "padding", "background"].contains(&k.as_str()) { return Err(format!("{at}: `{ty}` has no `{k}`; it takes {}", props.join(", "))) }
            if matches!(k.as_str(), "color" | "background") && !v.as_str().is_some_and(color_ok) { return Err(format!("{at}.{k}: use #RRGGBB or one of {}", COLORS.join(", "))) }
            if k != "children" { self.bound(v, &format!("{at}.{k}"))? }
        }
        let need = |k: &str| if n[k].is_null() { Err(format!("{at}: `{ty}` needs `{k}`")) } else { Ok(()) };
        let number = |v: &Value| v.is_number() || v.as_str().is_some_and(|t| t.starts_with("{{") || t.parse::<f64>().is_ok());
        match ty {
            "vstack" | "hstack" | "zstack" => {
                let kids = n["children"].as_array().ok_or_else(|| format!("{at}: `{ty}` needs `children`, a list of blocks"))?;
                for (i, k) in kids.iter().enumerate() { self.node(k, &format!("{at}.children[{i}]"), depth + 1)? }
            }
            "text" | "badge" => need("text")?,
            "metric" | "kpi" => need("value")?,
            "icon" => need("name")?,
            "progress" | "gauge" => if !number(&n["value"]) { return Err(format!("{at}.value must be a number or a \"{{{{path}}}}\" to one")) },
            "sparkline" | "bar_chart" => self.list(n, "values", at, MAX_SERIES, |x| x.is_number(), "numbers")?,
            "checklist" => {
                if n["items"].is_null() && n["key"].is_null() { return Err(format!("{at}: `checklist` needs `key` (a list in data of {{text, done}}, which a tap ticks) or `items`")) }
                if let Some(k) = n["key"].as_str() { if !self.data[k].is_array() { return Err(format!("{at}.key: `{k}` is no list in data")) } } else { self.list(n, "items", at, MAX_SERIES, |x| x["text"].is_string(), "{text, done}")? }
            }
            "list" => self.list(n, "items", at, MAX_SERIES, |x| x["text"].is_string(), "{text, detail, icon, color}")?,
            "timer" | "countdown" => if !number(&n["at"]) { return Err(format!("{at}.at must be a time in unix seconds")) },
            "button" => {
                need("label")?;
                let a = &n["action"]; let what = a["do"].as_str().unwrap_or("");
                let Some((_, needs)) = ACTIONS.iter().find(|x| x.0 == what) else { return Err(format!("{at}.action.do: no `{what}`; use one of {}", ACTIONS.iter().map(|a| a.0).collect::<Vec<_>>().join(", "))) };
                if let Some(k) = needs.iter().find(|k| a[**k].is_null()) { return Err(format!("{at}.action: `{what}` needs `{k}`")) }
                if what == "open" && !link_ok(a["url"].as_str().unwrap_or("")) { return Err(format!("{at}.action.url: only backplane:// and https:// open")) }
            }
            _ => (),
        }
        Ok(())
    }
}
fn link_ok(u: &str) -> bool { u.starts_with("backplane://") || u.starts_with("https://") || u.starts_with("{{") }

/// A blueprint and its data, checked. The error names the block.
pub fn check(bp: &Value, data: &Value) -> Result<(), String> {
    let o = bp.as_object().ok_or("`blueprint` must be an object with a `body`")?;
    if !data.is_object() { return Err("`data` must be an object".into()) }
    if bp.to_string().len() > MAX_BYTES { return Err(format!("the blueprint is over {MAX_BYTES} bytes")) }
    if data.to_string().len() > MAX_BYTES { return Err(format!("the data is over {MAX_BYTES} bytes: keep what the widget shows")) }
    let mut c = Check { data, nodes: 0 };
    for (k, v) in o {
        match k.as_str() {
            k if FAMILIES.contains(&k) => c.node(v, k, 1)?,
            "icon" | "inline" => c.bound(v, k)?,
            "accent" => if !v.as_str().is_some_and(color_ok) { return Err("accent: use #RRGGBB or a color name".into()) },
            "gradient" => if !v.as_array().is_some_and(|a| (2..=4).contains(&a.len()) && a.iter().all(|c| c.as_str().is_some_and(color_ok))) { return Err("gradient: two to four colors".into()) },
            "link" => if !v.as_str().is_some_and(link_ok) { return Err("link: only backplane:// and https:// open".into()) },
            _ => return Err(format!("no `{k}` in a blueprint; it takes {}, inline, icon, accent, gradient, link", FAMILIES.join(", "))),
        }
    }
    if bp["body"].is_null() { return Err("a blueprint needs `body`; `small`, `medium`, `large`, `rectangular` and `circular` may replace it at their size".into()) }
    Ok(())
}
/// New data laid over old: each key given replaces that key, null removes it.
fn merge(old: &Value, new: &Value) -> Value {
    let mut out = old.as_object().cloned().unwrap_or_default();
    for (k, v) in new.as_object().into_iter().flatten() { if v.is_null() { out.remove(k); } else { out.insert(k.clone(), v.clone()); } }
    Value::Object(out)
}

pub(super) async fn all(hub: &Hub) -> Vec<Value> {
    let mut v: Vec<Value> = hub.settings_with_prefix(KEY).await.into_values().filter_map(|t| serde_json::from_str::<Value>(&t).ok()).filter(Value::is_object).collect();
    v.sort_by_cached_key(|w| (std::cmp::Reverse(w["updated"].as_u64().unwrap_or(0)), w["id"].as_str().unwrap_or("").to_string()));
    v
}
async fn get(hub: &Hub, id: &str) -> Option<Value> { hub.setting(&format!("{KEY}{id}")).await.and_then(|t| serde_json::from_str(&t).ok()) }
async fn put(hub: &Arc<Hub>, id: &str, w: Option<&Value>) -> Result<(), String> {
    hub.commit(&json!({"$":"SettingSet","key":format!("{KEY}{id}"),"value":w.map(|w| w.to_string()).unwrap_or_default(),"at":now_s()})).await.map(|_| ()).map_err(|e| format!("{e:#}"))
}
/// Create or update. A new widget needs a title and a blueprint; an existing one takes any part alone, so an agent can push data often and cheaply.
pub async fn set(hub: &Arc<Hub>, p: &Value, by: &str) -> Result<Value, String> {
    let given = p["id"].as_str().unwrap_or("").trim().to_string();
    if !given.is_empty() && !id_ok(&given) { return Err("`id` takes lower-case letters, digits and hyphens".into()) }
    let id = if given.is_empty() { slug(p["title"].as_str().unwrap_or("")) } else { given.clone() };
    let old = get(hub, &id).await;
    // a title alone never writes over somebody's widget of that name
    if given.is_empty() && old.as_ref().is_some_and(|o| o["by"] != by) { return Err(format!("a widget `{id}` exists already: pass `id` to change it, or another title")) }
    let now = now_s();
    let title = p["title"].as_str().map(|t| plain(t, 60)).filter(|t| !t.is_empty()).or_else(|| old.as_ref().and_then(|o| o["title"].as_str().map(str::to_string))).ok_or("a new widget needs `title`")?;
    let blueprint = p.get("blueprint").filter(|b| !b.is_null()).cloned().or_else(|| old.as_ref().map(|o| o["blueprint"].clone())).ok_or("a new widget needs `blueprint`")?;
    let empty = json!({});
    let was = old.as_ref().map(|o| &o["data"]).unwrap_or(&empty);
    let data = match p.get("data") { Some(d) if !d.is_null() => { if !d.is_object() { return Err("`data` must be an object".into()) } merge(was, d) } _ => was.clone() };
    check(&blueprint, &data)?;
    if old.is_none() && all(hub).await.len() >= MAX_WIDGETS { return Err(format!("there are {MAX_WIDGETS} widgets already: delete one first")) }
    let keep = |k: &str| old.as_ref().map(|o| o[k].clone()).filter(|v| !v.is_null());
    let project = { let m = hub.model.read().await; m.threads.get(by).map(|t| t.project.clone()).unwrap_or_default() };
    let w = json!({"id":id,"title":title,"blueprint":blueprint,"data":data,"how":p["how_to_refresh"].as_str().map(|t| json!(short(t, 500))).or_else(|| keep("how")).unwrap_or(json!("")),
        "by":keep("by").unwrap_or(json!(by)),"project":keep("project").unwrap_or(json!(project)),"created":keep("created").unwrap_or(json!(now)),"updated":now});
    put(hub, &id, Some(&w)).await?;
    Ok(w)
}
/// A tap on the phone: tick a row of a list in the data, flip a value, or set one.
fn act(w: &mut Value, p: &Value) -> Result<(), String> {
    let key = p["key"].as_str().unwrap_or("");
    let data = w["data"].as_object_mut().ok_or("the widget has no data")?;
    let slot = data.get_mut(key).ok_or_else(|| format!("the widget has no `{key}`"))?;
    match p["do"].as_str().unwrap_or("") {
        "check" => {
            let i = p["index"].as_u64().unwrap_or(u64::MAX) as usize;
            let row = slot.as_array_mut().and_then(|a| a.get_mut(i)).and_then(Value::as_object_mut).ok_or("no such row")?;
            // the row the person saw, not whichever is there now
            if p["text"].as_str().is_some_and(|t| row.get("text").and_then(Value::as_str) != Some(t)) { return Err("the list changed: refresh the widget".into()) }
            let done = row.get("done") == Some(&json!(true));
            row.insert("done".into(), json!(!done));
        }
        "toggle" => *slot = json!(*slot != json!(true)),
        "set" => {
            let v = &p["value"];
            if !(v.is_boolean() || v.is_number() || v.as_str().is_some_and(|t| t.len() <= 500)) { return Err("a value is a word, a number, or true or false".into()) }
            *slot = v.clone();
        }
        x => return Err(format!("no action `{x}`")),
    }
    Ok(())
}

/// What a phone may see of one widget.
fn shown(w: &Value, streamer: bool) -> Value { if streamer { json!({"id":w["id"],"title":glance::HIDDEN,"private":true,"updated":w["updated"]}) } else { w.clone() } }

/// `widgets.list`, `widgets.get {id}` (with the live glance its bindings read), `widgets.save`, `widgets.delete {id}`, `widgets.act {id, do, key, index|value}`.
pub(super) struct Rpc(pub Arc<Push>);
impl crate::api::RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["widgets.list", "widgets.get", "widgets.save", "widgets.delete", "widgets.act"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, method: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let streamer = p["private"] == true || hub.setting("privacy.streamer").await.as_deref() == Some("on");
            let wid = p["id"].as_str().unwrap_or("");
            let r: Result<Value, String> = async {
                Ok(match method {
                    "widgets.list" => json!({"streamer":streamer,"widgets":all(hub).await.iter().map(|w| shown(w, streamer)).collect::<Vec<_>>()}),
                    "widgets.get" => {
                        let w = get(hub, wid).await.ok_or("the widget is gone")?;
                        json!({"streamer":streamer,"widget":shown(&w, streamer),"glance":glance::snapshot(hub, &self.0.bots, &self.0.live, streamer).await})
                    }
                    "widgets.save" => json!({"widget":set(hub, p, "").await?}),
                    "widgets.delete" => { get(hub, wid).await.ok_or("the widget is gone")?; put(hub, wid, None).await?; json!({}) }
                    _ => {
                        if streamer { return Err("Streamer Mode is on".into()) }
                        let mut w = get(hub, wid).await.ok_or("the widget is gone")?;
                        act(&mut w, p)?;
                        w["updated"] = json!(now_s());
                        put(hub, wid, Some(&w)).await?;
                        json!({"widget":w})
                    }
                })
            }.await;
            vec![match r { Ok(v) => json!({"t":"reply","id":id,"ok":true,"result":v}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e}) }]
        })
    }
}

/// Widgets that changed and have not been told to the phones yet.
#[derive(Default)]
pub(super) struct Told { ids: Vec<String>, last: u64 }
impl Told {
    pub fn changed(&mut self, id: &str, _now: u64) { if !self.ids.iter().any(|x| x == id) { self.ids.push(id.into()) } }
    pub fn due(&self) -> Option<u64> { (!self.ids.is_empty()).then_some(self.last + TELL_S) }
    pub fn take(&mut self, now: u64) -> Vec<String> { if self.due().is_some_and(|t| t <= now) { self.last = now; std::mem::take(&mut self.ids) } else { vec![] } }
}

pub fn defs() -> Vec<Value> {
    let obj = |d: &str| json!({"type":"object","description":d});
    let st = |d: &str| json!({"type":"string","description":d});
    vec![
        json!({"name":"widget_set","description":"Create or update a widget on the person's phone (Home Screen, Lock Screen, StandBy). It is data, not code: the phone draws it with native controls. For an existing widget pass its `id` and only what changes; `data` merges by key, so pushing new numbers is `{id, data}`. \
Blocks: vstack/hstack/zstack{children,spacing,align}, text{text,size:caption|footnote|body|headline|title|large,weight,color,lines,mono}, metric{label,value,unit,delta,trend:up|down|flat,icon}, progress and gauge{value,max,label}, sparkline{values,fill}, bar_chart{values,labels}, checklist{key: a list in data of {text,done}, ticked by a tap}, list{items:[{text,detail,icon,color}],max}, badge{text,color}, icon{name: an SF Symbol}, timer{at,style:up|down}, countdown{at}, divider, spacer, asks{max} (live approvals), threads{max} (live agents), button{label,icon,style,action:{do:toggle|set|prompt|refresh|open|stop|talk, key|value|text|url|thread}}. All take `if`, `padding`, `background`. \
Colors: #RRGGBB or red, orange, green, blue, purple, accent, secondary. `{{path}}` in a text, value or list reads `data`; `{{glance.running}}` and `{{glance.pending}}` are live. Keep `small` to one number and a label.",
            "inputSchema":{"type":"object","properties":{
                "id":st("The widget to change (from widget_list). Leave out to make a new one."),
                "title":st("Its name in the widget picker."),
                "blueprint":obj("{body: block (required), small?, medium?, large?, rectangular?, circular?: a block for that size, inline?: text, icon?: SF Symbol, accent?: color, gradient?: [color, color], link?: backplane:// or https:// to open on tap}"),
                "data":obj("What `{{path}}` reads. Merged by key into what is there; null removes a key."),
                "how_to_refresh":st("One line on how to get fresh data: sent back to you when the person presses refresh.")}}}),
        json!({"name":"widget_list","description":"The person's phone widgets: id, title, who made each, when it was updated, its blueprint and data.","inputSchema":{"type":"object","properties":{"id":st("Only this one.")}}}),
        json!({"name":"widget_delete","description":"Delete a phone widget. One the person placed on a screen then says it is gone.","inputSchema":{"type":"object","properties":{"id":st("The widget.")},"required":["id"]}}),
    ]
}
/// `widget_set`, `widget_list`, `widget_delete`, in every thread.
pub struct Tools(pub Weak<Hub>);
impl crate::agents::mcp::ToolSet for Tools {
    fn list(&self, _thread: &str) -> Vec<Value> { defs() }
    fn owns(&self, name: &str) -> bool { NAMES.contains(&name) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)> {
        Box::pin(async move {
            let Some(hub) = self.0.upgrade() else { return (false, json!("error: the hub is stopping")) };
            let id = a["id"].as_str().unwrap_or("").trim();
            let r = match name {
                "widget_list" => {
                    let mut v = all(&hub).await;
                    if !id.is_empty() { v.retain(|w| w["id"] == id) }
                    // the whole tree of one; of many, enough to pick one
                    if v.len() > 1 { for w in &mut v { if let Some(o) = w.as_object_mut() { o.remove("blueprint"); } } }
                    Ok(json!({"widgets":v}))
                }
                "widget_delete" => match get(&hub, id).await { None => Err(format!("no widget `{id}`")), Some(_) => put(&hub, id, None).await.map(|_| json!({"ok":true})) },
                _ => set(&hub, a, thread).await.map(|w| json!({"ok":true,"id":w["id"],"title":w["title"],"note":"The person adds it from the widget picker (Backplane, Personal widget); a placed one updates by itself."})),
            };
            match r { Ok(v) => (true, v), Err(e) => (false, json!(format!("error: {e}"))) }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(t: &str) -> Value { json!({"type":"text","text":t}) }
    #[test]
    fn a_good_blueprint_passes_and_a_bad_one_says_where() {
        let data = json!({"score":7,"series":[1,2,3],"tasks":[{"text":"a","done":false}]});
        let good = json!({"accent":"#34C759","gradient":["blue","purple"],"icon":"bolt.fill","link":"backplane://thread/t1","inline":"{{score}} pts",
            "small":{"type":"metric","label":"Score","value":"{{score}}"},
            "body":{"type":"vstack","children":[text("{{glance.running}} running"),{"type":"sparkline","values":"{{series}}"},{"type":"checklist","key":"tasks"},
                {"type":"button","label":"Go","action":{"do":"prompt","text":"hi"}},{"type":"asks","max":2}]}});
        check(&good, &data).unwrap();
        for (bp, want) in [
            (json!({"small":text("x")}), "needs `body`"),
            (json!({"body":{"type":"webview"}}), "no block `webview`"),
            (json!({"body":{"type":"vstack","children":[text("ok"),{"type":"text"}]}}), "body.children[1]: `text` needs `text`"),
            (json!({"body":text("{{missing}}")}), "names no data"),
            (json!({"body":text("{{oops")}), "without its }}"),
            (json!({"body":{"type":"text","text":"x","onclick":"y"}}), "has no `onclick`"),
            (json!({"body":{"type":"text","text":"x","color":"octarine"}}), "#RRGGBB"),
            (json!({"body":{"type":"button","label":"x","action":{"do":"open","url":"file:///etc"}}}), "only backplane://"),
            (json!({"body":{"type":"button","label":"x","action":{"do":"shell"}}}), "no `shell`"),
            (json!({"body":{"type":"sparkline","values":["a"]}}), "values[0] is not numbers"),
            (json!({"body":{"type":"checklist","key":"score"}}), "is no list"),
            (json!({"body":text("x"),"script":"x"}), "no `script`"),
        ] { let e = check(&bp, &data).unwrap_err(); assert!(e.contains(want), "{e} / {want}") }
        let mut deep = text("x"); for _ in 0..MAX_DEPTH { deep = json!({"type":"vstack","children":[deep]}) }
        assert!(check(&json!({"body":deep}), &data).unwrap_err().contains("deeper"));
        assert!(check(&json!({"body":{"type":"vstack","children":vec![text("x"); MAX_NODES]}}), &data).unwrap_err().contains("more than"));
        assert!(check(&json!({"body":text("x")}), &json!({"big":"x".repeat(MAX_BYTES)})).unwrap_err().contains("over"));
    }
    #[test]
    fn a_tap_ticks_the_row_the_person_saw() {
        let mut w = json!({"data":{"on":false,"tasks":[{"text":"a","done":false}]}});
        act(&mut w, &json!({"do":"check","key":"tasks","index":0,"text":"a"})).unwrap();
        assert_eq!(w["data"]["tasks"][0]["done"], true);
        assert!(act(&mut w, &json!({"do":"check","key":"tasks","index":0,"text":"b"})).unwrap_err().contains("changed"));
        assert!(act(&mut w, &json!({"do":"check","key":"tasks","index":4})).is_err());
        act(&mut w, &json!({"do":"toggle","key":"on"})).unwrap(); assert_eq!(w["data"]["on"], true);
        act(&mut w, &json!({"do":"set","key":"on","value":"later"})).unwrap(); assert_eq!(w["data"]["on"], "later");
        for bad in [json!({"do":"set","key":"on","value":{}}), json!({"do":"set","key":"none","value":1}), json!({"do":"rm","key":"on"})] { assert!(act(&mut w, &bad).is_err(), "{bad}") }
    }
    #[test]
    fn phones_are_told_once_a_minute_and_miss_nothing() {
        let mut t = Told::default();
        assert_eq!(t.due(), None);
        t.changed("a", 100); assert_eq!(t.take(100), ["a"]);
        t.changed("b", 101); t.changed("b", 102); t.changed("c", 103);
        assert!(t.take(103).is_empty()); assert_eq!(t.due(), Some(160)); assert_eq!(t.take(160), ["b", "c"]); assert_eq!(t.due(), None);
    }
    #[test]
    fn a_streamers_widget_leaves_as_its_id_alone() {
        let v = shown(&json!({"id":"w","title":"Bank","blueprint":{"body":{}},"data":{"balance":5},"updated":3}), true).to_string();
        assert!(!v.contains("Bank") && !v.contains("balance") && v.contains("private"), "{v}");
        assert_eq!(slug("My  Board: Status!"), "my-board-status"); assert_eq!(slug("日本"), "widget");
        assert_eq!(merge(&json!({"a":1,"b":2}), &json!({"b":null,"c":3})), json!({"a":1,"c":3}));
    }
}
