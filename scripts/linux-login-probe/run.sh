#!/bin/bash
# Caligo Linux headed-login research probe host helper (research-only).
#
# Subcommands:
#   run.sh build <official-qq.deb>
#   run.sh start <run-dir> [--data-dir DIR] [--account UIN] [--request-qr] [--vnc]
#                           [--hostname NAME] [--container NAME]
#                           --confirm-designated-test-instance
#   run.sh status <run-dir>
#   run.sh control <run-dir> <refresh|login-list|machine-guid|stop>...
#   run.sh shot <run-dir> <name.png>
#   run.sh stop <run-dir>
#
# All run/data directories must be under ignored local-evidence/. The official
# QQ package hash is pinned; unknown builds are rejected.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_RAW="$(cd "$SCRIPT_DIR/../.." && pwd)"
if command -v cygpath >/dev/null 2>&1; then
  ROOT="$(cygpath -m "$ROOT_RAW")"
else
  ROOT="$ROOT_RAW"
fi
IMAGE="caligo-linux-login-probe:3.2.36-55723"
QQ_VERSION="3.2.36-55723"
QQ_DEB_NAME="QQ_3.2.36_261216_amd64_01.deb"
QQ_DEB_SHA256="68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c"
IMAGE_CONTEXT="$ROOT/local-evidence/linux-login-probe-image-context"

die() { echo "ERROR: $*" >&2; exit 1; }
need_docker() { command -v docker >/dev/null 2>&1 || die "docker not found"; docker info >/dev/null 2>&1 || die "docker daemon is not running"; }

to_docker_path() {
  local p="$1"
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -m "$p"
  else
    printf '%s\n' "$p"
  fi
}

abs_existing_dir() {
  local p="$1"
  mkdir -p "$p"
  local abs
  abs="$(cd "$p" && pwd)"
  to_docker_path "$abs"
}

