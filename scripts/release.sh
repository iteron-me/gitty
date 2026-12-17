#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo "Usage: $0 <version> [--skip-ci-wait]" >&2
    echo "Example: $0 0.1.0   (or $0 v0.1.0)" >&2
    exit 1
fi

RAW_VERSION="$1"
SKIP_CI_WAIT=0
if [[ $# -eq 2 ]]; then
    if [[ "$2" == "--skip-ci-wait" ]]; then
        SKIP_CI_WAIT=1
    else
        echo "ERROR: Unknown option '$2'" >&2
        exit 1
    fi
fi
VERSION="${RAW_VERSION#v}"
TAG="v${VERSION}"
GH_REPO="iteron-me/gitty"

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "ERROR: Invalid semantic version: '$RAW_VERSION' (expected e.g. 0.1.0 or v0.1.0)" >&2
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$PATH"

# 1. Verify branch & clean working tree
CURRENT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$CURRENT_BRANCH" != "main" ]]; then
    echo "ERROR: Releases must be cut from 'main' (currently on '$CURRENT_BRANCH')." >&2
    exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
    echo "ERROR: Working tree is not clean. Commit or stash changes before releasing." >&2
    git status --short >&2
    exit 1
fi

# 2. Verify local iteron-me git identity & remote
GIT_USER="$(git config --local user.name || true)"
GIT_EMAIL="$(git config --local user.email || true)"
REMOTE_URL="$(git remote get-url origin || true)"
if [[ "$GIT_USER" != "iteron-me" ]]; then
    echo "ERROR: Local git user.name is '${GIT_USER:-<unset>}', expected 'iteron-me'." >&2
    echo "Run: git config user.name iteron-me && git config user.email iteron.me@gmail.com" >&2
    exit 1
fi
if [[ "$REMOTE_URL" != *"iteron-me/gitty"* ]]; then
    echo "ERROR: Unexpected origin remote: '$REMOTE_URL'" >&2
    exit 1
fi

# 3. Ensure tag doesn't already exist
if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    echo "ERROR: Tag '$TAG' already exists locally." >&2
    exit 1
fi
if git ls-remote --tags origin "refs/tags/$TAG" | grep -q "$TAG"; then
    echo "ERROR: Tag '$TAG' already exists on origin." >&2
    exit 1
fi

# 4. Bump workspace version in Cargo.toml & sync Cargo.lock
echo "==> Bumping workspace version to $VERSION..."
python3 - "$ROOT_DIR/Cargo.toml" "$VERSION" <<'PY'
import re, sys

path, new_ver = sys.argv[1], sys.argv[2]
with open(path, "r", encoding="utf-8") as f:
    content = f.read()

pattern = re.compile(r'(\[workspace\.package\]\n(?:[^\[]*?\n)?version\s*=\s*")([^"]+)(")')
m = pattern.search(content)
if not m:
    sys.exit("Could not find [workspace.package] version in Cargo.toml")

updated = content[:m.start(2)] + new_ver + content[m.end(2):]
with open(path, "w", encoding="utf-8") as f:
    f.write(updated)
PY

echo "==> Running clippy and tests (also refreshes Cargo.lock)..."
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

echo "==> Running workspace tests under Windows CRLF simulation (core.autocrlf=true)..."
GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.autocrlf GIT_CONFIG_VALUE_0=true cargo test --workspace

# 5. Commit version bump (if Cargo.toml / Cargo.lock changed)
if [[ -n "$(git status --porcelain Cargo.toml Cargo.lock)" ]]; then
    git add Cargo.toml Cargo.lock
    git commit -m "chore(release): ${TAG}"
else
    echo "==> Cargo.toml & Cargo.lock already at version $VERSION; skipping version-bump commit."
fi

# 6. Push main FIRST and verify cross-platform CI (macOS + Windows) passes before tagging
HEAD_SHA="$(git rev-parse HEAD)"
echo "==> Pushing main (${HEAD_SHA:0:7}) to origin before creating tag ${TAG}..."
git push origin main

if [[ "$SKIP_CI_WAIT" -eq 0 ]]; then
    echo "==> Waiting for GitHub Actions CI (macOS + Windows) on ${HEAD_SHA:0:7}..."
    RUN_ID=""
    RUN_STATUS=""
    RUN_CONCLUSION=""
    RUN_URL=""

    for attempt in $(seq 1 18); do
        if command -v gh >/dev/null 2>&1; then
            RAW_JSON="$(gh run list --repo "$GH_REPO" --workflow ci.yml --commit "$HEAD_SHA" --limit 1 --json databaseId,status,conclusion,url 2>/dev/null || echo '[]')"
        else
            RAW_JSON="$(python3 - "$GH_REPO" "$HEAD_SHA" <<'PY'
import json, sys, urllib.request
repo, sha = sys.argv[1], sys.argv[2]
url = f"https://api.github.com/repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&per_page=1"
req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "gitty-release-script"})
try:
    with urllib.request.urlopen(req, timeout=15) as resp:
        runs = json.loads(resp.read().decode("utf-8")).get("workflow_runs", [])
        out = [{
            "databaseId": r["id"],
            "status": r["status"],
            "conclusion": r.get("conclusion") or "",
            "url": r["html_url"],
        } for r in runs[:1]]
        print(json.dumps(out))
