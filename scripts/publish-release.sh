#!/usr/bin/env bash
# Uploads files to a GitHub release, creating it if it does not exist. Used by
# the workflows; needs `gh`, GH_TOKEN, GITHUB_REPOSITORY and GITHUB_SHA.
#
# Usage:
#   TAG=name ./scripts/publish-release.sh file...
#
# Without TAG the release is `dev-<version of the workspace>`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "${TAG:-}" ]; then
    version=$(sed -n '/^\[workspace\.package\]/,/^\[/ s/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml")
    [ -n "$version" ] || { echo "error: no version in Cargo.toml" >&2; exit 1; }
    TAG="dev-$version"
fi

exists() { gh release view "$TAG" --repo "$GITHUB_REPOSITORY" >/dev/null 2>&1; }

if ! exists; then
    # The other workflow may create it at the same time: then this one fails,
    # and the release is there all the same.
    gh release create "$TAG" \
        --repo "$GITHUB_REPOSITORY" \
        --target "$GITHUB_SHA" \
        --title "$TAG" \
        --prerelease \
        --generate-notes || { sleep 5; exists; }
fi
gh release upload "$TAG" "$@" --repo "$GITHUB_REPOSITORY" --clobber

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "### Published to [$TAG](https://github.com/$GITHUB_REPOSITORY/releases/tag/$TAG)" >>"$GITHUB_STEP_SUMMARY"
fi
