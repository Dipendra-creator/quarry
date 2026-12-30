#!/usr/bin/env bash
# Publishes the version of this commit, once. Needs GH_TOKEN, GH_REPO and what
# GitHub sets in a run.
#   publish.sh check    says publish=yes or publish=no in $GITHUB_OUTPUT
#   publish.sh release  puts target/downloads on GitHub
set -euo pipefail

tag="v$(python3 packaging/release.py version)"
# "true" for a draft, "false" for a public release, nothing when there is none.
if ! draft=$(gh release view "$tag" --json isDraft --jq .isDraft 2>target-error.txt); then
  # Anything but a plain "not found" is no answer, so nothing goes out on it.
  grep -qi "not found" target-error.txt || { cat target-error.txt >&2; rm target-error.txt; exit 1; }
  draft=""
fi
rm -f target-error.txt

case "$1" in
check)
  publish=yes
  if [ "$draft" = false ]; then
    echo "::notice::$tag is public already. Its downloads stay as they are; a new version is what gets released."
    publish=no
  elif [ "$GITHUB_REF_TYPE" != tag ] && [ -n "$(gh api "repos/$GH_REPO/git/matching-refs/tags/$tag" --jq ".[] | select(.ref == \"refs/tags/$tag\") | .ref")" ]; then
    echo "::notice::$tag has a tag, so the run of that tag publishes it."
    publish=no
  fi
  echo "publish=$publish" >> "$GITHUB_OUTPUT"
  ;;
release)
  if [ "$draft" = false ]; then
    echo "$tag is already public; existing downloads will not be replaced" >&2
    exit 1
  fi
  python3 packaging/release.py notes
  # A release from main makes its tag when it goes public.
  if [ "$GITHUB_REF_TYPE" = tag ]; then at=(--verify-tag); else at=(--target "$GITHUB_SHA"); fi
  if [ "$draft" = true ]; then
    # Left by a run that did not finish.
    gh release upload "$tag" target/downloads/* --clobber
    gh release edit "$tag" --draft "${at[@]}" --notes-file target/release-notes.md
  else
    gh release create "$tag" target/downloads/* "${at[@]}" --draft \
      --title "Quarry $tag" --notes-file target/release-notes.md --generate-notes
  fi
  gh release edit "$tag" --draft=false --latest
  ;;
esac
