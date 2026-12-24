//! Refs.agent: the references a sent message makes, read by the agent as a `<references>` block after the text.
//! `@bot`, `>thread`, `%project`, `#room`: each word starting with a sigil is resolved against this hub's own bots, threads, projects and
//! rooms (slugs); a bot on a linked machine (`@name@machine`) and a thread elsewhere (`>machine:slug`) are not resolved here.
use super::world::World;
use std::borrow::Cow;

const THREAD_ID: &str = "\" (thread id ";

/// Match both labels from bots/mail/funnel.rs through their own ending. A title can include
/// brackets, line breaks and even another copied label, sometimes cut short by title_of.
fn thread_labels(text: &str, envelope: bool) -> Vec<std::ops::Range<usize>> {
    const ROOM: &str = "[from the thread \"";
    const BOT: &str = "[the person mentioned you in the thread \"";
    const POST: &str = ")]";
    const READ: &str = "). Read it with thread_read, and answer there with thread_send when the message asks something of you]";
    if !text.contains(THREAD_ID) { return vec![] }
    // A project can contain the other form's ending. Separate stacks find the nearest
    // compatible opener in constant time, even for repeated mismatched endings.
    struct Open { index: usize, project: bool }
    let (mut rooms, mut bots) = (Vec::new(), Vec::new());
    let mut labels: Vec<std::ops::Range<usize>> = vec![];
    let mut skip = 0;
    for (i, _) in text.match_indices(['[', '"']) {
        if i < skip { continue }
        let s = &text[i..];
        if s.starts_with('[') {
            let (prefix, open) = if s.starts_with(ROOM) { (ROOM, &mut rooms) } else if s.starts_with(BOT) { (BOT, &mut bots) } else { continue };
            open.push(Open { index: labels.len(), project: false });
            labels.push(i..i);
            skip = i + prefix.len();
            continue
        }
        if rooms.is_empty() && bots.is_empty() { continue }
        let id = s.strip_prefix(THREAD_ID);
        let tail = if let Some(id) = id {
            let Some(n) = id.find(|c: char| c.is_whitespace() || matches!(c, ',' | ')' | ']' | '[' | '"')) else { continue };
            if n == 0 { continue }
            if let Some(project) = id[n..].strip_prefix(", project \"") {
                // Until the suffix, the id may belong to either form (a nested opener can be cut short).
                if let Some(room) = rooms.last_mut() { room.project = true }
                if let Some(bot) = bots.last_mut() { bot.project = true }
                skip = text.len() - project.len(); continue
            }
            &id[n..]
        } else { &s[1..] };
        let (open, other, rest) = if let Some(rest) = tail.strip_prefix(POST) { (&mut rooms, &bots, rest) }
            else if let Some(rest) = tail.strip_prefix(READ) { (&mut bots, &rooms, rest) } else { continue };
        let Some(label) = open.last() else { continue };
        if id.is_none() && !label.project { continue }
        let range = &mut labels[label.index];
        let end = text.len() - rest.len();
        // Only a newline ends the leading envelope. An inline copy can have prose after it.
        if envelope && range.start == 0 {
            if rest.starts_with('\n') {
                range.end = end;
                rooms.clear(); bots.clear(); // a clipped title ends here too
            } else if range.end == range.start { range.end = end }
            continue
        }
        // An intervening opener may be a clipped title. Keep this end in reserve until
        // we know whether the inner label itself closes around it.
        if other.last().is_some_and(|inner| inner.index > label.index) {
            if range.end == range.start { range.end = end }
            continue
        }
        range.end = end;
        let start = range.start;
        open.pop();
        if let Some(outer) = other.last() {
            let outer = &mut labels[outer.index];
            if outer.end > start { outer.end = outer.start }
        }
    }
    // In opening order, keep just the bytes not already covered by an enclosing label.
    let mut end = 0;
    labels.retain_mut(|r| {
        r.start = r.start.max(end);
        if r.start >= r.end { return false }
        end = r.end;
        true
    });
    labels
}

fn forwarded_text(mut t: &str) -> &str {
    if t.starts_with("[message from you in #") { t = t.split_once("]\n").map_or(t, |(_, b)| b) }
    if t.starts_with("[from the thread ") || t.starts_with("[the person mentioned you in the thread ") {
        t = match thread_labels(t, true).first().filter(|r| r.start == 0) {
            Some(label) => t[label.end..].strip_prefix('\n').unwrap_or(t),
            None => t.split_once("]\n").map_or(t, |(_, b)| b),
        };
    }
    t
}

