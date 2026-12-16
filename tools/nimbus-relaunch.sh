#!/usr/bin/env bash
# Reopen the installed /Applications/Nimbus.app after a rollout's own quit, install, upgrade or recovery, and
# pass only when it has a usable main window and a usable connection. A process, host health or tray alone fails.
# Run it on the Mac itself, in the logged-in user's GUI session (a launchd job, never an SSH-started GUI).
# It never runs on a schedule: a Mac the user quit stays quit until a rollout acts on it.
# Usage: tools/nimbus-relaunch.sh --role server|device [--server-id <pinned computer id>] [--relay-server <computer id>] [--attempts 2] [--timeout 90]
# The device role needs --server-id (an SSH-managed server) or --relay-server (a kept relay server, NB-007), or both. Its live computer-use link is confirmed on the server (its log), never from processes here.
# Exit: 0 verified, 1 failed after the bounded attempts, 2 bad usage or app.
set -uo pipefail

APP=${NIMBUS_APP:-/Applications/Nimbus.app}
PORT=${NIMBUS_PORT:-19422}
role="" server_id="" relay_id="" attempts=2 timeout=90
while [[ $# -gt 0 ]]; do
  case "$1" in
    --role) role=$2; shift 2 ;;
    --server-id) server_id=$2; shift 2 ;;
    --relay-server) relay_id=$2; shift 2 ;;
    --attempts) attempts=$2; shift 2 ;;
    --timeout) timeout=$2; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$role" == server || "$role" == device ]] || { echo "--role server|device is required" >&2; exit 2; }
[[ "$role" == server || "$server_id" =~ ^[A-Za-z0-9_-]+$ || "$relay_id" =~ ^[A-Za-z0-9_-]+$ ]] || { echo "--server-id or --relay-server is required for the device role" >&2; exit 2; }
[[ "$attempts" =~ ^[1-3]$ ]] || { echo "--attempts must be 1-3" >&2; exit 2; }
[[ -d "$APP" ]] || { echo "missing $APP" >&2; exit 2; }
codesign --verify --deep --strict "$APP" || { echo "$APP fails its signature check" >&2; exit 2; }

here=$(cd "$(dirname "$0")" && pwd)
probe=$(mktemp -d)/nimbus-window-probe
trap 'rm -rf "$(dirname "$probe")"' EXIT
swiftc -O -o "$probe" "$here/nimbus-window-probe.swift" 2>/dev/null || { echo "cannot build the window probe" >&2; exit 2; }

log() { echo "$(date -u +%FT%TZ) $*"; }
# The main process of this exact bundle, never another copy registered with LaunchServices.
gui_pid() { ps -axo pid=,command= | awk -v exe="$APP/Contents/MacOS/Nimbus" '$2 == exe && NF == 2 { print $1 }' | head -1; }
child() { ps -axo pid=,ppid=,command= | awk -v p="$1" -v pat="$2" '$2 == p && index($0, pat) { print $1 }' | head -1; }

connection_ok() {
  local pid=$1
  if [[ "$role" == server ]]; then
    curl -sf -m 3 "http://127.0.0.1:$PORT/health" | grep -q "\"binaryPath\":\"$APP/" || { log "host on $PORT is not healthy from $APP"; return 1; }
  else
    # A relay-only Mac keeps no SSH management tunnel: its relay server is confirmed by the live chat, never from processes here.
    [[ -z "$server_id" && -n "$relay_id" ]] && return 0
    [[ -n "$(child "$pid" 'codync-host device-node')" ]] || { log "no device-node under the app"; return 1; }
    # A process is not a connection: the server must answer through the app's own management tunnel, as the pinned server.
    local tunnel
    tunnel=$(ps -axo ppid=,command= | awk -v p="$pid" '$1 == p && index($0, "/usr/bin/ssh -N")' |
      grep -oE -- "-L 127\.0\.0\.1:[0-9]+:127\.0\.0\.1:$PORT" | head -1 | cut -d: -f2)
    [[ -n "$tunnel" ]] || { log "no management tunnel under the app"; return 1; }
    curl -sf -m 5 "http://127.0.0.1:$tunnel/health" | grep -q "\"computerId\":\"$server_id\"" ||
      { log "server $server_id does not answer through the tunnel on $tunnel"; return 1; }
  fi
}

# Passes only when the app stays up with a usable main window and connection for a short settle period.
verify() {
  local deadline=$((SECONDS + timeout)) pid="" good=0
  while (( SECONDS < deadline )); do
    pid=$(gui_pid)
    if [[ -n "$pid" ]] && "$probe" "$pid" >/dev/null && connection_ok "$pid" >/dev/null; then
      good=$((good + 1))
      (( good >= 3 )) && { "$probe" "$pid"; connection_ok "$pid"; log "VERIFIED pid=$pid role=$role"; return 0; }
    else
      good=0
    fi
    sleep 5
  done
  log "not usable after ${timeout}s: pid=${pid:-none}"
  [[ -n "$pid" ]] && { "$probe" "$pid" || log "no usable main window"; connection_ok "$pid"; }
  return 1
}

# A live app without a usable window is a failed launch: ask it to quit (never SIGKILL) before the next try.
stop_unusable() {
  local pid
  pid=$(gui_pid)
  [[ -z "$pid" ]] && return 0
  log "quitting unusable pid=$pid"
  kill -TERM "$pid" 2>/dev/null
  for _ in $(seq 30); do kill -0 "$pid" 2>/dev/null || return 0; sleep 1; done
  log "pid=$pid did not quit; stopping without further attempts"
  return 1
}

# An app already running was not started by this run: check it, never quit or reopen it.
if [[ -n "$(gui_pid)" ]]; then
  log "app already running (pid $(gui_pid)); checking without relaunching"
  verify && exit 0
  log "FAILED: the running app is not usable; left untouched for an operator"
  exit 1
fi

for attempt in $(seq "$attempts"); do
  log "attempt $attempt: open -g $APP"
  # -g: no activation and CODYNC_SHOW_INACTIVE: the window opens without taking focus, so the user's cursor
  # and keyboard focus stay where they are. Never -j (that launches it hidden).
  open -g --env CODYNC_SHOW_INACTIVE=1 "$APP" || log "open failed"
  verify && exit 0
  (( attempt < attempts )) && { stop_unusable || break; }
done
log "FAILED: $APP has no usable window and connection after $attempts attempt(s); leaving it for an operator"
exit 1
