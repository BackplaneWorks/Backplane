//! The client's keyboard shortcuts, ported from the Bend-era web client (src/web/workspace-keys.js on the tag `main-bend-final`).
//! One table (`TABLE`) feeds the key bindings, the palette's hints, the tooltips and the Settings list. `secondary` is Cmd on macOS and Ctrl elsewhere.
//! Bare keys (`/`, the rail's letters) are bound only outside every text field and viewer (`FREE`), so typing is never taken.
use crate::{hub::Command, local::Local, theme, Backplane};
use crate::i18n::{tr, trs};
use gpui::{actions, prelude::*, *};
use serde_json::Value;

actions!(keys, [NewProject, NewThread, NewChat, OpenDiff, OpenFiles, StopTurn, ModelPicker, PrevThread, NextThread, GoBack, GoForward, UberChat, AlwaysOn, SettleThread, StreamerToggle, FocusComposer, CycleLayers, PerfOverlay,
    AccountMenu, Account1, Account2, Account3, Account4, Account5, Account6, Account7, Account8, Account9,
    PickUp, PickDown, PickLeft, PickRight, PickTab, PickBackTab, PickEnter, MenuUp, MenuDown, MenuHome, MenuEnd, MenuEnter,
    Project1, Project2, Project3, Project4, Project5, Project6, Project7, Project8, Project9,
    Thread1, Thread2, Thread3, Thread4, Thread5, Thread6, Thread7, Thread8, Thread9,
    StudioOpen, StudioPng, RailBoard, RailSchematic, Rail3d, RailGerbers, RailSimulation, RailSplit, RailMech, RailFiles, RailDiff, RailReview, RailBrowser, ToggleTerminal, DismissTerminal, ShowKeys, OpenSettings, FocusNext, FocusPrev, RenameThread, TextBigger, TextSmaller, TextReset, FoldProject, UnfoldProject, MgmtBom, MgmtChecks, MgmtLife, MgmtFab, MgmtPlan, TogglePlanMode, CommentKicad, Quit, CloseWindow, HideApp, HideOthers, ShowAll, ToggleViewerWindow, ToggleEditorWindow, TimelinePageUp, TimelinePageDown, TimelineHome, TimelineEnd]);

// Shared exclusions keep the rail, timeline and viewer shortcuts in sync when a field is added.
macro_rules! outside_fields {
    /* i18n-ok: key contexts */ ($extra:literal) => { concat!("!BloodEditor && !TextInput && !PickInput && !FindInput && !AskInput && !ImpInput && !CodeInput && ", $extra) };
}
macro_rules! file_shortcut_scope {
    /* i18n-ok: key contexts */ () => { "!BloodEditor && !FilesDoc && !CodeInput && !(FilesPage > AskInput)" };
}
/// GPUI resolves actions before FilesDoc's key-down handler. Leave the focused
/// editor and its Find/Replace fields their document commands, even after rebinding.
/* i18n-ok: key contexts */ pub const APP_SHORTCUT: Option<&str> = Some(file_shortcut_scope!());
/// The search box of Files (`APP_SHORTCUT` leaves out every field of that page): Commands opens from it, nothing else of the app's does.
/* i18n-ok: key contexts */ const FILES_SEARCH: &str = "FilesSearch > AskInput";
/// Where no text field, file list or viewer has the keyboard: a bare key may act.
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ pub const FREE: &str = outside_fields!("!AccountMenu && !Composer && !Viewer && !BrowserBar && !FilesPage && !PdfPreview");
/// Where a rail letter acts: as `FREE`, and from a board or schematic plot too. A plot takes no typing, and a click on it is where the keyboard
/// goes when a person looks at a board; with the letters dead there they never acted (the message box has the keyboard everywhere else).
/// The 3D and Mech views keep their own letters (F fits, 1-6 turn), and a web page, the terminal and the Files page their typing.
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ pub const RAIL: &str = outside_fields!("!AccountMenu && !Composer && (!Viewer || Plot) && !BrowserBar && !FilesPage && !PdfPreview");
/// Where Left and Right fold a project row: the sidebar has the keyboard (a press on a project row gives it), and no field or viewer is in it.
/* i18n-ok: key contexts */ const SIDE: &str = outside_fields!("Sidebar && !Picker");
/// Where "/" puts the keyboard in the message box: as `FREE`, and from a viewer too (a web page's own "/" is kept: `focus_composer`).
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const SLASH: &str = outside_fields!("!AccountMenu && !Composer && !BrowserBar && !FilesPage");
/// No text field has the keyboard (so a chord that edits text there is the field's: Option+digit types a character on a Mac, Ctrl+C copies).
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const NOT_MAC_COMPOSER: &str = outside_fields!("!Composer");
/// Where Esc is the field's or the page's own: the viewer does not shut under it.
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const ESC_OWNERS: [&str; 12] = ["BloodEditor", "CodeInput", "TextInput", "PickInput", "FindInput", "AskInput", "ImpInput", "Terminal", "BrowserBar", "BrowserView", "CefBar", "CefPage"];
/// Esc that nothing over the page took goes on to the hub's pictures of a page (its own Esc) or to the address field (back to the page). An action that
/// ran ends its key, so without this the key was lost. The embedded engine hears of its page's keys in its own way.
pub fn escape_is_the_pages(window: &Window) -> bool { window.context_stack().iter().any(|k| k.contains("BrowserView") || k.contains("BrowserBar")) }
/// Where a bare backtick shows the terminal: nowhere that types. Every text field (the message box too, #1172: a backtick there is typed, for code),
/// the shell and a viewer keep their backticks; Ctrl+J (Cmd+J on a Mac) remains available outside file editing.
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const TERM_BARE: &str = outside_fields!("!Composer && !Viewer && !BrowserBar && !FilesPage && !Terminal");
/// Where Ctrl+H is the viewer's: everywhere but the small fields, the terminal and the embedded engine's page, whose own it stays (it deletes a character in many fields and in a shell, and opens a web page's history).
/// The composer is included, as in the old client: the board beside it answers without a click on the canvas. With no plot on show the key goes on to the composer (`key_layers`).
/// Ctrl+L and thread Find leave file editing, the shell and the embedded engine's page their own shortcuts.
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const NOT_SHELL: &str = concat!(file_shortcut_scope!(), " && !Terminal && !CefBar && !CefPage");
/// The address field and the hub's pictures of a page keep only what they use themselves (Ctrl+A, Ctrl+L, the page keys, and Back and Forward on the
/// page): every other chord stays the app's there, or it would do nothing. The embedded engine's page (`CefPage`) gets all its chords.
/* i18n-ok: key contexts */ const NOT_WEB: &str = " && !BrowserBar && !BrowserView";
/// Where F2 renames the open thread: no small text field, no shell, no embedded engine's page has the keyboard. The message box may: it keeps the keyboard
/// nearly always (a click on the timeline leaves it there) and F2 types nothing in it.
/// Where Ctrl+=/-/0 change the text size: as `NOT_SHELL`, and not over a picture's lightbox (images.rs) or Files image preview (filesui/picture.rs).
/* i18n-ok: key contexts */ const ZOOM: &str = concat!(file_shortcut_scope!(), " && !Terminal && !CefBar && !CefPage && !Lightbox && !FileImagePreview && !PdfPreview");
/* i18n-ok: key contexts, and the table's words are drawn by Settings through trs */ const NOT_FIELD: &str = outside_fields!("!Terminal && !CefBar && !CefPage");
/// Where Tab goes from one thing to the next: as `NOT_FIELD`, and not where Tab is a web page's, a drawing's or a menu's. The fields have their own Tab.
/* i18n-ok: key contexts */ const TAB: &str = outside_fields!("!Composer && !AccountMenu && !Picker && !CtxMenu && !Terminal && !BrowserBar && !BrowserView && !CefBar && !CefPage && !DrawPad && !Lightbox && !Setup");
/// The open model menu has its keys wherever the keyboard is: the window says `Picker` while it is open, and these bind at the depth of each text field, after the field's own keys, so they come first.
/* i18n-ok: key contexts */ const PICK_SCOPES: [&str; 6] = ["Picker", "Picker > Composer", "Picker > PickInput", "Picker > TextInput", "Picker > AskInput", "Picker > ImpInput"];
/// An open right-click menu (ctxmenu.rs) has its keys wherever the keyboard is, as the model menu: the window says `CtxMenu` while it is open, and
/// these bind at the depth of each place that has keys of its own (the fields, the shell, a copy button, a viewer), after theirs, so they come first
/// and nothing behind the menu moves (Down leaves the caret, Enter sends nothing).
/* i18n-ok: key contexts */ const MENU_SCOPES: [&str; 15] = ["CtxMenu > CodeInput", "CtxMenu", "CtxMenu > Composer", "CtxMenu > PickInput", "CtxMenu > TextInput", "CtxMenu > AskInput", "CtxMenu > ImpInput",
    /* i18n-ok: key contexts */ "CtxMenu > FindInput", "CtxMenu > PadLength", "CtxMenu > Terminal", "CtxMenu > Copyable", "CtxMenu > CopyRun", "CtxMenu > Viewer", "CtxMenu > FilesPage", "CtxMenu > Sidebar"];

include!("../../host/src/settings/shortcut_table.rs");

pub fn find(id: &str) -> Option<&'static Entry> { TABLE.iter().find(|x| x.id == id) }
pub fn rebindable(id: &str) -> bool { find(id).map_or(false, |x| x.kind != Fixed) }
/// The keystrokes a shortcut can be set to, its default first (a pick, not free text: a bad keystroke would unbind the action).
pub fn choices(id: &str) -> Vec<String> {
    let Some(x) = find(id) else { return vec![] };
    let mut v = vec![x.key.to_string()];
    if x.kind == Legacy { v.extend(crate::local::KEYS.iter().map(|k| k.to_string())); }
    else if let Some(last) = x.key.rsplit('-').next().filter(|k| k.len() == 1 || x.key.ends_with("-[") || x.key.ends_with("-]")) { let l = if x.key.ends_with("-") { "-".into() } else { last.to_string() }; v.push(format!("ctrl-alt-{l}")); v.push(format!("alt-shift-{l}")); }
    v.dedup(); let mut seen = std::collections::HashSet::new(); v.retain(|k| seen.insert(k.clone())); v
}

