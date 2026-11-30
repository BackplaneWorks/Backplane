// What a code span or block is, for its copy button: a shell command (copy, and Run in terminal), a path, a web address, a commit
// hash or an id (copy). A port of the hub's native/host/src/md/copy.rs, so the web draws the same buttons the desktop and phones do.
// Pure; no DOM.

/** Languages a fenced block names when it holds commands to type. */
const SHELLS = new Set(["sh", "bash", "shell", "zsh", "fish", "ksh", "shellscript", "powershell", "pwsh", "ps1", "ps", "cmd", "bat", "batch", "nu", "nushell"]);

/** Programs whose name opens a command line. */
const PROGRAMS = new Set([
  "sudo", "doas", "apt", "apt-get", "apt-cache", "dpkg", "dnf", "yum", "rpm", "pacman", "yay", "zypper", "apk", "brew", "port", "snap", "flatpak", "nix", "nix-shell",
  "winget", "choco", "scoop", "pip", "pip3", "pipx", "uv", "uvx", "poetry", "conda", "mamba", "npm", "npx", "pnpm", "yarn", "bun", "bunx", "deno", "node", "python", "python3",
  "py", "ruby", "gem", "bundle", "go", "cargo", "rustup", "rustc", "make", "cmake", "ninja", "meson", "gcc", "clang", "git", "gh", "glab", "cd", "ls", "cat", "less",
  "head", "tail", "mkdir", "rmdir", "rm", "cp", "mv", "ln", "touch", "chmod", "chown", "chgrp", "find", "grep", "rg", "sed", "awk", "xargs", "tee", "echo", "printf",
  "export", "source", "env", "which", "whereis", "type", "curl", "wget", "ssh", "scp", "rsync", "sftp", "tar", "unzip", "zip", "gzip", "gunzip", "xz", "7z", "docker",
  "podman", "docker-compose", "kubectl", "helm", "systemctl", "journalctl", "service", "loginctl", "usermod", "useradd", "groupadd", "passwd", "kill", "killall", "ps", "top",
  "htop", "df", "du", "free", "lsblk", "lsusb", "lspci", "mount", "umount", "ip", "ping", "dig", "nslookup", "nc", "tailscale", "ufw", "iptables", "open", "xdg-open",
  "code", "vim", "nvim", "nano", "emacs", "tmux", "screen", "watch", "time", "nohup", "kicad-cli", "kicad", "freecad", "freecadcmd", "backplane", "backplane-hub",
  "openocd", "esptool", "esptool.py", "idf.py", "west", "platformio", "pio", "arduino-cli", "avrdude", "dfu-util", "picotool", "probe-rs", "minicom",
  "xcode-select", "xcodebuild", "defaults", "launchctl", "codesign", "spctl", "softwareupdate", "Set-ExecutionPolicy", "Get-ChildItem", "Invoke-WebRequest", "iwr", "irm",
  "adb", "fastboot", "gradle", "./gradlew", "mvn", "java", "javac", "dotnet", "terraform", "aws", "gcloud", "az", "fly", "vercel", "wrangler", "claude", "codex", "bash",
  "sh", "zsh", "fish", "pwsh", "powershell", "cmd", "reg", "setx", "net", "sc", "wsl", "ldconfig", "update-alternatives", "modprobe", "dmesg", "udevadm", "chsh",
]);

export type CopyKind = "cmd" | "path" | "url" | "hash" | "id";

function assignment(w: string): boolean {
  const eq = w.indexOf("=");
  if (eq <= 0) return false;
  const k = w.slice(0, eq);
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(k);
}

/** One line that starts the way a command does: `VAR=x` assignments, then a known program or a path to one, a `$ ` prompt allowed. */
export function lineIsCommand(line: string): boolean {
  const tl = line.trim();
  const t = tl.startsWith("$ ") ? tl.slice(2) : tl;
  const words = t.split(/\s+/).filter(Boolean);
  let i = 0;
  while (i < words.length && assignment(words[i]!)) i++;
  const first = words[i];
  if (!first) return false;
  if (PROGRAMS.has(first)) return true;
  const pathy = first.startsWith("./") || first.startsWith("../") || first.startsWith("~/") || (first.startsWith("/") && first.slice(1).includes("/"))
    || (first.includes("/") && (first.endsWith(".sh") || first.endsWith(".py") || first.endsWith(".ps1")));
  return pathy && /^[A-Za-z0-9._\-/~+]+$/.test(first);
}

/** A fenced block is commands to type: it names a shell, or names no language and every line reads as a command line. */
export function blockIsCommand(text: string, lang: string): boolean {
  const l = lang.trim().toLowerCase();
  if (SHELLS.has(l)) return text.trim() !== "";
  if (!(l === "" || l === "text" || l === "txt" || l === "plain")) return false;
  let any = false;
  let cont = false;
  for (const raw of text.split(/\r?\n/)) {
    const t = raw.trim();
    if (cont) {
      cont = t.endsWith("\\");
      continue;
    }
    if (t === "" || t.startsWith("#")) continue;
    if (!lineIsCommand(t)) return false;
    any = true;
    cont = t.endsWith("\\");
  }
  return any;
}

/** What an inline code span is to copy; null for anything else (a name, a word, a snippet of code), which gets no button. */
export function inlineKind(text: string): CopyKind | null {
  const t = text.trim();
  if (!t || t.includes("\n") || [...t].length > 2000) return null;
  if (t.split(/\s+/).filter(Boolean).length >= 2 && lineIsCommand(t)) return "cmd";
  if (/\s/.test(t)) return null;
  if (t.startsWith("http://") || t.startsWith("https://") || t.startsWith("backplane://")) return "url";
  if (t.startsWith("/") || t.startsWith("~/") || t.startsWith("./") || t.startsWith("../") || (t.length > 2 && t[1] === ":" && (t[2] === "\\" || t[2] === "/"))
    || (t.includes("/") && !t.includes("://") && /[A-Za-z]/.test(t))) return "path";
  if (/^[0-9a-f]{7,40}$/.test(t) && /[0-9]/.test(t) && /[a-f]/.test(t)) return "hash";
  if (t.length >= 3 && /[0-9]/.test(t) && /^[A-Za-z0-9\-_.:@~|]+$/.test(t)) return "id";
  return null;
}

/**
 * What Run in terminal types (never Enter): the command as it is when the shell takes bracketed paste (a paste of several lines is
 * not run before the person's Enter), else one line, continuations joined and comments dropped, its commands joined with `&&`.
 * The desktop's `prefill_bytes` (native/gpui/src/screens/term.rs).
 */
export function prefillText(cmd: string, bracketedPaste: boolean): string {
  const c = cmd.replace(/[\r\n]+$/, "");
  if (bracketedPaste) return c.replace(/\x1b/g, "");
  const joined = c.replace(/\\\r?\n/g, " ");
  const one = joined.split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith("#")).join(" && ");
  return one.replace(/[\x1b\r\n]/g, "");
}
