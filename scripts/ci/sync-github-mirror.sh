#!/usr/bin/env bash
set -euo pipefail

: "${FORGEJO_TOKEN:?FORGEJO_TOKEN is required}"
: "${SOURCE_SERVER:?SOURCE_SERVER is required}"
: "${SOURCE_REPOSITORY:?SOURCE_REPOSITORY is required}"
: "${SOURCE_REF:?SOURCE_REF is required}"
: "${SOURCE_COMMIT:?SOURCE_COMMIT is required}"

GH_TOKEN="${GH_SYNC_TOKEN:-${GH_RELEASE_TOKEN:-}}"
if [ -z "$GH_TOKEN" ]; then
  echo "GH_SYNC_TOKEN (or GH_RELEASE_TOKEN with Contents: write for NodeLite) is required" >&2
  exit 1
fi

TARGET_REPOSITORY="${TARGET_REPOSITORY:-$SOURCE_REPOSITORY}"
TARGET_URL="${TARGET_REMOTE_URL:-https://github.com/${TARGET_REPOSITORY}.git}"
SOURCE_URL="${SOURCE_REMOTE_URL:-${SOURCE_SERVER%/}/${SOURCE_REPOSITORY}.git}"
FETCH_TIMEOUT_SECONDS="${FETCH_TIMEOUT_SECONDS:-180}"
PUSH_TIMEOUT_SECONDS="${PUSH_TIMEOUT_SECONDS:-180}"
TARGET_PROXY_URL="${TARGET_PROXY:-${OUTBOUND_PROXY:-}}"

validate_timeout() {
  local name="$1"
  local value="$2"
  case "$value" in
    ''|*[!0-9]*)
      echo "$name must be a non-negative integer, got: $value" >&2
      exit 1
      ;;
  esac
}

validate_timeout "FETCH_TIMEOUT_SECONDS" "$FETCH_TIMEOUT_SECONDS"
validate_timeout "PUSH_TIMEOUT_SECONDS" "$PUSH_TIMEOUT_SECONDS"

WORK_DIR="$(mktemp -d "${RUNNER_TEMP:-/tmp}/nodelite-sync-XXXXXX")"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

make_askpass() {
  local script_path="$1"
  local env_var="$2"
  if [ "$env_var" != "FORGEJO_TOKEN" ] && [ "$env_var" != "GH_TOKEN" ]; then
    echo "Unsupported askpass env var: $env_var" >&2
    return 1
  fi
  cat >"$script_path" <<EOF
#!/bin/sh
case "\$1" in
  *Username*) printf '%s\n' 'x-access-token' ;;
  *Password*) printf '%s\n' "\${$env_var}" ;;
  *) printf '\n' ;;
esac
EOF
  chmod 700 "$script_path"
}

SOURCE_ASKPASS="$WORK_DIR/askpass-source.sh"
TARGET_ASKPASS="$WORK_DIR/askpass-target.sh"
make_askpass "$SOURCE_ASKPASS" "FORGEJO_TOKEN"
make_askpass "$TARGET_ASKPASS" "GH_TOKEN"

export FORGEJO_TOKEN
export GH_TOKEN
export GIT_TERMINAL_PROMPT=0

git init -q --bare "$WORK_DIR/repo.git"

run_with_timeout() {
  local seconds="$1"
  local label="$2"
  shift 2
  local rc=0
  if [ "$seconds" -gt 0 ] && command -v timeout >/dev/null 2>&1; then
    timeout --signal=TERM "$seconds" "$@" || rc=$?
  else
    "$@" || rc=$?
  fi
  if [ "$rc" -eq 124 ]; then
    echo "Timed out after ${seconds}s during ${label}" >&2
  fi
  return "$rc"
}

# Abort stalled TCP streams (~3-18 KiB/s observed on akyuu.leeinx.com) early and
# alternate between direct and OUTBOUND_PROXY routes on retry.
run_source_git_once() {
  local mode="$1"
  shift
  if [ "$mode" = "direct" ]; then
    run_with_timeout "$FETCH_TIMEOUT_SECONDS" "Forgejo git $1 (direct)" \
      env -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY \
          -u http_proxy -u https_proxy -u all_proxy \
          GIT_ASKPASS="$SOURCE_ASKPASS" GIT_TERMINAL_PROMPT=0 \
          git -c http.proxy= -c http.noProxy='*' \
              -c http.lowSpeedLimit=8192 -c http.lowSpeedTime=30 \
              -C "$WORK_DIR/repo.git" "$@"
  else
    run_with_timeout "$FETCH_TIMEOUT_SECONDS" "Forgejo git $1 (proxy)" \
      env -u NO_PROXY -u no_proxy \
          GIT_ASKPASS="$SOURCE_ASKPASS" GIT_TERMINAL_PROMPT=0 \
          git -c "http.proxy=${OUTBOUND_PROXY}" -c http.noProxy= \
              -c http.lowSpeedLimit=8192 -c http.lowSpeedTime=30 \
              -C "$WORK_DIR/repo.git" "$@"
  fi
}