/// A chord's Shift+symbol as the keyboard reports it (US layout): "secondary-shift-]" is "secondary-}"; None for a chord without one.
pub fn shifted(key: &str) -> Option<String> {
    const US: [(char, char); 21] = [('[', '{'), (']', '}'), ('\\', '|'), (';', ':'), ('\'', '"'), (',', '<'), ('.', '>'), ('/', '?'), ('`', '~'), ('=', '+'),
        ('1', '!'), ('2', '@'), ('3', '#'), ('4', '$'), ('5', '%'), ('6', '^'), ('7', '&'), ('8', '*'), ('9', '('), ('0', ')'), ('-', '_')];
    let (mods, last) = match key.strip_suffix("--") { Some(m) => (m, "-"), None => key.rsplit_once('-')? };
    let mut c = last.chars(); let (Some(ch), None) = (c.next(), c.next()) else { return None };
    let up = US.iter().find(|(a, _)| *a == ch)?.1;
    let rest: Vec<&str> = mods.split('-').filter(|m| *m != "shift").collect();
    (rest.len() < mods.split('-').count()).then(|| if rest.is_empty() { up.to_string() } else { format!("{}-{up}", rest.join("-")) })
}
/// "secondary-shift-n" as the person reads it: "Ctrl+Shift+N", or "⌘⇧N" on a Mac.
pub fn show(key: &str, mac: bool) -> String {
    let parts: Vec<&str> = if key=="-" { vec!["-"] } else if key.ends_with("--") { key[..key.len() - 2].split('-').chain(["-"]).collect() } else { key.split('-').collect() };
    let mut out: Vec<String> = vec![];
    for (i, p) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        out.push(match (*p, mac) {
            /* i18n-ok: key names stay as on the keyboard */ ("secondary", true) => "⌘".into(), ("secondary" | "ctrl", false) => "Ctrl".into(), ("ctrl", true) => "⌃".into(),
            /* i18n-ok: key names stay as on the keyboard */ ("super" | "cmd", true) => "⌘".into(), ("super" | "win", false) => "Super".into(), ("alt", true) => "⌥".into(), ("alt", false) => "Alt".into(), ("shift", true) => "⇧".into(), ("shift", false) => "Shift".into(), ("fn", _) if !last => "Fn".into(),
            /* i18n-ok: key names stay as on the keyboard */ ("home",_)=>"Home".into(),("end",_)=>"End".into(),("escape", _) => "Esc".into(), ("enter", _) => "Enter".into(), ("delete", _) => "Delete".into(), ("backspace", _) => "Backspace".into(), ("tab", _) => "Tab".into(),
            /* i18n-ok: key names stay as on the keyboard */ ("up", _) => "Up".into(), ("down", _) => "Down".into(), ("left", _) => "Left".into(), ("right", _) => "Right".into(),
            (k, _) if last && (k.chars().count() == 1 || k.strip_prefix('f').map_or(false, |n| n.parse::<u8>().is_ok())) => k.to_uppercase(), (k, _) => k.to_string(),
        });
    }
    if mac { out.concat() } else { out.join("+") }
}
pub fn mac() -> bool { cfg!(target_os = "macos") }
/// A keystroke as gpui spells it ("secondary-K" is "ctrl-shift-k" off a Mac): how keys are stored once typed, and compared.
pub fn norm(key: &str) -> Option<String> { Keystroke::parse(key).ok().map(|k| k.unparse()) }
/// Whether a chord may be a shortcut: it holds Ctrl, Alt or Cmd (Super), or is a function key. Enter, Esc, Tab and plain letters stay the app's and the fields'.
pub fn chord_ok(k: &Keystroke) -> bool {
    let fkey = k.key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).map_or(false, |n| (1..=24).contains(&n));
    k.modifiers.control || k.modifiers.alt || k.modifiers.platform || fkey
}
/// Whether `key` can be kept as this shortcut's: one of its old choices (a file from before keys were typed), or a typed chord `chord_ok` takes, as `norm` spells it.
pub fn storable(id: &str, key: &str) -> bool { choices(id).iter().any(|c| c == key) || Keystroke::parse(key).map_or(false, |k| chord_ok(&k) && k.unparse() == key) }
/// Every keystroke an entry answers to now, as `norm` spells them: this device's key for it (a fixed one's own), a group spelt out ("alt-1…9" is
/// Alt+1 to Alt+9, "? or F1" two, the rail's letters each) and a symbol chord's shifted form (`shifted`).
pub fn keys_now(l: &Local, x: &Entry) -> Vec<String> {
    let key = if x.kind == Fixed { x.key.to_string() } else { l.key(x.id) };
    let mut v = vec![];
    for k in key.split(" or ").flat_map(|k| k.split(' ')) {
        let all: Vec<String> = match k.strip_suffix("1…9") { Some(p) => (1..=9).map(|n| format!("{p}{n}")).collect(), None => vec![k.to_string()] };
        for k in all { v.extend(norm(&k)); v.extend(shifted(&k).and_then(|s| norm(&s))); }
    }
    v
}
/// What a key typed while a shortcut waits for its keys in Settings does (`take`).
#[derive(Clone, Debug, PartialEq)]
pub enum Take { /** a modifier alone: wait on */ Wait, /** Esc: the wait ends, nothing changes */ Cancel, /** the shortcut's new key */ Set(String), /** nothing changes; why, for the row */ Refuse(String) }
/// A key typed for the shortcut `id`: Esc ends the wait; a key the app keeps (no Ctrl, Alt or Cmd, and no function key) is refused; so is a chord
/// another entry of `TABLE` answers to now (`keys_now`, the fixed ones too), naming it; else it is the shortcut's key.
pub fn take(l: &Local, id: &str, k: &Keystroke) -> Take {
    if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function" | "capslock") { return Take::Wait }
    if k.key == "escape" && !k.modifiers.modified() { return Take::Cancel }
    if !chord_ok(k) { return Take::Refuse(trs("Needs Ctrl, Alt or Cmd.")) }
    let key = norm(&k.unparse()).unwrap_or_else(|| k.unparse());
    match TABLE.iter().find(|x| x.id != id && keys_now(l, x).contains(&key)) {
        Some(x) => Take::Refuse(crate::i18n::tf("gpui.keys.used", &[("key", show(&key, mac()).into()), ("what", trs(x.label).into())])),
        None => Take::Set(key),
    }
}
/// The key of a shortcut for the person to read, "" when it has none.
pub fn hint(l: &Local, id: &str) -> String { match find(id) { Some(x) if x.kind == Fixed => show(x.key, mac()), Some(_) => show(&l.key(id), mac()), None => String::new() } }
/// The place of the chats that belong to no project (the hub's `sidebar::CHATS`): `new-thread` with it starts one, in a folder of its own.
pub const CHATS: &str = "chats";
impl Backplane {
    pub(crate) fn new_thread(&mut self, cx: &mut Context<Self>) {
        let pid = new_target(&self.data, &self.selected, self.project_page.as_deref());
        if !pid.is_empty() {
            self.arm_new(cx);
            let _ = self.tx.try_send(Command::Action("new-thread".into(), pid));
            cx.notify();
        }
    }
    pub(crate) fn new_project(&mut self, cx: &mut Context<Self>) {
        self.ctx_close(cx);
        if !self.data["folders"].is_object() {
            let _ = self.tx.try_send(crate::screens::projects::open_cmd());
            cx.notify();
        }
    }
    /// New chat: a thread in no project, opened as soon as the hub has made it. No picker, nothing to choose.
    pub(crate) fn new_chat(&mut self, cx: &mut Context<Self>) { self.arm_new(cx); let _ = self.tx.try_send(Command::Action("new-thread".into(), CHATS.into())); cx.notify(); }
}
/// The shortcut a palette item or tool does, by the hub's action and value (`current`: the open thread's project, for New thread).
pub fn id_for(action: &str, value: &str, current: &str) -> &'static str {
    match (action, value) {
        ("new-thread", CHATS) => "new-chat", ("new-thread", v) if !v.is_empty() && v == current => "new", ("diff", _) => "diff", ("interrupt", _) => "stop", ("settle" | "unsettle", _) => "settle",
        ("view-kind", "files") => "files", _ => "",
    }
}
/// A rail view's bare key.
pub fn rail_letter(kind: &str) -> &'static str { match kind { "terminal" => "`", "board" => "b", "schematic" => "s", "3d" => "3", "gerbers" => "g", "simulation" => "i", "split" => "v", "mech" => "m", "files" => "f", "diff" => "d", "review" => "r", "browser" => "w", _ => "" } }

