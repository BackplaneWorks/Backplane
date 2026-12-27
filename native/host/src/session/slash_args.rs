//! Positional command registry. Only the final parameter can consume the rest
//! of the draft. Optional parameters are trailing, never guessed by content.
use serde_json::{json, Value};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Project,
    Model,
    Target,
    Word,
    GreedyText,
    #[cfg_attr(not(test), allow(dead_code))]
    Choices(&'static [&'static str]),
}
use Kind::*;

#[derive(Debug)]
pub struct Arg {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    pub description: &'static str,
}
const fn arg(name: &'static str, kind: Kind, required: bool, description: &'static str) -> Arg {
    Arg {
        name,
        kind,
        required,
        description,
    }
}
#[derive(Debug)]
pub struct Spec {
    pub word: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub args: &'static [Arg],
    /// A command that can run without a source thread and returns a thread to open.
    pub launch: Option<&'static str>,
}
const PROJECT_ARGS: &[Arg] = &[
    arg("name or path", Word, false, "Folder or repository address"),
    arg(
        "first message",
        GreedyText,
        false,
        "First message in the new project",
    ),
];
pub const OWN: &[Spec] = &[
    Spec {
        word: "/btw",
        label: "Ask",
        desc: "Ask a side question; the thread never sees it",
        args: &[arg("question", GreedyText, true, "Ask a side question")],
        launch: None,
    },
    Spec {
        word: "/give",
        label: "Give",
        desc: "Hand this conversation to a >thread, %project or @bot",
        args: &[
            arg("target", Target, true, ">thread, %project or @bot"),
            arg("note", GreedyText, false, "Optional handoff instructions"),
        ],
        launch: None,
    },
    Spec {
        word: "/secret",
        label: "Send",
        desc: "Give an agent a key or token in a masked box, never in the chat",
        args: &[arg("name", Word, false, "Secret name only")],
        launch: None,
    },
    Spec {
        word: "/settle",
        label: "Settle",
        desc: "Settle this thread and stop all of its work",
        args: &[],
        launch: None,
    },
    Spec {
        word: "/intent",
        label: "Save",
        desc: "Edit this project's intent (.backplane/intent.md)",
        args: &[arg("intent", GreedyText, false, "Leave empty to edit")],
        launch: None,
    },
    Spec {
        word: "/project",
        label: "Create",
        desc: "Make a project: /project <name or path> [first message]; alone, Add project",
        args: PROJECT_ARGS,
        launch: None,
    },
    Spec {
        word: "/new-project",
        label: "Create",
        desc: "Make a project: /new-project <name or path> [first message]",
        args: PROJECT_ARGS,
        launch: None,
    },
    Spec {
        word: "/spawn",
        label: "Spawn",
        desc: "Start a thread",
        args: &[
            arg("project", Project, true, "Project name, key or ID"),
            arg("model", Model, true, "Model name or provider/model"),
            arg(
                "request",
                GreedyText,
                true,
                "First message to the new thread",
            ),
        ],
        launch: Some("composer.spawn"),
    },
];
pub fn lookup(text: &str) -> Option<&'static Spec> {
    let word = text.split_whitespace().next()?;
    OWN.iter().find(|s| s.word == word)
}
impl Spec {
    pub fn usage(&self, from: usize) -> String {
        self.args
            .iter()
            .skip(from)
            .map(|a| {
                if a.required {
                    format!("<{}>", a.name)
                } else {
                    format!("[{}]", a.name)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    pub fn palette(&self) -> String {
        if self.args.is_empty() || self.desc.contains(self.word) {
            self.desc.into()
        } else {
            format!("{} · {}", self.usage(0), self.desc)
        }
    }
    pub fn metadata(&self) -> Value {
        let args=self.args.iter().map(|a| {
            let kind=match a.kind {Project=>"project",Model=>"model",Target=>"target",Word=>"word",GreedyText=>"greedyText",Choices(_)=>"choices"};
            let mut v=json!({"name":a.name,"kind":kind,"required":a.required,"description":a.description});
            if let Choices(xs)=a.kind {v["choices"]=json!(xs)}
            v
        }).collect::<Vec<_>>();
        json!({"word":self.word,"label":self.label,"desc":self.palette(),"args":args,"usage":self.usage(0)})
    }
}

#[derive(Debug)]
pub struct Token<'a> {
    pub range: Range<usize>,
    pub value: &'a str,
    pub error: Option<String>,
}
#[derive(Debug)]
pub struct Parsed<'a> {
    pub spec: &'a Spec,
    pub tokens: Vec<Token<'a>>,
    pub active: Option<usize>,
    pub query: &'a str,
}
impl Parsed<'_> {
    pub fn validate(&self) -> Result<(), String> {
        for token in &self.tokens {
            if let Some(e) = &token.error {
                return Err(e.clone());
            }
        }
        Ok(())
    }
    pub fn ghost(&self) -> String {
        let Some(i) = self.active else {
            return String::new();
        };
        if self.spec.args[i].kind == GreedyText && !self.tokens[i].value.is_empty() {
            String::new()
        } else {
            self.spec.usage(i)
        }
    }
}

pub fn parse<'a>(spec: &'a Spec, text: &'a str, caret: usize) -> Parsed<'a> {
    let mut caret = caret.min(text.len());
    while !text.is_char_boundary(caret) {
        caret -= 1
    }
    let mut end = (text.len() - text.trim_start().len() + spec.word.len()).min(text.len());
    let mut tokens = Vec::new();
    let mut active = None;
    let mut query = "";
    for (i, a) in spec.args.iter().enumerate() {
        let prev = end;
        let start = text.len() - text[prev..].trim_start().len();
        let tail = &text[start..];
        let mut error = None;
        let value = if a.kind == GreedyText {
            end = text.len();
            tail
        } else if let Some(q @ ('"' | '\'')) = tail.chars().next() {
            if let Some(n) = tail[1..].find(q) {
                end = start + n + 2;
                if end < text.len() && !text[end..].starts_with(char::is_whitespace) {
                    error = Some(format!("Add a space after {}.", a.name))
                }
                &tail[1..1 + n]
            } else {
                error = Some(format!("Close the quote around {}.", a.name));
                // Without a closing delimiter only replace through the caret.
                // The suffix may already contain the next arguments.
                end = if caret > start { caret } else { text.len() };
                &text[start + 1..end]
            }
        } else {
            end = tail
                .find(char::is_whitespace)
                .map_or(text.len(), |n| start + n);
            &text[start..end]
        };
        if error.is_none() && a.required && value.trim().is_empty() {
            error = Some(format!(
                "Enter a {}. {} {}",
                a.name,
                spec.word,
                spec.usage(0)
            ))
        }
        if let Choices(xs) = a.kind {
            if error.is_none() && !value.is_empty() && !xs.contains(&value) {
                error = Some(format!("Choose {} from {}.", a.name, xs.join(", ")))
            }
        }
        if caret > prev && caret <= end {
            active = Some(i);
            query = text[start.min(caret)..caret].trim_matches(['"', '\'']);
        }
        tokens.push(Token {
            range: start..end,
            value,
            error,
        });
    }
    Parsed {
        spec,
        tokens,
        active,
        query,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(t: &str, c: usize) -> Parsed<'_> {
        parse(lookup(t).unwrap(), t, c)
    }
    #[test]
    fn spawn_slots_and_quotes() {
        let t = "/spawn \"Open 3D Scanner\"  claude/opus   build  it\n  /btw \"hi\"";
        let a = read(t, 15);
        assert_eq!(a.tokens[0].value, "Open 3D Scanner");
        assert_eq!(a.query, "Open 3D");
        assert_eq!(a.tokens[1].value, "claude/opus");
        assert_eq!(a.tokens[2].value, "build  it\n  /btw \"hi\"");
        for (i, slot) in [
            (6, None),
            (7, Some(0)),
            (23, Some(0)),
            (24, Some(0)),
            (25, Some(1)),
            (36, Some(1)),
            (37, Some(1)),
            (38, Some(2)),
        ] {
            assert_eq!(read(t, i).active, slot, "{i}")
        }
        assert_eq!(read(" /spawn\t'三 D' opus go", 11).tokens[0].value, "三 D");
        for t in [
            "/spawn",
            "/spawn ",
            "/spawn '' opus hi",
            "/spawn \"abc",
            "/spawn 'abc'bad x y",
            "/spawn p ",
            "/spawn p m\n ",
        ] {
            assert!(read(t, t.len()).validate().is_err(), "{t}")
        }
        assert!(lookup("/spawner").is_none());
        assert!(lookup("say /spawn").is_none());
    }
    #[test]
    fn registry_and_optional_words() {
        for s in OWN {
            for (i, a) in s.args.iter().enumerate() {
                assert!(a.kind != GreedyText || i + 1 == s.args.len());
                assert!(!a.required || s.args[..i].iter().all(|p| p.required))
            }
        }
        for (t, h) in [
            ("/spawn ", "<project> <model> <request>"),
            ("/spawn p ", "<model> <request>"),
            ("/spawn p m ", "<request>"),
            ("/spawn p m hello", ""),
            ("/give ", "<target> [note]"),
            ("/btw ", "<question>"),
            ("/intent ", "[intent]"),
            ("/project \"a b\" ", "[first message]"),
        ] {
            assert_eq!(read(t, t.len()).ghost(), h)
        }
        assert_eq!(read("/btw 'literal", 9).tokens[0].value, "'literal");
        assert!(read("/new-project", 12).validate().is_ok());
        const SPEC: Spec = Spec {
            word: "/test",
            label: "",
            desc: "",
            args: &[arg("level", Choices(&["high", "low"]), true, "Level")],
            launch: None,
        };
        assert!(parse(&SPEC, "/test high", 10).validate().is_ok());
        assert!(parse(&SPEC, "/test invalid", 13).validate().is_err());
    }
}
