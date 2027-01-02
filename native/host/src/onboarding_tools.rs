//! Compact first-run inventory from the same probes and installers as Settings.
use super::{btn, draft, freecad_row, git_row, install_progress, link, s, solidcraft_row, Facts, KICAD_STOCK};
use crate::files::kicad::install;
use serde_json::{json, Value};

fn read(info: &Value, key: &str) -> Value {
    serde_json::from_str(s(info, key)).unwrap_or_default()
}

fn item(id: &str, name: &str, desc: &str, state: &str, note: &str, buttons: Vec<Value>) -> Value {
    json!({"id":id,"name":name,"desc":desc,"state":state,"note":note,
        "version":"","path":"","progress":null,"buttons":buttons})
}

fn found(mut tool: Value, version: &str, exe: &str) -> Value {
    tool["version"] = json!(version);
    tool["path"] = json!(exe);
    tool["state"] = json!("ready");
    tool["note"] = json!("Installed");
    tool["buttons"] = json!([]);
    tool
}

fn kicad(f: &Facts, scan: &Value, session: &Value, blood: bool) -> Value {
    let mut tool = if blood {
        item(
            "kicad-blood",
            "Backplane-eCAD",
            "Experimental editor",
            "missing",
            "Experimental",
            vec![],
        )
    } else {
        item(
            "kicad",
            "KiCad",
            "Schematics and PCB layout",
            "missing",
            "Not installed",
            vec![],
        )
    };
    let progress = read(f.info, "kicad.install");
    let own = install::is_blood_version(s(&progress, "version")) == blood;
    if own && progress["state"] == "running" {
        let (note, bar) = install_progress(&progress, "", s(&progress, "note"));
        tool["progress"] = json!(bar);
        tool["state"] = json!("installing");
        tool["note"] = json!(note);
        if progress["cancellable"] != false {
            tool["buttons"] = if blood {
                json!([btn("Cancel", "ob-kicad-cancel", "", false)])
            } else {
                json!([
                    btn("Cancel", "ob-kicad-cancel", "", false),
                    btn("Use a KiCad I already have", "ob-kicad-locate", "", false)
                ])
            };
        }
        return tool;
    }
    let check = &f.checks["kicad"];
    let status = s(f.info, "kicad.status");
    let active = matches!(status, "ok" | "stock" | "old");
    for (ok, version, exe) in [
        (active, s(f.info, "kicad.version"), s(f.info, "kicad.cli")),
        (f.runs("kicad"), s(check, "version"), s(check, "path")),
    ] {
        let kind = install::is_blood_version(version)
            || matches!(
                exe.rsplit(['/', '\\']).next(),
                Some("blood-kicad-cli" | "blood-kicad-cli.exe")
            );
        if ok && kind == blood {
            let mut out = found(tool, version, exe);
            let is_backplane = (active && status == "ok" && exe == s(f.info, "kicad.cli"))
                || version.contains("-bp.");
            if !blood && is_backplane {
                out["note"] = json!(install::KICAD_FORMAT_NOTE);
            } else if !blood && status == "stock" {
                out["note"] = json!("Using your stock KiCad — viewing, checks, and export work. Backplane's patched KiCad (10.99.0-bp.*) is optional for live agent editing.");
                if progress["state"] != "running" {
                    if let Some(pkg) = install::regular_package() {
                        out["buttons"] = json!([btn("Install Backplane KiCad", "ob-kicad-install", pkg.version, false)]);
                    }
                }
            } else if !blood && status == "old" {
                out["note"] = json!("Older Backplane KiCad build — viewing and export work, but live IPC editing needs 10.99.0-bp.4 or newer.");
                if progress["state"] != "running" {
                    if let Some(pkg) = install::regular_package() {
                        out["buttons"] = json!([btn("Update Backplane KiCad", "ob-kicad-install", pkg.version, false)]);
                    }
                }
            }
            return out;
        }
    }
    if blood {
        let b = &scan["blood"];
        if !s(b, "version").is_empty() {
            return found(tool, s(b, "version"), "");
        }
        if !s(b, "path").is_empty() {
            return found(tool, "", s(b, "path"));
        }
    } else if !s(scan, "regular").is_empty() {
        let mut out = found(tool, s(scan, "regular"), "");
        out["note"] = json!(install::KICAD_FORMAT_NOTE);
        return out;
    } else if !f.checked {
        tool["state"] = json!("checking");
        tool["note"] = json!("Checking…");
        return tool;
    }
    let pkg = if blood {
        install::blood_package().filter(|_| install::OFFER_BLOOD)
    } else {
        install::regular_package()
    };
    let failed = own && progress["state"] == "failed";
    if failed {
        tool["state"] = json!("failed");
        tool["note"] = progress["note"].clone();
    }
    let label = if failed { "Retry" } else { "Install" };
    tool["buttons"] = if progress["state"] == "running" {
        tool["note"] = json!("Waiting for the other KiCad download");
        json!([])
    } else if let Some(pkg) = pkg {
        if blood && draft(session, "@ob.blood") == "ask" {
            tool["note"] = json!(format!(
                "Install the experimental editor ({} MB)? {}",
                pkg.size >> 20,
                install::BLOOD_LOSSES
            ));
            json!([
                btn("Install", "ob-blood-install", pkg.version, true),
                btn("Cancel", "ob-blood-cancel", "", false)
            ])
        } else if blood {
            json!([btn(label, "ob-blood-ask", "", false)])
        } else {
            if !failed {
                tool["note"] = json!(format!("Not installed. {}", install::KICAD_FORMAT_NOTE));
            }
            json!([
                btn(label, "ob-kicad-install", pkg.version, true),
                btn("Use a KiCad I already have", "ob-kicad-locate", "", false)
            ])
        }
    } else if blood {
        json!([link("Download", "https://github.com/BackplaneWorks/Backplane-eCAD/releases")])
    } else {
        json!([
            link("Download", KICAD_STOCK),
            btn("Use a KiCad I already have", "ob-kicad-locate", "", false)
        ])
    };
    tool
}