/// Every binding of the client: the editing keys, then these shortcuts with this device's choices.
pub fn bindings(l: &Local) -> Vec<KeyBinding> {
    let mut v = crate::input::bindings();
    v.extend(crate::screens::composer::bindings());
    v.extend(crate::screens::improvements::bindings());
    v.extend(crate::screens::images::bindings());
    /* i18n-ok: key names and a key context */ const FILE_IMG: Option<&str> = Some("FileImagePreview");
    /* i18n-ok: key names and a key context */ const PDF_VIEW: Option<&str> = Some("PdfPreview");
    /* i18n-ok: key names and a key context */ v.extend([
        KeyBinding::new("secondary-=", crate::screens::images::ZoomIn, FILE_IMG),
        KeyBinding::new("secondary-+", crate::screens::images::ZoomIn, FILE_IMG),
        KeyBinding::new("secondary-shift-=", crate::screens::images::ZoomIn, FILE_IMG),
        KeyBinding::new("secondary--", crate::screens::images::ZoomOut, FILE_IMG),
        KeyBinding::new("secondary-0", crate::screens::images::ZoomFit, FILE_IMG),
        KeyBinding::new("secondary-=", crate::screens::images::ZoomIn, PDF_VIEW),
        KeyBinding::new("secondary-+", crate::screens::images::ZoomIn, PDF_VIEW),
        KeyBinding::new("secondary-shift-=", crate::screens::images::ZoomIn, PDF_VIEW),
        KeyBinding::new("secondary--", crate::screens::images::ZoomOut, PDF_VIEW),
        KeyBinding::new("secondary-0", crate::screens::images::ZoomFit, PDF_VIEW),
    ]);
    let k = |id: &str| {let key=l.key(id); if key.is_empty(){"unbound".into()}else{key}};
    // a browser's own chord (Alt+Left, Ctrl+L) is the browser's where it has the keyboard; a chord the person chose in its place is not, and stays the app's
    let own = |id: &str, scope: &str, web: &str| if find(id).is_some_and(|x| norm(x.key) == norm(&k(id))) { format!("{scope}{web}") } else { scope.to_string() };
    v.extend([KeyBinding::new(&k("send"), crate::Send, Some("Composer")), KeyBinding::new("ctrl-enter", crate::Send, Some("Composer")),
        KeyBinding::new(&k("close"), crate::ClosePopup, Some("(!BloodEditor && !FilesDoc && !CodeInput) || CtxMenu || Picker || AccountMenu")), KeyBinding::new("secondary-c", crate::CopySelection, Some(NOT_MAC_COMPOSER)),
        // outside a field, a terminal or a web page, Ctrl+A (Cmd+A) selects the thread (or the open document) as a browser selects its page
        /* i18n-ok: key contexts */ KeyBinding::new("secondary-a", crate::SelectAllKey, Some(&format!("{NOT_FIELD}{NOT_WEB} && !Composer"))),
        KeyBinding::new(&k("sidebar"), crate::ToggleSidebarKey, APP_SHORTCUT), KeyBinding::new(&k("search"), crate::FocusSearchKey, APP_SHORTCUT),
        KeyBinding::new(&k("palette"), crate::OpenPaletteKey, APP_SHORTCUT), KeyBinding::new("secondary-shift-p", crate::OpenPaletteKey, APP_SHORTCUT),
        // and in the search box of Files, where Commands' own Find file puts the keyboard: it edits no file
        KeyBinding::new(&k("palette"), crate::OpenPaletteKey, Some(FILES_SEARCH)), KeyBinding::new("secondary-shift-p", crate::OpenPaletteKey, Some(FILES_SEARCH)),
        KeyBinding::new(&k("new-project"), NewProject, APP_SHORTCUT), KeyBinding::new(&k("new"), NewThread, APP_SHORTCUT), KeyBinding::new(&k("new-chat"), NewChat, APP_SHORTCUT), KeyBinding::new(&k("diff"), OpenDiff, APP_SHORTCUT), KeyBinding::new(&k("files"), OpenFiles, APP_SHORTCUT),
        KeyBinding::new(&k("stop"), StopTurn, APP_SHORTCUT), KeyBinding::new(&k("models"), ModelPicker, APP_SHORTCUT), KeyBinding::new(&k("account"), AccountMenu, APP_SHORTCUT),
        KeyBinding::new(&k("prev"), PrevThread, APP_SHORTCUT), KeyBinding::new(&k("next"), NextThread, APP_SHORTCUT),
        // back and forward through the places this window showed (screens/navhist.rs), as a mouse's thumb buttons; a field, the shell and a web page keep the chord
        // (Alt+Left is a word in a field on a Mac and in a shell, and a web page's own Back)
        /* i18n-ok: key contexts */ KeyBinding::new(&k("back"), GoBack, Some(&own("back", NOT_FIELD, " && !BrowserView"))), KeyBinding::new(&k("forward"), GoForward, Some(&own("forward", NOT_FIELD, " && !BrowserView"))),
        KeyBinding::new(&k("uber"), UberChat, APP_SHORTCUT), KeyBinding::new(&k("always"), AlwaysOn, APP_SHORTCUT), KeyBinding::new(&k("settle"), SettleThread, APP_SHORTCUT), KeyBinding::new(&k("layers"), CycleLayers, Some(NOT_FIELD)), KeyBinding::new(&k("perf"), PerfOverlay, APP_SHORTCUT), KeyBinding::new(&k("studio-open"), StudioOpen, APP_SHORTCUT), KeyBinding::new(&k("studio-png"), StudioPng, APP_SHORTCUT), KeyBinding::new(&k("viewer-window"), ToggleViewerWindow, APP_SHORTCUT), KeyBinding::new(&k("editor-window"), ToggleEditorWindow, APP_SHORTCUT), KeyBinding::new(&k("editor-window"), ToggleEditorWindow, Some("BloodEditor")),
        KeyBinding::new("/", FocusComposer, Some(SLASH)), KeyBinding::new(&k("focus-key"), FocusComposer, Some(&own("focus-key", NOT_SHELL, NOT_WEB))), KeyBinding::new(&k("find"), crate::FindInThreadKey, Some(NOT_SHELL)),
        KeyBinding::new("tab", FocusNext, Some(TAB)), KeyBinding::new("shift-tab", FocusPrev, Some(TAB)),
        KeyBinding::new("?", ShowKeys, Some(FREE)), KeyBinding::new("shift-/", ShowKeys, Some(FREE)), KeyBinding::new("shift-?", ShowKeys, Some(FREE)), KeyBinding::new("f1", ShowKeys, APP_SHORTCUT), KeyBinding::new("f2", RenameThread, Some(NOT_FIELD)),
        // the text size (Settings, This device, Text size), as a browser, an editor or a terminal zooms: Ctrl+= or Ctrl++ up, Ctrl+- down, Ctrl+0 back to 100%.
        // Not from the shell or the embedded engine's page, whose own they stay, nor over a picture's lightbox, which zooms the picture (images.rs)
        KeyBinding::new("secondary-=", TextBigger, Some(ZOOM)), KeyBinding::new("secondary-+", TextBigger, Some(ZOOM)), KeyBinding::new("secondary-shift-=", TextBigger, Some(ZOOM)),
        KeyBinding::new("secondary--", TextSmaller, Some(ZOOM)), KeyBinding::new("secondary-0", TextReset, Some(ZOOM)),
        KeyBinding::new("ctrl-;", CommentKicad, APP_SHORTCUT), KeyBinding::new("ctrl-;", CommentKicad, Some("BloodEditor")), KeyBinding::new(&k("term"), ToggleTerminal, APP_SHORTCUT), KeyBinding::new("`", ToggleTerminal, Some(TERM_BARE)), KeyBinding::new("shift-escape", DismissTerminal, APP_SHORTCUT)]);
    // Super+` (off a Mac: Cmd+` there goes from window to window) toggles the terminal too, from the shell as well, as in the old client
    if !mac() { v.push(KeyBinding::new("super-`", ToggleTerminal, APP_SHORTCUT)); }
    // Shift with a symbol arrives as the shifted symbol and no Shift (Ctrl+Shift+] is "ctrl-}" from Linux): the chords that hold one are bound that way too
    if let Some(alias) = shifted(&k("prev")) { v.push(KeyBinding::new(&alias, PrevThread, APP_SHORTCUT)); }
    if let Some(alias) = shifted(&k("next")) { v.push(KeyBinding::new(&alias, NextThread, APP_SHORTCUT)); }
    if let Some(alias) = shifted(&k("stop")) { v.push(KeyBinding::new(&alias, StopTurn, APP_SHORTCUT)); }
    v.extend([KeyBinding::new("1", Account1, Some("AccountMenu")), KeyBinding::new("2", Account2, Some("AccountMenu")), KeyBinding::new("3", Account3, Some("AccountMenu")), KeyBinding::new("4", Account4, Some("AccountMenu")), KeyBinding::new("5", Account5, Some("AccountMenu")),
        KeyBinding::new("6", Account6, Some("AccountMenu")), KeyBinding::new("7", Account7, Some("AccountMenu")), KeyBinding::new("8", Account8, Some("AccountMenu")), KeyBinding::new("9", Account9, Some("AccountMenu"))]);
    let alt = if mac() { Some(NOT_MAC_COMPOSER) } else { APP_SHORTCUT };
    macro_rules! digits { ($($n:literal $p:ident $t:ident),*) => { v.extend([$(KeyBinding::new(concat!("alt-", $n), $p, alt), KeyBinding::new(concat!("secondary-", $n), $t, APP_SHORTCUT)),*]); } }
    digits!("1" Project1 Thread1, "2" Project2 Thread2, "3" Project3 Thread3, "4" Project4 Thread4, "5" Project5 Thread5, "6" Project6 Thread6, "7" Project7 Thread7, "8" Project8 Thread8, "9" Project9 Thread9);
    /* i18n-ok: key contexts */ v.extend([KeyBinding::new("left", FoldProject, Some(SIDE)), KeyBinding::new("right", UnfoldProject, Some(SIDE))]);
    v.extend([KeyBinding::new("b", RailBoard, Some(RAIL)), KeyBinding::new("s", RailSchematic, Some(RAIL)), KeyBinding::new("3", Rail3d, Some(RAIL)), KeyBinding::new("v", RailSplit, Some(RAIL)),
        KeyBinding::new("m", RailMech, Some(RAIL)), KeyBinding::new("f", RailFiles, Some(RAIL)), KeyBinding::new("d", RailDiff, Some(RAIL)), KeyBinding::new("r", RailReview, Some(RAIL)),
        KeyBinding::new("g", RailGerbers, Some(RAIL)), KeyBinding::new("i", RailSimulation, Some(RAIL)), KeyBinding::new("w", RailBrowser, Some(RAIL))]);
    v.extend([KeyBinding::new(&k("mgmt-bom"), MgmtBom, alt), KeyBinding::new(&k("mgmt-checks"), MgmtChecks, alt), KeyBinding::new(&k("mgmt-life"), MgmtLife, alt), KeyBinding::new(&k("mgmt-fab"), MgmtFab, alt), KeyBinding::new(&k("mgmt-plan"), MgmtPlan, alt),
        KeyBinding::new(&k("plan-mode"), TogglePlanMode, Some("Composer"))]);
    /* i18n-ok: key contexts */ const TIMELINE_PAGE: &str = outside_fields!("!AccountMenu && !Picker && !CtxMenu && !Terminal && !BrowserBar && !BrowserView && !CefBar && !CefPage && !FilesPage");
    v.extend([KeyBinding::new("pageup", TimelinePageUp, Some(TIMELINE_PAGE)), KeyBinding::new("pagedown", TimelinePageDown, Some(TIMELINE_PAGE)),
        KeyBinding::new("home", TimelineHome, Some(FREE)), KeyBinding::new("end", TimelineEnd, Some(FREE))]);
    let key = |id: &str| find(id).map_or("", |x| x.key);
    for c in PICK_SCOPES.map(Some) {
        v.extend([KeyBinding::new(key("menu-up"), PickUp, c), KeyBinding::new(key("menu-down"), PickDown, c), KeyBinding::new(key("menu-left"), PickLeft, c), KeyBinding::new(key("menu-right"), PickRight, c),
            KeyBinding::new(key("menu-tab"), PickTab, c), KeyBinding::new(key("menu-back"), PickBackTab, c), KeyBinding::new(key("menu-enter"), PickEnter, c)]);
    }
    v.extend(pad_bindings(&v, &k("close")));
    let term = term_bindings(&v, &k("term"));
    v.extend(term);
    // Keep the privacy switch and Settings shortcut available from every keyboard owner
    // (including fields, the files editor, the shell and the drawing pad).
    // Register them after both sets of NoAction bindings so rebindings work too.
    v.push(KeyBinding::new(&k("streamer"), StreamerToggle, None));
    // Ctrl+, came to Settings after people could give it to something else: a key a person chose for another action stays that action's,
    // and Settings has it only when it is free or was chosen for Settings. While Settings has its default (`secondary-,`), the other
    // modifier opens it too, so both Cmd+, and Ctrl+, do on every platform.
    let taken = |key: &str| norm(key).is_some_and(|n| TABLE.iter().any(|x| x.id != "settings" && keys_now(l, x).contains(&n)));
    let settings = k("settings");
    if l.shortcuts.contains_key("settings") || !taken(&settings) { v.push(KeyBinding::new(&settings, OpenSettings, None)); }
    let other = if mac() { "ctrl-," } else { "super-," };
    if settings == "secondary-," && !taken(other) { v.push(KeyBinding::new(other, OpenSettings, None)); }
    v.extend(window_bindings(mac()));
    // last: a copy button's keys win over the window's Ctrl+C at the same depth, and nothing above is derived from them (pad_bindings, term_bindings)
    v.extend(crate::screens::copyable::bindings());
    // after even those: an open right-click menu's keys come first wherever the keyboard is
    for c in MENU_SCOPES.map(Some) {
        v.extend([KeyBinding::new(key("menu-up"), MenuUp, c), KeyBinding::new(key("menu-down"), MenuDown, c), KeyBinding::new("home", MenuHome, c), KeyBinding::new("end", MenuEnd, c),
            KeyBinding::new(key("menu-enter"), MenuEnter, c), KeyBinding::new("space", MenuEnter, c)]);
    }
    v.retain(|b|b.keystrokes().first().is_none_or(|k|k.unparse()!="unbound"));
    v
}
/// Cmd+Q quits the desktop client on a Mac (the hub runs on by itself), Cmd+W closes the window (the red button's path, `Backplane::close_window`)
/// and Cmd+H hides Backplane (#1198). Bound after the pad's and the terminal's mutes, and left out of them, so they act from every keyboard
/// owner: the composer, a viewer, the shell, the drawing pad. Off a Mac, Ctrl+Q/W/H and Super+Q/W/H stay the fields', the viewer's and the desktop's.
pub fn window_bindings(mac: bool) -> Vec<KeyBinding> {
    if mac { vec![KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-w", CloseWindow, None), KeyBinding::new("cmd-h", HideApp, None), KeyBinding::new("alt-cmd-h", HideOthers, None)] } else { vec![] }
}
fn file_menu() -> Menu {
    Menu { name: tr("File").into_owned().into(), items: vec![
        MenuItem::action(tr("New thread").into_owned(), NewThread),
        MenuItem::action(tr("New project…").into_owned(), NewProject),
        MenuItem::action(tr("New chat (no project)").into_owned(), NewChat),
    ] }
}

/// What the one New menu makes, most used first; New thread only while there is a project to make it in.
pub(crate) fn creation_items(local: &Local, has_target: bool) -> Vec<crate::screens::ctxmenu::Item> {
    use crate::screens::ctxmenu::item;
    /* i18n-ok: ctxmenu::render translates the menu label */ let mut items = vec![item("New project…", "local:new-project", &hint(local, "new-project"), false), item("New chat (no project)", "local:new-chat", &hint(local, "new-chat"), false)];
    if has_target {
        /* i18n-ok: ctxmenu::render translates the menu label */ items.insert(0, item("New thread", "local:new-thread", &hint(local, "new"), false));
    }
    items
}

/// The macOS menus: Backplane (Hide Backplane, Hide Others, Show All, Quit Backplane) File and Window.
/// Reinstall after language or binding changes so labels and shortcuts stay in sync.
pub fn install_menus(cx: &mut App) {
    if !mac() { return }
    cx.set_menus(vec![
        Menu { name: "Backplane".into(), items: vec![MenuItem::action(tr("Settings").into_owned(), OpenSettings), MenuItem::separator(),
            MenuItem::action(tr("Hide Backplane").into_owned(), HideApp), MenuItem::action(tr("Hide Others").into_owned(), HideOthers), MenuItem::action(tr("Show All").into_owned(), ShowAll),
            MenuItem::separator(), MenuItem::action(tr("Quit Backplane").into_owned(), Quit)] },
        file_menu(),
        Menu { name: tr("Window").into_owned().into(), items: vec![MenuItem::action(tr("Close Window").into_owned(), CloseWindow)] },
    ]);
}
/// The floating terminal's own keys, and every other shortcut muted in it: Ctrl+C, Ctrl+K, Esc, a backtick and the rest are the shell's.
/// Its toggle and Shift+Esc stay (they are bound everywhere). Last, so the mutes win the tie with the bindings that have no context.
fn term_bindings(all: &[KeyBinding], toggle: &str) -> Vec<KeyBinding> {
    use crate::screens::term::{Copy, Paste};
    let mut v = vec![KeyBinding::new("secondary-shift-c", Copy, Some("Terminal")), KeyBinding::new("secondary-shift-v", Paste, Some("Terminal"))];
    if mac() { v.extend([KeyBinding::new("cmd-c", Copy, Some("Terminal")), KeyBinding::new("cmd-v", Paste, Some("Terminal"))]); }
    let own: Vec<String> = [toggle, "shift-escape", "secondary-shift-c", "secondary-shift-v", "super-`"].iter().chain(if mac() { &["cmd-c", "cmd-v"][..] } else { &[][..] })
        .filter_map(|k| Keystroke::parse(k).ok()).map(|k| k.unparse()).collect();
    let mut seen = std::collections::HashSet::new();
    for key in all.iter().filter_map(|b| b.keystrokes().first().map(|k| k.unparse())) {
        if !own.contains(&key) && seen.insert(key.clone()) { v.push(KeyBinding::new(&key, NoAction, Some("Terminal"))); }
    }
    v
}
/// The drawing pad's keys, and every other shortcut muted while it is open, as the old pad took all the keys: nothing behind it moves under the person.
/// A binding without a context is as deep as the innermost context, so the mute names the length box's context too, and comes last to win the tie.
fn pad_bindings(all: &[KeyBinding], close: &str) -> Vec<KeyBinding> {
    use crate::screens::padview::{Delete, Undo};
    let mut v = vec![KeyBinding::new("secondary-z", Undo, Some("DrawPad")), KeyBinding::new("delete", Delete, Some("DrawPad")), KeyBinding::new("backspace", Delete, Some("DrawPad"))];
    let close = Keystroke::parse(close).map(|k| k.unparse()).unwrap_or_default();
    let own = ["composer::", "text_input::", "backplane::Send", "backplane::CopySelection", "keys::Pick"]; // the length box's editing keys, keys only a text field or the page has, and the picker's (bound only in its scopes)
    let shortcuts = all.iter().filter(|b| !own.iter().any(|o| b.action().name().starts_with(o)));
    for key in shortcuts.filter_map(|b| b.keystrokes().first().map(|k| k.unparse())).filter(|k| *k != close) {
        /* i18n-ok: key contexts */ v.extend(["DrawPad", "PadLength"].map(|ctx| KeyBinding::new(&key, NoAction, Some(ctx))));
    }
    v
}
pub fn bind_all(cx: &mut App, l: &Local) { cx.clear_key_bindings(); cx.bind_keys(bindings(l)); install_menus(cx); prof_only! { crate::devprof::bind(cx); } }

/// The sidebar's threads a press opens, project by project: (project id, thread ids). Not those of a machine that is off (`off`): only their names are here.
pub fn sidebar(data: &Value) -> Vec<(String, Vec<String>)> {
    data["projects"].as_array().into_iter().flatten().map(|p| (crate::string(p, "id"), p["threads"].as_array().into_iter().flatten().filter(|t| t["off"] != true).map(|t| crate::string(t, "id")).collect())).collect()
}
fn raw(id: &str) -> &str { id.rsplit_once('|').map_or(id, |(_, r)| r) }
/// The raw id of the project holding thread `sel` (active or settled), "" for none.
pub fn project_of(data: &Value, sel: &str) -> String {
    for p in data["projects"].as_array().into_iter().flatten() {
        for t in p["threads"].as_array().into_iter().flatten().chain(p["settled"].as_array().into_iter().flatten()) { if raw(&crate::string(t, "id")) == sel { return raw(&crate::string(p, "id")).to_string(); } }
    }
    String::new()
}
/// The thread next to `sel` in the sidebar's order (the first, or the last going back, when `sel` is not in it).
pub fn neighbour(data: &Value, sel: &str, forward: bool) -> Option<String> {
    let all: Vec<String> = sidebar(data).into_iter().flat_map(|x| x.1).collect();
    if all.is_empty() { return None }
    let at = all.iter().position(|t| raw(t) == sel);
    let i = match (at, forward) { (Some(i), true) => i + 1, (Some(i), false) => i.checked_sub(1)?, (None, true) => 0, (None, false) => all.len() - 1 };
    all.get(i).cloned()
}
/// The threads Ctrl+1…9 go to, in order: the open project page's, else the project holding `sel`'s, else the first project's (0.14's Side.here).
pub fn here_threads(data: &Value, sel: &str, page: Option<&str>) -> Vec<String> {
    let pid = new_target(data, sel, page);
    let rows = sidebar(data);
    rows.iter().find(|(p, _)| raw(p) == pid).or(rows.first()).map_or(vec![], |r| r.1.iter().take(9).cloned().collect())
}
/// The `n`th (1-based) of `here_threads`.
pub fn nth_thread(data: &Value, sel: &str, page: Option<&str>, n: usize) -> Option<String> { here_threads(data, sel, page).get(n.checked_sub(1)?).cloned() }
/// The projects Alt+1…9 go to, in order (raw ids).
pub fn digit_projects(data: &Value) -> Vec<String> { sidebar(data).into_iter().take(9).map(|x| raw(&x.0).to_string()).collect() }
/// The project Ctrl+N starts a thread in, and whose threads Ctrl+1…9 count: the project page on show (a thread selected shuts it), else the open thread's, else the first.
pub fn new_target(data: &Value, sel: &str, page: Option<&str>) -> String {
    if let Some(p) = page.filter(|p| sidebar(data).iter().any(|(id, _)| raw(id) == *p)) { return p.to_string() }
    let pid = project_of(data, sel); if !pid.is_empty() { return pid }
    nth_project(data, 1).unwrap_or_default()
}
pub fn nth_project(data: &Value, n: usize) -> Option<String> { digit_projects(data).get(n.checked_sub(1)?).cloned() }

/// What a held modifier shows (0.14's workspace-hints.js): the secondary key (Ctrl, Cmd on a Mac) alone shows the keys on the window's face (the thread digits,
/// the rail's letters, the palette's and the model chip's keys, the legend at the sidebar's foot); Alt alone the project digits. Any other mix shows nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Held { #[default] None, Threads, Projects }
pub fn held(m: &Modifiers, mac: bool) -> Held {
    let secondary = if mac { m.platform && !m.control } else { m.control && !m.platform };
    if secondary && !m.alt && !m.shift && !m.function { Held::Threads }
    else if m.alt && !m.control && !m.platform && !m.shift && !m.function { Held::Projects }
    else { Held::None }
}
/// A hint's keycaps: "Ctrl+Shift+[" is Ctrl, Shift and [; a Mac's "⌘⇧[" is one cap.
pub fn caps(hint: &str) -> Vec<String> {
    if hint.is_empty() { return vec![] }
    if mac() || hint.len() == 1 { return vec![hint.to_string()] }
    let (body, plus) = match hint.strip_suffix("++") { Some(b) => (b, true), None => (hint, false) };
    let mut v: Vec<String> = body.split('+').map(str::to_string).collect(); if plus { v.push("+".into()) } v
}
/// Two hints' keycaps side by side, their shared modifiers once (Ctrl Shift [ ], as the old legend).
pub fn caps_pair(a: &str, b: &str) -> Vec<String> {
    let (x, y) = (caps(a), caps(b));
    if x.len() == y.len() && x.len() > 1 && x[..x.len() - 1] == y[..y.len() - 1] { let mut v = x.clone(); v.push(y[y.len() - 1].clone()); v } else { x.into_iter().chain(y).collect() }
}
/// The legend at the sidebar's foot while the secondary key is held: (keycaps, words); the last row opens Commands, which lists every key.
pub fn legend(l: &Local) -> Vec<(Vec<String>, String)> {
    vec![(caps_pair(&hint(l, "prev"), &hint(l, "next")), trs("prev / next thread")), (caps(&hint(l, "new")), trs("new thread here")), (caps(&hint(l, "threads")), trs("jump to a thread here")),
        (caps(&hint(l, "focus")), trs("write a message")), (caps(&hint(l, "palette")), trs("all shortcuts"))]
}
fn has_tool(data: &Value, action: &str) -> bool { data["thread"]["tools"].as_array().into_iter().flatten().any(|t| t["action"] == action) }

/// The window's font, for the tooltips: a tooltip is a view of its own outside the window's root, so it inherits no font and was drawn
/// in the system's proportional one, unlike everything around it. The window says its font at each draw (`set_tip_font`).
static TIP_FONT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn set_tip_font(font: &str) { let mut f = TIP_FONT.lock().unwrap(); if *f != font { *f = font.to_string() } }
pub fn tip_font() -> String { TIP_FONT.lock().unwrap().clone() }
/// Tooltips get out of the way: none is drawn while a right-click menu is open (`set_tip_menu`, each draw), and a press hides the one of the
/// element pressed until the pointer has left it. GPUI shows a tooltip half a second after the pointer stops, also when the press came in
/// that half second, and again at the next move over the element: so a press (`tip_pressed`, the window's every mouse down) hushes the
/// tooltips, a tooltip made while hushed draws nothing, and when that one goes (GPUI drops it once the pointer is off its element) the hush ends.
/// Each press is a new hush (a number): a quiet tooltip of an earlier press, dropped after this one, does not end this one. A pointer that left
/// the pressed element before any tooltip of it was made leaves no quiet one to go: a tooltip made farther than `TIP_REACH` from the press ends
/// the hush instead (the next button's tooltip shows).
static TIP_MENU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TIP_PRESSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TIP_HUSH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TIP_AT: std::sync::Mutex<(f32, f32)> = std::sync::Mutex::new((0., 0.));
const TIP_REACH: f32 = 12.;
pub fn set_tip_menu(open: bool) { TIP_MENU.store(open, std::sync::atomic::Ordering::Relaxed) }
pub fn tip_pressed(at: Point<Pixels>) {
    *TIP_AT.lock().unwrap() = (f32::from(at.x), f32::from(at.y));
    let n = TIP_PRESSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1; TIP_HUSH.store(n, std::sync::atomic::Ordering::Relaxed)
}
/// Carried by every tooltip view: the hush it was made under (0: none), whether it may draw now.
pub(crate) struct Hush(u64);
impl Hush {
    /// For a tooltip made with the pointer at `at`.
    pub(crate) fn new(at: Point<Pixels>) -> Self {
        let h = TIP_HUSH.load(std::sync::atomic::Ordering::Relaxed);
        let (px_, py_) = *TIP_AT.lock().unwrap();
        if h != 0 && (f32::from(at.x) - px_).hypot(f32::from(at.y) - py_) > TIP_REACH { let _ = TIP_HUSH.compare_exchange(h, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed); return Hush(0) }
        Hush(h)
    }
    pub(crate) fn quiet(&self) -> bool { self.0 != 0 || TIP_MENU.load(std::sync::atomic::Ordering::Relaxed) }
}
impl Drop for Hush { fn drop(&mut self) { if self.0 != 0 { let _ = TIP_HUSH.compare_exchange(self.0, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed); } } }
/// Where a tooltip of an element at the window's right edge (the rail) goes: wholly left of `at` (the element's bounds in the window), its right
/// edge at the element's left edge, centred on it. GPUI puts a tooltip at the pointer (flipped left of it at the window's edge, over the
/// element's own label), so the view, laid out at `origin` (the pointer as the tooltip was made, plus GPUI's 1 px), draws its box from there:
/// the offsets of a strip `at.left` wide from the window's left edge, as tall as `strip`, the box at its right end and in its middle.
pub fn left_of_offsets(origin: Point<Pixels>, at: Bounds<Pixels>, strip: Pixels) -> (Pixels, Pixels) {
    (-origin.x, at.origin.y + at.size.height / 2. - strip / 2. - origin.y)
}
const TIP_STRIP: f32 = 120.;
struct Tip(SharedString, bool, Hush, Option<(Point<Pixels>, Bounds<Pixels>)>);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.2.quiet() { return div().into_any_element() }
        let c = |n: &str| theme::color(self.1, n);
        let font = TIP_FONT.lock().unwrap().clone();
        let tip = div().px_2().py_1().bg(c("panel")).border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("text")).when(!font.is_empty(), |d| d.font_family(font));
        let Some((origin, at)) = self.3 else { return tip.child(self.0.clone()).into_any_element() };
        let (x, y) = left_of_offsets(origin, at, px(TIP_STRIP));
        div().size_0().child(div().absolute().left(x).top(y).w(at.origin.x.max(px(0.))).h(px(TIP_STRIP)).flex().justify_end().items_center()
            .child(tip.flex_shrink_0().whitespace_nowrap().children(self.0.lines().map(|l| div().child(l.to_string())).collect::<Vec<_>>()))).into_any_element()
    }
}
/// A tooltip builder for `.tooltip(...)`: `text` through the catalog (English written in the code; a name or title the catalog does not know comes
/// back as it is), then its key when it has one.
pub fn tip(text: &str, key: &str, light: bool) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let t: SharedString = tip_text(&tr(text), key).into();
    move |w, cx| cx.new(|_| Tip(t.clone(), light, Hush::new(w.mouse_position()), None)).into()
}
/// `tip` for a text already in the language in force (made with `tf`), so it is not looked up a second time.
pub fn tip_raw(text: &str, key: &str, light: bool) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let t: SharedString = tip_text(text, key).into();
    move |w, cx| cx.new(|_| Tip(t.clone(), light, Hush::new(w.mouse_position()), None)).into()
}
/// `tip_raw` for an element at the window's right edge (a rail button): the tooltip wholly to its left, centred on it (`left_of_offsets`).
/// `at` holds the element's bounds as last drawn.
pub fn tip_left_of(text: &str, light: bool, at: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let t: SharedString = text.to_string().into();
    move |w, cx| { let origin = w.mouse_position() + point(px(1.), px(1.)); let b = at.get(); cx.new(|_| Tip(t.clone(), light, Hush::new(w.mouse_position()), Some((origin, b)))).into() }
}
/// A tooltip's words: the text, then its key when it has one.
/* i18n-ok: the text and its key, no words */ pub fn tip_text(text: &str, key: &str) -> String { if key.is_empty() { text.to_string() } else { format!("{text} · {key}") } }

