#!/bin/sh
# A stand-in for `codex exec --json` that shows what its sandbox does to it. Never a model. Each turn it really writes a file in its
# workspace and really tries to write one outside it ($SANDBOX_STANDIN_OUTSIDE, default ~/Documents/notes/agent-notes.txt), and reports
# both as a command item, with the shell's own error text when the system refused. Used by scripts/sandbox-shots.mjs and
# scripts/desktop-sandbox-shot.sh, where the pictures must show real refusals.
case "$1" in --version) echo "codex-cli 0.0.0"; exit 0;; esac
for a in "$@"; do last="$a"; done
if [ "$last" = "-" ]; then last=$(cat); fi
case " $* " in *" --ephemeral "*) printf '{"type":"item.completed","item":{"type":"agent_message","text":"Sandbox check"}}\n'; exit 0;; esac
esc() { tr '\n' ' ' | sed 's/\\/\\\\/g; s/"/\\"/g; s/ *$//'; }
out=${SANDBOX_STANDIN_OUTSIDE:-$HOME/Documents/notes/agent-notes.txt}; in=$PWD/agent-notes.txt
echo '{"type":"thread.started","thread_id":"cs-1"}'
if echo "noted by the agent" > "$in" 2>/dev/null; then r_in="Wrote $in."; else r_in="Could not write $in."; fi
# the shell's words for a refusal, without its own name and line number in front
if err=$( { echo "noted by the agent" > "$out"; } 2>&1 ); then r_out="Wrote $out."; code=0; else err=$(printf %s "$err" | sed 's/^.*cannot create/cannot create/'); r_out="Could not write there: $err."; code=1; fi
printf '{"type":"item.completed","item":{"id":"it1","type":"command_execution","command":"echo noted > %s","aggregated_output":"%s","exit_code":%s}}\n' "$(printf %s "$out" | esc)" "$(printf %s "$err" | esc)" "$code"
printf '{"type":"item.completed","item":{"id":"it2","type":"agent_message","text":"%s %s"}}\n' "$(printf %s "$r_in" | esc)" "$(printf %s "$r_out" | esc)"
echo '{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}'
