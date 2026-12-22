export const ALLOWED_VIDEO_MIMES = new Set([
  "video/mp4",
  "video/quicktime",
  "video/webm",
  "video/x-m4v",
  "video/3gpp",
]);

const VIDEO_EXT_RE = /\.(mp4|mov|m4v|webm|3gp|mkv)$/i;

export function isVideoAttachment(mime?: string, pathOrName?: string): boolean {
  if (mime && mime.toLowerCase().startsWith("video/")) return true;
  return Boolean(pathOrName && VIDEO_EXT_RE.test(pathOrName));
}

export function isAllowedVideoFile(file: { type?: string; name?: string }): boolean {
  return ALLOWED_VIDEO_MIMES.has((file.type || "").toLowerCase()) || VIDEO_EXT_RE.test(file.name || "");
}

const PDF_EXT_RE = /\.pdf$/i;

/** A PDF the composer takes as a file (uploaded with `POST /attach`, like a video), not as a picture: some browsers give a dropped one no type. */
export function isAllowedPdfFile(file: { type?: string; name?: string }): boolean {
  return (file.type || "").toLowerCase() === "application/pdf" || PDF_EXT_RE.test(file.name || "");
}

export function attachedFileUrl(path: string, inline: boolean, thread = ""): string {
  const peer = thread.includes("~") ? "&thread=" + encodeURIComponent(thread) : "";
  return `/file?path=${encodeURIComponent(path)}${peer}${inline ? "&inline=1" : ""}`;
}