/// Only the new words of a Reply can address someone. Keep the whole message for storage and delivery.
/// A forwarded copy (bots/mail/funnel.rs) may have the room and thread envelopes ahead of the same reply.
pub(crate) fn mention_text(text: &str, allow_envelopes: bool) -> Cow<'_, str> {
    let t = if allow_envelopes { forwarded_text(text) } else { text };
    let voice = t.starts_with(crate::voice::mark::OPEN).then(|| crate::voice::mark::split(t).0);
    // Match the chat row: split the counted quote first (it can contain its own closing tag), then trailing attachments.
    let Some((_, _, body)) = crate::session::composer::reply_split(voice.as_deref().unwrap_or(t)) else { return Cow::Borrowed(text) };
    Cow::Owned(if body.contains("[attachment: ") { crate::present::thread::att_split(&body).0 } else { body })
}

fn slug_into<'a>(s: &str, buf: &'a mut [u8; 40]) -> &'a str {
    let mut len = 0usize;
    let mut dash = true;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            buf[len] = c.to_ascii_lowercase() as u8;
            len += 1;
            dash = false;
            if len == 40 { break }
        } else if !dash {
            buf[len] = b'-';
            len += 1;
            dash = true;
            if len == 40 { break }
        }
    }
    while len > 0 && buf[len - 1] == b'-' { len -= 1; }
    // SAFETY: `buf[..len]` contains only ASCII alphanumerics and '-'.
    unsafe { std::str::from_utf8_unchecked(&buf[..len]) }
}
/// Slug.of: lower case letters and digits, any other run one '-', no leading or trailing '-', at most 40 characters.
pub fn slug_of(s: &str) -> String {
    let mut buf = [0u8; 40];
    slug_into(s, &mut buf).to_string()
}
/// Zero-allocation thread slug check (matches `thread_slug(title, id) == want || format!("{s}-{}", seq(id)) == want`).
fn thread_slug_matches(title: &str, id: &str, want: &str) -> bool {
    let mut buf = [0u8; 40];
    let s = {
        let t = slug_into(title, &mut buf);
        if t.is_empty() { slug_into(id, &mut buf) } else { t }
    };
    if s == want { return true; }
    let sq = seq(id);
    want.len() == s.len() + 1 + sq.len()
        && want.as_bytes().get(s.len()) == Some(&b'-')
        && want.starts_with(s)
        && want.ends_with(sq)
}
/// Slug.take: the leading slug characters (letters, digits, '-', '_') of what follows a sigil.
pub fn slug_take(s: &str) -> &str { let n = s.char_indices().find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_')).map_or(s.len(), |(i, _)| i); &s[..n] }
fn kind_of(c: char) -> &'static str { match c { '@' => "bot", '>' => "thread", '%' => "project", '#' => "room", _ => "" } }
/// A thread's slug, its id's own slug when the title has none.
fn thread_slug(title: &str, id: &str) -> String { let s = slug_of(title); if s.is_empty() { slug_of(id) } else { s } }
fn seq(id: &str) -> &str { id.rsplit('-').next().unwrap_or("") }

#[derive(Debug, Clone, PartialEq)]
pub struct Hit { pub kind: &'static str, pub id: String, pub name: String }

/// Refs.find: what one sigil word names (nothing, or one hit). `sel`: the thread the message is said in.
pub fn find(w: &World, sel: &str, word: &str) -> Option<(Hit, String)> {
    let first = word.chars().next()?; let kind = kind_of(first); if kind.is_empty() { return None }
    let rest = &word[first.len_utf8()..]; let taken = slug_take(rest); if taken.is_empty() { return None }
    let after = &rest[taken.len()..];
    if kind == "thread" && after.starts_with(':') && !slug_take(&after[1..]).is_empty() { return None } // a thread elsewhere: the mirror's, not here
    if kind == "bot" && after.starts_with('@') && !slug_take(&after[1..]).is_empty() { return None } // a bot on a linked machine
    let slug = slug_of(taken);
    match kind {
        "bot" => { let sel_bot = w.bot(sel).to_string(); let mut bs: Vec<(&String, &(String, String, bool))> = w.bots.iter().filter(|(_, b)| !b.2 && !b.0.is_empty()).collect(); bs.sort();
            bs.into_iter().find(|(id, b)| slug_of(&b.0) == slug && !(**id == sel_bot || b.1 == sel)).map(|(id, b)| (Hit { kind: "bot", id: id.clone(), name: b.0.clone() }, format!("@{}", b.0))) }
        "thread" => {
            fn consider<'a>(
                best: &mut Option<(&'a String, &'a super::world::T)>,
                here: &str,
                slug: &str,
                id: &'a String,
                t: &'a super::world::T,
            ) {
                if t.project.is_empty() || t.archived || t.deleted || !thread_slug_matches(&t.title, id, slug) {
                    return;
                }
                let replace = match *best {
                    None => true,
                    Some((bid, bt)) => {
                        let key_new = ((t.project.as_str() == here) as u8, t.act);
                        let key_old = ((bt.project.as_str() == here) as u8, bt.act);
                        match key_new.cmp(&key_old) {
                            std::cmp::Ordering::Greater => true,
                            std::cmp::Ordering::Less => false,
                            std::cmp::Ordering::Equal => id.as_str() < bid.as_str(),
                        }
                    }
                };
                if replace {
                    *best = Some((id, t));
                }
            }
            let here = w.threads.get(sel).map(|t| t.project.as_str()).unwrap_or("");
            let mut best: Option<(&String, &super::world::T)> = None;
            if w.thread_slug_ready {
                if let Some(ids) = w.thread_slug_index.get(&slug) {
                    for id in ids {
                        if let Some((k, t)) = w.threads.get_key_value(id) {
                            consider(&mut best, here, &slug, k, t);
                        }
                    }
                }
                if let Some((base, _)) = slug.rsplit_once('-') {
                    if let Some(ids) = w.thread_slug_index.get(base) {
                        for id in ids {
                            if let Some((k, t)) = w.threads.get_key_value(id) {
                                consider(&mut best, here, &slug, k, t);
                            }
                        }
                    }
                }
            } else {
                for (id, t) in &w.threads {
                    consider(&mut best, here, &slug, id, t);
                }
            }
            best.map(|(id, t)| (Hit { kind: "thread", id: id.clone(), name: t.title.clone() }, format!(">{slug}")))
        }
        "project" => { let mut ps: Vec<(&String, &(String, bool))> = w.projects.iter().filter(|(_, p)| !p.1).collect(); ps.sort();
            ps.into_iter().find(|(id, p)| thread_slug(&p.0, id) == slug).map(|(id, p)| (Hit { kind: "project", id: id.clone(), name: p.0.clone() }, format!("%{slug}"))) }
        _ => { let mut rs: Vec<(&String, &(String, bool))> = w.rooms.iter().filter(|(id, r)| !r.1 && !w.eph_rooms.contains(*id)).collect(); rs.sort();
            rs.into_iter().find(|(id, r)| thread_slug(&r.0, id) == slug).map(|(id, r)| (Hit { kind: "room", id: id.clone(), name: r.0.clone() }, format!("#{slug}"))) }
    }
}
/// Mask only recipient sigils in the lookup copy. Keep the brackets and word boundaries.
fn mask_thread_labels(text: &str, envelope: bool) -> Cow<'_, str> {
    let mut out = String::new(); let mut at = 0;
    for label in thread_labels(text, envelope) {
        let start = label.start;
        for (i, _) in text[label].match_indices(['@', '#']) {
            out.push_str(&text[at..start + i]);
            out.push('.');
            at = start + i + 1;
        }
    }
    if at == 0 { return Cow::Borrowed(text) }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// Room mail still checks the entire post, including exact-case names in the quote.
/// A copied label cut short at the quote limit cannot end in the person's new words.
pub(crate) fn mask_thread_mentions(text: &str) -> Cow<'_, str> {
    if !text.contains(THREAD_ID) { return Cow::Borrowed(text) }
    if !text.contains("<in_reply_to msg=") { return mask_thread_labels(text, false) }
    let t = forwarded_text(text);
    // Keep the raw suffix (even the voice footer) so the split gives an offset into text.
    let t = t.strip_prefix(crate::voice::mark::OPEN).and_then(|s| s.split_once('>')).map_or(t, |(_, s)| s.trim_start());
    let Some((_, _, body)) = crate::session::composer::reply_split(t) else { return mask_thread_labels(text, false) };
    let (before, after) = text.split_at(text.len() - body.len());
    match (mask_thread_labels(before, true), mask_thread_labels(after, false)) {
        (Cow::Borrowed(_), Cow::Borrowed(_)) => Cow::Borrowed(text),
        (a, b) => Cow::Owned(format!("{a}{b}")),
    }
}

