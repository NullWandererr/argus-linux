#!/bin/sh
set -eu
probe_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
session_dir=$(mktemp -d)
trap 'rm -rf -- "$session_dir"' EXIT
unset WAYLAND_DISPLAY WAYLAND_SOCKET
export XDG_SESSION_TYPE=x11 ARGUS_LOCALE=es-ES ARGUS_PROBE_SESSION=1
export XDG_CONFIG_HOME="$session_dir/config" XDG_CONFIG_DIRS="$session_dir/etc"
export XDG_STATE_HOME="$session_dir/state" XDG_CACHE_HOME="$session_dir/cache"
# Keep nested D-Bus portals away from the real desktop document mount.
export XDG_RUNTIME_DIR="$session_dir/runtime"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_CONFIG_DIRS" "$XDG_STATE_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
xvfb-run -a -s '-screen 0 1440x900x24 -nolisten tcp' \
    dbus-run-session -- python3 "$probe_dir/probe.py" "$@"
