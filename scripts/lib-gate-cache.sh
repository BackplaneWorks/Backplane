# Shared Linux test results. land-gate always runs its checks. Only dev-build
# reads passes, and only for the exact inputs that passed (including after a
# rebase). A missing tool, dirty checkout or unreadable input means run again.
GOK=${BP_GATE_OK:-$HOME/.backplane-gpui-dev/.gate-ok}
gate_clean_head() {
  local changes
  changes=$(git -C "$ROOT" status --porcelain --untracked-files=normal 2>/dev/null) || return 1
  [ -z "$changes" ] && git -C "$ROOT" rev-parse HEAD
}
gate_compiler() (
  set -o pipefail
  { rustc -vV && cargo -V; } | sha256sum | cut -d' ' -f1
)
gate_keys() {
  local head compiler k outside path
  local -a guard_inputs=(native/guard native/build_version.rs native/logline.rs native/host/src/update native/host/src/scopeprobe.rs native/host/vendor/ed25519-compact native/winres.rs assets/icon/backplane.ico)
  local -a extra=() hub_extra=(native/gpui/{Cargo.toml,build.rs,src/install.rs}) common=(scripts/dev-build.sh scripts/land-gate.sh scripts/lib-gate-cache.sh
    scripts/hub-outside-files.py scripts/gate-skip.txt scripts/cargo-q scripts/lib-buildslot.sh
    scripts/sccache-tmp scripts/lib-boat.sh .cargo rust-toolchain rust-toolchain.toml)
  head=$(gate_clean_head) || return 1
  compiler=$(gate_compiler) || return 1
  # Cargo overrides or a custom test runner may compile or execute a different suite.
  if compgen -e | grep -E '^(RUSTC$|RUSTFLAGS$|RUSTC_WORKSPACE_WRAPPER$|CARGO_(PROFILE_|TARGET_.*_(RUNNER|RUSTFLAGS)|BUILD_(TARGET$|RUST)|ENCODED_RUSTFLAGS))' >/dev/null; then return 1; fi
  case "${RUSTC_WRAPPER:-}" in ""|"$ROOT/scripts/sccache-tmp") ;; *) return 1;; esac
  # The window includes Rust modules from the hub by path. Keep those files
  # even though a change elsewhere in the hub cannot affect window tests.
  outside=$(python3 -I "$ROOT/scripts/hub-outside-files.py" --crate native/gpui "$ROOT") || return 1
  while IFS= read -r path; do [ -z "$path" ] || extra+=(":(literal)$path"); done <<< "$outside"
  outside=$(python3 -I "$ROOT/scripts/hub-outside-files.py" --crate native/host "$ROOT") || return 1
  while IFS= read -r path; do [ -z "$path" ] || hub_extra+=(":(literal)$path"); done <<< "$outside"
  gate_hash() (
    set -o pipefail
    { printf '%s\n' "$k $compiler ${PROFILE:-fast}"
      git -C "$ROOT" ls-files -sz -- "${common[@]}" "$@" || exit 1
      if [ "$k" = hub ]; then
        git -C "$ROOT" ls-files -sz -- "${hub_extra[@]}"
      fi
    } | sha256sum | cut -d' ' -f1
  )
  # Keep unknown inputs. The hub embeds web/dist and tests web sources, the
  # workflows, and the window's manifest, resource builder and installer.
  for k in hub window voice guard; do
    case $k in
      hub) KEY[$k]=$(gate_hash . ':(exclude,glob)docs/*.md' ':(exclude)mobile' ':(exclude)order' ':(exclude)native/voice' ':(exclude)native/gpui') || return 1;;
      window) KEY[$k]=$(gate_hash native/gpui native/host/Cargo.toml "${extra[@]}") || return 1;;
      voice) KEY[$k]=$(gate_hash native/voice) || return 1;;
      # The guard checks scripts and Rust sources at runtime. Only a
      # change to its build inputs affects the executable smoke-tested.
      guard)
        KEY[guard_build]=$(gate_hash "${guard_inputs[@]}") || return 1
        KEY[guard]=$(gate_hash "${guard_inputs[@]}" scripts test deploy tools native/host/src native/gpui/src) || return 1;;
    esac
  done
  GATE_HEAD=$head; GATE_COMPILER=$compiler
}
gok_get() {
  local f=$GOK/$1.d/$2
  [ -n "$2" ] && [ -s "$f" ] && [ "$(head -1 "$f")" = "$2" ] || return 1
  [ "$1" = smoke ] || grep -Eq "^gate: $1 tests [1-9][0-9]* passed, 0 failed," "$f" || return 1
  cat "$f"
}
gok_put() {
  local d=$GOK/$1.d
  [ -n "$2" ] && mkdir -p "$d" || return 1
  printf '%s\n%s\n%s\n' "$2" "$3" "$4" > "$d/$2.$$" && mv -f "$d/$2.$$" "$d/$2" || return 1
  find "$d" -type f -mtime +7 -delete 2>/dev/null
}
