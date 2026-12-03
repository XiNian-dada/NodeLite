#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
SYNC_SCRIPT="$SCRIPT_DIR/ci/sync-github-mirror.sh"
REAL_GIT=$(command -v git)

TEST_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/nodelite-sync-test.XXXXXX")
cleanup() {
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT HUP INT TERM

SOURCE_REPO="$TEST_ROOT/source.git"
TARGET_REPO="$TEST_ROOT/target.git"
EMPTY_TARGET_REPO="$TEST_ROOT/empty-target.git"
WORK_CLONE="$TEST_ROOT/work"
SHIM_DIR="$TEST_ROOT/bin"
GIT_LOG="$TEST_ROOT/git-calls.log"
FAIL_MARKER="$TEST_ROOT/fail-first-source-fetch"

mkdir -p "$SHIM_DIR"

# Intercept git invocations so we can verify proxy isolation, target pre-seed,
# and retry fallback without changing how real git operates on file:// repos.
cat >"$SHIM_DIR/git" <<EOF
#!/bin/sh
printf 'CALL|ARGS=%s|HTTP_PROXY=%s|HTTPS_PROXY=%s|ALL_PROXY=%s|NO_PROXY=%s|http_proxy=%s|https_proxy=%s|all_proxy=%s|no_proxy=%s\n' \
  "\$*" "\${HTTP_PROXY:-}" "\${HTTPS_PROXY:-}" "\${ALL_PROXY:-}" "\${NO_PROXY:-}" \
  "\${http_proxy:-}" "\${https_proxy:-}" "\${all_proxy:-}" "\${no_proxy:-}" >>"$GIT_LOG"
if [ -f "$FAIL_MARKER" ]; then
  case " \$* " in
    *" fetch "*"$SOURCE_REPO"*)
      rm -f "$FAIL_MARKER"
      exit 28
      ;;
  esac
fi
exec "$REAL_GIT" "\$@"
EOF
chmod 755 "$SHIM_DIR/git"

"$REAL_GIT" init -q --bare "$SOURCE_REPO"
"$REAL_GIT" init -q --bare "$TARGET_REPO"
"$REAL_GIT" init -q --bare "$EMPTY_TARGET_REPO"
"$REAL_GIT" init -q "$WORK_CLONE"
"$REAL_GIT" -C "$WORK_CLONE" remote add origin "$SOURCE_REPO"
"$REAL_GIT" -C "$WORK_CLONE" config user.name "NodeLite Test"
"$REAL_GIT" -C "$WORK_CLONE" config user.email "test@nodelite.invalid"

echo "one" >"$WORK_CLONE/file.txt"
"$REAL_GIT" -C "$WORK_CLONE" add file.txt
"$REAL_GIT" -C "$WORK_CLONE" commit -q -m "initial commit"
"$REAL_GIT" -C "$WORK_CLONE" branch -M main
"$REAL_GIT" -C "$WORK_CLONE" push -q origin main
"$REAL_GIT" -C "$SOURCE_REPO" symbolic-ref HEAD refs/heads/main

# Seed target with initial main plus an extra branch and tag that must not be pruned.
"$REAL_GIT" -C "$WORK_CLONE" push -q "$TARGET_REPO" HEAD:refs/heads/main
"$REAL_GIT" -C "$WORK_CLONE" checkout -q -b gh-only
echo "gh-only" >"$WORK_CLONE/gh-only.txt"
"$REAL_GIT" -C "$WORK_CLONE" add gh-only.txt
"$REAL_GIT" -C "$WORK_CLONE" commit -q -m "github only branch"
"$REAL_GIT" -C "$WORK_CLONE" push -q "$TARGET_REPO" HEAD:refs/heads/gh-only
"$REAL_GIT" -C "$WORK_CLONE" tag -a v0.0.1-gh-only -m "gh only tag"
"$REAL_GIT" -C "$WORK_CLONE" push -q "$TARGET_REPO" refs/tags/v0.0.1-gh-only
"$REAL_GIT" -C "$WORK_CLONE" checkout -q main

echo "one-point-five" >"$WORK_CLONE/file.txt"
"$REAL_GIT" -C "$WORK_CLONE" commit -qam "commit 1.5"
COMMIT_1B=$("$REAL_GIT" -C "$WORK_CLONE" rev-parse HEAD)
"$REAL_GIT" -C "$WORK_CLONE" push -q origin main