/// A copied room note (bots::rpc::note) can be embedded anywhere. Its sender and display name
/// aren't addresses. Mask just those sigils for recipient lookup and member tags. Keep word
/// boundaries intact so text next to the closing bracket can't become a new address.
pub(crate) fn mask_header_mentions(text: &str) -> Cow<'_, str> {
    const FROM: &str = "[message from ";
    fn header(part: &str) -> Option<(&str, &str)> {
        let line = part.strip_suffix(']')?;
        let start = line.find(FROM)? + FROM.len();
        let (sender, room) = line[start..].split_once(" in #")?;
        // Use the nearest opener before " in #". A room name may itself contain the opener.
        let (before, from) = line[..start + sender.len()].rsplit_once(FROM)?;
        if from.trim().is_empty() || room.trim().is_empty() { return None }
        Some(part.split_at(before.len() + FROM.len()))
    }
    let text = mask_thread_labels(text, false);
    if !text.contains(FROM) { return text }
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive([']', '\r', '\n']) {
        if let Some((before, label)) = header(part) {
            out.push_str(before);
            out.extend(label.chars().map(|c| if matches!(c, '@' | '#') { '.' } else { c }));
        } else { out.push_str(part) }
    }
    Cow::Owned(out)
}

/// The sigil words of a text, in order (split on space, tab, line break), the same hit once.
/// Only an outgoing message can name recipients. Incoming notes still have thread and project references.
pub fn found(w: &World, sel: &str, text: &str, outgoing: bool) -> Vec<(Hit, String)> {
    if !text.contains(['@', '>', '%', '#']) {
        return Vec::new();
    }
    let text = if outgoing { mask_header_mentions(text) } else { Cow::Borrowed(text) };
    let mut out: Vec<(Hit, String)> = vec![];
    let mut tried: crate::state::FastSet<(u8, String)> = Default::default();
    for word in text.split(|c: char| c == ' ' || c == '\n' || c == '\t' || c == '\r').filter(|x| !x.is_empty()) {
        let Some(first) = word.as_bytes().first().copied() else { continue };
        if !matches!(first, b'@' | b'>' | b'%' | b'#') { continue }
        if !outgoing && matches!(first, b'@' | b'#') { continue }
        let taken = slug_take(&word[1..]);
        if taken.is_empty() { continue }
        let after = &word[1 + taken.len()..];
        if first == b'>' && after.starts_with(':') && !slug_take(&after[1..]).is_empty() { continue }
        if first == b'@' && after.starts_with('@') && !slug_take(&after[1..]).is_empty() { continue }
        let slug = slug_of(taken);
        if !tried.insert((first, slug)) { continue }
        if let Some(h) = find(w, sel, word) { if !out.iter().any(|(o, _)| o.id == h.0.id) { out.push(h) } }
    }
    out
}
/// Refs.line.go: what the agent is told about each reference.
pub fn line(w: &World, hit: &Hit, word: &str) -> String {
    let sum = |id: &str| w.setting(&format!("summary.{id}")).to_string();
    match hit.kind {
        "bot" => format!("{word} is the bot \"{}\".", hit.name),
        "thread" => { let t = w.threads.get(&hit.id); let proj = t.and_then(|t| w.projects.get(&t.project)).map(|p| p.0.clone()).unwrap_or_default(); let s = sum(&hit.id);
            format!("{word} is the thread \"{}\" (id {}, project \"{proj}\"){}. Read it with thread_read.", hit.name, hit.id, if s.is_empty() { String::new() } else { format!(": {s}") }) }
        "project" => { let s = sum(&hit.id); format!("{word} is the project \"{}\" (id {}, folder {}){}.", hit.name, hit.id, w.roots.get(&hit.id).cloned().unwrap_or_default(), if s.is_empty() { String::new() } else { format!(": {s}") }) }
        _ => format!("{word} is the group chat \"{}\".", hit.name),
    }
}
/// Context-aware reference line for thread `sel`: when a bot/assistant thread receives a `%project` reference,
/// tell it to build there through a thread launched in that project (whose design files are committed from there), never by writing files into its own bot worktree (#2410).
pub fn line_for(w: &World, sel: &str, hit: &Hit, word: &str) -> String {
    let base = line(w, hit, word);
    if hit.kind == "project" && !w.bot(sel).is_empty() {
        format!("{base} To build in this project, use thread_launch with project \"{}\" (its design files are committed from there); do not create its files in your own bot worktree.", hit.id)
    } else {
        base
    }
}
use crate::session::composer::mention::{self, MachineMatch, MachineRow};