fn tscircuit(f: &Facts, scan: &Value) -> Value {
    let rt = &scan["tscircuit"];
    let inst = &f.installs["tscircuit"];
    let mut tool = item(
        "tscircuit",
        "tscircuit",
        "Circuit design in TypeScript",
        "missing",
        "Not installed",
        vec![],
    );
    if !s(rt, "path").is_empty() {
        return found(tool, s(rt, "version"), s(rt, "path"));
    }
    if inst["state"] == "running" {
        tool["state"] = json!("installing");
        let note = s(f.info, "tscircuit.install");
        tool["note"] = json!(if note.is_empty() {
            "Checking installation…"
        } else {
            note
        });
    } else if rt.is_null() {
        tool["state"] = json!("checking");
        tool["note"] = json!("Checking…");
    } else if rt["installable"] == true {
        let failed = inst["state"] == "failed";
        if failed {
            tool["state"] = json!("failed");
            tool["note"] = inst["note"].clone();
        }
        tool["buttons"] = json!([btn(
            if failed { "Retry" } else { "Install" },
            "ob-install",
            "tscircuit",
            true
        )]);
    } else {
        tool["buttons"] = json!([link("Download", "https://www.npmjs.com/package/tscircuit")]);
    }
    tool
}

fn mechanical(f: &Facts, solid: bool) -> Value {
    let (id, desc, rt, inst, row) = if solid {
        (
            "solidcraft",
            "Parametric 3D modeling",
            read(f.info, "solidcraft.runtime"),
            read(f.info, "solidcraft.install"),
            solidcraft_row(f.info),
        )
    } else {
        (
            "freecad",
            "Mechanical parts and assemblies",
            f.checks["freecad"].clone(),
            f.installs["freecad"].clone(),
            freecad_row(f).0,
        )
    };
    let mut tool = item(id, s(&row, "label"), desc, "missing", "Not installed", vec![]);
    tool["buttons"] = row["buttons"].clone();
    tool["progress"] = row["progress"].clone();
    let gui = s(&rt, "gui");
    let cli = s(&rt, "cli");
    if inst["state"] == "running" {
        tool["state"] = json!("installing");
        tool["note"] = row["note"].clone();
    } else if solid && !gui.is_empty() {
        return found(tool, s(&rt, "version"), gui);
    } else if !solid && f.runs(id) {
        return found(tool, s(&rt, "version"), s(&rt, "path"));
    } else if inst["state"] == "failed" || row["tone"] == "warn" {
        tool["state"] = json!("failed");
        tool["note"] = row["note"].clone();
    } else if (solid && rt.is_null()) || (!solid && (!f.checked || rt["checking"] == true)) {
        tool["state"] = json!("checking");
        tool["note"] = json!("Checking…");
    } else if solid && !cli.is_empty() {
        tool["state"] = json!("ready");
        tool["path"] = json!(cli);
        tool["version"] = json!(s(&rt, "version"));
        tool["note"] = json!("Command line installed");
    } else if !solid && tool["buttons"] == json!([]) {
        tool["buttons"] = json!([link("Download", "https://www.freecad.org/downloads.php")]);
    } else if solid && tool["buttons"] == json!([]) {
        tool["buttons"] = json!([link("Download", "https://github.com/tangency-labs/solidcraft/releases")]);
    }
    if tool["buttons"][0]["action"] == "ob-solidcraft-install" && inst["state"] != "failed" {
        tool["buttons"][0]["label"] = json!("Install");
    }
    tool
}