abs_path_out() {
  local p="$1"
  case "$p" in
    /*|[A-Za-z]:*) ;;
    *) p="$ROOT/$p" ;;
  esac
  mkdir -p "$(dirname "$p")"
  local dir base
  dir="$(cd "$(dirname "$p")" && pwd)"
  base="$(basename "$p")"
  to_docker_path "$dir/$base"
}

lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }

require_under_local_evidence() {
  local p="$1" le
  le="$(lower "$ROOT/local-evidence")"
  case "$(lower "$p")" in
    "$le"/*) ;;
    *) die "path must be under ignored local-evidence/: $p" ;;
  esac
}

container_name_for_dir() {
  local name_file="$1/container.txt"
  [ -f "$name_file" ] || die "missing $name_file; was start run for this directory?"
  cat "$name_file"
}

summary_node() {
  local file="$1"
  if command -v node >/dev/null 2>&1 && [ -f "$file" ]; then
    node -e '
      const fs=require("fs");
      const r=JSON.parse(fs.readFileSync(process.argv[1],"utf8"));
      console.log(JSON.stringify({
        status:r.status, stage:r.stage, phase:r.state&&r.state.phase,
        detail:r.state&&r.state.detail, qr_seen:r.state&&r.state.qr_seen,
        event_count:r.state&&r.state.event_count,
        callback_counts:r.callback_counts,
        listener:r.listener, stop:r.stop,
        controls:(r.controls||[]).map(c=>({op:c.op,result:c.result&&c.result.type?c.result.type:(c.result&&c.result.stop_probe?c.result.stop_probe:undefined)}))
      },null,2));
    ' "$file"
  else
    echo "(node not available; see $file)"
  fi
}

cmd_build() {
  need_docker
  local deb="${1:-}"
  [ -n "$deb" ] || die "usage: run.sh build <official-qq.deb>"
  if [ ! -f "$deb" ]; then
    deb="$ROOT/$deb"
  fi
  [ -f "$deb" ] || die "QQ deb not found: $deb"
  local actual
  actual="$(sha256sum "$deb" | awk '{print $1}')"
  [ "$actual" = "$QQ_DEB_SHA256" ] || die "QQ deb SHA-256 mismatch: expected $QQ_DEB_SHA256 got $actual"
  rm -rf "$IMAGE_CONTEXT"
  mkdir -p "$IMAGE_CONTEXT"
  cp "$SCRIPT_DIR/Dockerfile" "$SCRIPT_DIR/caligo_loader.c" "$SCRIPT_DIR/probe-loader.js" \
     "$SCRIPT_DIR/probe-agent.js" "$SCRIPT_DIR/entrypoint.sh" "$IMAGE_CONTEXT/"
  cp "$deb" "$IMAGE_CONTEXT/$QQ_DEB_NAME"
  echo "Building $IMAGE from pinned base and QQ deb $QQ_DEB_SHA256"
  docker build -t "$IMAGE" -f "$IMAGE_CONTEXT/Dockerfile" "$IMAGE_CONTEXT"
  rm -rf "$IMAGE_CONTEXT"
  docker image inspect "$IMAGE" --format 'image_id={{.Id}}' || true
}

cmd_start() {
  need_docker
  local run_dir_arg="" data_dir_arg="" account="" request_qr=0 vnc=0
  local hostname="caligo-qq-probe" container="" confirm=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --data-dir) data_dir_arg="${2:-}"; shift 2 ;;
      --account) account="${2:-}"; shift 2 ;;
      --request-qr) request_qr=1; shift ;;
      --vnc) vnc=1; shift ;;
      --hostname) hostname="${2:-}"; shift 2 ;;
      --container) container="${2:-}"; shift 2 ;;
      --confirm-designated-test-instance) confirm=1; shift ;;
      -*) die "unknown option $1" ;;
      *) if [ -z "$run_dir_arg" ]; then run_dir_arg="$1"; shift; else die "unexpected argument $1"; fi ;;
    esac
  done
  [ -n "$run_dir_arg" ] || die "usage: run.sh start <run-dir> ... --confirm-designated-test-instance"
  [ "$confirm" = 1 ] || die "pass --confirm-designated-test-instance after verifying the fresh designated container."
  [ -n "$account" ] && {
    [[ "$account" =~ ^[1-9][0-9]{0,19}$ ]] || die "--account must be a positive decimal UIN"
  }
  [[ "$hostname" =~ ^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$ ]] || die "invalid hostname"
  docker image inspect "$IMAGE" >/dev/null 2>&1 || die "image $IMAGE missing; run build first"

  local run_dir data_dir
  run_dir="$(abs_path_out "$run_dir_arg")"
  if [ -n "$data_dir_arg" ]; then
    data_dir="$(abs_existing_dir "$data_dir_arg")"
  else
    data_dir="$(abs_existing_dir "$(dirname "$run_dir_arg")/qq-home")"
  fi
  require_under_local_evidence "$run_dir"
  require_under_local_evidence "$data_dir"
  mkdir -p "$run_dir" "$data_dir"
  [ ! -e "$run_dir/probe-result.json" ] || die "run dir already has probe-result.json; use a new generation directory"
  [ ! -e "$run_dir/control.txt" ] || die "run dir already has control.txt; use a new generation directory"
  if [ -z "$container" ]; then
    local slug
    slug="$(basename "$run_dir" | tr '[:upper:]' '[:lower:]' | sed 's/[^a-z0-9_.-]/-/g; s/^-*//; s/-*$//')"
    slug="${slug:-gen}"
    container="caligo-linux-login-probe-$slug"
  fi
  [[ "$container" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$ ]] || die "invalid container name"
  if docker ps -a --format '{{.Names}}' | grep -qx "$container"; then
    die "container $container already exists; stop/remove it or use --container"
  fi

  local args=(
    run -d --name "$container" --hostname "$hostname" --shm-size=1g
    -e CALIGO_PROBE_DIR=/probe
    -v "$run_dir:/probe"
    -v "$data_dir:/home/qq"
  )
  if [ -n "$account" ]; then
    args+=(-e "CALIGO_PROBE_ACCOUNT=$account")
  fi
  if [ "$request_qr" = 1 ]; then
    args+=(-e CALIGO_PROBE_REQUEST_QR=1)
  fi
  if [ "$vnc" = 1 ]; then
    args+=(-e CALIGO_PROBE_VNC=1 -p 127.0.0.1:6080:6080)
  fi
  args+=("$IMAGE")
  local container_id
  container_id="$(docker "${args[@]}")"
  printf '%s\n' "$container" > "$run_dir/container.txt"
  printf '%s\n' "$container_id" > "$run_dir/container-id.txt"

  local image_id deb_sha qq_sha_line
  image_id="$(docker image inspect "$IMAGE" --format '{{.Id}}')"
  deb_sha="$QQ_DEB_SHA256"
  local captured_at
  captured_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  cat > "$run_dir/metadata.private.json" <<EOF
{
  "schema": 1,
  "captured_at_utc": "$captured_at",
  "run_dir": "$run_dir",
  "data_dir": "$data_dir",
  "container": "$container",
  "container_id": "$container_id",
  "image": "$IMAGE",
  "image_id": "$image_id",
  "hostname": "$hostname",
  "account_arg_supplied": $([ -n "$account" ] && echo true || echo false),
  "request_qr": $([ "$request_qr" = 1 ] && echo true || echo false),
  "vnc": $([ "$vnc" = 1 ] && echo true || echo false),
  "confirm_designated_test_instance": true,
  "qq_deb": "$QQ_DEB_NAME",
  "qq_deb_sha256": "$deb_sha",
  "qq_package_version": "$QQ_VERSION",
  "qq_modules_sha256_file": "qq-sha256.txt",
  "probe_result": "probe-result.json"
}
EOF

  # Wait briefly for the agent result (pre-login window) without treating a
  # timeout as failure; the operator can inspect later.
  local i
  for i in $(seq 1 40); do
    [ -f "$run_dir/probe-result.json" ] && break
    sleep 0.5
  done
  [ -f "$run_dir/qq-sha256.txt" ] || sleep 1
  echo "container=$container container_id=$container_id run_dir=$run_dir data_dir=$data_dir"
  if [ "$vnc" = 1 ]; then
    echo "noVNC (loopback only): http://127.0.0.1:6080/vnc.html"
  fi
  if [ -f "$run_dir/probe-result.json" ]; then
    summary_node "$run_dir/probe-result.json"
  else
    echo "probe-result.json not written yet; check $run_dir/qq.log and $run_dir/agent.log"
  fi
}