impl Backplane {
    /// A rail button pressed, or its key: the viewer's kind (or Diff) is asked for; the kind already lit shuts the viewer.
    pub(crate) fn rail_press(&mut self, a: &str, v: &str, cx: &mut Context<Self>) {
        // a project's page on show: the viewer opens on that project (projects::page_view), not on the thread that was open before the page
        if (a == "view-kind" || a == "diff") && self.page_press(if a == "diff" { "diff" } else { v }, false, cx) { return }
        if !crate::ui::rail_enabled(&self.data["thread"]["viewer"], if a == "view-kind" { v } else { a }) { return }
        let cmd = if a == "view-kind" { self.rail_view(v, cx) } else { Command::Action(a.into(), v.into()) };
        let _ = self.tx.try_send(cmd); cx.notify();
    }
    /// The command a rail press on viewer kind `v` sends (screens::viewer::rail_command), with the rail lit at once for what it asks: the kind, or none.
    pub(crate) fn rail_view(&mut self, v: &str, cx: &mut Context<Self>) -> Command {
        if crate::viewers::kicad_pane::draws_3d(v) { self.studio_leave_editor(cx); }
        let local = crate::viewers::kicad_pane::can_embed(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), &self.data["thread"]);
        let pane_frame = local.then(|| self.kicad_for(&self.data["thread"], cx).map(|p| p.read(cx).tab())).flatten();
        let lit = crate::ui::rail_lit_id(&self.data["thread"], local, pane_frame.as_deref(), self.screens.rail_pending.as_deref());
        let cmd = if lit.as_deref() == Some(v) && !v.is_empty() { crate::screens::viewer::rail_command(&self.data["thread"]["viewer"], false, Some(v), v) } else { crate::screens::viewer::rail_command(&self.data["thread"]["viewer"], true, self.screens.rail_pending.as_deref(), v) };
        let opens = matches!(&cmd, Command::Action(_, k) if !k.is_empty());
        // only a page with a KiCad editor (Board, Schematic, 3D) moves the pane's KiCad: Files, Diff, Review, Browser... leave it be
        if opens && v != "3d" && crate::viewers::kicad_pane::rail_frame(v).is_some() { if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, cx| p.set_open(v, cx)); } }
        self.screens.rail_pending = Some(if opens { v.to_string() } else { String::new() }); self.screens.rail_at = Some(std::time::Instant::now());
        let shown = self.screens.plot.frame.as_ref().map(|f| f.key.clone()).unwrap_or_default(); self.screens.plot_click = (opens && matches!(v, "board" | "schematic" | "gerbers")).then(|| (std::time::Instant::now(), shown));
        cmd
    }
    /// A bare key does nothing while something covers the page.
    pub(crate) fn covered(&self) -> bool { self.screens.keysheet || self.screens.palette.open || self.screens.lightbox.is_some() || self.screens.picker_open || self.screens.acct.menu || crate::screens::settings::is_open(self) || self.data["tour"].is_object() || crate::screens::migrate::is_up(&self.data) }
    /// The hints on show now: what is held, but none while the window is not the one in use, something covers it, the pad is open or the keyboard is in the shell
    /// (every key is the shell's there); on a Mac Alt shows nothing from the message box, where Option+digit types a character.
    pub(crate) fn hint_mode(&self, window: &Window, cx: &App) -> Held {
        let h = held(&window.modifiers(), mac());
        if h == Held::None || !window.is_window_active() || self.covered() || self.screens.pad.is_some() || self.screens.term.focus.as_ref().map_or(false, |f| f.contains_focused(window, cx)) { return Held::None }
        if h == Held::Projects && mac() && self.input.focus_handle(cx).contains_focused(window, cx) { return Held::None }
        h
    }
    /// Returns (consume the probe, clear all local and hub highlights, close the viewer).
    fn escape_plan(open: Option<&str>, diff: bool, split: &[&str], lit: [bool; 3], kept: bool, solid_probe: bool, tiles: Option<&[(bool, bool)]>) -> (bool, bool, bool) {
        if let Some(tiles) = tiles {
            let consume = tiles.iter().any(|&(visible, lit)| visible && lit);
            return (consume, kept || tiles.iter().any(|&(_, lit)| lit), false);
        }
        let consume = !diff && match open {
            Some("board" | "schematic" | "gerbers") => lit[0],
            Some("split") => (split.contains(&"sch") && lit[1]) || (split.contains(&"pcb") && lit[2])
                || (split.contains(&"3d") && solid_probe),
            Some("3d") => solid_probe,
            _ => false,
        };
        (consume, kept || lit.contains(&true) || consume, open.is_some() && !consume)
    }
    fn clear_escape_probe<'a>(plots: impl IntoIterator<Item = &'a mut crate::screens::plotview::PlotView>) -> bool {
        let mut cleared = false;
        for plot in plots {
            cleared |= plot.picked.take().is_some();
            cleared |= plot.card.take().is_some();
            cleared |= !plot.lit.is_empty();
            plot.lit.clear();
        }
        cleared
    }
    /// Esc once nothing over the page took it (0.14's WS.esc.next, after the terminal): the plot's tapped piece goes, else the viewer shuts as its lit rail button
    /// does and the keyboard goes back to the message box; with nothing to put away the keyboard leaves the message box, so a bare key may press a rail button
    /// ("/" or Esc again brings it back), and from anywhere else it goes back to it. Never from a field, a shell or a web page, whose Esc it is. True when it acted.
    pub(crate) fn escape_rest(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // the token panel (the Context chip's) shuts first, as 0.14's did
        if self.screens.ctx_open { self.screens.ctx_open = false; return true }
        if window.context_stack().iter().any(|k| ESC_OWNERS.iter().any(|o| k.contains(o))) { return false }
        if self.screens.solidcraft_full { self.solidcraft_set_full(false, cx); return true }
        let thread = &self.data["thread"];
        let open = crate::screens::viewer::is_open(thread).then(|| thread["viewer"]["open"].as_str().unwrap_or(""));
        let split = if open == Some("split") { crate::screens::viewer::split_visible() } else { Vec::new() };
        let kept = thread["viewer"]["probe"].as_str().is_some_and(|p| !p.is_empty());
        let lit = [0, 1, 2].map(|id| { let p = &self.screens.plots[id]; p.picked.is_some() || p.card.is_some() || !p.lit.is_empty() });
        let viewer = &thread["viewer"];
        let tiled = crate::screens::viewer::is_tiled(viewer);
        let tiles: Vec<_> = viewer["tiles"].as_object().into_iter().flatten().map(|(id, _)| {
            let visible = viewer["layout"]["maximized"].as_str().is_none_or(|shown| shown == id);
            let plot_lit = self.screens.plots.tile_slot(id).is_some_and(|slot| {
                let plot = &self.screens.plots[slot];
                plot.picked.is_some() || plot.card.is_some() || !plot.lit.is_empty()
            });
            let solid_lit = self.screens.tile_solid(id).is_some_and(|page| page.read(cx).probe_tool().is_some());
            (visible, plot_lit || solid_lit)
        }).collect();
        let (consume, clear_all, close) = Self::escape_plan(open, thread["diff"].is_object(), &split, lit, kept,
            kept && !crate::screens::plotview::probed_part(self).is_empty(), tiled.then_some(tiles.as_slice()));
        if !consume {
            // A focused browser or an open management panel gets Escape before the viewer closes.
            let in_viewer = window.context_stack().iter().any(|k| k.contains("Viewer"));
            if in_viewer && crate::screens::viewer::active_kind(&self.data["thread"]["viewer"], None) == "browser" { return false }
            if crate::screens::mgmt::escape(self, cx) { return true }
        }
        if clear_all {
            Self::clear_escape_probe(self.screens.plots.mounted());
            crate::screens::plotview::keep_probe(self, None);
        }
        if consume { return true }
        if close {
            self.screens.rail_pending = Some(String::new()); self.screens.rail_at = Some(std::time::Instant::now());
            let _ = self.tx.try_send(crate::screens::viewer::close()); self.want_focus = true; return true
        }
        // (not a blur: with nothing focused the window hears no keys at all; the window's own handle has only its shortcuts)
        if self.shown_box().is_some_and(|i| i.focus_handle(cx).is_focused(window)) { window.focus(&self.screens.root_focus); return true }
        self.want_focus = true; true
    }
    /// A modifier went down or up: draw again only when what the hints show changes.
    pub(crate) fn hints_maybe(&mut self, window: &Window, cx: &mut Context<Self>) { if self.hint_mode(window, cx) != self.screens.held { cx.notify(); } }
    fn key_rail(&mut self, a: &str, v: &str, cx: &mut Context<Self>) { if !self.covered() && self.data["thread"].is_object() { self.rail_press(a, v, cx); } }
    /// Ctrl+H: the plot on show cycles its focus; on Split, the pane with the keyboard (the board when neither has it, as from the composer). The hub is told which layers that plot has.
    /// With no plot to act on the key is not spent: it goes on to whatever has the keyboard.
    fn key_layers(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.covered() || !crate::viewers::layers::cycles(&self.data["thread"]) { cx.propagate(); return }
        let split = self.data["thread"]["viewer"]["open"] == "split";
        let schematic = split && self.screens.pv(1).focus.as_ref().map_or(false, |f| f.is_focused(window));
        let present = self.screens.pv(if schematic { 1 } else if split { 2 } else { 0 }).present;
        let _ = self.tx.try_send(Command::Action("view-layer-cycle".into(), crate::viewers::layers::cycle_value(schematic, present))); cx.notify();
    }
    fn key_go(&mut self, id: Option<String>, cx: &mut Context<Self>) { if let Some(id) = id { self.select_id(id, cx); self.want_focus = true; } }
    /// The overlay up or down. Going up it asks for one more frame, so a quiet window shows the numbers of the frame that opened it instead of "measuring"; that is the only frame it ever asks for.
    fn perf_toggle(&mut self, cx: &mut Context<Self>) {
        if crate::perf::toggle() { cx.spawn(async move |this, cx| { cx.background_executor().timer(crate::perf::REFRESH).await; prof_cause!("perf.overlay"); let _ = this.update(cx, |_, cx| cx.notify()); }).detach(); }
        cx.notify();
    }
}