/// Git, only where it is missing, too old or silent. Every thread needs it, so it stands before the tools one can do without.
fn git(f: &Facts) -> Option<Value> {
    let row = git_row(f)?;
    let state = match s(&f.installs["git"], "state") { "running" => "installing", "failed" => "failed", _ => "missing" };
    let mut tool = item("git", "Git", "", state, s(&row, "note"), vec![]);
    tool["buttons"] = row["buttons"].clone();
    tool["progress"] = row["progress"].clone();
    Some(tool)
}

pub(super) fn groups(f: &Facts, session: &Value) -> Value {
    let scan = read(f.info, "onboard.hardware");
    let electronics: Vec<Value> = git(f).into_iter().chain([kicad(f,&scan,session,false),tscircuit(f,&scan),kicad(f,&scan,session,true)]).collect();
    json!([
        {"id":"electronics","title":"Electronics","items":electronics},
        {"id":"mechanical","title":"Mechanical CAD","items":[mechanical(f,true),mechanical(f,false)]}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;

    fn inventory(scan: Value, checks: Value, progress: Value, solid: Value, confirm: bool) -> Value {
        let mut st = State::new();
        st.settings.insert("onboard.checks".into(), checks.to_string());
        let info = json!({"os":"linux","arch":"x64","onboard.hardware":scan.to_string(),
            "solidcraft.runtime":solid.to_string(),"kicad.install":progress.to_string()});
        groups(
            &Facts::of(&st, &info),
            &json!({"drafts":{"@ob.blood":if confirm {"ask"} else {""}}}),
        )
    }

    #[test]
    fn both_engines_are_independent_and_the_mechanical_editor_comes_first() {
        let scan = json!({"regular":"10.99.0-bp.17.4","tscircuit":{"path":"/bin/tsci"}});
        let checks = json!({"kicad":{"runs":true,"path":"/bin/blood-kicad-cli","version":"10.99.0-bp.18.1"},
            "freecad":{"runs":true,"version":"1.1"}});
        let tools = inventory(scan, checks, json!({}), json!({"gui":"/bin/solidcraft"}), false);
        let items: Vec<_> = tools
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["items"].as_array().unwrap())
            .collect();
        let ids: Vec<_> = items.iter().map(|t| s(t, "id")).collect();
        assert_eq!(ids, ["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"]);
        assert_eq!(items[0]["version"], "10.99.0-bp.17.4");
        assert_eq!(items[2]["version"], "10.99.0-bp.18.1");
        assert!(items.iter().all(|t| t["state"] == "ready" && t["buttons"] == json!([])));
    }

    #[test]
    fn git_is_the_first_tool_where_it_is_missing_and_nowhere_when_it_runs() {
        let at = |checks: Value, installs: Value| {
            let mut st = State::new();
            st.settings.insert("onboard.checks".into(), checks.to_string());
            let info = json!({"os":"linux","arch":"x64","onboard.installs":installs.to_string()});
            groups(&Facts::of(&st, &info), &json!({}))[0]["items"].clone()
        };
        let t = &at(json!({"git":false}), json!({}))[0];
        assert_eq!((&t["id"], &t["state"]), (&json!("git"), &json!("missing")));
        assert!(s(t, "note").contains("agents do not start in a project"), "{t}");
        assert_eq!(t["buttons"][0], btn("Install", "ob-install", "git", true));
        assert_eq!(t["buttons"].as_array().unwrap().last().unwrap()["action"], "copy", "{t}");
        let t = &at(json!({"git":false}), json!({"git":{"state":"running","note":"Starting.","progress":0.5}}))[0];
        assert_eq!((&t["state"], &t["progress"]), (&json!("installing"), &json!(0.5)));
        let t = &at(json!({"git":false}), json!({"git":{"state":"failed","note":"Request dismissed"}}))[0];
        assert_eq!((&t["state"], &t["buttons"][0]), (&json!("failed"), &btn("Try again", "ob-install", "git", true)));
        assert!(s(t, "note").contains("Request dismissed"), "{t}");
        assert_eq!(at(json!({"git":true,"gitVersion":"2.51.0"}), json!({}))[0]["id"], "kicad");
    }

    #[test]
    fn missing_tools_have_actions_and_blood_requires_explicit_confirmation() {
        let render = |confirm| {
            inventory(
                json!({"tscircuit":{"installable":true}}),
                json!({}),
                json!({}),
                json!({"offer":{"available":true}}),
                confirm,
            )
        };
        let tools = render(false);
        for group in tools.as_array().unwrap() {
            for tool in group["items"].as_array().unwrap() {
                assert_eq!(tool["state"], "missing");
                assert!(!s(&tool["buttons"][0], "action").is_empty(), "{tool}");
            }
        }
        let items = &tools[0]["items"];
        assert_eq!(items[1]["buttons"][0]["value"], "tscircuit");
        if let Some(pkg) = install::blood_package().filter(|_| install::OFFER_BLOOD) {
            assert_eq!(items[2]["buttons"][0]["action"], "ob-blood-ask");
            let confirmed = render(true);
            assert_eq!(confirmed[0]["items"][2]["buttons"][0]["value"], pkg.version);
        }
    }

    #[test]
    fn failed_tsci_install_can_retry_without_blocking_other_tools() {
        let info = json!({
            "onboard.hardware":json!({"tscircuit":{"installable":true}}).to_string(),
            "onboard.installs":json!({"tscircuit":{"state":"failed","note":"Download interrupted"}}).to_string()
        });
        let tools = groups(&Facts::of(&State::new(), &info), &json!({}));
        let tsci = &tools[0]["items"][1];
        assert_eq!(tsci["state"], "failed");
        assert_eq!(tsci["note"], "Download interrupted");
        assert_eq!(tsci["buttons"][0], btn("Retry", "ob-install", "tscircuit", true));
    }

    #[test]
    fn blood_download_progress_and_failure_stay_on_the_blood_row() {
        for (stage, state) in [("running", "installing"), ("failed", "failed")] {
            let tools = inventory(
                json!({}),
                json!({}),
                json!({"state":stage,"version":"10.99.0-bp.18.1",
                "note":"test","phase":"download","done":10,"total":20}),
                json!({}),
                false,
            );
            assert_eq!(tools[0]["items"][0]["state"], "missing");
            assert_eq!(tools[0]["items"][2]["state"], state);
            if stage == "running" {
                assert_eq!(tools[0]["items"][2]["progress"], 0.5);
                assert_eq!(tools[0]["items"][2]["buttons"][0], btn("Cancel", "ob-kicad-cancel", "", false));
            }
        }
    }

    #[test]
    fn kicad_row_surfaces_format_note_for_backplane_kicad_but_not_stock() {
        let mut st = State::new();
        st.settings.insert("onboard.checks".into(), json!({"kicad": {}}).to_string());
        let ok_info = json!({"os": "linux", "arch": "x64", "kicad.status": "ok", "kicad.version": "10.99.0-bp.17.4", "kicad.cli": "/h/kicad/bin/kicad-cli"});
        let ok_tools = groups(&Facts::of(&st, &ok_info), &json!({}));
        assert_eq!(ok_tools[0]["items"][0]["note"], install::KICAD_FORMAT_NOTE);

        let stock_info = json!({"os": "windows", "arch": "x64", "kicad.status": "stock", "kicad.version": "10.0.9", "kicad.cli": "C:\\Program Files\\KiCad\\10.0\\bin\\kicad-cli.exe"});
        let stock_tools = groups(&Facts::of(&st, &stock_info), &json!({}));
        let stock_note = s(&stock_tools[0]["items"][0], "note");
        assert!(!stock_note.contains(install::KICAD_FORMAT_NOTE), "{stock_note}");
        assert!(stock_note.contains("stock KiCad"), "{stock_note}");

        // Fallback probe finding stock KiCad before kicad.status is populated must not get the 10.99 note
        let mut st_probe = State::new();
        st_probe.settings.insert("onboard.checks".into(), json!({"kicad": {"runs": true, "version": "10.0.9", "path": "/usr/bin/kicad-cli"}}).to_string());
        let probe_tools = groups(&Facts::of(&st_probe, &json!({"os": "linux", "arch": "x64"})), &json!({}));
        assert_eq!(probe_tools[0]["items"][0]["note"], "Installed");

        let miss_tools = inventory(json!({}), json!({}), json!({}), json!({}), false);
        if install::regular_package().is_some() {
            assert!(s(&miss_tools[0]["items"][0], "note").contains(install::KICAD_FORMAT_NOTE));
        }
    }

    #[test]
    fn running_regular_kicad_download_exposes_cancel_and_use_existing_and_stock_copy_is_clear() {
        let running = inventory(
            json!({}),
            json!({}),
            json!({"state":"running","version":"10.99.0-bp.17.3","note":"Downloading","phase":"download","done":100,"total":200}),
            json!({}),
            false,
        );
        let kicad_run = &running[0]["items"][0];
        assert_eq!(kicad_run["state"], "installing");
        assert_eq!(kicad_run["buttons"][0], btn("Cancel", "ob-kicad-cancel", "", false));
        assert_eq!(kicad_run["buttons"][1], btn("Use a KiCad I already have", "ob-kicad-locate", "", false));

        // Stock KiCad 10.0.9 is shown as ready with clear non-alarming copy and an optional install button.
        let mut st = State::new();
        st.settings.insert("onboard.checks".into(), json!({"kicad":{"runs":true,"path":r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe","version":"10.0.9"}}).to_string());
        let info = json!({
            "os":"windows", "arch":"x64",
            "kicad.status":"stock", "kicad.version":"10.0.9", "kicad.cli":r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe",
            "onboard.hardware":json!({}).to_string(),
        });
        let tools = groups(&Facts::of(&st, &info), &json!({}));
        let kicad_stock = &tools[0]["items"][0];
        assert_eq!(kicad_stock["state"], "ready");
        assert_eq!(kicad_stock["version"], "10.0.9");
        assert_eq!(kicad_stock["path"], r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe");
        let note = s(kicad_stock, "note");
        assert!(note.contains("stock KiCad") && note.contains("10.99.0-bp.*") && !note.to_lowercase().contains("too old"), "{note}");
        if let Some(pkg) = install::regular_package() {
            assert_eq!(kicad_stock["buttons"][0], btn("Install Backplane KiCad", "ob-kicad-install", pkg.version, false));
        }

        // Cancelled download returns cleanly to missing (not failed) with Install + Use existing.
        let cancelled = inventory(
            json!({}),
            json!({}),
            json!({"state":"cancelled","version":"10.99.0-bp.17.3","note":"Download cancelled"}),
            json!({}),
            false,
        );
        assert_eq!(cancelled[0]["items"][0]["state"], "missing");
        assert_eq!(cancelled[0]["items"][0]["buttons"][1], btn("Use a KiCad I already have", "ob-kicad-locate", "", false));
    }
}
