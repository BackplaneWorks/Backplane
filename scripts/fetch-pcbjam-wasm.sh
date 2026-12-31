#!/usr/bin/env bash
# Turnkey fetcher/stager for the isolated GPL-3.0 PCBJam / KiCad-WASM runtime,
# following the same pinned-SHA256 managed-runtime pattern as Backplane_KiCad.
#
# LICENSE BOUNDARY (CRITICAL):
# PCBJam (`https://github.com/PCBJam/pcbjam`) and `PCBJam/kicad-source-mirror` are GPL-3.0.
# This script keeps all GPL-3.0 sources and WASM artifacts strictly outside Backplane's MIT
# source tree in Backplane's persistent managed runtime directory
# (`${XDG_DATA_HOME:-$HOME/.local/share}/backplane/wasm-runtimes/vendor-gpl/pcbjam` by default),
# served on a **separate origin** (`PORT+1`) by `scripts/serve-wasm.ts` and mounted by Backplane
# exclusively inside a separate-origin sandboxed iframe over `postMessage`
# (`web/src/browser-mode/pcbjam-bridge.ts`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

# Pinned official PCBJam KiCad-WASM release (kicad_editor merged PCB + Schematic + Footprint + Symbol WASM).
PCBJAM_VERSION="${PCBJAM_VERSION:-v0.4.4}"
PCBJAM_CDN_BASE="${PCBJAM_CDN_BASE:-https://cdn.pcbjam.com/wasm/kicad_editor/${PCBJAM_VERSION}}"
PCBJAM_REPO="https://github.com/PCBJam/pcbjam.git"
PCBJAM_COMMIT="${PCBJAM_COMMIT:-4ae64e6a}"

# Pinned uncompressed SHA-256 digests from cdn.pcbjam.com/wasm/kicad_editor/v0.4.4/meta.json
SHA_KICAD_EDITOR_WASM="bd2b37dcdde9835756b5bcf0f18cbf00bd652b7f97964534a4aeff8115c92eb2"
SHA_KICAD_EDITOR_JS="25f5cc4be304368d80f209f81e489d30e4e40a9e68200f6983d5aa31a826fcad"
SHA_WX_JS="0d3815f823a0e12c1a5a98ae53f54894783bc5a215d434126c4fe9ce9cecdc86"
SHA_WX_DOM_JS="79897e9f34ac8d65c03618498c24acb609a5be82b4c691474303b99e7d19a0ab"
SHA_IMAGES_TAR_GZ="c09a7aa3ec8dce373966adea38e1f67f50f36c4fba1359fbd1b1897e6f06d30a"

clean_win_dir() {
  local raw="$1"
  # Trim leading/trailing ASCII whitespace
  raw="${raw#"${raw%%[![:space:]]*}"}"
  raw="${raw%"${raw##*[![:space:]]}"}"
  [ -n "$raw" ] || return 1
  case "$raw" in
    [A-Za-z]:\\*|[A-Za-z]:/*)
      local trimmed="$raw"
      while [ "${#trimmed}" -gt 2 ]; do
        case "$trimmed" in
          *\\|*/) trimmed="${trimmed%?}" ;;
          *) break ;;
        esac
      done
      if [ "${#trimmed}" -eq 2 ]; then
        printf '%s\\\n' "$trimmed"
      else
        printf '%s\n' "$trimmed"
      fi
      return 0
      ;;
    \\\\\?\\*)
      local rest="${raw#\\\\\?\\}"
      case "$rest" in */*) return 1 ;; esac
      case "$rest" in
        [Uu][Nn][Cc]\\*)
          local unc="${rest#????}"
          local srv="${unc%%\\*}"
          local after="${unc#*\\}"
          local share="${after%%\\*}"
          [ -n "$srv" ] && [ "$after" != "$unc" ] && [ -n "$share" ] || return 1
          ;;
        [A-Za-z]:\\*)
          local rtrim="$rest"
          while [ "${#rtrim}" -gt 2 ]; do
            case "$rtrim" in
              *\\) rtrim="${rtrim%?}" ;;
              *) break ;;
            esac
          done
          if [ "${#rtrim}" -eq 2 ]; then
            printf '\\\\?\\%s\\\n' "$rtrim"
          else
            printf '\\\\?\\%s\n' "$rtrim"
          fi
          return 0
          ;;
        *) return 1 ;;
      esac
      while :; do
        case "$raw" in
          *\\) raw="${raw%?}" ;;
          *) break ;;
        esac
      done
      printf '%s\n' "$raw"
      return 0
      ;;
    \\\\*|//*)
      local rest="${raw#??}"
      case "$rest" in .*|\?*) return 1 ;; esac
      local srv="${rest%%[\\/]*}"
      local after="${rest#*[\\/]}"
      local share="${after%%[\\/]*}"
      [ -n "$srv" ] && [ "$after" != "$rest" ] && [ -n "$share" ] || return 1
      while :; do
        case "$raw" in
          *\\|*/) raw="${raw%?}" ;;
          *) break ;;
        esac
      done
      printf '%s\n' "$raw"
      return 0
      ;;
    *) return 1 ;;
  esac
}

