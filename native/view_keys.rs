//! Extra map keys for revision 2 of the desktop view protocol.
//! A separate range keeps the legacy append-only dictionaries unchanged.
pub const START: usize = 64;
pub const KEYS: &[&str] = &[
    "viewRevision",
    "requestRevision",
    "viewId",
    "viewDelta",
    "renderer",
    "generation",
    "epoch",
    "hub",
    "target",
    "remoteReady",
    "token",
    "base",
    "cmds",
    "window",
    "shown",
    "overlay",
    "nativeSidebar",
    "sidebarPages",
    "sidebar",
    "contextMessages",
    "messageIds",
    "historyUnits",
    "partial",
    "ids",
    "anchor",
    "older",
    "olderNext",
    "hasMore",
    "remaining",
    "newer",
    "total",
    "offset",
    "limit",
    "previous",
    "next",
    "entries",
    "head",
    "earlier",
    "active",
    "messages",
    "created",
    "updated",
    "revision",
    "status",
    "label",
    "selected",
    "expanded",
    "children",
    "options",
    "buttons",
    "action",
    "local",
    "machine",
    "quiet",
    "icon",
    "on",
    "sel",
    "drafts",
    "open",
    "adding",
    "panel",
    "rid",
    "wantNew",
    "note",
    "outbox",
    "online",
    "making",
    "lang",
    "theme",
    "empty",
    "projects",
    "threads",
    "view",
    "legacy",
    "rowMenu",
    "deleting",
    "renaming",
    "removing",
    "search",
    "folders",
    "settings",
    "tour",
    "starNudge",
    "find",
    "island",
    "islands",
    "projectHome",
    "uber",
    "bots",
    "rooms",
    "newBot",
    "newRoom",
    "bot",
    "hubs",
    "usageMachines",
    "found",
    "tabs",
    "selectedOutside",
    "home",
    "uid",
    "holder",
    "term",
    "stamp",
    "botName",
    "look",
    "rows",
    "threadsPage",
    "snoozedShelf",
    "snoozed",
    "snoozedPage",
    "shelf",
    "settledCount",
    "settledPage",
    "archOpen",
    "archivedCount",
    "archivedPage",
    "ago",
    "agents",
    "canChild",
    "lead",
    "trail",
    "query",
    "hint",
    "running",
    "headline",
    "lines",
    "changes",
    "routines",
    "badge",
    "machineUsage",
    "bubHome",
    "bubHomes",
    "islandAt",
    "plane",
    "boat",
    "permissions",
    "readingSeen",
    "tools",
    "menu",
    "subs",
    "sending",
    "asks",
    "order",
    "queued",
    "queue",
    "todos",
    "live",
    "working",
    "phase",
    "draft",
    "replying",
    "send",
    "sendAct",
    "picker",
    "skills",
    "btw",
    "attaching",
    "uploading",
    "chunk",
    "cap",
    "diff",
    "embs",
    "viewer",
    "voice",
    "attachments",
    "blocks",
    "images",
    "tag",
    "kids",
    "current",
    "choices",
    "tip",
    "danger",
    "addScope",
    "toggle",
    "more",
    "moreValue",
    "models",
    "efforts",
    "providers",
    "panes",
    "comments",
    "review",
    "files",
    "file",
    "layers",
    "hist",
    "mech",
    "sheets",
    "layerList",
    "off",
    "dim",
    "lift",
    "layerMode",
    "layerModes",
    "layerHead",
    "parts",
    "bg",
    "light",
    "fade",
    "margin",
    "zmin",
    "zmax",
    "tap",
    "top",
    "bottom",
    "slab",
    "fov",
    "picked",
    "card",
    "pins",
    "level",
    "bad",
    "mic",
    "stop",
    "fixes",
    "ask",
    "ops",
    "desc",
    "mailDraftContext",
    "@boot",
    "@bot",
    "@bot.want",
    "@btab",
    "@del",
    "@desk",
    "@draft.bound",
    "@mech.at",
    "@presentation",
    "@remote",
    "@room",
    "@solid.at",
    "@sync",
    "@telemetry.dismiss",
    "@thread.want",
    "@fab.at",
    "@intent",
    "@revert",
    "@sch:",
    "@split.sheet:",
    "panel:",
    "view.design:",
    "view.kind:",
    "view.path:",
    "view.sheet:",
    "view.tree:",
];
pub fn lookup(i: usize) -> Option<&'static &'static str> {
    KEYS.get(i.checked_sub(START)?)
}