/// Separate machine-scoped work from local references before looking up any project.
/// In particular, never give the bot two contradictory launch instructions for the same slug.
pub fn routed_block(w: &World, sel: &str, text: &str, model_lines: &[String], outgoing: bool, ms: &[MachineRow], targets: &serde_json::Value) -> String {
    if !text.contains('~') || ms.is_empty() { return block(w, sel, text, model_lines, outgoing) }
    let (local, mut lines) = route_words(ms, text, true, targets);
    lines.extend_from_slice(model_lines);
    block(w, sel, &local, &lines, outgoing)
}

/// The `<references>` block: the sigil references' lines, then the `&model` lines, in one block ("" when there are none).
pub fn block(w: &World, sel: &str, text: &str, model_lines: &[String], outgoing: bool) -> String {
    let mut ls: Vec<String> = found(w, sel, text, outgoing).iter().map(|(h, word)| line_for(w, sel, h, word)).collect(); ls.extend(model_lines.iter().cloned());
    if ls.is_empty() { String::new() } else { format!("\n\n<references>\n{}\n</references>", ls.join("\n")) }
}

/// A person can address Bub through @bot or a room. Those reach its mailroom
/// as copies with an origin, so resolve here, never by scanning arbitrary incoming mail.
pub(crate) fn delivery_hint(text: &str, targets: &serde_json::Value) -> String {
    if !text.contains('~') { return String::new() }
    let words = mention_text(forwarded_text(text), false);
    let (_, mut lines) = route_words(&mention::machines_arc(), &words, true, targets);
    if lines.is_empty() { return String::new() }
    if words.contains('&') {
        lines.extend(crate::settings::mentions::resolve_value(&words, &crate::settings::models::all_value()).iter().map(|r| r.line()));
    }
    format!("\n\n<references>\n{}\n</references>", lines.join("\n"))
}

