//! The merge gate's size matrix: the whole client, laid out and painted with its real fonts and Taffy into windows that draw nowhere
//! (`gpui::enable_headless_windows`), at the usual monitors' and tiled windows' sizes and at text sizes other than 100%. No display, GPU or
//! hub: each screen shows a picture a hub made (test/e2e/layout/pictures.json, written by `matrix.py --pictures`). Every frame's painted text
//! and boxes go to the size matrix's own judge (test/e2e/layout/check.py): text over text, text cut at an edge or past the window, a
//! message's bubble with empty room under its last line.
//!
//! The runs are child processes of this test program, each with a home of its own: the client reads its settings from the environment, and
//! the text size and the audit are one for a process.
//!
//! `BP_SIZE_MATRIX_KEEP=DIR` keeps the frames there.
#[cfg(test)]
pub(crate) use tests::{child, child_in};
#[cfg(test)]
mod tests {
    use crate::{Backplane, art, hub, screens::settings};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{Value, json};
    use std::{io::Write, path::Path, process::{Command, Stdio}, time::Instant};

    /// The judge's folder, spelled this way so scripts/hub-outside-files.py sees it: a change to a rule runs this test in the merge gate.
    fn layout() -> std::path::PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/e2e/layout") }
    /// Windows filling the usual monitors, then halves and thirds of them side by side.
    const SIZES: &[(f32, f32)] = &[
        (1280., 720.), (1366., 768.), (1440., 900.), (1920., 1080.), (2560., 1440.), (3840., 2160.),
        (640., 720.), (720., 900.), (960., 1080.), (1280., 1440.),
    ];
    /// Every size at three text sizes; a laptop's screen and half a desktop's at the ones between.
    const TEXT: &[u32] = &[80, 125, 160];
    const BETWEEN: &[u32] = &[90, 100, 110, 140, 150];
    const BETWEEN_AT: &[(f32, f32)] = &[(1366., 768.), (960., 1080.)];
    const SHARDS: usize = 8;

    fn runs() -> impl Iterator<Item = ((f32, f32), u32)> {
        SIZES.iter().flat_map(|s| TEXT.iter().chain(BETWEEN.iter().filter(|_| BETWEEN_AT.contains(s))).map(|t| (*s, *t)))
    }

    fn pictures() -> Value {
        serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/e2e/layout/pictures.json"))).unwrap()
    }
    /// The picture `name` drew: the shared one ("") with its own thread or Settings page.
    fn picture(all: &Value, name: &str) -> Value {
        let mut p = all[""].clone();
        for (k, v) in all[name].as_object().unwrap_or_else(|| panic!("no picture of {name}")) { p[k] = v.clone(); }
        p
    }

