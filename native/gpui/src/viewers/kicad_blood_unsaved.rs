//! Everything unsaved in the built-in KiCad editor, and saving it. The panes know what their tabs show. A sheet that an agent changed and
//! nobody opened is in the engine alone, so the engine is asked too: the requests an agent's client sends, within this process.
use gpui::{App, Entity};
use kicad_blood_gpui::{
    editors::pane::KicadBloodPane,
    engine::{
        Document,
        agents::{self, Answer},
        unsaved_files,
    },
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LIST: Duration = Duration::from_secs(3);
const SAVE: Duration = Duration::from_secs(20);

/// An open editor: its project file, and its pane.
pub(super) type Open = (PathBuf, Entity<KicadBloodPane>);

/// Files with changes. An engine that does not answer counts as unsaved, by the project's name.
pub(super) fn unsaved(open: &[Open], cx: &mut App) -> Vec<PathBuf> {
    if open.is_empty() {
        return vec![];
    }
    let mut all: Vec<PathBuf> = open.iter().flat_map(|(_, p)| p.update(cx, |p, cx| p.unsaved(cx))).collect();
    let (changed, listed) = open_files();
    all.extend(changed);
    all.extend(listed.map_or_else(|_| open.iter().map(|(p, _)| p.clone()).collect(), changes));
    let mut seen = HashSet::new();
    all.retain(|f| seen.insert(real(f)));
    all.sort();
    all
}

/// The first file that could not be saved is the error; the others are still tried. Ask `unsaved` again afterwards.
pub(super) fn save_all(open: &[Open], cx: &mut App) -> Result<(), String> {
    let mut said: Vec<String> = open.iter().filter_map(|(_, p)| p.update(cx, |p, cx| p.save_all(cx)).err()).collect();
    // A file that another program wrote waits for the person's answer in the editor's bar. Its save is refused, or, when the edits
    // here were undone, would do nothing.
    let (waits, rest): (Vec<_>, Vec<_>) = open_files().0.into_iter().partition(|f| Document::join(f).is_ok_and(|d| d.written_elsewhere()));
    if !waits.is_empty() {
        said.retain(|why| !waits.iter().any(|f| why.contains(&*f.to_string_lossy())));
        said.insert(0, answer_first(&waits));
    }
    said.extend(rest.iter().filter_map(|f| Document::open_shared(f).and_then(|mut d| d.save()).err()));
    match documents().map(changes) {
        Ok(left) => {
            for schematic in open.iter().flat_map(|(p, _)| schematics(&left, p)) {
                said.extend(ask("kiapi.common.commands.SaveDocument", &field(1, &schematic), SAVE).err());
            }
        }
        Err(e) => said.push(e),
    }
    said.into_iter().next().map_or(Ok(()), Err)
}

fn answer_first(waits: &[PathBuf]) -> String {
    let names: Vec<_> = waits.iter().map(|f| f.file_name().unwrap_or_default().to_string_lossy()).collect();
    crate::i18n::tf("gpui.close.ondisk", &[("files", names.join(", ").into())])
}

/// Whether an agent's change in this project's folder is in the engine only.
pub(super) fn kept_by_engine(project: &Path) -> bool {
    documents().map(changes).map_or(true, |all| all.iter().any(|f| under(f, project)))
}

fn under(file: &Path, project: &Path) -> bool {
    let real = || Some(file.canonicalize().ok()?.starts_with(project.parent()?.canonicalize().ok()?));
    folder_in(file, project).is_some() || real() == Some(true)
}
fn sheet_of(file: &Path, project: &Path) -> bool {
    file.extension().is_some_and(|e| e == "kicad_sch") && under(file, project)
}

/// The files that the panes have open and that are changed, and the engine's list. `unsaved_files` also names a file that the engine is busy
/// with at that moment. So while it names one that the list calls unchanged, it is asked again, five times at most, 20 ms apart. The list
/// alone does not decide: it knows nothing of a file that another program wrote and the person kept their own version of.
fn open_files() -> (Vec<PathBuf>, Result<Listed, String>) {
    let (mut files, mut list) = (unsaved_files(), documents());
    for _ in 0..5 {
        if !list.as_ref().is_ok_and(|l| disagree(&files, l)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        let still: HashSet<PathBuf> = unsaved_files().iter().map(|f| real(f)).collect();
        files.retain(|f| still.contains(&real(f)));
        list = documents();
    }
    (files, list)
}
fn disagree(files: &[PathBuf], list: &Listed) -> bool {
    list.iter().any(|(f, changed)| !changed && files.iter().any(|g| real(g) == real(f)))
}
fn real(f: &Path) -> PathBuf {
    f.canonicalize().unwrap_or_else(|_| f.to_owned())
}

/// Each file that the engine has open, and whether it is changed, whoever changed it.
type Listed = Vec<(PathBuf, bool)>;
fn changes(list: Listed) -> Vec<PathBuf> {
    list.into_iter().filter(|(_, changed)| *changed).map(|(f, _)| f).collect()
}
fn documents() -> Result<Listed, String> {
    let reply = ask("kiapi.backplane.v2.ListDocuments", &field(1, b"{}"), LIST)?;
    listed(&reply).ok_or_else(|| crate::i18n::trs("The KiCad editor does not answer."))
}
fn listed(body: &[u8]) -> Option<Listed> {
    let v: serde_json::Value = serde_json::from_slice(part(body, 1)?).ok()?;
    v["documents"].as_array()?.iter().map(|d| Some((d["doc_id"].as_str()?.into(), d["modified"] != false))).collect()
}

/// A `DocumentSpecifier` of this project's schematic, all its sheets, when one of them is `left` unsaved. The engine compares the folder
/// letter by letter, and on Windows it writes `/` where we have `\`. So the folder is taken from the name the engine gave the sheet. Were
/// sheets open under two names of the folder, there would be a request for each.
fn schematics(left: &[PathBuf], project: &Path) -> Vec<Vec<u8>> {
    let mut folders: Vec<&Path> = left.iter().filter(|f| sheet_of(f, project)).filter_map(|f| folder_in(f, project).or(project.parent())).collect();
    folders.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    folders.dedup_by(|a, b| a.as_os_str() == b.as_os_str()); // a `Path` takes `\` and `/` for the same
    folders.into_iter().map(|folder| whole_schematic(project, folder)).collect()
}
/// The project's folder, as it is written in this file's name.
fn folder_in<'a>(file: &'a Path, project: &Path) -> Option<&'a Path> {
    let folder = project.parent()?;
    let real = folder.canonicalize().ok();
    file.ancestors().skip(1).find(|d| *d == folder || real.is_some() && d.canonicalize().ok() == real)
}
fn whole_schematic(project: &Path, folder: &Path) -> Vec<u8> {
    let project = [field(1, project.file_stem().unwrap_or_default().to_string_lossy().as_bytes()), field(2, folder.to_string_lossy().as_bytes())].concat();
    [vec![1 << 3, 1], field(5, &project)].concat() // type = DOCTYPE_SCHEMATIC, project
}

