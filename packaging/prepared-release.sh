#!/usr/bin/env bash
# Run in a separate process. Any failure leaves the tag on the full build path.
set -euo pipefail
export LC_ALL=C GH_REPO="$GITHUB_REPOSITORY"
api="repos/$GH_REPO"
[[ $GITHUB_EVENT_NAME == push && $GITHUB_REF == "refs/tags/v$VERSION" && $GITHUB_RUN_ATTEMPT == 1 ]]

# A lightweight tag or a tag object for another name/commit cannot authorise reuse.
tag=$(gh api "$api/git/ref/tags/v$VERSION" | jq -er '.object | select(.type == "tag") | .sha')
[[ $tag =~ ^[0-9a-f]{40}$ ]]
gh api "$api/git/tags/$tag" | jq -e --arg tag "$tag" --arg name "v$VERSION" --arg sha "$GITHUB_SHA" '
  .sha == $tag and .tag == $name and .object.type == "commit" and .object.sha == $sha
  and .verification.verified == true and .verification.reason == "valid"' >/dev/null

runs="$api/actions/workflows/release.yml/runs?branch=main&event=workflow_dispatch&status=success&head_sha=$GITHUB_SHA"
run=$(gh api "$runs" | jq -er --arg sha "$GITHUB_SHA" --argjson repo "$GITHUB_REPOSITORY_ID" '
  first(.workflow_runs[] | select(
    .path == ".github/workflows/release.yml" and .event == "workflow_dispatch" and
    .repository.id == $repo and .head_repository.id == $repo and .head_branch == "main" and
    .head_sha == $sha and .run_attempt == 1 and .status == "completed" and .conclusion == "success" and
    ((now - (.created_at | fromdateiso8601)) | . >= 0 and . < 86400)) | .id)')
[[ $run =~ ^[1-9][0-9]*$ ]]

# Verify the small signed receipt before downloading several gigabytes of packages.
scratch=$(mktemp -d "$RUNNER_TEMP/release.XXXXXXXX")
cd "$scratch"
gh run download "$run" --name prepared-release --dir proof
gh attestation verify proof/receipt.txt --repo "$GH_REPO" --deny-self-hosted-runners \
  --signer-workflow "$GH_REPO/.github/workflows/release.yml" --signer-digest "$GITHUB_SHA" \
  --source-ref refs/heads/main --source-digest "$GITHUB_SHA"

# Keep groups separate until ln has rejected duplicate filenames and subdirectories.
gh run download "$run" --pattern 'release-*' --pattern sbom
shopt -s dotglob
mkdir -p checked/artifacts
ln -- release-*/* checked/artifacts/
mv -- sbom checked/
cd checked
for file in artifacts/* sbom/*; do
  [[ -f $file && -s $file && ! -L $file ]]
done
digest=$(sha256sum -- artifacts/* sbom/* | sha256sum | cut -d' ' -f1)
printf '%s %s %s %s %s %s\n' "$GH_REPO" "$GITHUB_SHA" "$run" "$VERSION" "$BUILD_DATE" "$digest" | cmp - ../proof/receipt.txt
mv -- "$scratch/checked" "$RUNNER_TEMP/checked"
printf 'run=%s\ndigest=%s\ntag=%s\n' "$run" "$digest" "$tag" >>"$GITHUB_OUTPUT"
