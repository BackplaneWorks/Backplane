#!/bin/bash
# The scripts that delete or install things on a Boat build box do nothing anywhere else (scripts/boat-agents-clean.sh, boat-prune.py, boat-disk.py,
# boat-artifacts.py, boat-base.sh, ...).
#   test/boat-box-only.sh        exit 0 when it holds (a few seconds)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# Never the real home, whatever the scripts do: everything runs with an empty environment, HOME a temporary folder, a copy of the scripts, and in front on PATH
# a login shell that only names folders of that home, an rm that refuses a path outside the test's folder, and a boat, sudo, rustup and az that only write
# down that they were called.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd); . "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/box-only.XXXXXX"); T=$(cd -P "$T" && pwd); trap 'rm -rf "$T"' EXIT
H=$T/home; B=$T/bin; S=$T/scripts; mkdir -p "$B" "$S"; cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"
sed -i "s|/opt/ascii-agent|$T/sign|g; s|/var/lib/ascii-lazy|$T/sign2|g" "$S/boat-agents-clean.sh"   # what only a box has: here, a folder of the test
fail() { echo "boat-box-only: FAILED: $*" >&2; sed 's/^/    /' "$T/out" >&2; exit 1; }

cat > "$B/bash" <<EOF2
#!/bin/bash
[ "\$1" != -lc ] || { printf '\n@@bp-path@@%s\n' "$H/.nvm/bin"; exit 0; }
exec /bin/bash "\$@"
EOF2
cat > "$B/rm" <<EOF2
#!/bin/bash
for a in "\$@"; do case "\$a" in -*) ;; "$T"/*) case "\$a" in *..*) exit 9;; esac;; *) echo "rm outside the test: \$a" >> "$T/bad"; exit 9;; esac; done
exec /bin/rm "\$@"
EOF2
for c in sudo rustup az curl apt-get; do printf '#!/bin/bash\n[ "%s $1 $2" = "sudo -n du" ] || echo "%s $*" >> "%s/bad"; exit 1\n' $c $c "$T" > "$B/$c"; done   # (boat-disk.py measures with it)
# one running box, whose home is the test's; a job's command runs detached and then its exit code is asked for
cat > "$B/boat" <<EOF2
#!/bin/bash
export HOME="$H" PATH="$B:/usr/bin:/bin"
case "\$2 \$5" in
  list*) echo '{"sandboxes":[{"id":"bx_0","name":"bp-build-0","state":"idle"}]}';;
  "exec --detach") bash -c "\$6" >> "$T/job" 2>&1 < /dev/null; echo \$? > "$T/rc"; echo '{"pid":1}';;
  "exec --attach") printf '{"type":"exit","exitCode":%d}\n' "\$(cat "$T/rc")";;
  "exec --timeout") while [ "\$1" != -- ]; do shift; done; shift; e=\$("\$@" 2>&1 >/dev/null < /dev/null); rc=\$?
    E=\$e python3 -I -c 'import json,os,sys; print(json.dumps({"stderr": os.environ["E"], "exitCode": int(sys.argv[1])}))' \$rc;;
  *) echo "boat \$*" >> "$T/bad"; exit 64;;
esac
EOF2
chmod +x "$B"/*
# in ENV... -- CMD...: in the test's home, and nothing of the real environment
in_home() { local e=(); while [ "$1" != -- ]; do e+=("$1"); shift; done; shift; : > "$T/out"; rc=0
  (cd "$H/ws/src" && exec env -i HOME="$H" PATH="$B:/usr/bin:/bin" TMPDIR="$T" BP_TMP="$T" BUILD_LOCK_DIR="$T/locks" "${e[@]}" timeout 40 "$@") > "$T/out" 2>&1 || rc=$?; }
P=.nvm/lib/node_modules/@anthropic-ai/claude-code
home() { rm -rf "$H"; mkdir -p "$H/ws/src/scripts" "$H/.nvm/bin" "$H/.local/bin" "$H/$P" "$H/.bpjobs/j" "$H/target/a/debug/deps" "$H/.cache/sccache"
  echo cli > "$H/$P/cli.js"; chmod +x "$H/$P/cli.js"; ln -s "../lib/node_modules/@anthropic-ai/claude-code/cli.js" "$H/.nvm/bin/claude"
  for c in grok muse; do printf '#!/bin/sh\n' > "$H/.nvm/bin/$c"; chmod +x "$H/.nvm/bin/$c"; done
  cp "$S/boat-agents-clean.sh" "$H/ws/src/scripts/"; echo kept > "$H/ws/src/file"; printf 'scripts/boat-agents-clean.sh\0' > "$H/.bpjobs/j/list"; list; }
list() { find "$H" | sort > "$T/before"; }
same() { [ "$rc" != 0 ] || fail "$1: exit 0"; find "$H" | sort | cmp -s - "$T/before" || fail "$1: the home was changed: $(find "$H" | sort | diff - "$T/before" | head -5)"; [ -z "${2:-}" ] || grep -q "$2" "$T/out" || fail "$1: it does not say '$2'"; }
gone() { for f in .nvm/bin/claude "$P" .nvm/bin/grok .nvm/bin/muse; do [ ! -e "$H/$f" ] && [ ! -L "$H/$f" ] || fail "$1: $f is still there"; done; [ -e "$H/ws/src/file" ] || fail "$1: something else went"; }
C="$S/boat-agents-clean.sh"; box() { mkdir -p "$T/$1"; }; nobox() { rm -rf "$T/sign" "$T/sign2"; }

# 1. the clean-up: only with the caller's word and on a box, and never with arguments
home; nobox
in_home -- bash "$C"; same "off a box" "refused, nothing touched"; [ "$rc" = 1 ] && [ "$(wc -l < "$T/out")" = 1 ] || fail "off a box: exit $rc"
in_home BP_BOX_CLEAN=1 -- bash "$C"; same "the word alone" refused
in_home -- bash "$S"/boat* status; same "what happened (bash scripts/boat* status)" refused
in_home BP_BOX_CLEAN=1 -- bash -c "$(cat "$C")"; same "as boat-pool.sh sends it, off a box" refused
box sign; in_home -- bash "$C"; same "on a box, without the word" refused
in_home BP_BOX_CLEAN=1 -- bash "$C" status; same "on a box, with an argument" refused
in_home BP_BOX_CLEAN=1 -- bash "$C"; [ "$rc" = 0 ] || fail "on a box: exit $rc"; gone "on a box"; grep -q 'removed the agent CLI a job installed: claude' "$T/out" || fail "on a box: not said"
nobox; box sign2; home; in_home BP_BOX_CLEAN=1 -- bash "$C"; [ "$rc" = 0 ] || fail "on a box (the other sign): exit $rc"; gone "on a box (the other sign)"

# 2. its two callers, on a box and off one: a job (bo_run) is cleaned first and runs, or ends with 98; boat-pool.sh clean-agents
job='. "$1/lib-boat.sh"; bo_run bx_0 j "" "echo ran > ~/ran; exit 7"'
home; in_home -- /bin/bash -c "$job" _ "$S"; [ "$rc" = 7 ] && [ -e "$H/ran" ] || fail "the job did not run on a box: exit $rc: $(cat "$T/job")"; gone "a job"
home; in_home -- /bin/bash "$S/boat-pool.sh" clean-agents; [ "$rc" = 0 ] || fail "clean-agents: exit $rc"; gone "clean-agents"
nobox; home; in_home -- /bin/bash -c "$job" _ "$S"; [ "$rc" = 98 ] && [ ! -e "$H/ran" ] && [ -L "$H/.nvm/bin/claude" ] || fail "a job off a box: exit $rc"

# 3. the others, started here by mistake
home; echo x > "$H/other"; : > "$T/empty"; list
for a in "" "$H/ws/src" "$H $T/empty" "$H/ws/src $T/empty" "$H/ws $H/.bpjobs/j/list" "$H/ws/src $H/.bpjobs/j/list more"; do in_home -- python3 "$S/boat-prune.py" $a; same "boat-prune.py $a" refused; done
in_home -- python3 "$S/boat-prune.py" "$H/ws/src" "$H/.bpjobs/j/list"; [ "$rc" = 0 ] && [ ! -e "$H/ws/src/file" ] && [ -e "$H/ws/src/scripts/boat-agents-clean.sh" ] && [ -e "$H/other" ] || fail "boat-prune.py on a box: exit $rc"
home; echo '{}' > "$H/m"; echo a > "$H/a"; echo b > "$H/b"; list
for a in "" "$H/m $H $H/a" "$H/m $H $H/a $H/b" "$H/m $H $H/a $H/b $H/m"; do in_home -- python3 "$S/boat-artifacts.py" $a; same "boat-artifacts.py $a" refused; [ "$(cat "$H/a" "$H/b")" = $'a\nb' ] || fail "boat-artifacts.py wrote over a file"; done
in_home -- python3 "$S/boat-artifacts.py" "$H/m" "$H" "$H/.bpjobs/j/artifacts" "$H/.bpjobs/j/sha256"; [ "$rc" = 0 ] && [ -e "$H/.bpjobs/j/sha256" ] || fail "boat-artifacts.py on a box: exit $rc"
home; mkdir "$H/.bpjobs/old"; echo x > "$H/.bpjobs/old/list"; touch -d '3 days ago' "$H/.bpjobs/old/list" "$H/.bpjobs/old"; list
mv "$H/ws/src" "$T/src"; list
rc=0; (cd "$T" && env -i HOME="$H" PATH="$B:/usr/bin:/bin" python3 "$S/boat-disk.py" guard) > "$T/out" 2>&1 || rc=$?; same "boat-disk.py guard" refused
mv "$T/src" "$H/ws/src"; in_home -- python3 "$S/boat-disk.py" guard; [ "$rc" = 0 ] && [ ! -e "$H/.bpjobs/old" ] || fail "boat-disk.py guard on a box: exit $rc"
home; printf '#!/bin/sh\necho someone\n' > "$B/id"; chmod +x "$B/id"   # (the account's name on a box is `user`)
for f in base visual latency solid render-check; do in_home -- sh "$S/boat-$f.sh"; [ "$rc" = 3 ] || fail "boat-$f.sh: exit $rc"; same "boat-$f.sh" "not a Boat sandbox"; done
in_home -- bash "$S/winbuild-down.sh" status; same "winbuild-down.sh status" "no arguments"
[ ! -e "$T/bad" ] || fail "called or deleted what it must not: $(cat "$T/bad")"
echo "boat-box-only: ok"