/// The mesh diagnostic lists known machines only.
pub fn machine_lines(ms: &[MachineRow], text: &str) -> Vec<String> {
    route_words(ms, text, false, &serde_json::Value::Null).1
}

fn route_words(ms: &[MachineRow], text: &str, explain: bool, targets: &serde_json::Value) -> (String, Vec<String>) {
    let resolve = |word: &str| mention::assigned(ms, word, targets);
    let mut on = mention::initial_scope(text, resolve);
    let mut local = Vec::new();
    let mut lines = Vec::new();
    for raw in text.split(mention::ref_sep) {
        let w = mention::trim_word(raw);
        let tag = resolve(w);
        if !matches!(tag, MachineMatch::NotTag) {
            on = tag;
            let line = match tag {
                MachineMatch::One(m) => {
                    let mut hint = m.metadata();
                    hint["word"] = serde_json::json!(w);
                    hint["machine"] = serde_json::json!(m.link);
                    let action = if m.local() {
                        "Run here. Omit machine and use a local project id.".to_string()
                    } else {
                        format!("Use machine \"{}\" for thread_launch or swarm_create members. {}",
                            m.link, if m.away { "Offline now. Report the blocker if unreachable, never substitute another machine." } else { "Reachable from here." })
                    };
                    hint["instruction"] = serde_json::json!(action);
                    format!("machine_route {hint}")
                }
                MachineMatch::Ambiguous | MachineMatch::Unknown if explain => {
                    let why = if matches!(tag, MachineMatch::Ambiguous) { "ambiguous" } else { "unknown" };
                    format!("{w} is {why}. Check machine_list and clarify the target before launching. Do not default to local.")
                }
                _ => continue,
            };
            if !lines.contains(&line) { lines.push(line) }
            continue
        }
        if w.starts_with(['%', '>']) && w.len() > 1 {
            let project = w.starts_with('%');
            match on {
                MachineMatch::One(m) if !m.local() => {
                    let list = if project { &m.projects } else { &m.threads };
                    let key = mention::slug(&w[1..]);
                    let mut hits = list.iter().filter(|(_, t)| !key.is_empty() && mention::slug(t) == key);
                    match (hits.next(), hits.next()) {
                        (Some((id, t)), None) if project => {
                            let id = id.split_once('~').map_or(id.as_str(), |(_, id)| id);
                            lines.push(format!("{w} is project {t:?} on {:?}. Use thread_launch with machine \"{}\" and project \"{id}\".", m.name, m.link));
                        }
                        (Some((id, t)), None) => lines.push(format!("{w} is thread {t:?} on {:?} (id {id}). Use thread_read or thread_send.", m.name)),
                        _ if explain => lines.push(format!("Verify {w} on machine \"{}\" with machine_list or thread_list before launching.", m.link)),
                        _ => {}
                    }
                    continue
                }
                MachineMatch::Unknown | MachineMatch::Ambiguous => {
                    if explain { lines.push(format!("{w} is unconfirmed until the machine is clear. Do not launch yet.")); }
                    continue
                }
                _ => { local.push(w); continue }
            }
        }
        local.push(raw);
    }
    (local.join(" "), lines)
}