cmd_status() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh status <run-dir>"
  local abs
  abs="$(abs_existing_dir "$run_dir")"
  local name
  name="$(container_name_for_dir "$abs")"
  docker ps -a --filter "name=^/${name}$" --format 'container={{.Names}} status={{.Status}}' || true
  if [ -f "$abs/probe-result.json" ]; then
    summary_node "$abs/probe-result.json"
  else
    echo "no probe-result.json in $abs"
  fi
}

cmd_control() {
  local run_dir="${1:-}"
  shift || true
  [ -n "$run_dir" ] && [ $# -gt 0 ] || die "usage: run.sh control <run-dir> <refresh|login-list|machine-guid|stop>..."
  local abs
  abs="$(abs_existing_dir "$run_dir")"
  local name
  name="$(container_name_for_dir "$abs")"
  local cmd
  for cmd in "$@"; do
    case "$cmd" in
      refresh|login-list|machine-guid|stop) ;;
      *) die "unsupported control command: $cmd" ;;
    esac
  done
  for cmd in "$@"; do
    printf '%s\n' "$cmd" >> "$abs/control.txt"
  done
  echo "queued: $* -> $abs/control.txt"
}

cmd_shot() {
  local run_dir="${1:-}" file="${2:-}" area="${3:-}"
  [ -n "$run_dir" ] && [ -n "$file" ] || die "usage: run.sh shot <run-dir> <name.png> [x,y,w,h]"
  [[ "$file" =~ ^[A-Za-z0-9._-]+\.png$ ]] || die "screenshot name must match ^[A-Za-z0-9._-]+\\.png$"
  if [ -n "$area" ]; then
    [[ "$area" =~ ^[0-9]+,[0-9]+,[0-9]+,[0-9]+$ ]] || die "area must be x,y,w,h"
  fi
  local abs
  abs="$(abs_existing_dir "$run_dir")"
  local name
  name="$(container_name_for_dir "$abs")"
  if [ -n "$area" ]; then
    docker exec -u qq -e DISPLAY=:99 "$name" scrot -o -a "$area" "/probe/$file"
  else
    docker exec -u qq -e DISPLAY=:99 "$name" scrot -o "/probe/$file"
  fi
  echo "$abs/$file"
}

cmd_stop() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh stop <run-dir>"
  local abs
  abs="$(abs_existing_dir "$run_dir")"
  local name
  name="$(container_name_for_dir "$abs")"
  printf 'stop\n' >> "$abs/control.txt" 2>/dev/null || true
  local i stopped=0
  for i in $(seq 1 20); do
    if [ -f "$abs/probe-result.json" ] && grep -q '"status": "stopped"' "$abs/probe-result.json" 2>/dev/null; then
      stopped=1
      break
    fi
    sleep 0.5
  done
  if [ "$stopped" = 1 ]; then
    echo "probe stop observed in $abs/probe-result.json"
  else
    echo "probe stop not observed within wait; stopping container"
  fi
  docker stop -t 10 "$name" >/dev/null || true
  echo "container stopped: $name"
  if [ -f "$abs/probe-result.json" ]; then
    summary_node "$abs/probe-result.json"
  fi
}

sub="${1:-}"
[ $# -gt 0 ] && shift || true
case "$sub" in
  build) cmd_build "$@" ;;
  start) cmd_start "$@" ;;
  status) cmd_status "$@" ;;
  control) cmd_control "$@" ;;
  shot) cmd_shot "$@" ;;
  stop) cmd_stop "$@" ;;
  *) die "usage: run.sh build|start|status|control|shot|stop ..." ;;
esac