except Exception:
    print("[]")
PY
)"
        fi

        IFS=$'\t' read -r RUN_ID RUN_STATUS RUN_CONCLUSION RUN_URL < <(python3 -c '
import json, sys
data = json.load(sys.stdin)
if not data:
    print("\t\t\t")
else:
    r = data[0]
    parts = [
        str(r.get("databaseId") or ""),
        str(r.get("status") or ""),
        str(r.get("conclusion") or ""),
        str(r.get("url") or ""),
    ]
    print("\t".join(parts))
' <<<"$RAW_JSON")

        if [[ -n "$RUN_ID" ]]; then
            break
        fi
        echo "    Waiting for CI workflow run to register (${attempt}/18)..."
        sleep 5
    done

    if [[ -z "$RUN_ID" ]]; then
        echo "ERROR: Could not find a GitHub Actions CI run for ${HEAD_SHA}." >&2
        echo "       Tag ${TAG} was NOT created. Check https://github.com/${GH_REPO}/actions" >&2
        exit 1
    fi

    echo "    Found CI run #${RUN_ID} (${RUN_STATUS}): ${RUN_URL}"
    if [[ "$RUN_STATUS" != "completed" ]]; then
        if command -v gh >/dev/null 2>&1; then
            if ! gh run watch "$RUN_ID" --repo "$GH_REPO" --exit-status; then
                echo "ERROR: Cross-platform CI failed: ${RUN_URL}" >&2
                echo "       Tag ${TAG} was NOT created. Fix CI on main and re-run." >&2
                exit 1
            fi
        else
            while true; do
                sleep 10
                IFS=$'\t' read -r RUN_STATUS RUN_CONCLUSION < <(python3 - "$GH_REPO" "$RUN_ID" <<'PY'
import json, sys, urllib.request
repo, rid = sys.argv[1], sys.argv[2]
url = f"https://api.github.com/repos/{repo}/actions/runs/{rid}"
req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "gitty-release-script"})
with urllib.request.urlopen(req, timeout=15) as resp:
    r = json.loads(resp.read().decode("utf-8"))
    print(f"{r.get('status', '')}\t{r.get('conclusion') or ''}")
PY
)
                echo "    CI run #${RUN_ID} status: ${RUN_STATUS}"
                if [[ "$RUN_STATUS" == "completed" ]]; then
                    if [[ "$RUN_CONCLUSION" != "success" ]]; then
                        echo "ERROR: Cross-platform CI finished with '${RUN_CONCLUSION}': ${RUN_URL}" >&2
                        echo "       Tag ${TAG} was NOT created. Fix CI on main and re-run." >&2
                        exit 1
                    fi
                    break
                fi
            done
        fi
    elif [[ "$RUN_CONCLUSION" != "success" ]]; then
        echo "ERROR: Cross-platform CI already finished with '${RUN_CONCLUSION}': ${RUN_URL}" >&2
        echo "       Tag ${TAG} was NOT created. Fix CI on main and re-run." >&2
        exit 1
    fi
    echo "==> Cross-platform CI passed on macOS & Windows!"
else
    echo "==> WARNING: --skip-ci-wait set; skipping remote cross-platform CI gate."
fi

# 7. Create annotated tag & push ONLY after cross-platform CI is green
echo "==> Creating tag $TAG and pushing to origin..."
git tag -a "$TAG" -m "Release ${TAG}"
git push origin "$TAG"

echo ""
echo "✅ Released ${TAG}!"
echo "   Actions:  https://github.com/${GH_REPO}/actions"
echo "   Releases: https://github.com/${GH_REPO}/releases/tag/${TAG}"
