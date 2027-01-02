#!/bin/bash
# Caligo Linux headed-login control-plane host helper (issue #42, P2).
#
# Subcommands:
#   run.sh build <official-qq.deb>
#   run.sh start <run-dir> --account <uin> [--data-volume NAME | --data-dir DIR]
#                          [--caligo-volume NAME | --caligo-dir DIR]
#                          [--public-port 57600] [--vnc] [--hostname NAME]
#                          [--container NAME] --confirm-designated-test-instance
#   run.sh status <run-dir>
#   run.sh token <run-dir>
#   run.sh logs <run-dir> [lines]
#   run.sh evidence <run-dir>
#   run.sh stop <run-dir>
#   run.sh rm <run-dir>
#
# The management HTTP listener stays loopback-only inside the container; the
# browser port is mapped to host 127.0.0.1 only. Run/data directories must be
# under ignored local-evidence/. The official QQ deb hash is pinned.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_RAW="$(cd "$SCRIPT_DIR/../.." && pwd)"
if command -v cygpath >/dev/null 2>&1; then
  ROOT="$(cygpath -m "$ROOT_RAW")"
else
  ROOT="$ROOT_RAW"
fi
IMAGE="caligo-docker-package:3.2.36-55723"
QQ_VERSION="3.2.36-55723"
QQ_DEB_NAME="QQ_3.2.36_261216_amd64_01.deb"
QQ_DEB_SHA256="68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c"
IMAGE_CONTEXT="$ROOT/local-evidence/linux-login-image-context"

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

cmd_build() {
  need_docker
  local deb="${1:-}"
  [ -n "$deb" ] || die "usage: run.sh build <official-qq.deb>"
  if [ ! -f "$deb" ]; then deb="$ROOT/$deb"; fi
  [ -f "$deb" ] || die "QQ deb not found: $deb"
  local actual
  actual="$(sha256sum "$deb" | awk '{print $1}')"
  [ "$actual" = "$QQ_DEB_SHA256" ] || die "QQ deb SHA-256 mismatch: expected $QQ_DEB_SHA256 got $actual"
  rm -rf "$IMAGE_CONTEXT"
  mkdir -p "$IMAGE_CONTEXT"
  cp "$SCRIPT_DIR/Dockerfile" "$SCRIPT_DIR/caligo_loader.c" "$SCRIPT_DIR/login-loader.js" \
      "$SCRIPT_DIR/login-agent.js" "$SCRIPT_DIR/bridge-agent.js" "$SCRIPT_DIR/entrypoint.sh" "$IMAGE_CONTEXT/"
  cp -R "$SCRIPT_DIR/rust-silk" "$IMAGE_CONTEXT/rust-silk"
  cp "$ROOT_RAW/crates/caligo-bridge/src/login_observer.js" "$IMAGE_CONTEXT/login_observer.js"
  cp "$ROOT_RAW/docs/contracts/linux-qq-3.2.36-55723.manifest.json" "$IMAGE_CONTEXT/linux-qq-manifest.json"
  mkdir -p "$IMAGE_CONTEXT/docs/contracts"
  cp "$ROOT_RAW/docs/contracts/linux-qq-3.2.36-55723.manifest.json" \
     "$IMAGE_CONTEXT/docs/contracts/linux-qq-3.2.36-55723.manifest.json"
  cp "$deb" "$IMAGE_CONTEXT/$QQ_DEB_NAME"
  cp "$ROOT_RAW/Cargo.toml" "$ROOT_RAW/Cargo.lock" "$IMAGE_CONTEXT/"
  mkdir -p "$IMAGE_CONTEXT/crates"
  cp -R "$ROOT_RAW/crates/." "$IMAGE_CONTEXT/crates/"
  echo "Building $IMAGE from pinned bases and QQ deb $QQ_DEB_SHA256"
  local build_args=()
  if [ -n "${CALIGO_APT_MIRROR:-}" ]; then
    build_args+=(--build-arg "APT_MIRROR=$CALIGO_APT_MIRROR")
  fi
  docker build "${build_args[@]}" -t "$IMAGE" -f "$IMAGE_CONTEXT/Dockerfile" "$IMAGE_CONTEXT"
  rm -rf "$IMAGE_CONTEXT"
  docker image inspect "$IMAGE" --format 'image_id={{.Id}}' || true
}