run_source_git() {
  local modes=("direct")
  if [ -n "${OUTBOUND_PROXY:-}" ]; then
    modes+=("proxy" "direct")
  else
    modes+=("direct")
  fi

  local attempt=0
  local rc=1
  local mode
  for mode in "${modes[@]}"; do
    attempt=$((attempt + 1))
    if run_source_git_once "$mode" "$@"; then
      return 0
    else
      rc=$?
    fi
    if [ "$attempt" -lt "${#modes[@]}" ]; then
      echo "Forgejo git $1 ($mode) failed with exit $rc; retrying..." >&2
    fi
  done
  return "$rc"
}

TARGET_GIT_ARGS=()
if [ -n "$TARGET_PROXY_URL" ]; then
  TARGET_GIT_ARGS=(-c "http.proxy=${TARGET_PROXY_URL}")
fi

run_target_git() {
  run_with_timeout "$PUSH_TIMEOUT_SECONDS" "target git $1" \
    env GIT_ASKPASS="$TARGET_ASKPASS" GIT_TERMINAL_PROMPT=0 \
        git ${TARGET_GIT_ARGS[@]+"${TARGET_GIT_ARGS[@]}"} -C "$WORK_DIR/repo.git" "$@"
}

# Pre-seed existing history from GitHub via OUTBOUND_PROXY (~8s) so Forgejo only
# needs to transfer the incremental commit delta rather than the full 37 MiB pack.
preseed_target_history() {
  echo "Pre-seeding base objects from target remote..."
  if ! run_target_git fetch --no-tags "$TARGET_URL" "refs/heads/main:refs/target-cache/main"; then
    echo "Target pre-seed unavailable; continuing with full Forgejo fetch" >&2
  fi
}

clear_target_cache() {
  git -C "$WORK_DIR/repo.git" update-ref -d refs/target-cache/main 2>/dev/null || true
}

case "$SOURCE_REF" in
  refs/heads/main)
    preseed_target_history
    echo "Fetching refs/heads/main from Forgejo..."
    run_source_git fetch --no-tags --progress "$SOURCE_URL" "refs/heads/main:refs/heads/main"
    clear_target_cache
    FETCHED_SHA="$(git -C "$WORK_DIR/repo.git" rev-parse refs/heads/main)"
    if [ "$FETCHED_SHA" != "$SOURCE_COMMIT" ]; then
      echo "Fetched main ($FETCHED_SHA) differs from workflow commit ($SOURCE_COMMIT); pushing exact $SOURCE_COMMIT instead"
      if ! git -C "$WORK_DIR/repo.git" cat-file -e "${SOURCE_COMMIT}^{commit}" 2>/dev/null; then
        run_source_git fetch --no-tags --progress "$SOURCE_URL" "$SOURCE_COMMIT"
      fi
      PUSH_SPEC="$SOURCE_COMMIT:refs/heads/main"
    else
      PUSH_SPEC="refs/heads/main:refs/heads/main"
    fi
    echo "Pushing main (non-pruning, fast-forward only) to target remote..."
    run_target_git push "$TARGET_URL" "$PUSH_SPEC"
    ;;
  refs/tags/*)
    preseed_target_history
    echo "Fetching $SOURCE_REF from Forgejo..."
    run_source_git fetch --no-tags --progress "$SOURCE_URL" "$SOURCE_REF:$SOURCE_REF"
    clear_target_cache
    echo "Pushing $SOURCE_REF (non-pruning) to target remote..."
    run_target_git push "$TARGET_URL" "$SOURCE_REF:$SOURCE_REF"
    ;;
  *)
    echo "Skipping unsupported ref: $SOURCE_REF (only refs/heads/main and refs/tags/* are synced)"
    exit 0
    ;;
esac

echo "Non-pruning sync complete for $SOURCE_REF"
