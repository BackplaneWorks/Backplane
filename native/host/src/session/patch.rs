//! Merging an action's `session_patch` into the request's session: one helper for every lane that answers an action
//! (composer::act, select::select, commands::actions::act). A patch is `{sel?, rid?, panel?, adding?, wantNew?, error?, note?, drafts?, info?, open?, outbox?}`: scalars are set, the four maps are
//! merged key by key (a key set to a value replaces it; the maps keep every key the patch does not name).
use serde_json::{Map, Value};

pub fn merge(session: &mut Value, patch: &Value) {
    let (Some(s), Some(p)) = (session.as_object_mut(), patch.as_object()) else { return };
    for (k, v) in p {
        match (k.as_str(), v) {
            ("drafts" | "info" | "open" | "outbox", Value::Object(m)) => {
                let slot = s.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
                if !slot.is_object() { *slot = Value::Object(Map::new()) }
                let dst = slot.as_object_mut().unwrap();
                for (mk, mv) in m { dst.insert(mk.clone(), mv.clone()); }
            }
            // a patch somebody only looked into (`patch["drafts"].as_object_mut()` makes the key, with null): nothing to merge, and the map stays
            ("drafts" | "info" | "open" | "outbox", Value::Null) => {}
            _ => { s.insert(k.clone(), v.clone()); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn a_patch_that_was_only_looked_into_wipes_no_map() {
        let was = json!({"sel": "t1", "drafts": {"t1": "half a thought", "@view:t1": "board"}, "info": {"a": "1"}});
        let mut p = json!({}); assert!(p["drafts"].as_object_mut().is_none()); assert_eq!(p, json!({"drafts": null}), "looking made the key");
        let mut s = was.clone(); merge(&mut s, &p); assert_eq!(s, was);
    }
    #[test] fn scalars_set_and_maps_merge_key_by_key() {
        let mut s = json!({"sel": "", "rid": 1, "drafts": {"@boot": "", "t": "x"}, "info": {"a": "1"}});
        merge(&mut s, &json!({"sel": "t9", "rid": 2, "drafts": {"t": "", "@fab.at": "k"}, "info": {"panel:": ""}, "open": {"settings": false}, "outbox": {"2": "{}"}}));
        assert_eq!(s, json!({"sel": "t9", "rid": 2, "drafts": {"@boot": "", "t": "", "@fab.at": "k"}, "info": {"a": "1", "panel:": ""}, "open": {"settings": false}, "outbox": {"2": "{}"}}));
    }
}