run_sync() {
  sync_ref="$1"
  sync_commit="$2"
  sync_target="${3:-$TARGET_REPO}"
  sync_target_proxy="${4:-}"
  sync_timeout="${5:-180}"
  PATH="$SHIM_DIR:$PATH" \
  FORGEJO_TOKEN="forgejo-test-token" \
  GH_SYNC_TOKEN="gh-test-token" \
  SOURCE_SERVER="https://forgejo.invalid" \
  SOURCE_REPOSITORY="owner/NodeLite" \
  SOURCE_REF="$sync_ref" \
  SOURCE_COMMIT="$sync_commit" \
  SOURCE_REMOTE_URL="file://$SOURCE_REPO" \
  TARGET_REMOTE_URL="file://$sync_target" \
  OUTBOUND_PROXY="socks5h://127.0.0.1:1" \
  TARGET_PROXY="$sync_target_proxy" \
  FETCH_TIMEOUT_SECONDS="$sync_timeout" \
  HTTP_PROXY="http://127.0.0.1:2" \
  HTTPS_PROXY="http://127.0.0.1:3" \
  ALL_PROXY="socks5h://127.0.0.1:4" \
  NO_PROXY="akyuu.leeinx.com" \
  http_proxy="http://127.0.0.1:5" \
  https_proxy="http://127.0.0.1:6" \
  all_proxy="socks5h://127.0.0.1:7" \
  no_proxy="akyuu.leeinx.com" \
  bash "$SYNC_SCRIPT"
}

# 1. Pre-seed from target with OUTBOUND_PROXY, then fetch Forgejo directly with proxies stripped.
: >"$GIT_LOG"
run_sync "refs/heads/main" "$COMMIT_1B" >/dev/null 2>&1

if [ "$("$REAL_GIT" -C "$TARGET_REPO" rev-parse refs/heads/main)" != "$COMMIT_1B" ]; then
  echo "Expected target main to match $COMMIT_1B" >&2
  exit 1
fi
if ! "$REAL_GIT" -C "$TARGET_REPO" rev-parse --verify refs/heads/gh-only >/dev/null 2>&1; then
  echo "Expected target-only branch refs/heads/gh-only to be preserved" >&2
  exit 1
fi
if ! "$REAL_GIT" -C "$TARGET_REPO" rev-parse --verify refs/tags/v0.0.1-gh-only >/dev/null 2>&1; then
  echo "Expected target-only tag v0.0.1-gh-only to be preserved" >&2
  exit 1
fi

PRESEED_LINE=$(grep "fetch --no-tags file://$TARGET_REPO refs/heads/main:refs/target-cache/main" "$GIT_LOG" | head -n 1 || true)
case "$PRESEED_LINE" in
  *"-c http.proxy=socks5h://127.0.0.1:1 "*) ;;
  *)
    echo "Expected target pre-seed fetch to use OUTBOUND_PROXY: $PRESEED_LINE" >&2
    exit 1
    ;;
esac

SOURCE_FETCH_LINE=$(grep "fetch --no-tags --progress file://$SOURCE_REPO" "$GIT_LOG" | head -n 1 || true)
case "$SOURCE_FETCH_LINE" in
  *"-c http.proxy= -c http.noProxy=* -c http.lowSpeedLimit=8192 -c http.lowSpeedTime=30 "*"|HTTP_PROXY=|HTTPS_PROXY=|ALL_PROXY=|NO_PROXY=akyuu.leeinx.com|http_proxy=|https_proxy=|all_proxy=|no_proxy=akyuu.leeinx.com"*) ;;
  *)
    echo "Source fetch did not strip proxy settings: $SOURCE_FETCH_LINE" >&2
    exit 1
    ;;
esac

PUSH_LINE=$(grep " push file://$TARGET_REPO " "$GIT_LOG" | head -n 1 || true)
case "$PUSH_LINE" in
  *"-c http.proxy=socks5h://127.0.0.1:1 "*"|HTTPS_PROXY=http://127.0.0.1:3|"*) ;;
  *)
    echo "Target push did not use OUTBOUND_PROXY / preserve container env: $PUSH_LINE" >&2
    exit 1
    ;;
esac

# 2. If direct Forgejo fetch stalls/fails once, retry via OUTBOUND_PROXY with NO_PROXY cleared.
echo "one-point-seven" >"$WORK_CLONE/file.txt"
"$REAL_GIT" -C "$WORK_CLONE" commit -qam "commit 1.7"
COMMIT_1C=$("$REAL_GIT" -C "$WORK_CLONE" rev-parse HEAD)
"$REAL_GIT" -C "$WORK_CLONE" push -q origin main

: >"$GIT_LOG"
: >"$FAIL_MARKER"
run_sync "refs/heads/main" "$COMMIT_1C" >/dev/null 2>&1
if [ "$("$REAL_GIT" -C "$TARGET_REPO" rev-parse refs/heads/main)" != "$COMMIT_1C" ]; then
  echo "Expected fallback retry to sync $COMMIT_1C" >&2
  exit 1
fi
RETRY_LINE=$(grep "fetch --no-tags --progress file://$SOURCE_REPO" "$GIT_LOG" | sed -n '2p' || true)
case "$RETRY_LINE" in
  *"-c http.proxy=socks5h://127.0.0.1:1 -c http.noProxy= "*"|NO_PROXY=|"*|"|no_proxy="*) ;;
  *)
    echo "Expected second source fetch attempt to retry via OUTBOUND_PROXY with NO_PROXY cleared: $RETRY_LINE" >&2
    exit 1
    ;;
esac

