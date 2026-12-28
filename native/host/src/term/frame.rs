//! One terminal frame and the forms it travels in. A form is built when the first client that takes it is reached and is the same bytes for the next one,
//! so a chunk of output costs one build a form, however many windows are open, and nothing when none is.
//!
//! The output is `"b"`, an array of numbers, for every client that did not say more: a window, a hub or a phone of any version reads it. A window that asks
//! with `tb=1` on `/ws` gets `"s"` instead: a string with one character for each byte, U+0000 to U+00FF (`chars`, `bytes`). Not base64: the window's socket
//! is deflated, and base64 hides a text's repeats from it (14 to 25 % more bytes than the numbers, where this is 10 to 20 % fewer).
use crate::hub::Out;
use serde_json::{Map, Value};

/// How a client takes terminal output (`Hub::attach_as`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Form {
    /// a value with `"b"` numbers
    #[default] Numbers,
    /// a value with `"s"`: readers in this hub (data/term.rs)
    Text,
    /// bytes ready for a `/ws` socket: `view`, the view dictionary (`up`); `text`, `"s"` instead of `"b"`
    Packed { view: bool, text: bool },
}

pub struct Frame { head: Map<String, Value>, b: Vec<u8>, tail: Map<String, Value>, made: Vec<(Form, Out)> }

/// One character for each byte, and back.
pub fn chars(b: &[u8]) -> String { b.iter().map(|&x| x as char).collect() }
pub fn bytes(s: &str) -> Vec<u8> { s.chars().map(|c| c as u32 as u8).collect() }
/// The output a frame's value carries, in either form.
pub fn output(f: &Value) -> Vec<u8> {
    if let Some(s) = f["s"].as_str() { return bytes(s) }
    f["b"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0) as u8).collect()).unwrap_or_default()
}

impl Frame {
    /// `head` goes before the output and `set` after it.
    pub fn new(head: Map<String, Value>, b: &[u8]) -> Frame { Frame { head, b: b.to_vec(), tail: Map::new(), made: vec![] } }
    pub fn set(&mut self, k: &str, v: Value) { self.made.clear(); self.tail.insert(k.into(), v); }
    fn value(&self, text: bool) -> Value {
        #[cfg(test)] BUILT.with(|n| n.set(n.get() + 1));
        let mut o = self.head.clone();
        if text { o.insert("s".into(), chars(&self.b).into()); } else { o.insert("b".into(), Value::Array(self.b.iter().map(|&x| Value::from(x)).collect())); }
        for (k, v) in &self.tail { o.insert(k.clone(), v.clone()); }
        Value::Object(o)
    }
    /// The frame as the outbox item of a client of this form.
    pub fn out(&mut self, form: Form) -> Out {
        if let Some((_, o)) = self.made.iter().find(|(f, _)| *f == form) { return o.clone() }
        let o = match form {
            Form::Numbers => Out::Value(self.value(false)),
            Form::Text => Out::Value(self.value(true)),
            Form::Packed { view, text } => { let v = self.value(text); Out::Raw(if view { crate::cbor::encode_view(&v) } else { crate::cbor::encode(&v) }) }
        };
        self.made.push((form, o.clone())); o
    }
    /// What the frame counts against a client's outbox, whatever its form: `hub::frame_bytes` of the numbers, so how far a slow client may fall behind does
    /// not depend on what it understands.
    pub fn counts(&self) -> usize {
        let fields: usize = self.head.iter().chain(&self.tail).map(|(k, v)| k.len() + 3 + crate::hub::frame_bytes(v)).sum();
        2 + fields + ("b".len() + 3 + 2 + 9 * self.b.len())
    }
}

// the values this thread has built (the tests count them: one a form, not one a client)
#[cfg(test)] thread_local! { pub(crate) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
