#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "Usage: $0 <version>" >&2
    echo "Example: $0 0.1.0   (or $0 v0.1.0)" >&2
    exit 1
fi

RAW_VERSION="$1"
VERSION="${RAW_VERSION#v}"
TAG="v${VERSION}"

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

# 5. Commit version bump (if Cargo.toml / Cargo.lock changed)
if [[ -n "$(git status --porcelain Cargo.toml Cargo.lock)" ]]; then
    git add Cargo.toml Cargo.lock
    git commit -m "chore(release): ${TAG}"
else
    echo "==> Cargo.toml & Cargo.lock already at version $VERSION; skipping version-bump commit."
fi

# 6. Create annotated tag & push
echo "==> Creating tag $TAG and pushing to origin..."
git tag -a "$TAG" -m "Release ${TAG}"
git push origin main
git push origin "$TAG"

echo ""
echo "✅ Released ${TAG}!"
echo "   Actions:  https://github.com/iteron-me/gitty/actions"
echo "   Releases: https://github.com/iteron-me/gitty/releases/tag/${TAG}"