    struct Rig<'a> { at: String, window: WindowHandle<Backplane>, out: &'a mut dyn Write }
    impl Rig<'_> {
        fn draw(&mut self, cx: &mut App, set: impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>)) {
            self.window.update(cx, |a, w, cx| set(a, w, cx)).unwrap();
            AnyWindowHandle::from(self.window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap();
        }
        /// Put a screen up and keep the frame it settles on (what a frame measures is laid out in the next).
        fn frame(&mut self, cx: &mut App, name: &str, set: impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>)) {
            self.draw(cx, set);
            AnyWindowHandle::from(self.window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap();
            let frame: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
            assert!(frame["recs"].as_array().is_some_and(|r| r.len() > 20), "{name} at {} drew nothing", self.at);
            writeln!(self.out, "{}", json!({"at": self.at, "name": name, "frame": frame})).unwrap();
        }
    }
    fn show(a: &mut Backplane, p: Value, cx: &mut Context<Backplane>) {
        a.receive(hub::Event::Picture(json!({"shown": p}), Default::default()), cx);
    }

    /// The design panels' tabs under a design (the hub sends them beside the picture, as infos) and a page of Checks.
    fn panels(a: &mut Backplane) {
        let m = &mut a.screens.mgmt;
        (m.project, m.digest) = ("/home/user/rows/proj/ecc83.kicad_pro".into(), "d".into());
        let tabs: Vec<Value> = [("bom", "BOM"), ("checks", "Checks"), ("lifecycle", "Lifecycle"), ("plan", "Plan"), ("fab", "Fab")].map(|(id, label)| json!({"id": id, "label": label})).into();
        m.info("mgmt.state.d", &json!({"open": "", "side": "right", "size": 420, "panels": tabs}).to_string());
        let row = |id: &str, names: &str| json!({"id": id, "severity": "warning", "title": "Footprint doesn't match symbol's footprint filters", "names": names});
        let ran = |n: u64| json!({"state": "fresh", "counts": {"error": 0, "warning": n}, "note": "Library checks are not in the background runs"});
        m.info("mgmt.checks.d", &json!({"project": m.project, "badge": {"n": 12, "tone": "warn"}, "total": 12, "drc": ran(12), "erc": ran(0), "groups": [
            {"source": "drc", "rule": "footprint_symbol_mismatch", "excluded": false, "n": 10, "rows": [row("a", "C1"), row("b", "C2"), row("c", "P5")]},
            {"source": "drc", "rule": "silk_edge_clearance", "excluded": false, "n": 2, "rows": [row("d", "P1")]}]}).to_string());
        m.info("mgmt.bom.d", &json!({"project": m.project, "source": "file", "parts": 11, "boards": 5, "lines": [
            {"id": "l1", "refs": ["C1", "C2"], "qty": 2, "value": "10uF", "footprint": "Capacitor_SMD:C_0603_1608Metric", "mpn": "CL10A106KP8NNNC", "fab": "C19702", "dnp": false, "stock": {"status": "in", "stock": 50000, "price": 0.012, "class": "basic", "need": 10}},
            {"id": "l2", "refs": ["R1"], "qty": 1, "value": "10k", "footprint": "Resistor_SMD:R_0603_1608Metric", "mpn": "", "fab": "", "dnp": false, "stock": null}
        ]}).to_string());
    }

    /// Keyboard's rows (the hub answers `keybinds.list` with them): long chords, one changed, one fixed, one with no key.
    fn keys(a: &mut Backplane, cx: &mut Context<Backplane>) {
        let row = |id: &str, scope: &str, key: &str, title: &str, modified: bool, fixed: bool| json!({"id": id, "scope": scope, "key": key, "title": title,
            "detail": "Shows or hides the list of projects and threads beside the conversation.", "keywords": "", "category": "", "modified": modified, "fixed": fixed});
        let rows = [row("side", "Global", "ctrl-alt-shift-backspace", "Show or hide the sidebar", true, false), row("send", "Chat", "enter", "Send the message", false, true),
            row("none", "Viewer", "", "Fit the board to the pane", false, false)];
        settings::keybinds::receive(a, json!({"ok": true, "result": {"rows": rows, "overrides": {}, "status": ""}}), cx);
    }

    /// The hub's Settings menu (the pages the nav lists), which it shows before the page asked for.
    fn menu(all: &Value) -> Value {
        let mut p = picture(all, "replies");
        let rows: Vec<Value> = all[""]["settingsPages"].as_array().unwrap().iter()
            .map(|g| json!({"label": g["title"], "note": "", "buttons": [{"action": "settings-page", "label": "Open", "value": g["id"], "on": false}]})).collect();
        assert!(rows.len() > 5, "the recorded picture lists the Settings pages");
        p["settings"] = json!({ "rows": rows });
        p
    }

    fn screens(rig: &mut Rig, cx: &mut App, all: &Value) {
        for name in ["replies", "streaming"] {
            rig.frame(cx, name, |a, _, cx| show(a, picture(all, name), cx));
        }
        rig.frame(cx, "media-actions", |a, _, cx| {
            let mut p = picture(all, "replies");
            p["thread"]["entries"] = json!([
                {"kind":"user","text":"Preview","id":"media-user","attachments":[
                    {"path":"/uploads/key-demo.mp4","label":"demo.mp4","image":false}]},
                {"kind":"assistant","text":"Files","id":"media-reply","files":[
                    {"path":"/project/voice.wav","name":"voice.wav","open":"download"},
                    {"path":"/project/report.zip","name":"report.zip","open":"download"}]}
            ]);
            show(a, p, cx);
        });
        rig.frame(cx, "home", |a, _, cx| show(a, picture(all, "home"), cx));
        rig.frame(cx, "sidebar-fold", |a, _, cx| { a.sidebar_open = false; cx.notify(); });
        rig.frame(cx, "picker", |a, w, cx| { a.sidebar_open = true; assert!(a.picker_show(w, cx)); });
        rig.frame(cx, "palette", |a, _, cx| { a.picker_close(cx); a.palette_open(cx); });
        rig.window.update(cx, |a, _, cx| { a.palette_close(cx); panels(a); }).unwrap();
        for name in all.as_object().unwrap().keys().filter(|n| n.starts_with("viewer-")) {
            rig.frame(cx, name, |a, _, cx| show(a, picture(all, name), cx));
        }
        rig.frame(cx, "viewer-review-bom", |a, _, cx| {
            let mut p = picture(all, "viewer-review");
            if let Some(tabs) = p["thread"]["viewer"]["review"]["tabs"].as_array_mut() {
                for tab in tabs {
                    tab["on"] = json!(tab["page"] == "bom");
                }
            }
            show(a, p, cx);
        });
        // the menu first, drawn: the nav is taken from it
        rig.draw(cx, |a, _, cx| { a.open_settings(cx); show(a, menu(all), cx); });
        for (name, page) in [("settings-open", "general"), ("settings-notifications", "notifications"), ("settings-accounts", "accounts"), ("settings-agents", "agents"),
            ("settings-voice", "voice"), ("settings-machines", "machines"), ("settings-about", "about"), ("settings-keyboard", "@keys")] {
            rig.frame(cx, name, |a, _, cx| {
                settings::open_nav(a, page, cx);
                // its folds open, so what they hold is judged too
                a.screens.settings_ui.adv.insert(page.into());
                if page == "@keys" { keys(a, cx) } else { show(a, picture(all, name), cx) }
            });
        }
    }

    #[test]
    #[ignore = "one shard of every_screen_fits_at_every_monitor_and_text_size, which runs it"]
    fn shard() {
        let shard: usize = std::env::var("BP_SIZE_SHARD").expect("run by every_screen_fits_at_every_monitor_and_text_size").parse().unwrap();
        let out = std::env::var_os("BP_SIZE_OUT").unwrap();
        gpui::enable_headless_windows();
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            gpui::audit::enable();
            let all = pictures();
            let mut out = std::io::BufWriter::new(std::fs::File::create(&out).unwrap());
            for (_, ((w, h), pct)) in runs().enumerate().filter(|(i, _)| i % SHARDS == shard) {
                let bounds = Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)));
                let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| cx.new(|cx| {
                    let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                        launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                    let mut a = Backplane::new(window, cx, config, Instant::now());
                    (a.pair, a.usable, a.local.text_pct) = (None, true, pct);
                    a
                })).unwrap();
                screens(&mut Rig { at: format!("{w}x{h} at {pct}%"), window, out: &mut out }, cx, &all);
                window.update(cx, |_, w, _| w.remove_window()).unwrap();
            }
            out.flush().unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    /// This test program again, running the one ignored test `test` in a home of its own, in the Classic interface: a home with no settings
    /// opens in Studio (`Local::first_studio`), and these tests look for Classic's own parts.
    pub(crate) fn child(test: &str, home: &Path) -> Command { child_in(test, home, false) }
    /// The same in Studio or Classic. Studio without its splash: that covers the window until it is pressed away, as it should.
    pub(crate) fn child_in(test: &str, home: &Path, studio: bool) -> Command {
        std::fs::create_dir_all(home).unwrap();
        let settings = home.join("gpui-local-settings.json");
        if !settings.exists() { std::fs::write(&settings, json!({"shell_said": true, "editor_shell": studio, "splash": false}).to_string()).unwrap(); }
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", test, "--nocapture"]).env_clear();
        for k in ["PATH", "LD_LIBRARY_PATH"] { if let Some(v) = std::env::var_os(k) { c.env(k, v); } }
        c.envs(["HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "BACKPLANE_HOME"].map(|k| (k, home)))
            .env("BACKPLANE_GPUI_ASSETS", Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")).env("BACKPLANE_NO_UPDATE", "1").env("BACKPLANE_GPUI_LOCAL", &settings).env("BP_TEST_STUDIO", if studio { "1" } else { "" })
            .env("LC_ALL", "en_US.UTF-8")   // the words the tests look for, on a machine that speaks another language
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    #[test]
    fn every_screen_fits_at_every_monitor_and_text_size() { every_screen_fits(false) }
    #[test]
    fn every_screen_fits_in_studio() { every_screen_fits(true) }
    fn every_screen_fits(studio: bool) {
        let tmp = crate::tmp::dir(if studio { "size-matrix-studio" } else { "size-matrix" });
        let kids: Vec<_> = (0..SHARDS).map(|i| child_in("screens::size_matrix::tests::shard", &tmp.join(format!("home-{i}")), studio)
            .env("BP_SIZE_SHARD", i.to_string()).env("BP_SIZE_OUT", tmp.join(format!("{i}.jsonl"))).spawn().unwrap()).collect();
        let mut frames = Vec::new();
        for (i, k) in kids.into_iter().enumerate() {
            let o = k.wait_with_output().unwrap();
            let said = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("GPUI_")).collect::<Vec<_>>().join("\n");
            assert!(o.status.success(), "shard {i}: {}\n{said}", o.status);
            frames.extend(std::fs::read(tmp.join(format!("{i}.jsonl"))).unwrap());
        }
        let all = tmp.join("frames.jsonl");
        std::fs::write(&all, &frames).unwrap();
        if let Some(d) = std::env::var_os("BP_SIZE_MATRIX_KEEP") { std::fs::write(Path::new(&d).join(if studio { "frames-studio.jsonl" } else { "frames.jsonl" }), &frames).unwrap(); }
        let o = Command::new("python3").arg("-I").arg(layout().join("check.py")).arg(if studio { "--judge-studio" } else { "--judge" }).arg(&all).output().expect("python3");
        assert!(o.status.success(), "layout findings (docs/e2e/SIZES.md):\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}