join_win_subpath() {
  local base="$1" sub="$2"
  case "$base" in
    \\\\\?\\*)
      local win_sub="${sub//\//\\}"
      printf '%s\\%s\n' "${base%\\}" "$win_sub"
      ;;
    *)
      base="${base%/}"
      base="${base%\\}"
      printf '%s/%s\n' "$base" "$sub"
      ;;
  esac
}

default_managed_dir() {
  if [ -n "${BP_PCBJAM_DIR:-}" ]; then
    printf '%s\n' "$BP_PCBJAM_DIR"
  elif [ -n "${BP_WASM_RUNTIME_DIR:-}" ]; then
    printf '%s/vendor-gpl/pcbjam\n' "$BP_WASM_RUNTIME_DIR"
  else
    case "$(uname -s 2>/dev/null || true)" in
      MINGW*|MSYS*|CYGWIN*)
        local root=""
        if root="$(clean_win_dir "${BACKPLANE_PREFIX:-}")"; then
          join_win_subpath "$root" "wasm-runtimes/vendor-gpl/pcbjam"
          return 0
        elif root="$(clean_win_dir "${BACKPLANE_BUILDS:-}")"; then
          join_win_subpath "$root" "wasm-runtimes/vendor-gpl/pcbjam"
          return 0
        elif root="$(clean_win_dir "${LOCALAPPDATA:-}")"; then
          join_win_subpath "$root" "Backplane/wasm-runtimes/vendor-gpl/pcbjam"
          return 0
        fi
        ;;
    esac
    printf '%s/backplane/wasm-runtimes/vendor-gpl/pcbjam\n' "${XDG_DATA_HOME:-$HOME/.local/share}"
  fi
}

DEST="$(default_managed_dir)"
PCBJAM_URL="${PCBJAM_BUNDLE_URL:-}"
BUILD_FROM_SRC=0
FORCE=0

for arg in "$@"; do
  case "$arg" in
    --build) BUILD_FROM_SRC=1 ;;
    --force) FORCE=1 ;;
    -h|--help)
      cat <<EOF
Usage: scripts/fetch-pcbjam-wasm.sh [--force] [--build] [DEST_DIR]

Default (turnkey): downloads the pinned prebuilt GPL-3.0 PCBJam KiCad-WASM
runtime ($PCBJAM_VERSION) into Backplane's persistent managed runtime dir
($DEST), verifies every file's SHA-256 digest, and writes the isolated
separate-origin bridge entrypoint (index.html).

Optional overrides:
  PCBJAM_BUNDLE_URL=https://.../pcbjam.tar.gz   Download a custom bundle tarball
  --build                                       Build pinned upstream PCBJam from source in \$BP_TMP
  --force                                       Re-fetch even if already staged
EOF
      exit 0
      ;;
    *) DEST="$arg" ;;
  esac
done

