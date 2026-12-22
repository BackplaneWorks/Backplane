//! Copy the original file through the same authenticated, streaming route as Save.
//! Never interpret a path sent by a remote hub as a path on this computer.
use crate::{
    Backplane,
    i18n::{t, trs},
    theme,
    viewers::downloads::{self, Event, Source, pct},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;

#[derive(Default)]
pub struct State {
    // Keep the last download alive across navigation and pastes. TempDir removes
    // failed, superseded and abandoned transfers, including partial files.
    cached: Option<tempfile::TempDir>,
    generation: u64,
    feedback: Option<(String, String)>,
}

fn route(path: &str, thread: &str, project: bool) -> String {
    if project {
        format!("/files/get?thread={}&path={}", pct(thread), pct(path))
    } else if thread.contains('~') {
        format!("/file?thread={}&path={}", pct(thread), pct(path))
    } else {
        format!("/file?path={}", pct(path))
    }
}

// Never probe a peer path on this machine. Cache renamed attachments too,
// since the hub stores them with an upload key prefixed to the name.
fn local_file(path: &str, name: &str, remote: bool) -> Option<PathBuf> {
    let file = std::path::Path::new(path);
    if remote
        || !file.is_absolute()
        || file.file_name()?.to_str()? != name
        || !file.symlink_metadata().ok()?.is_file()
    {
        return None;
    }
    std::fs::File::open(file).ok()?;
    Some(file.to_owned())
}

fn cache(src: &Source, url: &str, name: &str) -> Option<(tempfile::TempDir, PathBuf)> {
    if !super::images::safe_url(url) {
        return None;
    }
    let dir = tempfile::Builder::new()
        .prefix("bp-clipboard-")
        .tempdir()
        .ok()?;
    let name = downloads::safe_name(name.rsplit(['/', '\\']).next()?);
    let mut path = None;
    downloads::fetch(
        src,
        url,
        dir.path(),
        &name,
        Default::default(),
        &Default::default(),
        |event| {
            if let Event::Done { path: p, .. } = event {
                path = Some(p);
            }
        },
    );
    Some((dir, path?))
}

impl Backplane {
    pub(crate) fn media_feedback(&mut self, id: String, ok: bool, cx: &mut Context<Self>) {
        let s = &mut self.screens.media_copy;
        s.generation += 1;
        let generation = s.generation;
        s.feedback = Some((
            id,
            if ok {
                trs("Copied")
            } else {
                t("gpui.f.note.notcopied")
            },
        ));
        cx.notify();
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(super::copyable::SHOWN).await;
            let _ = weak.update(cx, |this, cx| {
                if this.screens.media_copy.generation == generation {
                    this.screens.media_copy.feedback = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_file(
        &mut self,
        id: String,
        path: String,
        project: bool,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.screens.attacher.target.as_ref() else {
            return self.media_feedback(id, false, cx);
        };
        let src = Source::of(target);
        let thread = self.thread_raw_id();
        let remote = project || self.screens.elsewhere.is_some() || thread.contains('~');
        let url = route(&path, &thread, project);
        let state = &mut self.screens.media_copy;
        state.generation += 1;
        let generation = state.generation;
        state.feedback = Some((id.clone(), "…".into()));
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(path) = local_file(&path, &name, remote) {
                        Some((None, path))
                    } else {
                        cache(&src, &url, &name).map(|(dir, path)| (Some(dir), path))
                    }
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.screens.media_copy.generation != generation {
                    return;
                }
                let ok = result.is_some();
                if let Some((dir, path)) = result {
                    cx.write_to_clipboard(ClipboardEntry::File(path).into());
                    this.screens.media_copy.cached = dir;
                }
                this.media_feedback(id, ok, cx);
            });
        })
        .detach();
    }
}

pub fn label(state: &State, id: &str) -> String {
    state
        .feedback
        .as_ref()
        .filter(|(key, _)| key == id)
        .map(|(_, text)| text.clone())
        .unwrap_or_else(|| t("common.copy"))
}

pub fn actions(
    cx: &mut Context<Backplane>,
    light: bool,
    state: &State,
    id: String,
    path: String,
    name: String,
    project: bool,
) -> Div {
    let button = |kind: &str, text: String| {
        div()
            .id(SharedString::from(format!("{kind}-{id}")))
            .flex_none()
            .px_2()
            .py_1()
            .text_size(crate::scale::tpx(11.))
            .whitespace_nowrap()
            .border_1()
            .border_color(theme::color(light, "line"))
            .text_color(theme::color(light, "dim"))
            .cursor_pointer()
            .hover(|s| s.bg(theme::color(light, "raise")))
            .child(text)
    };
    let save = button("save", t("common.save"));
    let copy = button("copy", label(state, &id));
    let (p, n) = (path.clone(), name.clone());
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .child(save.on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.download(
                route(&p, &this.thread_raw_id(), project),
                downloads::safe_name(&n),
                super::dlbar::From::Other,
                cx,
            );
        })))
        .child(copy.on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.copy_file(id.clone(), path.clone(), project, name.clone(), cx);
        })))
}

#[cfg(test)]
mod tests {
    use super::{Source, cache, route};
    #[cfg(target_os = "linux")]
    use gpui::ClipboardEntry;
    #[test]
    fn save_and_copy_route_to_original_files() {
        assert_eq!(
            route("/a #1.mp4", "peer~t", false),
            "/file?thread=peer~t&path=%2Fa%20%231.mp4"
        );
        assert_eq!(route("/sound.wav", "t", false), "/file?path=%2Fsound.wav");
        assert_eq!(
            route("dir/a.pdf", "t", true),
            "/files/get?thread=t&path=dir%2Fa.pdf"
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn file_offers_are_not_plain_text_or_images() {
        let item = ClipboardEntry::File("/tmp/α #1%.mp4".into()).into();
        let uri = "file:///tmp/%CE%B1%20%231%25.mp4";
        assert_eq!(
            gpui::linux_clipboard_offers(&item),
            vec![
                ("text/uri-list", format!("{uri}\r\n").into_bytes()),
                (
                    "x-special/gnome-copied-files",
                    format!("copy\n{uri}").into_bytes()
                )
            ]
        );
    }
    #[test]
    fn remote_paths_never_reuse_a_local_file() {
        let dir = crate::tmp::dir("media-copy");
        let file = dir.join("movie.mp4");
        std::fs::write(&file, b"local").unwrap();
        let path = file.to_str().unwrap();
        assert_eq!(
            super::local_file(path, "movie.mp4", false).as_ref(),
            Some(&file)
        );
        assert!(super::local_file(path, "movie.mp4", true).is_none());
        assert!(super::local_file(path, "renamed.mp4", false).is_none());
    }
    #[test]
    fn remote_cache_preserves_basename_and_contents() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let src = Source {
            addr: listener.local_addr().unwrap().to_string(),
            tls: false,
            token: "test".into(),
        };
        assert!(cache(&src, "//elsewhere", "bad").is_none());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut b = [0; 4096];
            let _ = stream.read(&mut b).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nclip")
                .unwrap();
        });
        let (dir, path) = cache(&src, "/file?path=x", "../my clip.mp4").unwrap();
        server.join().unwrap();
        assert_eq!(path, dir.path().join("my clip.mp4"));
        assert_eq!(std::fs::read(&path).unwrap(), b"clip");
        drop(dir);
        assert!(!path.exists());
    }
}