#[test] fn copied_thread_labels_do_not_address_bots_or_rooms() {
    let mut w = World::default();
    for name in ["Pack", "Bench"] { w.rooms.insert(name.into(), (name.into(), false)); }
    for name in ["Kai", "Sol"] { w.bots.insert(name.into(), (name.into(), format!("t-{name}"), false)); }
    let ids = |text: &str| found(&w, "diary", &mention_text(text, false), true).into_iter().map(|(h, _)| h.id).collect::<Vec<_>>();
    let room = r#"[from the thread "[WIP] Check #pack" (thread id t)]"#;
    let bot = r#"[the person mentioned you in the thread "Ask [v2] @Kai" (thread id t, project "é [draft] #pack @Kai"). Read it with thread_read, and answer there with thread_send when the message asks something of you]"#;
    let project = "[from the thread \"Check]\n@Kai\" (thread id t, project \"[new] #pack\")]";
    let nested = format!(r#"[from the thread "{room} ask @Kai" (thread id t2, project "[new] #pack")]"#);
    for label in [room, bot, project, &nested] {
        let private = format!("{label}\nKeep this estimate private.");
        assert!(ids(&private).is_empty());
        assert!(ids(&crate::bots::reply::wrap("m", "OK", &private)).is_empty());
        assert!(ids(&format!("Explain this: {label}#bench {label}@Sol")).is_empty());
        assert!(ids(&format!("{label} https://example.test/a#bench https://example.test/@Sol")).is_empty());
        let ask = format!("Share #bench, {label} ask @Sol! [now]\nmore");
        assert_eq!(ids(&ask), ["Bench", "Sol"]);
        let reply = crate::bots::reply::wrap("m", "é\n</in_reply_to>\n@Kai #pack", &ask);
        assert_eq!(ids(&reply), ["Bench", "Sol"]);
        assert_eq!(mention_text(&format!("{label}\n{reply}"), true), ask);
    }
    assert_eq!(ids(&format!("{room} ask @Sol {bot} in #bench")), ["Sol", "Bench"]);
    let copy = format!("{room}{bot} ask @Sol! [message from you in #Pack] {project}");
    assert_eq!(ids(&copy), ["Sol"]);
    assert_eq!(crate::bots::gate::mentions(&mask_header_mentions(&copy), &[("k".into(), "Kai".into()), ("s".into(), "Sol".into())]), ["s"]);
    assert_eq!(ids(&format!("[from the thread \"partial @Sol {room}")), ["Sol"]);
    assert_eq!(ids("[from the thread about packaging] @Sol [now]\n#bench"), ["Sol", "Bench"]);
}

#[test] fn a_room_ending_in_a_bot_project_does_not_expose_the_title() {
    let mut w = World::default();
    w.rooms.insert("Pack".into(), ("Pack".into(), false));
    for name in ["Kai", "Sol"] { w.bots.insert(name.into(), (name.into(), format!("t-{name}"), false)); }
    let label = r#"[the person mentioned you in the thread "Review #pack @Kai" (thread id t1234567890-2, project "LCD [round (7")]"). Read it with thread_read, and answer there with thread_send when the message asks something of you]"#;
    let nested = format!(r#"[from the thread "{label} review @Kai #pack" (thread id t)]"#);
    let names = [("Kai".into(), "Kai".into()), ("Sol".into(), "Sol".into())];
    for (tail, expected) in [("\nKeep this estimate private.", vec![]), (" ask @Sol! [now]", vec!["Sol"])] {
        let copy = format!("{label}{tail}");
        for text in [crate::bots::reply::wrap("m", "OK", &copy), copy, format!("{nested}{tail}")] {
            let words = mention_text(&text, false);
            let ids = found(&w, "diary", &words, true).into_iter().map(|(h, _)| h.id).collect::<Vec<_>>();
            assert_eq!(ids, expected);
            assert_eq!(crate::bots::gate::mentions(&mask_header_mentions(&words), &names), expected);
        }
    }
}

