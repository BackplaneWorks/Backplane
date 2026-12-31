import { mediaCopyButton } from "../media-copy";
import { isImeEvent } from "../dom";
// One player for video and audio, inline in the chat and in the Files viewer: play/pause, a scrub bar with the buffered span,
// elapsed / total, mute and volume, loop, speed, picture-in-picture, fullscreen and "open in the viewer". The element is the
// browser's own <video>/<audio> (the hub answers ranges, so a seek fetches only what it needs); only the controls are ours.
// No repaint loop: the bar moves on the element's own `timeupdate`.

export type MediaKind = "video" | "audio";

export const MEDIA_SPEEDS: readonly number[] = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3];

/** `1:05`, `1:02:03`; a live or unknown length is `–:––`. */
export function formatMediaTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "–:––";
  const s = Math.floor(seconds);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${two(m)}:${two(r)}` : `${m}:${two(r)}`;
}

/** The speed one step up or down the ladder from `now` (clamped at its ends; an off-ladder value goes to its neighbour). */
export function stepMediaSpeed(now: number, dir: 1 | -1): number {
  if (dir > 0) return MEDIA_SPEEDS.find((s) => s > now + 1e-6) ?? MEDIA_SPEEDS[MEDIA_SPEEDS.length - 1];
  return [...MEDIA_SPEEDS].reverse().find((s) => s < now - 1e-6) ?? MEDIA_SPEEDS[0];
}

/** `1×`, `0.5×`, `1.25×`. */
export function speedLabel(s: number): string { return `${Number(s.toFixed(2))}×`; }

/** Where a seek lands: clamped into the file; an unknown length seeks nowhere. */
export function clampSeek(t: number, duration: number): number {
  if (!Number.isFinite(duration) || duration <= 0) return 0;
  return Math.max(0, Math.min(duration, t));
}

/** The buffered share (0..1) that covers the playhead: what the bar draws behind the thumb. */
export function bufferedShare(ranges: ReadonlyArray<readonly [number, number]>, at: number, duration: number): number {
  if (!Number.isFinite(duration) || duration <= 0) return 0;
  let end = 0;
  for (const [a, b] of ranges) if (a <= at + 0.25 && b > end) end = b;
  return Math.max(0, Math.min(1, end / duration));
}

/** What a key does in a focused player (the same keys the big video sites use). */
export type MediaKeyAction =
  | { do: "toggle" } | { do: "seek"; by: number } | { do: "seekTo"; share: number } | { do: "volume"; by: number }
  | { do: "mute" } | { do: "loop" } | { do: "fullscreen" } | { do: "speed"; dir: 1 | -1 } | { do: "frame"; dir: 1 | -1 };
export function mediaKeyAction(key: string, shift = false): MediaKeyAction | null {
  switch (key) {
    case " ": case "k": case "K": return { do: "toggle" };
    case "ArrowLeft": return { do: "seek", by: shift ? -1 : -5 };
    case "ArrowRight": return { do: "seek", by: shift ? 1 : 5 };
    case "j": case "J": return { do: "seek", by: -10 };
    case "l": return { do: "seek", by: 10 };
    case "L": return { do: "loop" };
    case "ArrowUp": return { do: "volume", by: 0.1 };
    case "ArrowDown": return { do: "volume", by: -0.1 };
    case "m": case "M": return { do: "mute" };
    case "f": case "F": return { do: "fullscreen" };
    case ">": return { do: "speed", dir: 1 };
    case "<": return { do: "speed", dir: -1 };
    case ".": return { do: "frame", dir: 1 };
    case ",": return { do: "frame", dir: -1 };
    case "Home": return { do: "seekTo", share: 0 };
    case "End": return { do: "seekTo", share: 1 };
    default: return /^[0-9]$/.test(key) ? { do: "seekTo", share: Number(key) / 10 } : null;
  }
}

export interface MediaPlayerOptions {
  kind: MediaKind;
  src: string;
  title?: string;
  /** Inline in the chat: a bounded picture, the smaller bar. */
  compact?: boolean;
  /** Start looping (a short clip, a turntable). */
  loop?: boolean;
  /** "Open in the viewer" (the right pane). Absent: no such button. */
  onExpand?: () => void;
  /** Download link. */
  downloadUrl?: string;
  /** Width × height and length, once known. */
  onMeta?: (m: { width: number; height: number; duration: number }) => void;
  /** The element refused the file (a codec the browser lacks). */
  onError?: () => void;
}
export interface MediaPlayerHandle {
  el: HTMLElement;
  media: HTMLMediaElement;
  destroy(): void;
}

const SVG = "http://www.w3.org/2000/svg";
const ICONS: Record<string, string> = {
  play: "M5 3.5v9l7.5-4.5z",
  pause: "M4.5 3.5h2.5v9H4.5zM9 3.5h2.5v9H9z",
  vol: "M2.5 6h2.4L8 3.4v9.2L4.9 10H2.5zM10 5.6a3.4 3.4 0 0 1 0 4.8M11.6 3.8a6 6 0 0 1 0 8.4",
  mute: "M2.5 6h2.4L8 3.4v9.2L4.9 10H2.5zM10.4 6.2l3.2 3.6M13.6 6.2l-3.2 3.6",
  loop: "M4 6.5V5.4A1.4 1.4 0 0 1 5.4 4h6.2L10 2.4M12 9.5v1.1a1.4 1.4 0 0 1-1.4 1.4H4.4L6 13.6",
  pip: "M2.5 3.5h11v9h-11zM8 8h4v3H8z",
  full: "M2.5 6V3.5H5M11 3.5h2.5V6M13.5 10v2.5H11M5 12.5H2.5V10",
  expand: "M9 2.5h4.5V7M13.5 2.5 8 8M6.5 4.5h-4v9h9v-4",
  copy: "M6 5h7v9H6zM3 11V2h7",
  down: "M8 2.5v7.5M5 7.2 8 10.2l3-3M3 13h10",
};
function icon(name: string): SVGSVGElement {
  const s = document.createElementNS(SVG, "svg");
  s.setAttribute("viewBox", "0 0 16 16");
  s.setAttribute("width", "16"); s.setAttribute("height", "16");
  s.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(SVG, "path");
  p.setAttribute("d", ICONS[name] || "");
  const solid = name === "play" || name === "pause";
  p.setAttribute("fill", solid ? "currentColor" : "none");
  if (!solid) { p.setAttribute("stroke", "currentColor"); p.setAttribute("stroke-width", "1.3"); p.setAttribute("stroke-linecap", "round"); p.setAttribute("stroke-linejoin", "round"); }
  s.append(p);
  return s;
}
function ctl(cls: string, ic: string, label: string, on: () => void): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = `bp-mp-b ${cls}`;
  b.title = label; b.setAttribute("aria-label", label);
  b.append(icon(ic));
  b.addEventListener("click", (e) => { e.stopPropagation(); on(); });
  return b;
}
function setIcon(b: HTMLButtonElement, ic: string, label: string): void {
  b.replaceChildren(icon(ic));
  b.title = label; b.setAttribute("aria-label", label);
}

const VOL_KEY = "bp.media.volume";
function keptVolume(): { v: number; muted: boolean } {
  try {
    const j = JSON.parse(localStorage.getItem(VOL_KEY) || "{}") as { v?: number; muted?: boolean };
    return { v: typeof j.v === "number" && j.v >= 0 && j.v <= 1 ? j.v : 1, muted: j.muted === true };
  } catch { return { v: 1, muted: false }; }
}
function keepVolume(v: number, muted: boolean): void {
  try { localStorage.setItem(VOL_KEY, JSON.stringify({ v, muted })); } catch { /* private mode */ }
}

export function mountMediaPlayer(o: MediaPlayerOptions): MediaPlayerHandle {
  const root = document.createElement("div");
  root.className = `bp-mp is-${o.kind}${o.compact ? " is-compact" : ""} is-paused`;
  root.tabIndex = 0;
  root.setAttribute("role", "group");
  root.setAttribute("aria-label", o.title || (o.kind === "video" ? "Video" : "Audio"));
  root.setAttribute("data-testid", `media-${o.kind}`);

  const media = document.createElement(o.kind) as HTMLMediaElement;
  media.className = "bp-mp-el";
  media.preload = "metadata";
  media.loop = o.loop === true;
  if (o.kind === "video") (media as HTMLVideoElement).playsInline = true;
  const kept = keptVolume();
  media.volume = kept.v; media.muted = kept.muted;

  const stage = document.createElement("div");
  stage.className = "bp-mp-stage";
  const big = document.createElement("div");
  big.className = "bp-mp-big";
  big.append(icon("play"));
  const spin = document.createElement("div");
  spin.className = "bp-mp-spin";
  spin.hidden = true;
  stage.append(media, big, spin);

  const bar = document.createElement("div");
  bar.className = "bp-mp-bar";
  const toggle = () => { if (media.paused || media.ended) void media.play().catch(() => {}); else media.pause(); };
  const playB = ctl("bp-mp-play", "play", "Play (Space)", toggle);

  const seek = document.createElement("input");
  seek.type = "range"; seek.className = "bp-mp-seek";
  seek.min = "0"; seek.max = "1000"; seek.step = "1"; seek.value = "0";
  seek.setAttribute("aria-label", "Seek");
  const timeEl = document.createElement("span");
  timeEl.className = "bp-mp-time";
  timeEl.textContent = "0:00 / –:––";

  const muteB = ctl("bp-mp-mute", "vol", "Mute (M)", () => { media.muted = !media.muted; });
  const vol = document.createElement("input");
  vol.type = "range"; vol.className = "bp-mp-vol";
  vol.min = "0"; vol.max = "100"; vol.step = "1";
  vol.setAttribute("aria-label", "Volume");

  const speedB = document.createElement("button");
  speedB.type = "button"; speedB.className = "bp-mp-b bp-mp-speed";
  speedB.title = "Playback speed (< >)"; speedB.setAttribute("aria-label", "Playback speed");
  const speedMenu = document.createElement("div");
  speedMenu.className = "bp-mp-menu"; speedMenu.hidden = true;
  speedMenu.setAttribute("role", "menu");
  const setSpeed = (s: number) => { media.playbackRate = s; media.defaultPlaybackRate = s; };
  const speedWrap = document.createElement("span");
  speedWrap.className = "bp-mp-speedwrap";
  const drawSpeed = () => {
    speedB.textContent = speedLabel(media.playbackRate);
    speedB.classList.toggle("is-on", Math.abs(media.playbackRate - 1) > 1e-6);
    speedMenu.replaceChildren();
    for (const s of MEDIA_SPEEDS) {
      const it = document.createElement("button");
      it.type = "button"; it.className = "bp-mp-mi" + (Math.abs(s - media.playbackRate) < 1e-6 ? " is-on" : "");
      it.setAttribute("role", "menuitemradio");
      it.textContent = speedLabel(s);
      it.addEventListener("click", (e) => { e.stopPropagation(); setSpeed(s); showMenu(false); });
      speedMenu.append(it);
    }
  };
  // the outside-press listener lives only while the menu is open, so a row that goes away leaves nothing on the document
  const outside = (e: MouseEvent) => { if (!(e.target instanceof Node && speedWrap.contains(e.target))) showMenu(false); };
  const showMenu = (on: boolean) => {
    if (speedMenu.hidden === !on) return;
    speedMenu.hidden = !on;
    if (on) document.addEventListener("mousedown", outside, true);
    else document.removeEventListener("mousedown", outside, true);
  };
  speedB.addEventListener("click", (e) => { e.stopPropagation(); showMenu(speedMenu.hidden !== false); });
  speedWrap.append(speedB, speedMenu);

  const loopB = ctl("bp-mp-loop", "loop", "Loop (Shift+L)", () => { media.loop = !media.loop; drawLoop(); });
  const drawLoop = () => { loopB.classList.toggle("is-on", media.loop); loopB.setAttribute("aria-pressed", String(media.loop)); };

  bar.append(playB, timeEl, seek, muteB, vol, speedWrap, loopB);

  const fullscreen = () => {
    if (document.fullscreenElement === root) void document.exitFullscreen().catch(() => {});
    else void root.requestFullscreen?.().catch(() => {});
  };
  if (o.kind === "video") {
    const v = media as HTMLVideoElement;
    if (typeof document !== "undefined" && document.pictureInPictureEnabled) {
      bar.append(ctl("bp-mp-pip", "pip", "Picture in picture", () => {
        if (document.pictureInPictureElement === v) void document.exitPictureInPicture().catch(() => {});
        else void v.requestPictureInPicture().catch(() => {});
      }));
    }
    bar.append(ctl("bp-mp-full", "full", "Fullscreen (F)", fullscreen));
  }
  if (o.onExpand) bar.append(ctl("bp-mp-expand", "expand", "Open in the viewer", o.onExpand));
  const files = document.createElement("div");
  files.className = "bp-mp-files";
  if (o.downloadUrl) {
    const a = document.createElement("a");
    a.className = "bp-mp-b bp-mp-dl";
    a.href = o.downloadUrl; a.download = o.title || "";
    a.title = "Download"; a.setAttribute("aria-label", "Download");
    a.append(icon("down"));
    a.addEventListener("click", (e) => e.stopPropagation());
    files.append(a);
  }
  bar.append(files);
  files.append(mediaCopyButton("bp-mp-b bp-mp-copy", () => o.downloadUrl || o.src, o.title || "", false, icon("copy")));

  if (o.kind === "audio") {
    const name = document.createElement("div");
    name.className = "bp-mp-name";
    name.textContent = o.title || "Audio";
    root.append(name);
  }
  root.append(stage, bar);

  // ------------------------------------------------------------ state → controls
  let scrubbing = false;
  const paint = () => {
    const d = media.duration, t = media.currentTime;
    const share = Number.isFinite(d) && d > 0 ? t / d : 0;
    if (!scrubbing) seek.value = String(Math.round(share * 1000));
    const ranges: [number, number][] = [];
    for (let i = 0; i < media.buffered.length; i++) ranges.push([media.buffered.start(i), media.buffered.end(i)]);
    seek.style.setProperty("--mp-at", `${(Number(seek.value) / 10).toFixed(2)}%`);
    seek.style.setProperty("--mp-buf", `${(bufferedShare(ranges, t, d) * 100).toFixed(2)}%`);
    timeEl.textContent = `${formatMediaTime(t)} / ${formatMediaTime(d)}`;
    seek.setAttribute("aria-valuetext", timeEl.textContent);
  };
  const paintPlay = () => {
    const paused = media.paused || media.ended;
    root.classList.toggle("is-paused", paused);
    setIcon(playB, paused ? "play" : "pause", paused ? "Play (Space)" : "Pause (Space)");
  };
  const paintVol = () => {
    const silent = media.muted || media.volume === 0;
    setIcon(muteB, silent ? "mute" : "vol", silent ? "Unmute (M)" : "Mute (M)");
    vol.value = String(Math.round((media.muted ? 0 : media.volume) * 100));
    vol.style.setProperty("--mp-at", `${vol.value}%`);
  };
  // a row the timeline dropped while it played: nothing left to stop it with, so it stops
  media.addEventListener("timeupdate", () => { if (!root.isConnected && !media.paused && document.pictureInPictureElement !== media) media.pause(); else paint(); });
  media.addEventListener("progress", paint);
  media.addEventListener("durationchange", paint);
  media.addEventListener("loadedmetadata", () => {
    paint();
    const v = media as HTMLVideoElement;
    o.onMeta?.({ width: v.videoWidth || 0, height: v.videoHeight || 0, duration: media.duration });
  });
  for (const ev of ["play", "pause", "ended"]) media.addEventListener(ev, paintPlay);
  media.addEventListener("volumechange", () => { paintVol(); keepVolume(media.volume, media.muted); });
  media.addEventListener("ratechange", drawSpeed);
  media.addEventListener("waiting", () => { spin.hidden = false; });
  for (const ev of ["playing", "canplay", "seeked", "pause"]) media.addEventListener(ev, () => { spin.hidden = true; });
  media.addEventListener("error", () => { root.classList.add("is-error"); spin.hidden = true; o.onError?.(); });

  seek.addEventListener("input", () => {
    scrubbing = true;
    seek.style.setProperty("--mp-at", `${(Number(seek.value) / 10).toFixed(2)}%`);
    const d = media.duration;
    if (Number.isFinite(d) && d > 0) { media.currentTime = clampSeek((Number(seek.value) / 1000) * d, d); timeEl.textContent = `${formatMediaTime(media.currentTime)} / ${formatMediaTime(d)}`; }
  });
  seek.addEventListener("change", () => { scrubbing = false; });
  seek.addEventListener("click", (e) => e.stopPropagation());
  vol.addEventListener("input", () => { media.muted = false; media.volume = Number(vol.value) / 100; });
  vol.addEventListener("click", (e) => e.stopPropagation());
  stage.addEventListener("click", () => { root.focus({ preventScroll: true }); toggle(); });
  if (o.kind === "video") stage.addEventListener("dblclick", fullscreen);

  const onKey = (e: KeyboardEvent) => {
    if (isImeEvent(e) || e.ctrlKey || e.metaKey || e.altKey) return;
    const tgt = e.target as HTMLElement | null;
    // the sliders keep their own arrows; a button keeps Space/Enter
    if (tgt instanceof HTMLInputElement && e.key.startsWith("Arrow")) return;
    if ((tgt instanceof HTMLButtonElement || tgt instanceof HTMLAnchorElement) && (e.key === " " || e.key === "Enter")) return;
    if (e.key === "Escape" && !speedMenu.hidden) { showMenu(false); e.stopPropagation(); return; }
    const a = mediaKeyAction(e.key, e.shiftKey);
    if (!a) return;
    if (a.do === "fullscreen" && o.kind !== "video") return;
    e.preventDefault(); e.stopPropagation();
    const d = media.duration;
    switch (a.do) {
      case "toggle": toggle(); break;
      case "seek": media.currentTime = clampSeek(media.currentTime + a.by, d); break;
      case "seekTo": media.currentTime = clampSeek(a.share * (Number.isFinite(d) ? d : 0), d); break;
      case "volume": media.muted = false; media.volume = Math.max(0, Math.min(1, Math.round((media.volume + a.by) * 100) / 100)); break;
      case "mute": media.muted = !media.muted; break;
      case "loop": media.loop = !media.loop; drawLoop(); break;
      case "fullscreen": fullscreen(); break;
      case "speed": setSpeed(stepMediaSpeed(media.playbackRate, a.dir)); break;
      case "frame": media.pause(); media.currentTime = clampSeek(media.currentTime + a.dir / 30, d); break;
    }
  };
  root.addEventListener("keydown", onKey);

  drawSpeed(); drawLoop(); paintVol(); paintPlay(); paint();
  media.src = o.src;

  return {
    el: root,
    media,
    destroy(): void {
      document.removeEventListener("mousedown", outside, true);
      try { media.pause(); media.removeAttribute("src"); media.load(); } catch { /* detached */ }
      root.remove();
    },
  };
}
