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
    let mut all: Vec<PathBuf> = open.iter().flat_map(|(_, p)| p.update(cx, |p, cx| p.unsaved(cx))).chain(unsaved_files()).collect();
    all.extend(modified().unwrap_or_else(|_| open.iter().map(|(p, _)| p.clone()).collect()));
    let mut seen = HashSet::new();
    all.retain(|f| seen.insert(f.canonicalize().unwrap_or_else(|_| f.clone())));
    all.sort();
    all
}

/// The first file that could not be saved is the error; the others are still tried. Ask `unsaved` again afterwards.
pub(super) fn save_all(open: &[Open], cx: &mut App) -> Result<(), String> {
    let mut said: Vec<String> = open.iter().filter_map(|(_, p)| p.update(cx, |p, cx| p.save_all(cx)).err()).collect();
    said.extend(unsaved_files().iter().filter_map(|f| Document::open_shared(f).and_then(|mut d| d.save()).err()));
    match modified() {
        Ok(left) => {
            for (project, _) in open.iter().filter(|(p, _)| left.iter().any(|f| sheet_of(f, p))) {
                said.extend(ask("kiapi.common.commands.SaveDocument", &field(1, &whole_schematic(project)), SAVE).err());
            }
        }
        Err(e) => said.push(e),
    }
    said.into_iter().next().map_or(Ok(()), Err)
}

/// Whether an agent's change in this project's folder is in the engine only.
pub(super) fn kept_by_engine(project: &Path) -> bool {
    modified().map_or(true, |all| all.iter().any(|f| under(f, project)))
}

fn under(file: &Path, project: &Path) -> bool {
    let Some(folder) = project.parent() else { return false };
    file.starts_with(folder) || file.canonicalize().ok().zip(folder.canonicalize().ok()).is_some_and(|(f, d)| f.starts_with(d))
}
fn sheet_of(file: &Path, project: &Path) -> bool {
    file.extension().is_some_and(|e| e == "kicad_sch") && under(file, project)
}

/// What the engine has open and changed, whoever changed it.
fn modified() -> Result<Vec<PathBuf>, String> {
    let reply = ask("kiapi.backplane.v2.ListDocuments", &field(1, b"{}"), LIST)?;
    listed(&reply).ok_or_else(|| crate::i18n::trs("The KiCad editor does not answer."))
}
fn listed(body: &[u8]) -> Option<Vec<PathBuf>> {
    let v: serde_json::Value = serde_json::from_slice(part(body, 1)?).ok()?;
    v["documents"].as_array()?.iter().filter(|d| d["modified"] != false).map(|d| d["doc_id"].as_str().map(PathBuf::from)).collect()
}

/// A `DocumentSpecifier`: the project's schematic with all its sheets.
fn whole_schematic(project: &Path) -> Vec<u8> {
    let of = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
    let project = [field(1, of(project.file_stem()).as_bytes()), field(2, of(project.parent().map(Path::as_os_str)).as_bytes())].concat();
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
    // ApiResponse: status = 2 (error_message = 2), message = 3 (Any: value = 2)
    match part(&reply, 2).and_then(|s| part(s, 2)).filter(|w| !w.is_empty()) {
        Some(why) => Err(String::from_utf8_lossy(why).into_owned()),
        None => Ok(part(&reply, 3).and_then(|any| part(any, 2)).unwrap_or_default().to_vec()),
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
    fn a_changed_sheet_is_found_in_the_engines_list() {
        let list = |s: &str| listed(&field(1, s.as_bytes()));
        assert_eq!(
            list(r#"{"documents":[{"doc_id":"/p/a.kicad_sch","modified":false},{"doc_id":"/p/b.kicad_sch","modified":true},{"doc_id":"/p/c.kicad_sch"}]}"#),
            Some(vec!["/p/b.kicad_sch".into(), "/p/c.kicad_sch".into()]),
            "one of which it is not said counts as changed"
        );
        assert_eq!(list(r#"{"documents":[]}"#), Some(vec![]));
        assert_eq!(list(r#"{"documents":[{"modified":true}]}"#), None, "a changed file without a name is no answer");
        assert_eq!(list("{}"), None);
        assert_eq!(listed(b""), None);
    }
    #[test]
    fn a_save_names_the_project() {
        let spec = whole_schematic(Path::new("/p/video/video.kicad_pro"));
        assert_eq!(spec[..2], [8, 1]);
        let project = part(&spec, 5).unwrap();
        assert_eq!((part(project, 1), part(project, 2)), (Some(&b"video"[..]), Some(&b"/p/video"[..])));
        assert!(sheet_of(Path::new("/p/video/sub/x.kicad_sch"), Path::new("/p/video/video.kicad_pro")));
        assert!(!sheet_of(Path::new("/p/video2/x.kicad_sch"), Path::new("/p/video/video.kicad_pro")));
    }
}
