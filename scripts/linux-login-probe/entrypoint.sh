#!/bin/bash
# Caligo Linux headed-login research container entrypoint (research-only).
#
# Starts Xvfb + session DBus + Openbox (optional noVNC), then runs the official
# Linux QQ binary with the Caligo loader shim and probe agent. All state stays
# under the mounted /probe and /home/qq directories.
set -u

export DISPLAY="${DISPLAY:-:99}"
export HOME="${HOME:-/home/qq}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp/runtime-qq}"
export CALIGO_PROBE_DIR="${CALIGO_PROBE_DIR:-/probe}"
export CALIGO_LOADER_MAIN="${CALIGO_LOADER_MAIN:-../../../caligo/probe-loader.js}"

mkdir -p "$CALIGO_PROBE_DIR" "$XDG_RUNTIME_DIR" /tmp/.X11-unix
chmod 700 "$XDG_RUNTIME_DIR" 2>/dev/null || true
chmod 1777 /tmp/.X11-unix 2>/dev/null || true
DISPLAY_NUM="${DISPLAY#:}"
DISPLAY_NUM="${DISPLAY_NUM%%.*}"
X_LOCK="/tmp/.X${DISPLAY_NUM}-lock"
X_SOCKET="/tmp/.X11-unix/X${DISPLAY_NUM}"

cleanup() {
  trap - TERM INT EXIT
  if [ -n "${QQ_PID:-}" ]; then
    kill -TERM "$QQ_PID" 2>/dev/null || true
    sleep 1
    kill -KILL "$QQ_PID" 2>/dev/null || true
  fi
  for pid in ${OPENBOX_PID:-} ${XVFB_PID:-} ${X11VNC_PID:-} ${NOVNC_PID:-}; do
    kill -TERM "$pid" 2>/dev/null || true
  done
  if [ -n "${DBUS_SESSION_BUS_PID:-}" ]; then
    kill -TERM "$DBUS_SESSION_BUS_PID" 2>/dev/null || true
  fi
  rm -f "$X_LOCK" "$X_SOCKET" 2>/dev/null || true
  exit 0
}
trap cleanup TERM INT

# A stopped/restarted container keeps /tmp; remove stale X server state only
# when no Xvfb is actually running.
if ! pgrep -x Xvfb >/dev/null 2>&1; then
  rm -f "$X_LOCK" "$X_SOCKET" 2>/dev/null || true
fi

# Fixed runtime facts for local evidence (no QR/identity values).
{
  echo "captured_at_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "hostname=$(hostname)"
  echo "user=$(id)"
  echo "kernel=$(uname -a)"
  echo "display=$DISPLAY"
  echo "qq_version=$(sed -n 's/.*\"version\": \"\([^\"]*\)\".*/\1/p' /opt/QQ/resources/app/package.json | head -1)"
} > "$CALIGO_PROBE_DIR/runtime.txt" 2>/dev/null || true
sha256sum \
  /opt/QQ/qq \
  /opt/QQ/resources/app/wrapper.node \
  /opt/QQ/resources/app/major.node \
  /opt/QQ/resources/app/application.asar \
  /opt/QQ/resources/app/package.json \
  /opt/QQ/resources/app/app_launcher/index.js \
  /opt/QQ/resources/app/app_launcher/launcher.js \
  > "$CALIGO_PROBE_DIR/qq-sha256.txt" 2>/dev/null || true

Xvfb "$DISPLAY" -screen 0 1280x900x24 -nolisten tcp > "$CALIGO_PROBE_DIR/xvfb.log" 2>&1 &
XVFB_PID=$!
sleep 1
if ! pgrep -x Xvfb >/dev/null 2>&1; then
  echo "Xvfb failed to start; see $CALIGO_PROBE_DIR/xvfb.log" >&2
  exit 1
fi

eval "$(dbus-launch --sh-syntax)"
export DBUS_SESSION_BUS_ADDRESS
echo "$DBUS_SESSION_BUS_ADDRESS" > "$CALIGO_PROBE_DIR/dbus.addr" 2>/dev/null || true

openbox > "$CALIGO_PROBE_DIR/openbox.log" 2>&1 &
OPENBOX_PID=$!
sleep 1

if [ "${CALIGO_PROBE_VNC:-0}" = "1" ]; then
  x11vnc -display "$DISPLAY" -forever -shared -nopw -listen 0.0.0.0 -rfbport 5900 \
    > "$CALIGO_PROBE_DIR/x11vnc.log" 2>&1 &
  X11VNC_PID=$!
  websockify --web /usr/share/novnc 6080 127.0.0.1:5900 \
    > "$CALIGO_PROBE_DIR/novnc.log" 2>&1 &
  NOVNC_PID=$!
fi

export LD_PRELOAD=/opt/caligo/caligo_loader.so
/opt/QQ/qq --no-sandbox > "$CALIGO_PROBE_DIR/qq.log" 2>&1 &
QQ_PID=$!
echo "$QQ_PID" > "$CALIGO_PROBE_DIR/qq.pid"

wait "$QQ_PID"
QQ_EXIT=$?
echo "$QQ_EXIT" > "$CALIGO_PROBE_DIR/qq-exit.txt"
trap - TERM INT
cleanup