# 3. Empty target (no main to pre-seed) still syncs cleanly from Forgejo.
run_sync "refs/heads/main" "$COMMIT_1C" "$EMPTY_TARGET_REPO" >/dev/null 2>&1
if [ "$("$REAL_GIT" -C "$EMPTY_TARGET_REPO" rev-parse refs/heads/main)" != "$COMMIT_1C" ]; then
  echo "Expected empty target sync to succeed without pre-seed" >&2
  exit 1
fi

# 4. If source main moves ahead of SOURCE_COMMIT, push the exact workflow commit.
echo "two" >"$WORK_CLONE/file.txt"
"$REAL_GIT" -C "$WORK_CLONE" commit -qam "second commit"
COMMIT_2=$("$REAL_GIT" -C "$WORK_CLONE" rev-parse HEAD)
echo "three" >"$WORK_CLONE/file.txt"
"$REAL_GIT" -C "$WORK_CLONE" commit -qam "third commit"
"$REAL_GIT" -C "$WORK_CLONE" push -q origin main

run_sync "refs/heads/main" "$COMMIT_2" >/dev/null 2>&1
if [ "$("$REAL_GIT" -C "$TARGET_REPO" rev-parse refs/heads/main)" != "$COMMIT_2" ]; then
  echo "Expected target main to sync exact SOURCE_COMMIT $COMMIT_2" >&2
  exit 1
fi

# 5. Sync an annotated tag without pruning target-only tags, honoring TARGET_PROXY override.
: >"$GIT_LOG"
"$REAL_GIT" -C "$WORK_CLONE" tag -a v1.0.0 -m "release v1.0.0" "$COMMIT_2"
"$REAL_GIT" -C "$WORK_CLONE" push -q origin refs/tags/v1.0.0
run_sync "refs/tags/v1.0.0" "$COMMIT_2" "$TARGET_REPO" "socks5h://127.0.0.1:9" >/dev/null 2>&1
if ! "$REAL_GIT" -C "$TARGET_REPO" rev-parse --verify refs/tags/v1.0.0 >/dev/null 2>&1; then
  echo "Expected tag v1.0.0 to sync to target" >&2
  exit 1
fi
if ! "$REAL_GIT" -C "$TARGET_REPO" rev-parse --verify refs/tags/v0.0.1-gh-only >/dev/null 2>&1; then
  echo "Expected target-only tag v0.0.1-gh-only to survive tag sync" >&2
  exit 1
fi
TAG_PUSH_LINE=$(grep " push file://$TARGET_REPO " "$GIT_LOG" | head -n 1 || true)
case "$TAG_PUSH_LINE" in
  *"-c http.proxy=socks5h://127.0.0.1:9 "*) ;;
  *)
    echo "Expected TARGET_PROXY to override OUTBOUND_PROXY on target push: $TAG_PUSH_LINE" >&2
    exit 1
    ;;
esac

# 6. Unsupported refs exit 0 without pushing.
: >"$GIT_LOG"
run_sync "refs/heads/feature" "$COMMIT_2" >/dev/null 2>&1
if grep -q ' push ' "$GIT_LOG"; then
  echo "Unsupported ref must not push to target" >&2
  exit 1
fi

# 7. Missing GitHub token or invalid timeout fails closed.
if (
  FORGEJO_TOKEN="forgejo-test-token" \
  SOURCE_SERVER="https://forgejo.invalid" \
  SOURCE_REPOSITORY="owner/NodeLite" \
  SOURCE_REF="refs/heads/main" \
  SOURCE_COMMIT="$COMMIT_2" \
  bash "$SYNC_SCRIPT" >/dev/null 2>&1
); then
  echo "Expected missing GH token to fail" >&2
  exit 1
fi

if (
  run_sync "refs/heads/main" "$COMMIT_2" "$TARGET_REPO" "" "abc" >/dev/null 2>&1
); then
  echo "Expected invalid FETCH_TIMEOUT_SECONDS to fail" >&2
  exit 1
fi

# 8. Simulated timeout exits with 124 and reports a clear timeout diagnostic.
cat >"$SHIM_DIR/timeout" <<EOF
#!/bin/sh
case " \$* " in
  *" fetch --no-tags --progress file://$SOURCE_REPO "*) exit 124 ;;
esac
shift
shift
exec "\$@"
EOF
chmod 755 "$SHIM_DIR/timeout"

set +e
TIMEOUT_OUT=$(run_sync "refs/heads/main" "$COMMIT_2" 2>&1)
TIMEOUT_RC=$?
set -e
if [ "$TIMEOUT_RC" -ne 124 ]; then
  echo "Expected timeout exit code 124, got $TIMEOUT_RC" >&2
  exit 1
fi
case "$TIMEOUT_OUT" in
  *"Timed out after 180s during Forgejo git fetch (direct)"*) ;;
  *)
    echo "Unexpected timeout diagnostic output: $TIMEOUT_OUT" >&2
    exit 1
    ;;
esac

echo "sync-github-mirror.sh tests passed"
