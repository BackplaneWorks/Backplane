/**
 * Resolve a sibling asset filename relative to the running module's URL
 * (e.g. `/assets/~<hash>/app.js` -> `/assets/~<hash>/<name>`), so dynamic
 * imports stay inside the hub's versioned asset folder and share one ESM
 * module graph with `app.js`.
 */
export function assetUrl(name: string, hash = "", base: string = import.meta.url): string {
  const clean = name.replace(/^\/+/, "");
  const suffix = hash ? `#${hash}` : "";
  if (base.startsWith("http://") || base.startsWith("https://")) {
    return new URL(clean, base).pathname + suffix; // a path, not a whole address: streamer mode knows the page's own pictures by it (shell.css)
  }
  return ["", "assets", clean].join("/") + suffix;
}