cmd_start() {
  need_docker
  local run_dir_arg="" account="" data_volume="" data_dir_arg="" caligo_volume="" caligo_dir_arg=""
  local public_port=57600 vnc=0 hostname="caligo-qq-login" container="" confirm=0
  local onebot_http_port="" onebot_ws_port="" onebot_sse_port="" onebot_mcp_port=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --account) account="${2:-}"; shift 2 ;;
      --data-volume) data_volume="${2:-}"; shift 2 ;;
      --data-dir) data_dir_arg="${2:-}"; shift 2 ;;
      --caligo-volume) caligo_volume="${2:-}"; shift 2 ;;
      --caligo-dir) caligo_dir_arg="${2:-}"; shift 2 ;;
      --public-port) public_port="${2:-}"; shift 2 ;;
      --onebot-http-port) onebot_http_port="${2:-}"; shift 2 ;;
      --onebot-ws-port) onebot_ws_port="${2:-}"; shift 2 ;;
      --onebot-sse-port) onebot_sse_port="${2:-}"; shift 2 ;;
      --onebot-mcp-port) onebot_mcp_port="${2:-}"; shift 2 ;;
      --vnc) vnc=1; shift ;;
      --hostname) hostname="${2:-}"; shift 2 ;;
      --container) container="${2:-}"; shift 2 ;;
      --confirm-designated-test-instance) confirm=1; shift ;;
      -*) die "unknown option $1" ;;
      *) if [ -z "$run_dir_arg" ]; then run_dir_arg="$1"; shift; else die "unexpected argument $1"; fi ;;
    esac
  done
  [ -n "$run_dir_arg" ] || die "usage: run.sh start <run-dir> --account <uin> ... --confirm-designated-test-instance"
  [ "$confirm" = 1 ] || die "pass --confirm-designated-test-instance after verifying the designated test instance."
  [[ "$account" =~ ^[1-9][0-9]{0,19}$ ]] || die "--account must be a positive decimal QQ uin"
  [[ "$public_port" =~ ^[0-9]+$ ]] && [ "$public_port" -ge 1 ] && [ "$public_port" -le 65535 ] || die "invalid --public-port"
  for pair in "http:$onebot_http_port" "ws:$onebot_ws_port" "sse:$onebot_sse_port" "mcp:$onebot_mcp_port"; do
    local label="${pair%%:*}" port="${pair#*:}"
    [ -z "$port" ] && continue
    [[ "$port" =~ ^[0-9]+$ ]] && [ "$port" -ge 1 ] && [ "$port" -le 65535 ] || die "invalid --onebot-$label-port"
  done
  [[ "$hostname" =~ ^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$ ]] || die "invalid hostname"
  docker image inspect "$IMAGE" >/dev/null 2>&1 || die "image $IMAGE missing; run build first"

  local run_dir
  run_dir="$(abs_path_out "$run_dir_arg")"
  require_under_local_evidence "$run_dir"
  mkdir -p "$run_dir"
  [ ! -e "$run_dir/metadata.private.json" ] || die "run dir already has metadata; use a new generation directory"
  if [ -z "$container" ]; then
    local slug
    slug="$(basename "$run_dir" | tr '[:upper:]' '[:lower:]' | sed 's/[^a-z0-9_.-]/-/g; s/^-*//; s/-*$//')"
    slug="${slug:-gen}"
    container="caligo-linux-login-$slug"
  fi
  [[ "$container" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$ ]] || die "invalid container name"
  if docker ps -a --format '{{.Names}}' | grep -qx "$container"; then
    die "container $container already exists; remove it or use --container"
  fi
  if [ -n "$data_dir_arg" ] && [ -n "$data_volume" ]; then die "choose one of --data-dir or --data-volume"; fi
  if [ -n "$caligo_dir_arg" ] && [ -n "$caligo_volume" ]; then die "choose one of --caligo-dir or --caligo-volume"; fi
  [ -n "$data_volume" ] || [ -n "$data_dir_arg" ] || data_volume="caligo-qq-home"
  [ -n "$caligo_volume" ] || [ -n "$caligo_dir_arg" ] || caligo_volume="caligo-linux-data"

  local args=(
    run -d --name "$container" --hostname "$hostname" --shm-size=1g
    -e "CALIGO_ACCOUNT=$account"
    -e "CALIGO_PUBLIC_AUTHORITY=127.0.0.1:$public_port"
    -p "127.0.0.1:$public_port:57600"
  )
  if [ -n "$data_dir_arg" ]; then
    local data_dir
    data_dir="$(abs_existing_dir "$data_dir_arg")"
    require_under_local_evidence "$data_dir"
    args+=(-v "$data_dir:/home/qq")
  else
    args+=(-v "$data_volume:/home/qq")
  fi
  if [ -n "$caligo_dir_arg" ]; then
    local caligo_dir
    caligo_dir="$(abs_existing_dir "$caligo_dir_arg")"
    require_under_local_evidence "$caligo_dir"
    args+=(-v "$caligo_dir:/var/lib/caligo")
  else
    args+=(-v "$caligo_volume:/var/lib/caligo")
  fi
  if [ -n "$onebot_http_port" ]; then args+=(-p "127.0.0.1:$onebot_http_port:5700"); fi
  if [ -n "$onebot_ws_port" ]; then args+=(-p "127.0.0.1:$onebot_ws_port:6700"); fi
  if [ -n "$onebot_sse_port" ]; then args+=(-p "127.0.0.1:$onebot_sse_port:6701"); fi
  if [ -n "$onebot_mcp_port" ]; then args+=(-p "127.0.0.1:$onebot_mcp_port:6702"); fi
  if [ "$vnc" = 1 ]; then
    args+=(-e CALIGO_VNC=1 -p 127.0.0.1:6080:6080)
  fi
  args+=("$IMAGE")
  local container_id
  container_id="$(docker "${args[@]}")"
  printf '%s\n' "$container" > "$run_dir/container.txt"
  printf '%s\n' "$container_id" > "$run_dir/container-id.txt"
  local image_id captured_at
  image_id="$(docker image inspect "$IMAGE" --format '{{.Id}}')"
  captured_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  local data_mount caligo_mount
  if [ -n "$data_dir_arg" ]; then data_mount="bind:$data_dir_arg"; else data_mount="volume:$data_volume"; fi
  if [ -n "$caligo_dir_arg" ]; then caligo_mount="bind:$caligo_dir_arg"; else caligo_mount="volume:$caligo_volume"; fi
  cat > "$run_dir/metadata.private.json" <<EOF
{
  "schema": 1,
  "captured_at_utc": "$captured_at",
  "run_dir": "$run_dir",
  "container": "$container",
  "container_id": "$container_id",
  "image": "$IMAGE",
  "image_id": "$image_id",
  "hostname": "$hostname",
  "timezone": "UTC",
  "user": "qq (uid 1000)",
   "public_port": $public_port,
   "onebot_http_port": ${onebot_http_port:-null},
   "onebot_ws_port": ${onebot_ws_port:-null},
   "onebot_sse_port": ${onebot_sse_port:-null},
   "onebot_mcp_port": ${onebot_mcp_port:-null},
   "vnc": $([ "$vnc" = 1 ] && echo true || echo false),
  "confirm_designated_test_instance": true,
  "qq_volume": "$data_mount",
  "caligo_volume": "$caligo_mount",
  "qq_deb": "$QQ_DEB_NAME",
  "qq_deb_sha256": "$QQ_DEB_SHA256",
  "qq_package_version": "$QQ_VERSION"
}
EOF
  # Wait for the container healthcheck (agent connected + loopback manager).
  local health="starting" i
  for i in $(seq 1 90); do
    health="$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$container" 2>/dev/null || echo unknown)"
    [ "$health" = "healthy" ] && break
    sleep 0.5
  done
  echo "container=$container container_id=$container_id health=$health"
  echo "browser (host loopback only): http://127.0.0.1:$public_port/"
  echo "token: bash scripts/linux-login/run.sh token $run_dir_arg"
  if [ "$vnc" = 1 ]; then
    echo "noVNC (host loopback only): http://127.0.0.1:6080/vnc.html"
  fi
}