# The file on stdin: GNU sha256sum escapes its line with a leading `\` when the file name holds a backslash (every
# Windows path, e.g. %LOCALAPPDATA%\Backplane\... from serve-wasm.ts), which made the digest read `\<sha>` and never match.
sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum < "$1" | awk '{print $1}'
  else
    shasum -a 256 < "$1" | awk '{print $1}'
  fi
}

write_bridge_index() {
  local target_dir="$1"
  cat > "$target_dir/index.html" <<'HTML'
<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>KiCad WASM (Isolated GPL-3.0 Runtime)</title>
  <style>
    html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #14171c; color: #e2e8f0; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
    #main-window { position: absolute; inset: 0; width: 100vw; height: 100vh; }
    #canvas { border: 0 none; display: none; outline: none; }
    #bp-status { position: fixed; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; background: rgba(20, 23, 28, 0.94); z-index: 2000; font-size: 13px; }
    #bp-status.hidden { display: none; }
    #bp-bar-wrap { width: 280px; height: 6px; background: #262c36; overflow: hidden; }
    #bp-bar { height: 100%; width: 8%; background: #3b82f6; transition: width 0.2s ease; }
    #bp-err { color: #f87171; max-width: 520px; text-align: center; }
  </style>
</head>
<body>
  <div id="main-window"></div>
  <div id="window-container"></div>
  <div id="bp-status">
    <div id="bp-status-text">Initializing KiCad-WASM…</div>
    <div id="bp-bar-wrap"><div id="bp-bar"></div></div>
    <div id="bp-err"></div>
  </div>
  <script>
    (function () {
      var PROJECT_ROOT = "/home/kicad/project";
      var RESOURCES_DIR = "/workspace/build-wasm/sysroot/share/kicad/resources";
      var statusWrap = document.getElementById("bp-status");
      var statusText = document.getElementById("bp-status-text");
      var barEl = document.getElementById("bp-bar");
      var errEl = document.getElementById("bp-err");
      var mainWindow = document.getElementById("main-window");

      var params = new URLSearchParams(window.location.search);
      var requestedFile = params.get("bp_file") || "";
      var isSch = /\.kicad_sch$/i.test(requestedFile);
      var frameArg = isSch ? "--frame=sch" : "--frame=pcb";

      var parentOrigin = "*";
      try {
        if (document.referrer) parentOrigin = new URL(document.referrer).origin;
      } catch (_) {}

      var runtimeReady = false;
      var pendingMount = null;
      var mountedRelPaths = [];
      var activeRelPath = requestedFile;
      var imagesData = null;

      function postParent(msg, transfers) {
        if (window.parent && window.parent !== window) {
          window.parent.postMessage(msg, parentOrigin, transfers || []);
        }
      }

      function setUiStatus(text, pct) {
        statusText.textContent = text;
        if (typeof pct === "number") barEl.style.width = Math.max(5, Math.min(100, pct)) + "%";
        postParent({ type: "bp:pcbjam:status", message: text });
      }

      function showErr(text) {
        errEl.textContent = text;
        postParent({ type: "bp:pcbjam:error", message: text });
      }

      function normalizeRel(p) {
        return String(p || "").replace(/^\/+/, "").replace(/\\/g, "/");
      }

      function writeMountedFiles(msg) {
        if (!window.FS || !msg || !Array.isArray(msg.files)) return;
        window.FS.mkdirTree(PROJECT_ROOT);
        mountedRelPaths = [];
        for (var i = 0; i < msg.files.length; i++) {
          var item = msg.files[i];
          var rel = normalizeRel(item.path);
          if (!rel || rel.indexOf("..") !== -1) continue;
          var abs = PROJECT_ROOT + "/" + rel;
          var slash = abs.lastIndexOf("/");
          if (slash > 0) window.FS.mkdirTree(abs.slice(0, slash));
          var bytes = item.buffer instanceof ArrayBuffer ? new Uint8Array(item.buffer) : new Uint8Array(0);
          window.FS.writeFile(abs, bytes);
          mountedRelPaths.push(rel);
        }
        if (msg.activeFile) activeRelPath = normalizeRel(msg.activeFile);
        if (!activeRelPath && mountedRelPaths.length > 0) {
          activeRelPath = mountedRelPaths.find(function (p) { return isSch ? /\.kicad_sch$/i.test(p) : /\.kicad_pcb$/i.test(p); }) || mountedRelPaths[0];
        }
        tryOpenActive();
      }

      function tryOpenActive() {
        if (!runtimeReady || !activeRelPath) return;
        var abs = PROJECT_ROOT + "/" + activeRelPath;
        try {
          if (window.FS && window.FS.analyzePath(abs).exists && window.Module && typeof window.Module.kicadOpenFile === "function") {
            setUiStatus("Opening " + activeRelPath + "…", 95);
            Promise.resolve(window.Module.kicadOpenFile(abs)).then(function () {
              statusWrap.classList.add("hidden");
              postParent({ type: "bp:pcbjam:ready", runtime: "kicad-wasm" });
            }).catch(function (e) {
              console.warn("[bp-pcbjam] kicadOpenFile warning:", e);
              statusWrap.classList.add("hidden");
            });
          } else {
            statusWrap.classList.add("hidden");
          }
        } catch (e) {
          console.warn("[bp-pcbjam] open failed:", e);
          statusWrap.classList.add("hidden");
        }
      }

      function emitSavedFile(absPath) {
        if (!window.FS) return;
        var prefix = PROJECT_ROOT + "/";
        if (absPath.indexOf(prefix) !== 0) return;
        var rel = absPath.slice(prefix.length);
        try {
          var data = window.FS.readFile(absPath);
          var copy = data.slice().buffer;
          postParent({ type: "bp:pcbjam:saved", path: rel, buffer: copy }, [copy]);
        } catch (e) {
          console.warn("[bp-pcbjam] read back saved file failed:", rel, e);
        }
      }

      window.kicadCollab = {
        onSave: function (absPath) {
          emitSavedFile(absPath);
        }
      };

      window.addEventListener("message", function (ev) {
        if (parentOrigin !== "*" && ev.origin !== parentOrigin) return;
        var msg = ev.data;
        if (!msg || typeof msg !== "object" || typeof msg.type !== "string") return;
        if (msg.type === "bp:pcbjam:mount-files") {
          if (runtimeReady && window.FS) {
            writeMountedFiles(msg);
          } else {
            pendingMount = msg;
          }
        } else if (msg.type === "bp:pcbjam:save-request") {
          if (!window.FS) return;
          for (var i = 0; i < mountedRelPaths.length; i++) {
            emitSavedFile(PROJECT_ROOT + "/" + mountedRelPaths[i]);
          }
        }
      });

      var imagesPromise = fetch("images.tar.gz")
        .then(function (r) {
          if (!r.ok) throw new Error("images.tar.gz HTTP " + r.status);
          return r.arrayBuffer();
        })
        .then(function (buf) {
          imagesData = new Uint8Array(buf);
        })
        .catch(function (e) {
          console.warn("[bp-pcbjam] images.tar.gz fetch failed:", e);
        });

      function setupPreRun() {
        var canvas = document.createElement("canvas");
        canvas.id = "canvas";
        canvas.style.width = window.innerWidth + "px";
        canvas.style.height = window.innerHeight + "px";
        canvas.addEventListener("contextmenu", function (e) { e.preventDefault(); });
        canvas.addEventListener("webglcontextlost", function (e) {
          e.preventDefault();
          showErr("WebGL context lost in KiCad-WASM.");
        });
        mainWindow.appendChild(canvas);
        window.Module.canvas = canvas;

        window.FS.mkdirTree("/home/kicad");
        window.FS.mkdirTree(PROJECT_ROOT);
        window.FS.chdir("/home/kicad");

        ["9.99", "10.0"].forEach(function (ver) {
          var cfgDir = "/home/kicad/.config/kicad/kicad/" + ver;
          window.FS.mkdirTree(cfgDir);
          var writeOnce = function (p, s) {
            try { window.FS.stat(p); return; } catch (_) {}
            window.FS.writeFile(p, s);
          };
          writeOnce(cfgDir + "/kicad_common.json", JSON.stringify({
            do_not_show_again: { update_check_prompt: true, data_collection_prompt: true }
          }, null, 2));
          writeOnce(cfgDir + "/sym-lib-table", "(sym_lib_table\n  (version 7)\n)\n");
          writeOnce(cfgDir + "/fp-lib-table", "(fp_lib_table\n  (version 7)\n)\n");
          writeOnce(cfgDir + "/design-block-lib-table", "(design_block_lib_table\n  (version 7)\n)\n");
        });

        try {
          window.FS.mkdirTree(RESOURCES_DIR);
          if (imagesData) {
            window.FS.writeFile(RESOURCES_DIR + "/images.tar.gz", imagesData);
          }
        } catch (e) {
          console.warn("[bp-pcbjam] writing images.tar.gz failed:", e);
        }
      }

      window.Module = {
        thisProgram: isSch ? "/usr/bin/eeschema" : "/usr/bin/pcbnew",
        arguments: [frameArg],
        preRun: [setupPreRun],
        postRun: [],
        print: function () {
          console.log("[kicad-wasm]", Array.prototype.join.call(arguments, " "));
        },
        printErr: function () {
          console.warn("[kicad-wasm]", Array.prototype.join.call(arguments, " "));
        },
        setStatus: function (text) {
          if (!text) return;
          var m = text.match(/(\d+)\/(\d+)/);
          var pct = m ? Math.round((Number(m[1]) / Math.max(1, Number(m[2]))) * 85) : undefined;
          setUiStatus(text, pct);
        },
        locateFile: function (path) {
          return path;
        },
        onRuntimeInitialized: function () {
          runtimeReady = true;
          if (window.Module.canvas) {
            window.Module.canvas.style.display = "block";
          }
          setUiStatus("KiCad-WASM runtime initialized", 90);
          postParent({ type: "bp:pcbjam:ready", runtime: "kicad-wasm" });
          if (pendingMount) {
            var msg = pendingMount;
            pendingMount = null;
            writeMountedFiles(msg);
          } else {
            setTimeout(function () {
              statusWrap.classList.add("hidden");
            }, 600);
          }
        }
      };

      window.addEventListener("error", function (ev) {
        showErr((ev && ev.message) || "KiCad-WASM runtime error");
      });

      var domReady = new Promise(function (resolve) {
        if (document.readyState === "interactive" || document.readyState === "complete") resolve();
        else document.addEventListener("DOMContentLoaded", function () { resolve(); }, { once: true });
      });

      Promise.all([imagesPromise, domReady]).finally(function () {
        setUiStatus("Loading KiCad-WASM engine…", 20);
        var s = document.createElement("script");
        s.src = "kicad_editor.js";
        s.async = true;
        document.body.appendChild(s);
      });
    })();
  </script>
  <script src="wx.js"></script>
  <script src="wx-dom.js"></script>
</body>
</html>
HTML
}

