//! A string that many records hold the same words of, kept once: `Shared` reads as a `&str`, is 16 bytes in its record, and equal ones point at one copy.
//! For fields with far fewer values than records (a mail's kind, its addresses, the prompt thousands of mailroom runs began with). Not for texts that are
//! all different: each would pay for a place in the pool and share nothing. It is written and read as a plain string, so what is saved does not change.
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

/// `None` is the empty string: it costs nothing and never asks the pool.
#[derive(Default)]
pub struct Shared(Option<Arc<str>>);

/// Every distinct string a `Shared` holds. An entry goes with the last `Shared` of it (`Drop`).
static POOL: Mutex<Option<HashSet<Arc<str>>>> = Mutex::new(None);
// (a panic cannot leave the set half changed: nothing here runs foreign code under the lock)
fn pool() -> MutexGuard<'static, Option<HashSet<Arc<str>>>> { POOL.lock().unwrap_or_else(|e| e.into_inner()) }

impl Shared {
    pub fn new(s: &str) -> Shared {
        if s.is_empty() { return Shared(None) }
        let mut g = pool(); let set = g.get_or_insert_with(HashSet::new);
        if let Some(a) = set.get(s) { return Shared(Some(a.clone())) }
        let a: Arc<str> = s.into(); set.insert(a.clone()); Shared(Some(a))
    }
    pub fn as_str(&self) -> &str { self.0.as_deref().unwrap_or("") }
    /// whether both are the one copy
    #[cfg(test)] fn same(&self, o: &Shared) -> bool { match (&self.0, &o.0) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false } }
}

/// A clone is a count, no lock and no allocation.
impl Clone for Shared { fn clone(&self) -> Shared { Shared(self.0.clone()) } }
impl Drop for Shared {
    fn drop(&mut self) {
        let Some(a) = self.0.take() else { return };
        // Others hold it beside the pool: only the count goes down.
        if Arc::strong_count(&a) > 2 { return }
        let mut g = pool();
        // Asked and answered under the lock, which a new holder must take too. Should two last holders go at the same instant, both may have left above and the
        // string stays in the pool with no holder: the next one of it takes it up, and its last drop removes it.
        if Arc::strong_count(&a) == 2 { if let Some(set) = g.as_mut() { set.remove(&*a); if set.capacity() > 1024 && set.len() < set.capacity() / 8 { set.shrink_to_fit() } } }
    }
}

impl std::ops::Deref for Shared { type Target = str; fn deref(&self) -> &str { self.as_str() } }
impl AsRef<str> for Shared { fn as_ref(&self) -> &str { self.as_str() } }
impl std::fmt::Debug for Shared { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.as_str().fmt(f) } }
impl std::fmt::Display for Shared { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.as_str().fmt(f) } }
impl PartialEq for Shared { fn eq(&self, o: &Shared) -> bool { self.as_str() == o.as_str() } }
impl Eq for Shared {}
impl PartialEq<str> for Shared { fn eq(&self, o: &str) -> bool { self.as_str() == o } }
impl PartialEq<&str> for Shared { fn eq(&self, o: &&str) -> bool { self.as_str() == *o } }
impl PartialEq<String> for Shared { fn eq(&self, o: &String) -> bool { self.as_str() == o } }
impl PartialEq<Shared> for String { fn eq(&self, o: &Shared) -> bool { self == o.as_str() } }
impl PartialEq<Shared> for str { fn eq(&self, o: &Shared) -> bool { self == o.as_str() } }
impl From<&str> for Shared { fn from(s: &str) -> Shared { Shared::new(s) } }
impl From<String> for Shared { fn from(s: String) -> Shared { Shared::new(&s) } }
impl From<&String> for Shared { fn from(s: &String) -> Shared { Shared::new(s) } }
impl From<Shared> for String { fn from(s: Shared) -> String { s.as_str().to_string() } }

impl serde::Serialize for Shared { fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self) } }
/// Looked up from the text as it is read: one the pool has makes no String on the way.
impl<'de> serde::Deserialize<'de> for Shared {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Shared, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Shared;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("a string") }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Shared, E> { Ok(Shared::new(s)) }
        }
        d.deserialize_str(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn held(s: &str) -> bool { pool().as_ref().is_some_and(|p| p.contains(s)) }

    #[test] fn equal_strings_are_one_copy_and_the_last_holder_takes_it_out() {
        let (a, b) = (Shared::new("share-test one"), Shared::from("share-test one".to_string()));
        assert!(a.same(&b) && a.same(&a.clone()) && a == "share-test one" && a != Shared::new("share-test two"));
        drop(a); assert!(held("share-test one"), "b still has it");
        drop(b); assert!(!held("share-test one"), "nobody does: a text that changes with every message must not pile up");
        assert!(Shared::new("").0.is_none() && Shared::default() == "");
        assert_eq!(size_of::<Shared>(), 16);
    }
    #[test] fn it_is_written_and_read_as_a_plain_string() {
        for s in ["", "person", "quote \" slash \\ line\nü 🐈", "\u{0}\u{1f}"] {
            let j = serde_json::to_string(&Shared::new(s)).unwrap();
            assert_eq!(j, serde_json::to_string(s).unwrap());
            let back: Shared = serde_json::from_str(&j).unwrap(); assert_eq!(back, s);
            assert_eq!(serde_json::from_value::<Shared>(serde_json::json!(s)).unwrap(), s);
        }
        assert!(serde_json::from_str::<Shared>("null").is_err() && serde_json::from_str::<Shared>("1").is_err(), "refused as a String refuses them");
    }
    #[test] fn threads_that_make_and_drop_the_same_strings_leave_nothing_wrong() {
        let hs: Vec<_> = (0..8).map(|t| std::thread::spawn(move || for i in 0..4000 {
            let w = format!("share-race {}", (i * 7 + t) % 5); let a = Shared::new(&w); let b = a.clone(); assert_eq!(a, w.as_str()); drop(a); assert_eq!(b, w);
        })).collect();
        for h in hs { h.join().unwrap() }
        let a = Shared::new("share-race 1"); let b = Shared::new("share-race 1"); assert!(a.same(&b));
        drop(a); drop(b); assert!(!held("share-race 1"), "one left behind by a race goes with its next holder");
    }
}
