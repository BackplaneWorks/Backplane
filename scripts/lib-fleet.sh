# Local out-of-repo host and runner config reader (POSIX sh).
# Source from scripts that talk to private build/test hosts configured in
# ~/.config/bp-ci/runners.env (override path with BP_CI_RUNNERS_CONF).
# Environment variables always take precedence over file values.

bp_fleet_get() {
  _bf_conf=${BP_CI_RUNNERS_CONF:-$HOME/.config/bp-ci/runners.env}
  [ -r "$_bf_conf" ] || return 0
  awk -v k="$1" '
    /^[[:space:]]*(#|$)/ { next }
    {
      sub(/^[[:space:]]+/, "")
      idx = index($0, "=")
      if (idx == 0) next
      key = substr($0, 1, idx - 1)
      if (key != k) next
      val = substr($0, idx + 1)
      if ((substr(val, 1, 1) == "\"" && substr(val, length(val), 1) == "\"") ||
          (substr(val, 1, 1) == "\047" && substr(val, length(val), 1) == "\047")) {
        val = substr(val, 2, length(val) - 2)
      }
      print val
      exit
    }
  ' "$_bf_conf"
}

bp_linux_host() {
  _bf_h=${BP_LINUX_HOST:-$(bp_fleet_get BP_LINUX_HOST)}
  [ -n "$_bf_h" ] || { echo "error: set BP_LINUX_HOST or configure it in ~/.config/bp-ci/runners.env" >&2; exit 2; }
  printf '%s' "$_bf_h"
}

bp_mac_host() {
  _bf_h=${MAC_HOST:-${MAC:-$(bp_fleet_get BP_MAC_HOST)}}
  [ -n "$_bf_h" ] || { echo "error: set MAC_HOST or configure BP_MAC_HOST in ~/.config/bp-ci/runners.env" >&2; exit 2; }
  printf '%s' "$_bf_h"
}

bp_winvm_rg() {
  _bf_rg=${WINVM_RG:-$(bp_fleet_get WINVM_RG)}
  [ -n "$_bf_rg" ] || { echo "error: set WINVM_RG or configure it in ~/.config/bp-ci/runners.env" >&2; exit 2; }
  printf '%s' "$_bf_rg"
}