mkdir -p "$(dirname "$DEST")"

# Custom tarball override
if [ -n "$PCBJAM_URL" ]; then
  STAGE="$(mktemp -d "$(dirname "$DEST")/.pcbjam-stage-XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  echo "[pcbjam] Downloading custom bundle from $PCBJAM_URL ..."
  curl --proto '=https' --tlsv1.2 -fsSL "$PCBJAM_URL" -o "$STAGE/bundle.tar.gz"
  tar -xzf "$STAGE/bundle.tar.gz" -C "$STAGE"
  rm -f "$STAGE/bundle.tar.gz"
  [ -f "$STAGE/index.html" ] || write_bridge_index "$STAGE"
  printf '%s\n' "custom" > "$STAGE/.stamp"
  rm -rf "$DEST"
  mv "$STAGE" "$DEST"
  trap - EXIT
  echo "[pcbjam] Ready at $DEST"
  exit 0
fi

# Build from source override
if [ "$BUILD_FROM_SRC" = "1" ]; then
  SRC_DIR="$BP_TMP/pcbjam-gpl-src"
  if [ ! -d "$SRC_DIR/.git" ]; then
    git clone --recursive "$PCBJAM_REPO" "$SRC_DIR"
  fi
  git -C "$SRC_DIR" fetch origin
  git -C "$SRC_DIR" checkout "$PCBJAM_COMMIT"
  git -C "$SRC_DIR" submodule update --init --recursive
  if ! command -v docker >/dev/null 2>&1; then
    echo "fetch-pcbjam-wasm: docker is required to run upstream PCBJam's ./docker/build.sh." >&2
    exit 1
  fi
  echo "[pcbjam] Building pinned PCBJam ($PCBJAM_COMMIT) in isolated directory $SRC_DIR ..."
  (
    cd "$SRC_DIR"
    ./docker/build.sh kicad_editor
  )
  STAGE="$(mktemp -d "$(dirname "$DEST")/.pcbjam-stage-XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  for f in kicad_editor.wasm kicad_editor.js wx.js wx-dom.js images.tar.gz; do
    cp "$SRC_DIR/output/$f" "$STAGE/$f"
  done
  write_bridge_index "$STAGE"
  printf '%s\n' "src-$PCBJAM_COMMIT" > "$STAGE/.stamp"
  rm -rf "$DEST"
  mv "$STAGE" "$DEST"
  trap - EXIT
  echo "[pcbjam] Built and staged isolated GPL-3.0 PCBJam WASM bundle at $DEST"
  exit 0