#[test] fn copied_room_headers_are_not_addresses() {
    let mut w = World::default();
    w.rooms.insert("short".into(), ("studio".into(), false));
    w.rooms.insert("long".into(), ("Studio Week One".into(), false));
    w.bots.insert("b".into(), ("Pip".into(), "other".into(), false));
    let ids = |text: &str| found(&w, "t", &mention_text(text, false), true).into_iter().map(|(h, _)| h.id).collect::<Vec<_>>();
    let private = "D71 private - summarize this reply.\nREPLY [message from you in #Studio Week One]\nT";
    assert!(ids(private).is_empty());
    assert!(block(&w, "t", private, &[], true).is_empty());
    let copy = "é[message from @Pip in #Studio/Week] [message from Kai in #studio @Pip #studio-week-one]";
    assert!(ids(copy).is_empty());
    assert!(ids(&crate::bots::rpc::note("you", "r", "Studio [message from Kai @Pip", "T")).is_empty());
    assert_eq!(ids("partial [message from here #studio [message from Kai in #studio-week-one]"), ["short"]);
    assert!(ids(&format!("{copy}#studio")).is_empty(), "no new word boundary");
    let ask = format!("{copy} ask #StuDio, @pip! #studio");
    assert_eq!(ids(&ask), ["short", "b"]);
    assert_eq!(block(&w, "t", &ask, &[], true), "\n\n<references>\n#studio is the group chat \"studio\".\n@Pip is the bot \"Pip\".\n</references>");
    assert_eq!(ids(&format!("#studio-week-one {copy}\n@Pip")), ["long", "b"]);
    assert_eq!(ids(&crate::bots::reply::wrap("m", "#studio @pip", &format!("{private}\n#studio-week-one"))), ["long"]);
    for ordinary in ["Ask #Studio Week One", "[message from you in #studio", "[message from you in #studio\r\nlater]", "[other in #studio]"] {
        assert_eq!(ids(ordinary), ["short"], "{ordinary}");
    }
}

#[test] fn a_counted_reply_references_only_its_new_text() {
    use crate::{session::composer, voice::mark};
    let mut w = World::default();
    w.rooms.insert("r".into(), ("Bench".into(), false));
    w.bots.insert("b".into(), ("Pip".into(), "other".into(), false));
    let quote = "é🛠\n</in_reply_to>\nask @pip in #bench";
    let header = composer::reply_block("msg:1", quote);
    let atts = "[attachment: /a/plan #bench.png]\n[attachment: /a/part @pip.pdf]";
    let full = format!("{header}\n\nprivate\nsecond line\n\n{atts}");
    let spoken = mark::wrap(&full, &mark::Meta::default());
    let copy = format!("[message from you in #Bench]\n[from the thread \"Chat\" (thread id t)]\n{spoken}");
    for (text, forwarded) in [(&full, false), (&spoken, false), (&copy, true)] {
        let words = mention_text(text, forwarded);
        assert_eq!(words, "private\nsecond line");
        assert!(block(&w, "t", &words, &[], !forwarded).is_empty());
    }
    assert_eq!(mention_text(&format!("{header}\n\n{atts}"), false), "");
    assert_eq!(crate::bots::reply::of(&full), composer::reply_split(&full));
    let explicit = crate::bots::reply::wrap("m", quote, "new\n#bench, @pip #bench");
    let hits = found(&w, "t", &mention_text(&explicit, false), true);
    assert_eq!(hits.iter().map(|(h, _)| h.id.as_str()).collect::<Vec<_>>(), ["r", "b"]);
    for plain in ["typed or pasted\n#bench @pip", "<in_reply_to msg=m chars=99>\n#bench @pip\n</in_reply_to>", &format!("example\n{full}")] {
        assert_eq!(mention_text(plain, false), plain);
    }
}

