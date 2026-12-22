import { mediaCopyButton } from "./media-copy";
// Media in the timeline: a video or sound a message attaches, or names by its absolute path on a line of its own, plays in place
// with the shared player (viewers/media-player.ts); "open in the viewer" hands the same file to the right pane.

import { mountMediaPlayer, type MediaKind, type MediaPlayerHandle } from "./viewers/media-player";
import { attachedFileUrl } from "./video-attach";

const VIDEO_EXT = new Set(["mp4", "mov", "m4v", "webm", "3gp", "mkv", "ogv"]);
const AUDIO_EXT = new Set(["wav", "mp3", "ogg", "oga", "flac", "m4a", "aac", "opus", "weba"]);

/** Video, audio, or neither, by MIME first and the name's extension second. */
export function mediaKindOf(mime?: string, pathOrName?: string): MediaKind | null {
  const m = (mime || "").toLowerCase();
  if (m.startsWith("video/")) return "video";
  if (m.startsWith("audio/")) return "audio";
  const n = (pathOrName || "").toLowerCase();
  const dot = n.lastIndexOf(".");
  if (dot < 0 || dot < n.lastIndexOf("/")) return null;
  const e = n.slice(dot + 1);
  return VIDEO_EXT.has(e) ? "video" : AUDIO_EXT.has(e) ? "audio" : null;
}

function isAbsolutePath(s: string): boolean {
  return /^(\/|~\/|[A-Za-z]:[\\/])/.test(s) && !s.startsWith("//");
}

/** The media files a message names by absolute path on a line of their own (outside code fences), each once, in order. */
export function ownLineMedia(text: string, limit = 8): { path: string; kind: MediaKind }[] {
  const out: { path: string; kind: MediaKind }[] = [];
  const seen = new Set<string>();
  let fence = "";
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    const f = /^(```+|~~~+)/.exec(line);
    if (f) {
      if (!fence) fence = f[1][0];
      else if (f[1][0] === fence) fence = "";
      continue;
    }
    if (fence || !line) continue;
    let p = line;
    const tick = /^`([^`]+)`$/.exec(p);
    if (tick) p = tick[1];
    if (p.startsWith("file://")) { try { p = decodeURIComponent(p.slice(7)); } catch { continue; } }
    if (!isAbsolutePath(p)) continue;
    const kind = mediaKindOf(undefined, p);
    if (!kind || seen.has(p)) continue;
    seen.add(p);
    out.push({ path: p, kind });
    if (out.length >= limit) break;
  }
  return out;
}

export interface MediaCardOptions {
  kind: MediaKind;
  /** What plays (an attachment's preview blob, or the hub's `/file`). */
  src: string;
  name: string;
  /** The file's path on the hub's machine, when it has one: Download and "open in the viewer" use it. */
  path?: string;
  thread?: string;
  onOpen?: (path: string) => void;
}

/** One inline player card. The caller keeps the handle to destroy it when the row goes. */
export function mediaCard(o: MediaCardOptions): MediaPlayerHandle {
  const path = o.path || "";
  const h = mountMediaPlayer({
    kind: o.kind,
    src: o.src,
    title: o.name,
    compact: true,
    downloadUrl: path ? attachedFileUrl(path, false, o.thread) : undefined,
    onExpand: path && o.onOpen ? () => o.onOpen?.(path) : undefined,
  });
  const card = document.createElement("div");
  card.className = `bp-media-card is-${o.kind}`;
  card.setAttribute("data-testid", `inline-${o.kind}`);
  card.append(h.el);
  if (o.kind === "video") {
    const cap = document.createElement("div");
    cap.className = "bp-media-cap";
    cap.textContent = o.name;
    cap.title = path || o.name;
    card.append(cap);
  }
  h.media.addEventListener("error", () => {
    card.classList.add("is-error");
    const note = document.createElement("div");
    note.className = "bp-media-note";
    note.textContent = o.kind === "video" ? "This video does not play in the browser." : "This sound does not play in the browser.";
    if (path) {
      const a = document.createElement("a");
      a.href = attachedFileUrl(path, false, o.thread);
      a.download = o.name;
      a.textContent = "Download";
      note.append(" ", a, mediaCopyButton("bp-v-btn", () => a.href, o.name));
    }
    card.replaceChildren(note);
  }, { once: true });
  return { el: card, media: h.media, destroy: h.destroy };
}

function baseName(p: string): string {
  const c = p.replace(/\\/g, "/");
  return c.slice(c.lastIndexOf("/") + 1) || p;
}

/** The cards for a message's own-line media paths. */
export function ownLineMediaCards(text: string, onOpen?: (path: string) => void, skip?: ReadonlySet<string>, thread?: string): HTMLElement | null {
  const found = ownLineMedia(text).filter((m) => !skip?.has(m.path));
  if (!found.length) return null;
  const wrap = document.createElement("div");
  wrap.className = "bp-entry-images bp-entry-media";
  for (const m of found) wrap.append(mediaCard({ kind: m.kind, src: attachedFileUrl(m.path, true, thread), thread, name: baseName(m.path), path: m.path, onOpen }).el);
  return wrap;
}
