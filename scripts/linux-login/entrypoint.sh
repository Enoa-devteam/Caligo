#!/bin/bash
# Caligo Linux headed-login container entrypoint (issue #42, P2).
#
# Startup order: display stack (Xvfb -> session DBus -> Openbox) -> official
# headed QQ with loader/login agent -> Caligo manager/control plane. Shutdown
# order reverses it: manager (removes listener via agent stop) -> QQ -> VNC ->
# Openbox -> DBus -> Xvfb. QR payloads are never logged or written to disk.
set -u

export DISPLAY="${DISPLAY:-:99}"
export HOME="${HOME:-/home/qq}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp/runtime-qq}"
export TZ="${TZ:-UTC}"
CALIGO_ROOT="${CALIGO_ROOT:-/var/lib/caligo}"
LOG_DIR="$CALIGO_ROOT/logs"
mkdir -p "$CALIGO_ROOT" "$LOG_DIR" /run/caligo "$XDG_RUNTIME_DIR" /tmp/.X11-unix
chmod 700 /run/caligo "$XDG_RUNTIME_DIR" 2>/dev/null || true
chmod 1777 /tmp/.X11-unix 2>/dev/null || true
lifecycle() {
  echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $1" >> "$LOG_DIR/lifecycle.log" 2>/dev/null || true
}
lifecycle "entrypoint_start"

# Clear stale per-run IPC state and any X server lock only when no Xvfb runs.
rm -f /run/caligo/agent-loaded /run/caligo/login.sock \
  /run/caligo/core-bridge /run/caligo/core-control "$CALIGO_ROOT/agent.token" 2>/dev/null || true
DISPLAY_NUM="${DISPLAY#:}"
DISPLAY_NUM="${DISPLAY_NUM%%.*}"
X_LOCK="/tmp/.X${DISPLAY_NUM}-lock"
X_SOCKET="/tmp/.X11-unix/X${DISPLAY_NUM}"
if ! pgrep -x Xvfb >/dev/null 2>&1; then
  rm -f "$X_LOCK" "$X_SOCKET" 2>/dev/null || true
fi

# Fixed configuration: use the mounted config if present, otherwise initialize
# from CALIGO_ACCOUNT. Never silently rewrite a different account.
if [ -f "$CALIGO_ROOT/config.json" ]; then
  if [ -n "${CALIGO_ACCOUNT:-}" ]; then
    /opt/caligo/caligo-linux init --root "$CALIGO_ROOT" --account "$CALIGO_ACCOUNT" >/dev/null || {
      echo "existing config account differs from CALIGO_ACCOUNT" >&2
      exit 3
    }
  fi
else
  if [ -z "${CALIGO_ACCOUNT:-}" ]; then
    echo "config.json missing and CALIGO_ACCOUNT is not set" >&2
    exit 3
  fi
  /opt/caligo/caligo-linux init --root "$CALIGO_ROOT" --account "$CALIGO_ACCOUNT" >/dev/null || exit 3
fi

# Fixed runtime facts and official module hashes (no QR/identity values).
{
  echo "captured_at_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "hostname=$(hostname)"
  echo "user=$(id)"
  echo "timezone=$TZ"
  echo "kernel=$(uname -a)"
  echo "display=$DISPLAY"
  echo "qq_version=$(sed -n 's/.*\"version\": \"\([^\"]*\)\".*/\1/p' /opt/QQ/resources/app/package.json | head -1)"
} > "$LOG_DIR/runtime.txt" 2>/dev/null || true
sha256sum \
  /opt/QQ/qq \
  /opt/QQ/resources/app/wrapper.node \
  /opt/QQ/resources/app/major.node \
  /opt/QQ/resources/app/application.asar \
  /opt/QQ/resources/app/package.json \
  /opt/QQ/resources/app/app_launcher/index.js \
  /opt/QQ/resources/app/app_launcher/launcher.js \
  > "$LOG_DIR/qq-sha256.txt" 2>/dev/null || true

MANAGER_PID=""
QQ_PID=""
XVFB_PID=""
OPENBOX_PID=""
X11VNC_PID=""
NOVNC_PID=""

 cleanup() {
   trap - TERM INT EXIT
   # 1) manager/control plane sends agent stop and closes its listeners.
   if [ -n "$MANAGER_PID" ] && kill -0 "$MANAGER_PID" 2>/dev/null; then
     lifecycle "stop_manager_requested"
     kill -TERM "$MANAGER_PID" 2>/dev/null || true
    for _ in $(seq 1 40); do
      kill -0 "$MANAGER_PID" 2>/dev/null || break
      sleep 0.1
    done
     kill -KILL "$MANAGER_PID" 2>/dev/null || true
     wait "$MANAGER_PID" 2>/dev/null || true
     lifecycle "manager_stopped"
   fi
   # 2) official QQ process (agent listener removed by manager stop above).
   if [ -n "$QQ_PID" ] && kill -0 "$QQ_PID" 2>/dev/null; then
     lifecycle "stop_qq_requested"
     kill -TERM "$QQ_PID" 2>/dev/null || true
    for _ in $(seq 1 60); do
      kill -0 "$QQ_PID" 2>/dev/null || break
      sleep 0.1
    done
     kill -KILL "$QQ_PID" 2>/dev/null || true
     wait "$QQ_PID" 2>/dev/null || true
     lifecycle "qq_stopped"
   fi
   # 3) optional VNC, then window manager/display/session bus.
   lifecycle "stop_display_stack"
   for pid in $NOVNC_PID $X11VNC_PID $OPENBOX_PID $DBUS_SESSION_BUS_PID $XVFB_PID; do
     [ -n "$pid" ] && kill -TERM "$pid" 2>/dev/null || true
   done
   rm -f "$X_LOCK" "$X_SOCKET" 2>/dev/null || true
   lifecycle "entrypoint_stopped"
 }
