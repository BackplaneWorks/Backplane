//! Compaction contract shared by the writer, historical index and replay checks.
//! The date range comes from the two endpoints, never the model's clock.
use super::{tree, Part};
use crate::bots::clock::civil;
use std::collections::{HashMap, HashSet};

pub(super) fn stamp(t: u64) -> String {
    let (y, m, d) = civil(t / 86400);
    format!(
        "[{y:04}-{m:02}-{d:02} {:02}:{:02}]",
        t % 86400 / 3600,
        t % 3600 / 60
    )
}

fn inputs(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(|s| s.split_once("] ").map_or(s, |(_, text)| text))
}

fn range(source: &str) -> Option<String> {
    let (a, b) = source.split_once('\n')?;
    Some(format!(
        "[{}–{}] ",
        a.get(6..11)?.replace('-', "/"),
        b.get(6..11)?.replace('-', "/")
    ))
}

fn leaked(s: &str) -> bool {
    s.split('|').take(s.matches('|').count()).any(|part| {
        let digits = part
            .trim_end()
            .trim_end_matches(|c: char| c.is_ascii_digit());
        digits.len() != part.trim_end().len()
            && digits
                .strip_suffix(['/', '+'])
                .is_some_and(|pre| pre.ends_with(|c: char| c.is_ascii_digit()))
    })
}
const META: &[&str] = &[
    "is not a summary",
    "malformed",
    "cannot emit",
    "not provided",
    "reply format only",
    "no tasks to merge",
    "no merge inputs",
];

fn words(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "user"
                    | "you"
                    | "note"
                    | "the"
                    | "and"
                    | "for"
                    | "to"
                    | "is"
                    | "of"
                    | "a"
                    | "in"
                    | "on"
                    | "it"
            )
        })
        .collect()
}

/// No truncation of generated summaries. A too-long answer is retried, never
/// silently converted into a description of only the older half.
pub(super) fn valid(p: Part, line: &str, source: &str) -> bool {
    let body = if p.0 > 0 {
        let Some(prefix) = range(source) else {
            return false;
        };
        let Some(body) = line.strip_prefix(&prefix) else {
            return false;
        };
        if line.len() > tree::MERGED || body.trim().chars().count() < 15 {
            return false;
        }
        body
    } else {
        if line.len() > tree::NODE {
            return false;
        }
        line
    };
    let lower = body.to_lowercase();
    if body.trim().is_empty()
        || body.contains(['\n', '\r'])
        || leaked(body)
        || META.iter().any(|phrase| lower.contains(phrase))
    {
        return false;
    }
    let output = words(body);
    inputs(source).all(|input| {
        let child = words(input);
        if child.is_empty() {
            // An emoji-only reply or a stopword still has to survive literally.
            let raw = input
                .split_once(": ")
                .filter(|(tag, _)| matches!(*tag, "user" | "you" | "note"))
                .map_or(input, |(_, s)| s);
            !raw.is_empty() && lower.contains(&raw.to_lowercase())
        } else {
            !child.is_disjoint(&output)
        }
    })
}

pub(super) fn answers(text: &str, batch: &[(Part, String)]) -> HashMap<Part, String> {
    let mut out = HashMap::new();
    for raw in text.lines() {
        let Some((id, line)) = raw.trim().split_once('|') else {
            continue;
        };
        let Some((l, i)) = id.split_once('/') else {
            continue;
        };
        let (Ok(l), Ok(i)) = (l.parse::<u32>(), i.parse::<u64>()) else {
            continue;
        };
        let p = (l, i);
        let Some((_, src)) = batch.iter().find(|(k, _)| *k == p) else {
            continue;
        };
        let mut line = line.trim().to_owned();
        if l > 0 {
            let Some(prefix) = range(src) else { continue };
            // Canonicalize missing date headers, reject contradictory dates.
            if !line.starts_with('[') {
                line.insert_str(0, &prefix)
            }
        }
        if valid(p, &line, src) {
            out.insert(p, line);
        }
    }
    out
}

// Select a contiguous excerpt with the most decision/outcome evidence. Prefer
// a later sentence at equal scores. Never copy task wrappers or child headers.
fn excerpt(input: &str, budget: usize) -> String {
    let mut text = input.replace('|', " ");
    for phrase in META {
        while let Some(i) = text.to_ascii_lowercase().find(phrase) {
            text.replace_range(
                i..i + phrase.len(),
                &phrase
                    .replace(' ', " / ")
                    .replace("malformed", "format error"),
            );
        }
    }
    if text.len() <= budget {
        return text;
    }
    let mut best = None;
    for sentence in text
        .split_inclusive(['.', '!', '?', '。', ';', '•'])
        .map(str::trim)
        .filter(|s| s.len() >= 8)
    {
        let mut score = 0;
        for token in sentence.split_whitespace().take(50) {
            score += match token
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
                .as_str()
            {
                "decided" | "approved" | "blocked" | "pending" | "failed" | "fixed" | "landed"
                | "shipped" | "instead" | "correct" | "never" | "must" | "need" | "next"
                | "waiting" | "done" => 8,
                _ if token.contains(|c: char| c.is_ascii_digit()) => 2,
                _ => 0,
            };
        }
        if sentence.ends_with('?') {
            score += 3
        }
        if best.is_none_or(|(old, _)| score >= old) {
            best = Some((score, sentence))
        }
    }
    let s = best.map_or(text.as_str(), |(_, s)| s);
    if s.len() <= budget {
        return s.to_owned();
    }
    let part = tree::cut(s, budget - 3);
    let end = part
        .rfind(char::is_whitespace)
        .filter(|n| *n > budget / 2)
        .unwrap_or(part.len());
    format!("{}…", &part[..end])
}

/// Historical indexing happens locally, bottom up. Each merge selects from
/// both children independently. All results pass the same checks as model text.
pub(super) fn extract(p: Part, source: &str) -> Option<String> {
    let mut children = inputs(source);
    let a = children.next()?;
    let line = if p.0 == 0 {
        let (role, text) = a.split_once(": ")?;
        format!("{role}: {}", excerpt(text, 124))
    } else {
        let b = children.next()?;
        let (left, right) = (excerpt(a, 150), excerpt(b, 190));
        let body = if left.len() + right.len() < 15 {
            format!("Earlier {left} · Later {right}")
        } else {
            format!("{left} · {right}")
        };
        format!("{}{body}", range(source)?)
    };
    valid(p, &line, source).then_some(line)
}
