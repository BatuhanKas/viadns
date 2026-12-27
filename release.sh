#!/usr/bin/env bash
set -euo pipefail

# ==========================================
# Edit these two values, then run ./release.sh
# (Or pass them as args: ./release.sh 1.2.1 "Release message")
# ==========================================
VERSION="${1:-1.2.1}"
RELEASE_MSG="${2:-Release v${VERSION}}"

# Optional: set DRY_RUN=1 to preview without committing/tagging/pushing
DRY_RUN="${DRY_RUN:-0}"

TAG="v${VERSION#v}"
VERSION="${TAG#v}"

if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Error: invalid version '$VERSION' (expected X.Y.Z, e.g. 1.2.0)" >&2
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "Error: working tree is not clean. Commit or stash your changes first." >&2
  git status -s
  exit 1
fi

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "Error: tag '$TAG' already exists locally." >&2
  exit 1
fi

echo "==> Preparing release $TAG ($RELEASE_MSG)"

# 1. Update version numbers across Cargo manifests and macOS bundle script
perl -i -pe 's/^version = "[^"]+"/version = "'"$VERSION"'"/' Cargo.toml tray/Cargo.toml
perl -0777 -i -pe 's{(<key>CFBundleShortVersionString</key>\s*<string>)[^<]+(</string>)}{${1}'"$VERSION"'${2}}s' macos-app/scripts/bundle.sh

# 2. Refresh lockfiles and verify checks
echo "==> Updating lockfiles & running checks..."
cargo check
cargo check --manifest-path tray/Cargo.toml
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo fmt --manifest-path tray/Cargo.toml --check
cargo clippy --manifest-path tray/Cargo.toml --all-targets -- -D warnings

if [[ "$DRY_RUN" == "1" ]]; then
  echo "==> DRY_RUN=1: stopping before commit/tag/push."
  git diff --stat
  exit 0
fi

# 3. Commit, tag, and push (pushing the v* tag triggers GitHub Actions Release)
echo "==> Committing, tagging $TAG, and pushing..."
git add Cargo.toml Cargo.lock tray/Cargo.toml tray/Cargo.lock macos-app/scripts/bundle.sh
if ! git diff --cached --quiet; then
  git commit -m "chore: bump version to ${VERSION}"
fi
git tag -a "$TAG" -m "$RELEASE_MSG"
git push origin HEAD
git push origin "$TAG"

echo "==> Done! Watch the release build at:"
echo "    https://github.com/BatuhanKas/viadns/actions"