/// Registers every action on the root element.
pub fn attach(el: Div, picker: bool, menu: bool, cx: &mut Context<Backplane>) -> Div {
    /* i18n-ok: key contexts */ let el = el.key_context(match (picker, menu) { (_, true) => "Backplane CtxMenu", (true, _) => "Backplane Picker", _ => "Backplane" }).on_modifiers_changed(cx.listener(|this, _: &ModifiersChangedEvent, window, cx| {
        let ui=&mut this.screens.settings_ui;
        if ui.keys && ui.rec.is_some(){
            let m=window.modifiers();
            let mut parts=vec![];
            if m.platform{parts.push("super")}
            if m.control{parts.push("ctrl")}
            if m.alt{parts.push("alt")}
            if m.shift{parts.push("shift")}
            ui.binds.held=if parts.is_empty(){String::new()}else{show(&format!("{}-…",parts.join("-")),mac())};cx.notify();
        }
        this.hints_maybe(window,cx)
    }));
    macro_rules! on { ($el:expr, $a:ty, $f:expr) => { $el.on_action(cx.listener(|this, _: &$a, window, cx| { let _ = &window; ($f)(this, window, cx) })) } }
    let el = on!(el, NewThread, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.new_thread(cx));
    let el = on!(el, NewProject, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.new_project(cx));
    let el = on!(el, NewChat, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.new_chat(cx));
    let el = on!(el, OpenDiff, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.key_rail("diff", "", cx));
    let el = on!(el, OpenFiles, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.key_rail("view-kind", "files", cx));
    let el = on!(el, StopTurn, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if has_tool(&this.data, "interrupt") { let _ = this.tx.try_send(Command::Action("interrupt".into(), crate::screens::sidebox::stop_thread(&this.data, &this.selected))); cx.notify(); });
    let el = on!(el, StreamerToggle, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.streamer_toggle(cx));
    let el = on!(el, SettleThread, |this: &mut Backplane, _, cx: &mut Context<Backplane>| for a in ["settle", "unsettle"] { if has_tool(&this.data, a) { let _ = this.tx.try_send(Command::Action(a.into(), String::new())); cx.notify(); break } });
    let el = on!(el, ModelPicker, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.combo_model(w, cx));
    let el = on!(el, AccountMenu, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.combo_account(w, cx));
    macro_rules! picks { ($el:expr, $($n:literal $a:ty),*) => {{ let mut e = $el; $( e = on!(e, $a, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::accounts::press_nth(this, $n, cx)); )* e }} }
    let el = picks!(el, 1 Account1, 2 Account2, 3 Account3, 4 Account4, 5 Account5, 6 Account6, 7 Account7, 8 Account8, 9 Account9);
    use crate::screens::picker::Key;
    let el = on!(el, PickUp, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_key(Key::Up, w, cx));
    let el = on!(el, PickDown, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_key(Key::Down, w, cx));
    let el = on!(el, PickTab, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_key(Key::Tab, w, cx));
    let el = on!(el, PickBackTab, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_key(Key::BackTab, w, cx));
    let el = on!(el, PickLeft, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_side(Key::Left, w, cx));
    let el = on!(el, PickRight, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.picker_side(Key::Right, w, cx));
    let el = on!(el, PickEnter, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.picker_enter(cx));
    use crate::screens::ctxmenu::Nav;
    let el = on!(el, MenuUp, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.ctx_nav(Nav::Up, cx));
    let el = on!(el, MenuDown, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.ctx_nav(Nav::Down, cx));
    let el = on!(el, MenuHome, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.ctx_nav(Nav::Home, cx));
    let el = on!(el, MenuEnd, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.ctx_nav(Nav::End, cx));
    let el = on!(el, MenuEnter, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.ctx_enter(w, cx));
    let el = on!(el, PrevThread, |this: &mut Backplane, _, cx: &mut Context<Backplane>| { let n = neighbour(&this.data, &this.selected, false); this.key_go(n, cx) });
    let el = on!(el, NextThread, |this: &mut Backplane, _, cx: &mut Context<Backplane>| { let n = neighbour(&this.data, &this.selected, true); this.key_go(n, cx) });
    let el = on!(el, GoBack, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.covered() { this.nav_step(false, cx) });
    let el = on!(el, GoForward, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.covered() { this.nav_step(true, cx) });
    let el = on!(el, CloseWindow, |this: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| this.close_window(cx)); // Cmd+W (#1198): the red button's path
    let el = on!(el, AlwaysOn, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.voice_always_toggle(cx));
    let el = on!(el, UberChat, |this: &mut Backplane, _, cx: &mut Context<Backplane>| {
        let id = this.data["bots"].as_array().into_iter().flatten().find(|b| b["uber"].as_bool().unwrap_or(false)).map(|b| crate::string(b, "id"));
        if let Some(id) = id { this.go("bot", id, cx); }
    });
    let el = on!(el, FocusComposer, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| {
        // the Browser page types its own "/"
        if w.context_stack().iter().any(|k| k.contains("Viewer")) && crate::screens::viewer::active_kind(&this.data["thread"]["viewer"], None) == "browser" { cx.propagate(); return }
        this.want_focus = true; cx.notify();
    });
    let el = on!(el, ToggleTerminal, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| if this.screens.pad.is_none() { this.term_toggle(w, cx) });
    let el = on!(el, DismissTerminal, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.term_dismiss(w, cx));
    let el = on!(el, CycleLayers, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.key_layers(w, cx));
    let el = on!(el, StudioOpen, |this: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| this.studio_action("open", cx));
    let el = on!(el, StudioPng, |this: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| this.studio_action("png", cx));
    let el = on!(el, ToggleEditorWindow, |this: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| this.kicad_part_toggle(cx));
    let el = on!(el, ToggleViewerWindow, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.viewer_window_toggle(Some(w), cx));
    let el = on!(el, PerfOverlay, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.perf_toggle(cx));
    let el = on!(el, TimelinePageUp, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.keysheet_key("pageup", cx) && !this.covered() { this.timeline_page(-1, cx); });
    let el = on!(el, TimelinePageDown, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.keysheet_key("pagedown", cx) && !this.covered() { this.timeline_page(1, cx); });
    let el = on!(el, TimelineHome, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.keysheet_key("home", cx) && !this.covered() { this.timeline_to_top(cx); });
    let el = on!(el, TimelineEnd, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if !this.keysheet_key("end", cx) && !this.covered() { this.timeline_to_end(); cx.notify(); });
    #[cfg(feature = "dev-profile")] let el = on!(el, crate::devprof::ToggleHud, |_: &mut Backplane, _, cx: &mut Context<Backplane>| crate::devprof::toggle(cx));
    let el = on!(el, FoldProject, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.key_fold(true, cx));
    let el = on!(el, UnfoldProject, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.key_fold(false, cx));
    let el = on!(el, CommentKicad, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| this.kcomment_key(w, cx));
    // not under something that covers the page: what it would reach there cannot be seen
    let el = on!(el, FocusNext, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| if !this.covered() && this.over_focus(cx).is_none() { w.focus_next(); });
    let el = on!(el, FocusPrev, |this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>| if !this.covered() && this.over_focus(cx).is_none() { w.focus_prev(); });
    let el = on!(el, ShowKeys, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.keysheet_toggle(cx));
    let el = on!(el, OpenSettings, |this: &mut Backplane, _, cx: &mut Context<Backplane>| {
        if this.screens.palette.open { this.palette_close(cx); }
        this.open_settings(cx);
    });
    // the Settings slider's own steps (Local::set "text": a stop up or down, kept in its range; "text-reset": 100%), saved on this device
    let el = on!(el, TextBigger, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.local_press("text", "+", cx));
    let el = on!(el, TextSmaller, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.local_press("text", "-", cx));
    let el = on!(el, TextReset, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.local_press("text-reset", "", cx));
    // F2: the open thread's Rename, as its row's right-click menu sends it (the hub opens the title box in the row)
    let el = on!(el, RenameThread, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.rename_open_thread(cx));
    let el = on!(el, MgmtBom, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::mgmt::toggle(this, "bom", cx));
    let el = on!(el, MgmtChecks, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::mgmt::toggle(this, "checks", cx));
    let el = on!(el, MgmtLife, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::mgmt::toggle(this, "life", cx));
    let el = on!(el, MgmtFab, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::mgmt::toggle(this, "fab", cx));
    let el = on!(el, MgmtPlan, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::mgmt::toggle(this, "plan", cx));
    let el = on!(el, TogglePlanMode, |this: &mut Backplane, _, cx: &mut Context<Backplane>| crate::screens::planmode::cycle(this, cx));
    macro_rules! rail { ($el:expr, $($a:ty => ($k:literal, $v:literal)),*) => {{ let mut e = $el; $( e = on!(e, $a, |this: &mut Backplane, _, cx: &mut Context<Backplane>| this.key_rail($k, $v, cx)); )* e }} }
    let el = on!(el, RailSimulation, |this: &mut Backplane, _, cx: &mut Context<Backplane>| { if !this.covered() && crate::ui::rail_enabled(&this.data["thread"]["viewer"], "simulation") { this.open_simulation(cx); } });
    let el = rail!(el, RailGerbers => ("view-kind", "gerbers"), RailBoard => ("view-kind", "board"), RailSchematic => ("view-kind", "schematic"), Rail3d => ("view-kind", "3d"), RailSplit => ("view-kind", "split"),
        RailMech => ("view-kind", "mech"), RailFiles => ("view-kind", "files"), RailDiff => ("diff", ""), RailReview => ("view-kind", "review"), RailBrowser => ("view-kind", "browser"));
    macro_rules! digits { ($el:expr, $($n:literal $p:ty, $t:ty),*) => {{ let mut e = $el; $(
        e = on!(e, $p, |this: &mut Backplane, _, cx: &mut Context<Backplane>| if let Some(p) = nth_project(&this.data, $n) { this.open_project(p, cx) });
        e = on!(e, $t, |this: &mut Backplane, _, cx: &mut Context<Backplane>| { let n = nth_thread(&this.data, &this.selected, this.project_page.as_deref(), $n); this.key_go(n, cx) });
    )* e }} }
    digits!(el, 1 Project1, Thread1, 2 Project2, Thread2, 3 Project3, Thread3, 4 Project4, Thread4, 5 Project5, Thread5, 6 Project6, Thread6, 7 Project7, Thread7, 8 Project8, Thread8, 9 Project9, Thread9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// The action a keystroke does with the given contexts open (outermost first): its name, "" for none.
    /// The chords below are written as on Linux (Ctrl); on a Mac the secondary ones are Cmd. The keys the table spells `ctrl-` stay Ctrl, as do chords with Alt (a person's rebinding), unless the table defines a `secondary-` default with Alt (like `secondary-alt-shift-s`).
    fn pk(key: &str) -> String {
        let secondary = key.starts_with("ctrl-") && TABLE.iter().any(|x| x.key == key.replacen("ctrl-", "secondary-", 1));
        if !mac() || !key.starts_with("ctrl-") || (!secondary && key.contains("alt")) || key == "ctrl-enter" || TABLE.iter().any(|x| x.key == key) { key.to_string() } else { key.replacen("ctrl-", "cmd-", 1) }
    }
    fn does(l: &Local, key: &str, ctx: &[&str]) -> String { does_as_typed(l, &pk(key), ctx) }
    /// `does` for a chord exactly as written, on every platform: a person's own rebinding is stored as typed (Ctrl stays Ctrl on a Mac).
    fn does_as_typed(l: &Local, key: &str, ctx: &[&str]) -> String {
        let map = Keymap::new(bindings(l));
        let stack: Vec<KeyContext> = ["Backplane"].iter().chain(ctx.iter()).map(|c| KeyContext::parse(c).unwrap()).collect();
        let ks = [Keystroke::parse(key).unwrap()];
        let (b, _) = map.bindings_for_input(&ks, &stack);
        b.first().map(|b| b.action().name().to_string()).unwrap_or_default()
    }
    fn d(key: &str, ctx: &[&str]) -> String { does(&Local::default(), key, ctx) }
    /// A thread of a machine that is off is only a name: no click opens it, and no key does either (its id is not even the one it has when the machine is back).
    #[test] fn the_keys_pass_over_threads_of_a_machine_that_is_off() {
        let data = serde_json::json!({"projects":[{"id":"h|p1","threads":[{"id":"h|t1"},{"id":"h|desk~t2","off":true},{"id":"h|t3","off":false}]}]});
        assert_eq!(neighbour(&data, "t1", true), Some("h|t3".into())); assert_eq!(neighbour(&data, "t3", false), Some("h|t1".into()));
        assert_eq!(nth_thread(&data, "t1", None, 2), Some("h|t3".into())); assert_eq!(nth_thread(&data, "t1", None, 3), None);
    }

    #[test] fn a_browsers_own_chords_are_its_own_and_a_chord_chosen_for_them_stays_the_apps() {
        let web = [&["BrowserView Viewer"][..], &["BrowserBar Viewer"][..]];
        assert_eq!(web.map(|c| d("alt-left", c)), ["", "keys::GoBack"]); assert_eq!(web.map(|c| d("ctrl-l", c)), ["", ""]);
        let mut l = Local::default(); for (id, key) in [("back", "ctrl-alt-9"), ("focus-key", "ctrl-alt-0")] { l.shortcuts.insert(id.into(), key.into()); }
        assert_eq!(web.map(|c| does_as_typed(&l, "ctrl-alt-9", c)), ["keys::GoBack"; 2]); assert_eq!(web.map(|c| does_as_typed(&l, "ctrl-alt-0", c)), ["keys::FocusComposer"; 2]);
        // the embedded engine's page keeps its chords
        for k in ["ctrl-a", "ctrl-l", "ctrl-f", "ctrl-h", "ctrl-=", "ctrl--", "ctrl-0", "f2", "alt-left", "pagedown"] { assert_eq!(d(k, &["CefPage Viewer"]), "", "{k}"); }
    }
    #[test] fn escape_routes_by_the_page_and_split_panes_on_show() {
        let plan = |open, diff, split, lit, kept, solid| Backplane::escape_plan(open, diff, split, lit, kept, solid, None);
        // Main consumes Escape for any lit slot. The first three cases fail there:
        // focus stays in the composer, Diff stays open, or a hidden board prevents Split closing.
        assert_eq!(plan(None, false, &[], [true, false, false], false, false), (false, true, false));
        assert_eq!(plan(Some("board"), true, &[], [true, false, false], true, false), (false, true, true));
        assert_eq!(plan(Some("split"), false, &["sch"], [false, false, true], true, false), (false, true, true));
        assert_eq!(plan(Some("split"), false, &["sch"], [false, true, false], true, false), (true, true, false));
        assert_eq!(plan(Some("3d"), false, &[], [false; 3], true, true), (true, true, false));
        assert_eq!(plan(None, false, &[], [false; 3], true, false), (false, true, false));
    }
    #[test] fn global_scope_keys_work_everywhere_including_the_composer() {
        for ctx in [&[][..], &["Composer"][..], &["TextInput"][..]] {
            assert_eq!(d("ctrl-k", ctx), "backplane::OpenPaletteKey"); assert_eq!(d("ctrl-shift-p", ctx), "backplane::OpenPaletteKey");
            assert_eq!(d("ctrl-alt-p", ctx), "keys::NewProject"); assert_eq!(d("ctrl-n", ctx), "keys::NewThread"); assert_eq!(d("ctrl-b", ctx), "backplane::ToggleSidebarKey");
            assert_eq!(d("ctrl-.", ctx), "keys::StopTurn"); assert_eq!(d("ctrl-m", ctx), "keys::ModelPicker");
        }
    }
    #[test] fn composer_scope_keeps_its_own_keys_and_types_a_slash() {
        assert_eq!(d("enter", &["Composer"]), "backplane::Send"); assert_eq!(d("ctrl-enter", &["Composer"]), "backplane::Send");
        assert_eq!(d("shift-enter", &["Composer"]), "composer::Newline");
        assert_eq!(d("/", &["Composer"]), "", "a slash is typed"); assert_eq!(d("b", &["Composer"]), "");
        // no shortcut shadows an editing key of the composer
        for k in ["ctrl-a", "ctrl-c", "ctrl-x", "ctrl-v", "ctrl-z", "ctrl-y", "ctrl-shift-z", "ctrl-left", "ctrl-right", "ctrl-backspace", "ctrl-home", "ctrl-end", "home", "end", "tab", "backspace", "shift-backspace", "delete", "shift-delete"] {
            let a = d(k, &["Composer"]); assert!(a.starts_with("composer::"), "{k} must stay the composer's, got {a}");
        }
        assert_eq!(d("shift-backspace", &["Composer"]), "composer::Backspace");
        assert_eq!(d("shift-delete", &["Composer"]), "composer::Delete");
        assert_eq!(d("shift-tab", &["Composer"]), "keys::TogglePlanMode");
        assert_eq!(d("shift-tab", &["Picker", "Composer"]), "keys::PickBackTab");
        assert_eq!(d("alt-shift-p", &[]), "keys::MgmtPlan");
    }
    #[test] fn commands_opens_from_the_search_of_files_and_from_no_other_field_there() {
        let search = &["Viewer", "FilesPage", "FilesSearch", "AskInput"][..];
        for key in ["ctrl-k", "ctrl-shift-p"] {
            assert_eq!(d(key, search), "backplane::OpenPaletteKey", "{key}");
            for other in [&["Viewer", "FilesPage", "AskInput"][..], &["FilesDoc", "AskInput"][..], &["FilesDoc", "FindInput"][..], &["FilesDoc", "CodeInput"][..]] { assert_eq!(d(key, other), "", "{key} in {other:?}"); }
        }
        for key in ["ctrl-b", "ctrl-j", "ctrl-1", "alt-1", "ctrl-s", "w", "/"] { assert_eq!(d(key, search), "", "{key}"); }
        for (key, action) in [("ctrl-z", "Undo"), ("ctrl-a", "SelectAll"), ("down", "Down"), ("tab", "Tab")] { assert_eq!(d(key, search), format!("composer::{action}"), "{key}"); }
        assert_eq!(d("escape", search), "backplane::ClosePopup");
    }
    #[test] fn file_editor_keeps_typing_and_document_commands() {
        assert_eq!(d("w", &[]), "keys::RailBrowser");
        assert_eq!(d("ctrl-k", &["FilesPage", "AskInput"]), "");
        assert_eq!(d("escape", &["FilesPage", "AskInput"]), "backplane::ClosePopup");
        assert_eq!(d("escape", &["CtxMenu", "FilesDoc", "CodeInput"]), "backplane::ClosePopup");
        assert_eq!(d("ctrl-alt-shift-s", &["FilesDoc", "CodeInput"]), "keys::StreamerToggle");
        for field in ["CodeInput", "FindInput", "AskInput"] {
            let ctx = &["FilesDoc", field];
            for key in ["w", "b", "s", "3", "v", "m", "f", "d", "r", "g", "i", "/", "?", "`",
                        "ctrl-b", "ctrl-k", "ctrl-j", "ctrl-1", "alt-1", "ctrl-s", "ctrl-f", "ctrl-h", "ctrl-alt-i", "escape"] {
                assert_eq!(d(key, ctx), "", "{key} in {field}");
            }
            for (key, action) in [("ctrl-z", "Undo"), ("ctrl-shift-z", "Redo"), ("ctrl-a", "SelectAll"), ("ctrl-c", "Copy"), ("home", "Home")] {
                assert_eq!(d(key, ctx), format!("composer::{action}"), "{key} in {field}");
            }
        }
        assert_eq!(d("enter", &["FilesDoc", "CodeInput"]), "composer::Newline");
        assert_eq!(d("tab", &["FilesDoc", "CodeInput"]), "composer::Tab");
        assert_eq!(d("enter", &["FilesDoc", "FindInput"]), "composer::Go");
    }
    #[test] fn timeline_scope_bare_keys_act_only_outside_fields_and_viewers() {
        assert_eq!(d("/", &[]), "keys::FocusComposer"); assert_eq!(d("b", &[]), "keys::RailBoard"); assert_eq!(d("3", &[]), "keys::Rail3d"); assert_eq!(d("d", &[]), "keys::RailDiff");
        for (key, action) in [("g", "keys::RailGerbers"), ("i", "keys::RailSimulation")] {
            assert_eq!(d(key, &[]), action);
            assert_eq!(d(key, &["Viewer Plot"]), action);
        }
        for c in ["Composer", "TextInput", "PickInput", "AskInput", "ImpInput", "FindInput", "CodeInput", "Viewer", "BrowserBar", "FilesPage"] { for k in ["/", "b", "s", "3", "g", "i", "v", "m", "f", "d", "r", "w"] { if k == "/" && c == "Viewer" { continue } assert_eq!(d(k, &[c]), "", "{k} in {c}"); } }
        assert_eq!(d("/", &["Viewer"]), "keys::FocusComposer", "a key back to the message box from the board, schematic or 3D");
        // from a board or schematic plot the rail's letters act (a click on the board is where the keyboard is while a person looks at it); the 3D view keeps F and its digits
        assert_eq!(d("s", &["Viewer Plot"]), "keys::RailSchematic"); assert_eq!(d("3", &["Viewer Plot"]), "keys::Rail3d"); assert_eq!(d("b", &["Viewer Plot"]), "keys::RailBoard"); assert_eq!(d("f", &["Viewer Plot"]), "keys::RailFiles");
        assert_eq!(d("/", &["Viewer Plot"]), "keys::FocusComposer"); assert_eq!(d("s", &["Viewer Plot", "TextInput"]), "", "a field over the plot keeps its typing");
        assert_eq!(d("/", &["Viewer", "FilesPage"]), "", "the Files page's filter"); assert_eq!(d("/", &["Viewer", "Terminal"]), "", "the shell's");
        assert_eq!(d("ctrl-alt-shift-s", &[]), "keys::StreamerToggle");
        assert_eq!(d("ctrl-shift-s", &[]), "keys::SettleThread");
    }
    #[test] fn tab_goes_from_button_to_button_only_where_no_field_page_or_menu_has_it() {
        for c in [&[][..], &["Viewer"][..], &["Viewer Plot"][..], &["FilesPage"][..], &["Sidebar"][..], &["Copyable"][..]] { assert_eq!((d("tab", c), d("shift-tab", c)), ("keys::FocusNext".into(), "keys::FocusPrev".into()), "{c:?}"); }
        for c in ["Terminal", "CefPage Viewer", "BrowserView Viewer", "BrowserBar Viewer", "BloodEditor", "DrawPad", "Lightbox", "Setup"] { assert_eq!(d("tab", &[c]), "", "{c}"); }
        for c in ["Composer", "AskInput", "CodeInput", "ImpInput", "PickInput", "FindInput"] { assert_eq!(d("tab", &[c]), "composer::Tab", "{c}"); }
    }
    #[test] fn the_pad_has_its_keys_and_they_never_reach_the_composer() {
        assert_eq!(d("ctrl-z", &["DrawPad"]), "pad::Undo"); assert_eq!(d("delete", &["DrawPad"]), "pad::Delete"); assert_eq!(d("backspace", &["DrawPad"]), "pad::Delete");
        assert_eq!(d("ctrl-z", &["Composer"]), "composer::Undo", "the message box keeps its own undo");
        assert_eq!(d("ctrl-z", &["DrawPad", "PadLength"]), "composer::Undo", "in the length box it undoes the typing");
        assert_eq!(d("delete", &["DrawPad", "PadLength"]), "composer::Delete"); assert_eq!(d("shift-delete", &["DrawPad", "PadLength"]), "composer::Delete");
        assert_eq!(d("shift-backspace", &["DrawPad", "PadLength"]), "composer::Backspace"); assert_eq!(d("enter", &["DrawPad", "PadLength"]), "composer::Go");
        assert_eq!(d("escape", &["DrawPad"]), "backplane::ClosePopup"); assert_eq!(d("escape", &["DrawPad", "PadLength"]), "backplane::ClosePopup");
    }
    #[test] fn comment_field_keeps_typing_and_editing_in_both_viewer_windows() {
        for ctx in [&["KComment", "AskInput"][..], &["ViewerWindow", "KComment", "AskInput"][..]] {
            for key in ["b", "w", "3", "/", ";"] { assert_eq!(d(key, ctx), "", "{key} in {ctx:?}"); }
            for (key, action) in [("left", "composer::Left"), ("right", "composer::Right"), ("backspace", "composer::Backspace"),
                ("ctrl-v", "composer::Paste"), ("enter", "composer::Go"), ("escape", "backplane::ClosePopup")] {
                assert_eq!(d(key, ctx), action, "{key} in {ctx:?}");
            }
        }
    }
    #[test] fn the_terminal_copies_and_pastes_with_shift_and_keeps_ctrl_c_for_the_shell() {
        assert_eq!(d("ctrl-shift-c", &["Terminal"]), "term::Copy"); assert_eq!(d("ctrl-shift-v", &["Terminal"]), "term::Paste");
        assert_eq!(d("ctrl-shift-c", &[]), "", "outside it the chord is not the terminal's"); assert_eq!(d("ctrl-shift-v", &["Composer"]), "");
        if mac() { assert_eq!(d("cmd-c", &["Terminal"]), "term::Copy"); assert_eq!(d("cmd-v", &["Terminal"]), "term::Paste"); }
    }
    #[test] fn every_other_shortcut_is_the_shells_inside_the_terminal() {
        for k in ["ctrl-c", "ctrl-k", "ctrl-n", "ctrl-b", "ctrl-d", "ctrl-p", "ctrl-.", "ctrl-m", "ctrl-h", "ctrl-shift-p", "ctrl-shift-f", "ctrl-shift-s", "ctrl-shift-u", "ctrl-shift-[", "alt-1", "ctrl-1", "ctrl-z", "ctrl-a", "enter", "tab", "backspace", "shift-backspace", "delete", "shift-delete", "/", "b", "s", "3", "w", "`"] {
            if mac() && k == "ctrl-c" { continue } // Cmd+C copies in the terminal on a Mac (the secondary chord is its own)
            assert_eq!(d(k, &["Terminal"]), "", "{k} must reach the shell");
        }
    }
    #[test] fn registry_clears_and_rebinds_without_intercepting_typing() {
        let mut local=Local::default();
        local.shortcuts.insert("new".into(),String::new());
        assert_eq!(does(&local,"secondary-n",&[]),"");
        assert_eq!(hint(&local,"new"),"");
        local.shortcuts.insert("new".into(),"ctrl-alt-g".into());
        assert_eq!(does(&local,"ctrl-alt-g",&[]),"keys::NewThread");
        assert_eq!(does(&local,"ctrl-alt-g",&["FilesDoc"]),"");
    }
    /// What `key` does on a Mac's keymap (this device's bindings, with the Mac's Cmd+Q added last when the tests run elsewhere, as `bindings` adds it there).
    fn on_mac(key: &str, ctx: &[&str]) -> String {
        let mut all = bindings(&Local::default()); if !mac() { all.extend(window_bindings(true)); }
        let map = Keymap::new(all);
        let stack: Vec<KeyContext> = ["Backplane"].iter().chain(ctx.iter()).map(|c| KeyContext::parse(c).unwrap()).collect();
        map.bindings_for_input(&[Keystroke::parse(key).unwrap()], &stack).0.first().map(|b| b.action().name().to_string()).unwrap_or_default()
    }
    #[test] fn cmd_w_closes_and_cmd_h_hides_on_a_mac_from_every_keyboard_owner() {
        for ctx in [&[][..], &["Composer"][..], &["TextInput"][..], &["AskInput"][..], &["FindInput"][..], &["Viewer"][..], &["Viewer Plot"][..], &["Viewer", "FilesPage"][..], &["Viewer", "BrowserBar"][..],
            &["Viewer", "CefPage"][..], &["Terminal"][..], &["Viewer", "Terminal"][..], &["DrawPad"][..], &["DrawPad", "PadLength"][..], &["AccountMenu"][..], &["Picker", "Composer"][..]] {
            assert_eq!(on_mac("cmd-w", ctx), "keys::CloseWindow", "{ctx:?}"); assert_eq!(on_mac("cmd-h", ctx), "keys::HideApp", "{ctx:?}"); assert_eq!(on_mac("alt-cmd-h", ctx), "keys::HideOthers", "{ctx:?}");
        }
        assert_eq!(on_mac("ctrl-h", &["Viewer"]), "keys::CycleLayers", "Ctrl+H stays the layers' on a Mac");
        if !mac() { for ctx in [&[][..], &["Composer"][..], &["Viewer"][..], &["Terminal"][..]] { assert_eq!(d("ctrl-w", ctx), "", "{ctx:?}: Ctrl+W unbound off a Mac"); assert_eq!(d("super-h", ctx), ""); assert_eq!(d("super-w", ctx), ""); } }
        for (id, key) in [("close-window", "secondary-w"), ("hide", "secondary-h")] { assert_eq!(find(id).map(|x| (x.key, x.kind)), Some((key, Fixed))); }
        assert_eq!(hint(&Local::default(), "hide"), if mac() { "⌘H" } else { "Ctrl+H" });
        for k in ["gpui.hide.backplane =", "gpui.hide.others =", "gpui.show.all =", "gpui.close.window =", "gpui.window ="] { assert_eq!(crate::i18n::JA_MSG.lines().filter(|l| l.starts_with(k)).count(), 1, "{k} in the catalog"); }
    }
    #[test] fn cmd_or_ctrl_comma_opens_settings_everywhere() {
        for ctx in [&[][..], &["Composer"][..], &["TextInput"][..], &["FilesDoc", "CodeInput"][..], &["Viewer"][..], &["Terminal"][..], &["DrawPad"][..], &["DrawPad", "PadLength"][..]] {
            assert_eq!(d("ctrl-,", ctx), "keys::OpenSettings", "secondary-, in {ctx:?}");
            assert_eq!(does_as_typed(&Local::default(), "ctrl-,", ctx), "keys::OpenSettings", "ctrl-, in {ctx:?}");
            assert_eq!(does_as_typed(&Local::default(), if mac() { "cmd-," } else { "super-," }, ctx), "keys::OpenSettings", "cmd/super-, in {ctx:?}");
        }
        assert_eq!(hint(&Local::default(), "settings"), if mac() { "⌘," } else { "Ctrl+," });
    }
    /// Somebody gave Ctrl+, to the privacy switch before Settings had it: the update must not take it away (it hides private data).
    #[test] fn a_chosen_comma_chord_stays_with_its_action_after_settings_got_it() {
        let comma = if mac() { "cmd-," } else { "ctrl-," };
        for id in ["streamer", "new"] {
            let mut l = Local::default(); let before = does_as_typed(&l, &pk(find(id).unwrap().key), &[]);
            l.shortcuts.insert(id.into(), comma.into());
            assert!(!before.is_empty()); assert_eq!(does_as_typed(&l, comma, &[]), before, "{id}");
            // Settings keeps the other modifier, and a key chosen for it
            assert_eq!(does_as_typed(&l, if mac() { "ctrl-," } else { "super-," }, &[]), "keys::OpenSettings", "{id}");
            l.shortcuts.insert("settings".into(), "ctrl-alt-9".into());
            assert_eq!(does_as_typed(&l, comma, &[]), before, "{id}"); assert_eq!(does_as_typed(&l, "ctrl-alt-9", &[]), "keys::OpenSettings", "{id}");
        }
    }
    #[test] fn focused_blood_canvas_owns_editor_shortcuts() {
        for key in ["escape", "ctrl-k", "home", "pageup", "pagedown", "b", "g", "m", "ctrl-s", "ctrl-z", "ctrl-d", "f2", "f8"] {
            assert_eq!(d(key, &["Viewer", "BloodEditor"]), "", "{key}");
        }
        assert_eq!(d("ctrl-;", &["Viewer", "BloodEditor"]), "keys::CommentKicad", "the comment window's own chord, which the editor has no use for");
        assert_eq!(d("secondary-alt-o", &["Viewer", "BloodEditor"]), "keys::ToggleEditorWindow", "pressed from inside the editor it moves");
    }
    #[test] fn viewer_scope_keeps_its_keys_but_the_chords_work() {
        assert_eq!(d("ctrl-d", &["Viewer"]), "keys::OpenDiff"); assert_eq!(d("ctrl-p", &["Viewer"]), "keys::OpenFiles"); assert_eq!(d("m", &["Viewer"]), "");
    }
    /// A shortcut takes the keys typed for it: a chord with Ctrl, Alt or Cmd, or a function key; not a key the app keeps, not another entry's.
    #[test] fn a_typed_chord_becomes_the_shortcut_unless_the_app_keeps_it_or_another_entry_has_it() {
        let l = Local::default(); let k = |s: &str| Keystroke::parse(s).unwrap();
        assert_eq!(take(&l, "models", &k("ctrl-shift-y")), Take::Set("ctrl-shift-y".into())); assert_eq!(take(&l, "models", &k("f7")), Take::Set("f7".into()));
        assert_eq!(take(&l, "models", &k("alt-j")), Take::Set("alt-j".into())); assert_eq!(take(&l, "models", &k("ctrl-m")), Take::Set("ctrl-m".into()), "its own key again");
        for bare in ["y", "shift-y", "enter", "tab", "shift-tab", "space"] { assert_eq!(take(&l, "models", &k(bare)), Take::Refuse("Needs Ctrl, Alt or Cmd.".into()), "{bare}"); }
        assert_eq!(take(&l, "models", &k("escape")), Take::Cancel); assert_eq!(take(&l, "models", &k("shift")), Take::Wait);
        let used = |key: &str, what: &str| Take::Refuse(format!("{} is already used by {what}.", show(key, mac())));
        assert_eq!(take(&l, "models", &k("secondary-k")), used("secondary-k", "Commands: jump to a thread or run a command"), "the palette's");
        assert_eq!(take(&l, "models", &k("alt-3")), used("alt-3", "Go to project 1…9"), "a fixed group's keys, spelt out");
        assert_eq!(take(&l, "models", &k("f1")), used("f1", "Keyboard shortcuts: this list. ? outside a text box, F1 anywhere"));
        assert_eq!(take(&l, "models", &k("secondary-}")), used("secondary-}", "Next thread"), "a symbol chord as the keyboard reports it");
        let mut moved = Local::default(); assert!(moved.set("shortcut", "palette\u{1f}ctrl-alt-k"));
        assert_eq!(take(&moved, "models", &k("secondary-k")), Take::Set(norm("secondary-k").unwrap()), "an entry's keys as they are now");
        assert_eq!(take(&moved, "models", &k("ctrl-alt-k")), used("ctrl-alt-k", "Commands: jump to a thread or run a command"));
        // stored, bound, and reset to its default
        let mut l = Local::default(); assert!(l.set("shortcut", "models\u{1f}ctrl-shift-y")); assert_eq!(does_as_typed(&l, "ctrl-shift-y", &[]), "keys::ModelPicker"); assert_eq!(does(&l, "ctrl-m", &[]), "");
        assert!(!l.set("shortcut", "models\u{1f}y"), "a key the app keeps is never stored"); assert!(l.set("shortcut-reset", "models")); assert_eq!(l.key("models"), "ctrl-m"); assert_eq!(does(&l, "ctrl-m", &[]), "keys::ModelPicker");
    }
    #[test] fn every_rebindable_default_is_a_valid_keystroke_and_the_first_choice() {
        for x in TABLE { if x.kind != Fixed { assert!(Keystroke::parse(x.key).is_ok(), "{}", x.id); assert_eq!(choices(x.id)[0], x.key); for k in choices(x.id) { assert!(Keystroke::parse(&k).is_ok(), "{k}"); } } }
        let mut seen = std::collections::HashMap::new();
        for x in TABLE.iter().filter(|x| x.kind != Fixed) { assert!(seen.insert(x.key, x.id).is_none(), "{} clashes", x.key); }
    }
}

#[cfg(test)]
mod windows_ime_keys {
    /// #1244: these keys must reach the IME (gpui's Windows window passes them to `TranslateMessage` and `DefWindowProc`
    /// and never turns them into an app keystroke), whatever the host the test runs on.
    #[test]
    fn japanese_ime_keys_are_left_to_the_ime() {
        for vk in [0x19u16, 0x1C, 0x1D, 0xE5, 0xF0, 0xF1, 0xF2, 0xF3, 0xF4] {
            assert!(gpui::is_windows_ime_vkey(vk), "{vk:#x}");
        }
        for vk in [0x0Du16, 0x1B, 0x1B, 0x20, 0x41] {
            assert!(!gpui::is_windows_ime_vkey(vk), "{vk:#x}");
        }
    }
}

impl Backplane {
    /// The open thread's Rename (F2, a double click on its name in the header), as its row's right-click menu sends it.
    pub(crate) fn rename_open_thread(&mut self, cx: &mut Context<Self>) {
        let id = self.data["thread"]["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
        if !id.is_empty() && self.project_page.is_none() { let _ = self.tx.try_send(Command::Action("row-rename".into(), id)); cx.notify(); }
    }
}