cmd_status() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh status <run-dir>"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  docker ps -a --filter "name=^/${name}$" --format 'container={{.Names}} status={{.Status}}' || true
  docker inspect --format 'health={{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name" 2>/dev/null || true
  docker exec "$name" /opt/caligo/caligo-linux healthcheck --root /var/lib/caligo --bind 127.0.0.1:57601 --require-agent || true
}

cmd_token() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh token <run-dir>"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  docker exec "$name" cat /var/lib/caligo/management.token
  echo
}

cmd_logs() {
  local run_dir="${1:-}" lines="${2:-120}"
  [ -n "$run_dir" ] || die "usage: run.sh logs <run-dir> [lines]"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  docker logs --tail "$lines" "$name" 2>&1 || true
  docker exec "$name" sh -c 'tail -n 80 /var/lib/caligo/logs/manager.log 2>/dev/null; echo ---; tail -n 80 /var/lib/caligo/logs/startup.log 2>/dev/null' || true
}

cmd_evidence() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh evidence <run-dir>"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  mkdir -p "$abs/logs" "$abs/journal"
  docker exec "$name" /opt/caligo/caligo-linux healthcheck --root /var/lib/caligo --bind 127.0.0.1:57601 --require-agent > "$abs/healthcheck.txt" 2>&1 || true
  docker cp "$name:/var/lib/caligo/logs/." "$abs/logs/" >/dev/null 2>&1 || true
  docker cp "$name:/var/lib/caligo/journal/login-events.jsonl" "$abs/journal/login-events.jsonl" >/dev/null 2>&1 || true
  docker inspect "$name" --format '{{json .State.Health}}' > "$abs/health.json" 2>/dev/null || true
  echo "evidence copied to $abs (logs, journal, health; no token/config copied)"
}

cmd_stop() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh stop <run-dir>"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  docker stop -t 20 "$name" >/dev/null || true
  echo "container stopped: $name"
}

cmd_rm() {
  local run_dir="${1:-}"
  [ -n "$run_dir" ] || die "usage: run.sh rm <run-dir>"
  local abs name
  abs="$(abs_existing_dir "$run_dir")"
  name="$(container_name_for_dir "$abs")"
  docker rm -f "$name" >/dev/null 2>&1 || true
  echo "container removed: $name (volumes preserved)"
}

sub="${1:-}"
[ $# -gt 0 ] && shift || true
case "$sub" in
  build) cmd_build "$@" ;;
  start) cmd_start "$@" ;;
  status) cmd_status "$@" ;;
  token) cmd_token "$@" ;;
  logs) cmd_logs "$@" ;;
  evidence) cmd_evidence "$@" ;;
  stop) cmd_stop "$@" ;;
  rm) cmd_rm "$@" ;;
  *) die "usage: run.sh build|start|status|token|logs|evidence|stop|rm ..." ;;
esac