// The catalogue is already shipped with both clients. Exchange a build
// identifier over the exact ordered vocabulary, independent of locale.
// A mismatch leaves both sides on legacy keys / literal words.
pub const WORD_START: usize = 256;
pub fn words() -> &'static [String] {
    static WORDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    WORDS.get_or_init(|| {
        let mut v: Vec<String> = KEYS.iter().map(|s| s.to_string()).collect();
        for catalog in [
            include_str!("../i18n/en.msg"),
            include_str!("../i18n/es.msg"),
            include_str!("../i18n/ja.msg"),
        ] {
            for line in catalog.lines() {
                if let Some((_, text)) = line.split_once(" = ") {
                    if (5..=256).contains(&text.len()) && !text.contains('{') {
                        v.push(text.replace("''", "'"))
                    }
                }
            }
        }
        v
    })
}
pub fn word(i: usize) -> Option<&'static str> {
    words().get(i.checked_sub(WORD_START)?).map(String::as_str)
}
pub fn version() -> &'static str {
    // FNV-1a/128 identifies the exact schema revision. The WS credential
    // and the server's authorization checks are independent of this id.
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut h = 0x6c62272e07bb014262b821756295c58du128;
        for word in words() {
            for b in word.bytes().chain([0]) {
                h = (h ^ b as u128).wrapping_mul(0x1000000000000000000013b);
            }
        }
        format!("{h:032x}")
    })
}

/// The view extension occupies a separate index space. A future append to
/// the ordinary wire dictionary must never shadow a negotiated view symbol.
#[derive(Clone, Copy)]
pub(super) enum Dictionary {
    Legacy,
    View,
}

impl Dictionary {
    pub(super) fn key(self, n: usize) -> Option<&'static str> {
        match self {
            Self::Legacy => super::KEYS.get(n),
            Self::View => super::KEYS[..50].get(n).or_else(|| lookup(n)),
        }
        .copied()
    }

    pub(super) fn word(self, n: usize) -> Option<&'static str> {
        match self {
            Self::Legacy => super::WORDS.get(n).copied(),
            Self::View => super::WORDS[..61].get(n).copied().or_else(|| word(n)),
        }
    }
}

// Compiled against both independent CBOR readers.
#[test]
fn negotiated_indices_never_alias_legacy_entries() {
    use super::{decode, decode_view};
    let key = [0xa1, 24, 64, 1];
    let value = [198, 25, 1, 0];
    assert_eq!(decode_view(&key).unwrap()["viewRevision"], 1);
    assert_eq!(decode_view(&value).unwrap(), "viewRevision");
    // As the append-only dictionaries grow, legacy decoding may resolve
    // these indices only to the corresponding ordinary entries.
    match super::KEYS.get(64) {
        None => assert!(decode(&key).is_err()),
        Some(name) => assert_eq!(decode(&key).unwrap()[*name], 1),
    }
    match super::WORDS.get(256) {
        None => assert!(decode(&value).is_err()),
        Some(word) => assert_eq!(decode(&value).unwrap(), *word),
    }
    let end = decode_view(&[0xa1, 24, 49, 198, 24, 60]).unwrap();
    assert_eq!(end[super::KEYS[49]], super::WORDS[60]);
    for i in 50..64 {
        assert!(decode_view(&[0xa1, 24, i, 1]).is_err());
    }
    for i in 61..=255 {
        assert!(decode_view(&[198, 24, i]).is_err());
    }
}