fi

# Fast path: already staged and stamped at pinned version
if [ "$FORCE" = "0" ] \
  && [ -f "$DEST/.stamp" ] \
  && [ "$(cat "$DEST/.stamp" 2>/dev/null || true)" = "$PCBJAM_VERSION" ] \
  && [ -f "$DEST/index.html" ] \
  && [ -f "$DEST/kicad_editor.wasm" ] \
  && [ -f "$DEST/kicad_editor.js" ] \
  && [ -f "$DEST/wx.js" ] \
  && [ -f "$DEST/wx-dom.js" ] \
  && [ -f "$DEST/images.tar.gz" ]; then
  echo "[pcbjam] Already staged ($PCBJAM_VERSION) at $DEST"
  exit 0
fi

if ! command -v curl >/dev/null 2>&1; then
  echo "fetch-pcbjam-wasm: curl is required to download PCBJam KiCad-WASM." >&2
  exit 1
fi

STAGE="$(mktemp -d "$(dirname "$DEST")/.pcbjam-stage-XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

download_and_verify() {
  local name="$1"
  local expected="$2"
  local url="${PCBJAM_CDN_BASE}/${name}"
  echo "[pcbjam] Downloading ${name} (${PCBJAM_VERSION})..."
  # --compressed transparently decompresses br/gzip for .wasm/.js while preserving raw images.tar.gz
  curl --compressed --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --retry 3 "$url" -o "$STAGE/$name"
  local got
  got="$(sha256_file "$STAGE/$name")"
  if [ "$got" != "$expected" ]; then
    echo "[pcbjam] SHA-256 mismatch for ${name}: expected ${expected}, got ${got}" >&2
    exit 1
  fi
  echo "[pcbjam] Verified ${name} (sha256:${got:0:12}…)"
}

download_and_verify "wx.js" "$SHA_WX_JS"
download_and_verify "wx-dom.js" "$SHA_WX_DOM_JS"
download_and_verify "images.tar.gz" "$SHA_IMAGES_TAR_GZ"
download_and_verify "kicad_editor.js" "$SHA_KICAD_EDITOR_JS"
download_and_verify "kicad_editor.wasm" "$SHA_KICAD_EDITOR_WASM"

echo "[pcbjam] Writing isolated separate-origin bridge entrypoint..."
write_bridge_index "$STAGE"
printf '%s\n' "$PCBJAM_VERSION" > "$STAGE/.stamp"

rm -rf "$DEST"
mv "$STAGE" "$DEST"
trap - EXIT

echo "[pcbjam] Ready ($PCBJAM_VERSION) at $DEST"