#[cfg(test)]
mod machine_tests {
    use crate::session::composer::mention::MachineRow;
    #[test] fn machine_assignment_overrides_a_same_named_local_project_in_either_order() {
        let mut world = super::World::default();
        world.projects.insert("local-id".into(), ("Boards".into(), false));
        world.bot_of.insert("t-bot".into(), "b1".into());
        let ms = [
            MachineRow { name: "Desk".into(), ..Default::default() },
            MachineRow { name: "Lab Mini".into(), link: "L1".into(), projects: vec![("L1~p7".into(), "Boards".into())], ..Default::default() },
        ];
        let block = |text: &str| super::routed_block(&world, "t-bot", text, &["model claude/opus: usable".into()], false, &ms, &serde_json::Value::Null);
        for text in ["~mini %boards &claude/opus", "%boards with &claude/opus on (~lab-mini)."] {
            let b = block(text);
            assert!(b.contains("machine \"L1\" and project \"p7\"") && !b.contains("local-id"), "{b}");
            assert!(b.contains("model claude/opus: usable") && b.contains("swarm_create"), "{b}");
            let route = b.lines().find_map(|l| l.strip_prefix("machine_route ")).unwrap();
            let json: serde_json::Value = serde_json::from_str(route).unwrap();
            assert_eq!(json["machine"], "L1");
            assert_eq!(json["local"], false);
        }
        let b = block("~mini %boards ~local %boards");
        assert!(b.contains("local-id") && b.contains("project \"p7\"") && b.contains("Omit machine"), "{b}");
        let b = block("~missing %boards");
        assert!(!b.contains("local-id") && b.contains("clarify"), "{b}");
        assert!(b.contains("%boards is unconfirmed"), "{b}");
        let reply = crate::bots::reply::wrap("m", "try ~mini", "do %boards");
        assert!(super::delivery_hint(&reply, &serde_json::Value::Null).is_empty());
        let copy = super::delivery_hint("[from the thread \"~local\" (thread id t1)]\n@bub ~missing %boards", &serde_json::json!({}));
        assert!(copy.contains("~missing is unknown") && !copy.contains("~local"), "{copy}");
        let b = block(&super::mention_text(&reply, false));
        assert!(b.contains("local-id") && !b.contains("machine_route"), "{b}");
    }

    #[test]
    fn thread_slug_index_matches_linear_scan() {
        let mut w = super::World::default();
        w.apply(r#"{"$":"ProjectCreated","id":"p1","title":"P1","root":"/r1","at":1}"#);
        w.apply(r#"{"$":"ThreadCreated","id":"t1-7","project":"p1","title":"Board Layout","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}"#);
        w.apply(r#"{"$":"ThreadCreated","id":"t2-9","project":"p1","title":"Board Layout","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":20}"#);
        w.apply(r#"{"$":"ThreadCreated","id":"t3-11","project":"p1","title":"Old Name","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":30}"#);
        w.apply(r#"{"$":"ThreadRenamed","id":"t3-11","title":"Renamed Thread","at":31}"#);
        w.apply(r#"{"$":"ThreadCreated","id":"t4-12","project":"p1","title":"Archived","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":40}"#);
        w.apply(r#"{"$":"ThreadArchived","id":"t4-12","archived":true,"at":41}"#);
        assert!(w.thread_slug_ready);
        let mut w_linear = w.clone();
        w_linear.thread_slug_ready = false;
        for q in [">board-layout", ">board-layout-7", ">board-layout-9", ">renamed-thread", ">old-name", ">archived", ">missing"] {
            assert_eq!(super::find(&w, "t1-7", q), super::find(&w_linear, "t1-7", q), "mismatch for {q}");
        }
    }

    #[test]
    #[ignore]
    fn bench_scale_refs_found_13500_threads() {
        use std::time::Instant;
        let mut w = super::World::default();
        for p in 0..109u32 {
            w.projects.insert(format!("p{p:03}"), (format!("Project {p:03}"), false));
        }
        for i in 0..3200u32 {
            let tid = format!("t{i:05}");
            w.threads.insert(tid, crate::agents::world::T {
                project: format!("p{:03}", i % 109),
                title: format!("Visible thread {i} implementation details"),
                act: 1_750_000_000 - i as u64,
                ..Default::default()
            });
        }
        for i in 0..10300u32 {
            let tid = format!("run1750000000-{i:05}");
            w.threads.insert(tid, crate::agents::world::T {
                project: String::new(),
                title: format!("Run {i}"),
                act: 1_750_000_000 - i as u64,
                ..Default::default()
            });
        }
        w.rebuild_thread_slug_index();
        let text = "Check >visible-thread-42-implementation-details and >missing-one >missing-two >missing-three >missing-four >missing-five";
        let iters = 30usize;
        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(super::found(&w, "t00001", text, true));
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("[BENCH T3 agents.refs::found 13.5k threads, 6 >slugs] = {ms:.3} ms");
    }
}