trap 'cleanup; exit 0' TERM INT

Xvfb "$DISPLAY" -screen 0 1280x900x24 -nolisten tcp > "$LOG_DIR/xvfb.log" 2>&1 &
XVFB_PID=$!
sleep 1
if ! pgrep -x Xvfb >/dev/null 2>&1; then
  echo "Xvfb failed to start; see $LOG_DIR/xvfb.log" >&2
  cleanup
  exit 1
fi

eval "$(dbus-launch --sh-syntax)"
export DBUS_SESSION_BUS_ADDRESS
openbox > "$LOG_DIR/openbox.log" 2>&1 &
OPENBOX_PID=$!
lifecycle "display_ready"
sleep 1
 
 if [ "${CALIGO_VNC:-0}" = "1" ]; then
  x11vnc -display "$DISPLAY" -forever -shared -nopw -localhost -listen 127.0.0.1 -rfbport 5900 \
    > "$LOG_DIR/x11vnc.log" 2>&1 &
  X11VNC_PID=$!
  websockify --web /usr/share/novnc 0.0.0.0:6080 127.0.0.1:5900 \
    > "$LOG_DIR/novnc.log" 2>&1 &
  NOVNC_PID=$!
fi

# Official headed QQ with the in-memory package.json shim; the loader chains
# the official main entry and then starts the login agent in the same process.
export LD_PRELOAD=/opt/caligo/caligo_loader.so
/opt/QQ/qq --no-sandbox >> "$LOG_DIR/qq.log" 2>&1 &
 QQ_PID=$!
echo "$QQ_PID" > "$LOG_DIR/qq.pid"
lifecycle "qq_started"

# Wait (bounded) for the injected loader/agent to report its start marker before
# starting the manager so startup order is explicit in logs.
AGENT_LOADED=0
for _ in $(seq 1 300); do
  if [ -f /run/caligo/agent-loaded ]; then
    AGENT_LOADED=1
    break
  fi
  kill -0 "$QQ_PID" 2>/dev/null || break
  sleep 0.1
done
 echo "agent_loaded_marker=$AGENT_LOADED" >> "$LOG_DIR/startup.log" 2>/dev/null || true
lifecycle "agent_loaded_marker=$AGENT_LOADED"

# Caligo manager/control plane: loopback management HTTP + audited loopback
# public-authority proxy + private agent IPC socket.
/opt/caligo/caligo-linux manage \
  --root "$CALIGO_ROOT" \
  --bind 127.0.0.1:57601 \
  --agent-socket /run/caligo/login.sock \
  --proxy-listen 0.0.0.0:57600 \
  --public-authority "${CALIGO_PUBLIC_AUTHORITY:-127.0.0.1:57600}" \
  --core-pipe-prefix /run/caligo/core \
  --onebot-http-bind 127.0.0.1:5710 \
  --onebot-ws-bind 127.0.0.1:6710 \
  --onebot-sse-bind 127.0.0.1:6711 \
  --onebot-mcp-bind 127.0.0.1:6712 \
  --onebot-http-public-bind 0.0.0.0:5700 \
  --onebot-ws-public-bind 0.0.0.0:6700 \
  --onebot-sse-public-bind 0.0.0.0:6701 \
  --onebot-mcp-public-bind 0.0.0.0:6702 \
  >> "$LOG_DIR/manager.log" 2>&1 &
 MANAGER_PID=$!
echo "$MANAGER_PID" > "$LOG_DIR/manager.pid"
lifecycle "manager_started"

MANAGER_EXIT=""
QQ_EXIT=""
while true; do
  if ! kill -0 "$MANAGER_PID" 2>/dev/null; then
    wait "$MANAGER_PID" 2>/dev/null
    MANAGER_EXIT=$?
    break
  fi
  if ! kill -0 "$QQ_PID" 2>/dev/null; then
    wait "$QQ_PID" 2>/dev/null
    QQ_EXIT=$?
    break
  fi
  sleep 0.5
done
cleanup
if [ -n "$MANAGER_EXIT" ]; then
  exit "$MANAGER_EXIT"
fi
exit "${QQ_EXIT:-1}"
