#!/usr/bin/env bash
set -uo pipefail

: "${FORGEJO_TOKEN:?FORGEJO_TOKEN is required}"
: "${SOURCE_SERVER:?SOURCE_SERVER is required}"
: "${SOURCE_REPOSITORY:?SOURCE_REPOSITORY is required}"

SOURCE_URL="${SOURCE_SERVER%/}/${SOURCE_REPOSITORY}.git"
WORK_DIR="$(mktemp -d "${RUNNER_TEMP:-/tmp}/nodelite-fetch-diagnostic-XXXXXX")"
trap 'rm -r -- "$WORK_DIR"' EXIT
ASKPASS="$WORK_DIR/askpass.sh"
cat >"$ASKPASS" <<'ASKPASS_EOF'
#!/bin/sh
case "$1" in
  *Username*) printf '%s\n' 'x-access-token' ;;
  *Password*) printf '%s\n' "$FORGEJO_TOKEN" ;;
  *) printf '\n' ;;
esac
ASKPASS_EOF
chmod 700 "$ASKPASS"

if [[ -n "${ARCHIVE_PROXY:-}" ]]; then
  echo "Proxy configured: yes (value withheld)"
else
  echo "Proxy configured: no"
fi

run_git() {
  local mode="$1" limit="$2"
  shift 2
  if [[ "$mode" == proxy ]]; then
    timeout --signal=TERM "$limit" env \
      GIT_ASKPASS="$ASKPASS" GIT_TERMINAL_PROMPT=0 \
      git -c "http.proxy=${ARCHIVE_PROXY}" "$@"
  else
    timeout --signal=TERM "$limit" env \
      -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY \
      -u http_proxy -u https_proxy -u all_proxy \
      GIT_ASKPASS="$ASKPASS" GIT_TERMINAL_PROMPT=0 \
      git -c http.proxy= -c http.noProxy='*' "$@"
  fi
}

test_ls_remote() {
  local mode="$1" start elapsed rc log
  log="$WORK_DIR/$mode-ls-remote.log"
  start=$SECONDS
  run_git "$mode" 60 ls-remote "$SOURCE_URL" refs/heads/main >"$log" 2>&1
  rc=$?
  elapsed=$((SECONDS - start))
  printf '[%s ls-remote] elapsed=%ss exit=%s' "$mode" "$elapsed" "$rc"
  if [[ "$rc" -eq 0 ]]; then
    printf ' result=success\n'
  elif [[ "$rc" -eq 124 ]]; then
    printf ' result=timeout(limit=60s)\n'
  elif grep -qiE 'authentication failed|http basic: access denied|invalid username or password|could not read username' "$log"; then
    printf ' result=authentication-failed\n'
  elif grep -qiE 'could not resolve proxy|connect tunnel failed' "$log"; then
    printf ' result=proxy-connection-failed\n'
  elif grep -qiE 'failed to connect|connection timed out|operation timed out' "$log"; then
    printf ' result=connection-failed\n'
  else
    printf ' result=git-error(stderr-withheld)\n'
  fi
}

test_fetch() {
  local mode="$1" start elapsed rc bare log
  bare="$WORK_DIR/$mode.git"
  log="$WORK_DIR/$mode.log"
  git init --bare "$bare" >/dev/null 2>&1 || return 1
  start=$SECONDS
  run_git "$mode" 300 -C "$bare" fetch --no-tags --progress "$SOURCE_URL" \
    refs/heads/main:refs/heads/main >"$log" 2>&1
  rc=$?
  elapsed=$((SECONDS - start))

  printf '\n[%s] elapsed=%ss exit=%s' "$mode" "$elapsed" "$rc"
  if [[ "$rc" -eq 0 ]]; then
    printf ' result=success sha=%s\n' "$(git -C "$bare" rev-parse refs/heads/main)"
  elif [[ "$rc" -eq 124 ]]; then
    printf ' result=timeout(limit=300s)\n'
  elif grep -qiE 'authentication failed|http basic: access denied|invalid username or password' "$log"; then
    printf ' result=authentication-rejected\n'
  elif grep -qiE 'could not resolve proxy|connect tunnel failed' "$log"; then
    printf ' result=proxy-connection-failed\n'
  elif grep -qiE 'failed to connect|connection timed out|operation timed out' "$log"; then
    printf ' result=connection-failed\n'
  else
    printf ' result=git-error(stderr-withheld)\n'
  fi

  tr '\r' '\n' <"$log" | grep -E '^(remote: (Enumerating|Counting|Compressing)|Receiving objects:|Resolving deltas:)' | tail -n 8 || true
}

if [[ -n "${ARCHIVE_PROXY:-}" ]]; then
  test_ls_remote proxy
  test_fetch proxy
else
  echo "Proxy route tests skipped: SOURCE_ARCHIVE_PROXY is not configured"
fi
test_ls_remote direct
test_fetch direct