/// One request to the engine, and the body of its answer. The engine may be busy with an agent, so it is asked on a thread of its own and
/// not waited for longer than `limit`.
fn ask(kind: &'static str, body: &[u8], limit: Duration) -> Result<Vec<u8>, String> {
    let any = [field(1, format!("type.googleapis.com/{kind}").as_bytes()), field(2, body)].concat();
    let request = [field(1, &field(2, b"backplane-close")), field(2, &any)].concat();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let came = Instant::now();
        let reply = loop {
            let seen = agents::bell();
            match agents::answer(&request, came.elapsed()) {
                Ok(Answer::Reply(bytes)) => break Ok(bytes),
                Ok(Answer::Later(wait)) if came.elapsed() < limit => agents::wait(seen, wait.min(limit)),
                Ok(Answer::Later(_)) => return,
                Err(e) => break Err(e),
            }
        };
        let _ = tx.send(reply);
    });
    let reply = rx.recv_timeout(limit).map_err(|_| crate::i18n::trs("The KiCad editor does not answer."))??;
    answer(&reply)
}
/// ApiResponse: status = 2 (code = 1, error_message = 2), message = 3 (Any: value = 2). A save that is made can say what the
/// file's format does not hold: words beside AS_OK (1) are no failure.
fn answer(reply: &[u8]) -> Result<Vec<u8>, String> {
    let status = part(reply, 2).unwrap_or_default();
    match part(status, 2).filter(|w| !w.is_empty() && !status.starts_with(&[8, 1])) {
        Some(why) => Err(String::from_utf8_lossy(why).into_owned()),
        None => Ok(part(reply, 3).and_then(|any| part(any, 2)).unwrap_or_default().to_vec()),
    }
}

fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
/// A length-delimited protobuf field.
fn field(number: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    varint(number << 3 | 2, &mut out);
    varint(data.len() as u64, &mut out);
    out.extend_from_slice(data);
    out
}
/// The last length-delimited field with this number.
fn part(mut b: &[u8], number: u64) -> Option<&[u8]> {
    fn int(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (&c, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(c & 127) << shift;
            if c < 128 {
                return Some(n);
            }
        }
        None
    }
    let mut found = None;
    while !b.is_empty() {
        let key = int(&mut b)?;
        let len = match key & 7 {
            0 => {
                int(&mut b)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(int(&mut b)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let (data, rest) = b.split_at_checked(len)?;
        b = rest;
        if key == number << 3 | 2 {
            found = Some(data);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_beside_ok_are_no_failure() {
        let reply = |code: u8, why: &str| {
            let mut status = vec![8, code];
            status.extend(field(2, why.as_bytes()));
            let mut all = field(2, &status);
            all.extend(field(3, &field(2, b"body")));
            all
        };
        assert_eq!(answer(&reply(1, "The file does not have 'Do not place' for R1.")), Ok(b"body".to_vec()));
        assert_eq!(answer(&reply(1, "")), Ok(b"body".to_vec()));
        assert_eq!(answer(&reply(7, "the board is busy")), Err("the board is busy".into()));
    }
    #[test]
    fn a_changed_sheet_is_found_in_the_engines_list() {
        let list = |s: &str| listed(&field(1, s.as_bytes()));
        assert_eq!(
            list(r#"{"documents":[{"doc_id":"/p/a.kicad_sch","modified":false},{"doc_id":"/p/b.kicad_sch","modified":true},{"doc_id":"/p/c.kicad_sch"}]}"#),
            Some(vec![("/p/a.kicad_sch".into(), false), ("/p/b.kicad_sch".into(), true), ("/p/c.kicad_sch".into(), true)]),
            "one of which it is not said counts as changed"
        );
        assert_eq!(list(r#"{"documents":[]}"#), Some(vec![]));
        assert_eq!(list(r#"{"documents":[{"modified":true}]}"#), None, "a changed file without a name is no answer");
        assert_eq!(list("{}"), None);
        let open = |n: &[&str]| n.iter().map(PathBuf::from).collect::<Vec<_>>();
        let all = list(r#"{"documents":[{"doc_id":"/p/a.kicad_sch","modified":false},{"doc_id":"/p/b.kicad_sch","modified":true}]}"#).unwrap();
        assert!(disagree(&open(&["/p/b.kicad_sch", "/p/a.kicad_sch"]), &all));
        assert!(!disagree(&open(&["/p/b.kicad_sch", "/p/new.kicad_sch"]), &all), "the list does not have it");
        assert_eq!(changes(all), open(&["/p/b.kicad_sch"]));
        assert_eq!(listed(b""), None);
    }
    fn folders(left: &[PathBuf], project: &Path) -> Vec<String> {
        let of = |spec: Vec<u8>| {
            assert_eq!(spec[..2], [8, 1]);
            let named = part(&spec, 5).unwrap();
            assert_eq!(part(named, 1), Some(&b"video"[..]));
            String::from_utf8(part(named, 2).unwrap().to_vec()).unwrap()
        };
        schematics(left, project).into_iter().map(of).collect()
    }
    #[test]
    fn a_save_names_the_project() {
        let project = Path::new("/p/video/video.kicad_pro");
        assert_eq!(folders(&["/p/video/sub/x.kicad_sch".into(), "/p/video/y.kicad_sch".into()], project), ["/p/video"], "once");
        assert!(folders(&["/p/video2/x.kicad_sch".into(), "/p/video/video.kicad_pcb".into()], project).is_empty());
    }
    /// 18.0 did not save a sheet on Windows whose folder was named with `\`.
    #[test]
    fn a_save_writes_the_folder_as_the_engine_does() {
        let at = crate::tmp::dir("unsaved");
        let real = at.join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        let project = real.canonicalize().unwrap().join("video.kicad_pro");
        let slashes = |p: &Path| p.to_str().unwrap().replace('\\', "/");
        #[cfg(unix)]
        let other = {
            std::os::unix::fs::symlink(&real, at.join("link")).unwrap();
            at.join("link").to_str().unwrap().to_owned()
        };
        #[cfg(windows)]
        let other = slashes(&real).to_lowercase();
        let left = [format!("{other}/sub/x.kicad_sch").into(), format!("{other}/y.kicad_sch").into()];
        assert_eq!(folders(&left, &project), [other.clone()]);
        let real = if cfg!(windows) { slashes(&real) } else { real.to_str().unwrap().to_owned() };
        let mut both = folders(&[left[0].clone(), format!("{real}/z.kicad_sch").into()], &project);
        both.sort();
        let mut want = [other, real];
        want.sort();
        assert_eq!(both, want, "two names of the folder are two requests");
    }
    /// BACKPLANE_KICAD_BLOOD=<package> cargo test the_engine_saves -- --ignored
    #[test]
    #[ignore = "needs the KiCad editor's package"]
    fn the_engine_saves_a_sheet_that_nobody_opened() {
        unsafe { kicad_blood_sys::load() }.unwrap();
        let at = crate::tmp::dir("engine-saves");
        let head = |id: u32| format!(r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-00000000000{id}") (paper "A4") (lib_symbols)"#);
        let sheet = r#"(sheet (at 50 50) (size 20 20) (uuid "00000000-0000-4000-8000-000000000003") (property "Sheetname" "x" (at 50 50 0)) (property "Sheetfile" "sub/x.kicad_sch" (at 50 70 0)))"#;
        for (name, linked) in [("plain", false), ("linked", true)] {
            let mut folder = at.join(name);
            std::fs::create_dir_all(folder.join("sub")).unwrap();
            let project = folder.canonicalize().unwrap().join("video.kicad_pro");
            std::fs::write(&project, "{}").unwrap();
            std::fs::write(folder.join("video.kicad_sch"), format!("{}\n{sheet}\n)\n", head(1))).unwrap();
            std::fs::write(folder.join("sub/x.kicad_sch"), format!("{}\n)\n", head(2))).unwrap();
            if linked {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&folder, at.join(format!("{name}-link"))).unwrap();
                    folder = at.join(format!("{name}-link"));
                }
                #[cfg(windows)]
                {
                    folder = folder.to_str().unwrap().to_lowercase().into();
                }
            }
            let file = folder.join("sub").join("x.kicad_sch");
            // the pane shows the schematic, and an agent reads the other sheet
            let _root = Document::open_shared(&folder.join("video.kicad_sch")).unwrap();
            // other tests have files in this engine too
            let listed = |end: &str| {
                let list = ask("kiapi.backplane.v2.ListDocuments", &field(1, b"{}"), LIST).unwrap();
                let list: serde_json::Value = serde_json::from_slice(part(&list, 1).unwrap()).unwrap();
                let ours = |d: &&serde_json::Value| d["doc_id"].as_str().is_some_and(|f| f.ends_with(end) && under(Path::new(f), &project));
                list["documents"].as_array().unwrap().iter().find(ours).cloned().unwrap_or_else(|| panic!("{name}: no {end} in {list}"))
            };
            let root = PathBuf::from(listed("video.kicad_sch")["doc_id"].as_str().unwrap());
            let sheet = [whole_schematic(&project, folder_in(&root, &project).unwrap()), field(3, &field(1, &field(1, b"00000000-0000-4000-8000-000000000003")))].concat();
            ask("kiapi.common.commands.SaveDocumentToString", &field(1, &sheet), SAVE).unwrap();
            let doc = listed("x.kicad_sch");
            let text = r#"(text "UNOPENED" (exclude_from_sim no) (at 50.8 50.8 0) (effects (font (size 1.27 1.27))) (uuid "00000000-0000-4000-8000-000000000004"))"#;
            let edit = serde_json::json!({"doc_id": doc["doc_id"], "base_seq": doc["seq"], "edits": [{"id": "00000000-0000-4000-8000-000000000004", "sexpr": text}]});
            ask("kiapi.backplane.v2.AtomicCommit", &field(1, edit.to_string().as_bytes()), SAVE).unwrap();
            let changed = || changes(documents().unwrap()).into_iter().filter(|f| under(f, &project)).collect::<Vec<_>>();
            let left = changed();
            assert_eq!(left.len(), 1, "{name}: {left:?}");
            assert!(!std::fs::read_to_string(&file).unwrap().contains("UNOPENED"));
            if cfg!(windows) {
                let ours = project.parent().unwrap().to_str().unwrap().trim_start_matches(r"\\?\");
                let said = ask("kiapi.common.commands.SaveDocument", &field(1, &whole_schematic(&project, Path::new(ours))), SAVE);
                assert!(said.is_err_and(|e| e.contains("no handler")), "{name}: the folder as we write it is not known");
            }
            let asked = schematics(&left, &project);
            assert_eq!(asked.len(), 1, "{name}");
            for schematic in asked {
                ask("kiapi.common.commands.SaveDocument", &field(1, &schematic), SAVE).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            assert!(changed().is_empty(), "{name}");
            assert!(std::fs::read_to_string(&file).unwrap().contains("UNOPENED"), "{name}");
        }
    }
}
