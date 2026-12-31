#!/usr/bin/env bash
# Publishes files to a GitHub release. Used by release.yml; needs `gh`,
# GH_TOKEN, GITHUB_REPOSITORY and GITHUB_SHA.
#
# Usage:
#   ./scripts/publish-release.sh nightly file...   # replaces the last nightly
#   ./scripts/publish-release.sh stable file...    # v<version>, fails if it exists
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
channel=$1
shift

version=$(sed -n '/^\[workspace\.package\]/,/^\[/ s/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml")
[ -n "$version" ] || { echo "error: no version in Cargo.toml" >&2; exit 1; }

case "$channel" in
    nightly)
        tag=nightly
        # Created again, so the tag, the date and the files are all new.
        if gh release view "$tag" --repo "$GITHUB_REPOSITORY" >/dev/null 2>&1; then
            gh release delete "$tag" --repo "$GITHUB_REPOSITORY" --cleanup-tag --yes
        fi
        options=(
            --title "Nightly $version (${GITHUB_SHA:0:7})"
            --notes "Unfinished build of $GITHUB_SHA. Every new one replaces it."
            --prerelease
        )
        ;;
    stable)
        tag="v$version"
        options=(--title "$version" --generate-notes)
        ;;
    *)
        echo "error: unknown channel '$channel'" >&2
        exit 1
        ;;
esac

gh release create "$tag" "$@" \
    --repo "$GITHUB_REPOSITORY" \
    --target "$GITHUB_SHA" \
    "${options[@]}"

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "### Published to [$tag](https://github.com/$GITHUB_REPOSITORY/releases/tag/$tag)" >>"$GITHUB_STEP_SUMMARY"
fi
