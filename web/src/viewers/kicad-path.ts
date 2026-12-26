// viewer.files returns absolute paths in the hub's OS syntax, even in a remote browser.
export function kicadDocumentPath(root: string | undefined, file: string): string {
  if (!root || !file || /^(?:[A-Za-z]:)?[\\/]/.test(file)) return file;
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  return root.replace(/[\\/]+$/, "") + sep + file;
}
