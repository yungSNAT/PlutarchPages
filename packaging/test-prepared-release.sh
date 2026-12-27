#!/usr/bin/env bash
# Exercise the real tag preflight with a local GitHub CLI stand-in and no credentials.
set -euo pipefail
export LC_ALL=C
unset GH_TOKEN GITHUB_TOKEN
script=$(realpath "$(dirname "$0")/prepared-release.sh")
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
export RUNNER_TEMP="$tmp" GITHUB_OUTPUT="$tmp/outputs"
export GITHUB_REPOSITORY=owner/project GITHUB_REPOSITORY_ID=45 VERSION=1.2.3 BUILD_DATE=2026-12-01
export GITHUB_EVENT_NAME=push GITHUB_REF=refs/tags/v1.2.3 GITHUB_RUN_ATTEMPT=1
export GITHUB_SHA=0123456789012345678901234567890123456789
export object=9876543210987654321098765432109876543210

mkdir artifacts sbom
for n in {01..30}; do echo "$n" >"artifacts/package-$n"; done
echo spdx >sbom/manifest.json
digest=$(sha256sum -- artifacts/* sbom/* | sha256sum | cut -d' ' -f1)
printf '%s %s 123 %s %s %s\n' "$GITHUB_REPOSITORY" "$GITHUB_SHA" "$VERSION" "$BUILD_DATE" "$digest" >receipt.txt

gh() {
  case "$*" in
    'api repos/owner/project/git/ref/tags/v1.2.3')
      jq -n '{object:{type:"tag",sha:env.object}}' | jq "$ref_filter" ;;
    "api repos/owner/project/git/tags/$object")
      jq -n '{sha:env.object,tag:"v1.2.3",object:{type:"commit",sha:env.GITHUB_SHA},
        verification:{verified:true,reason:"valid"}}' | jq "$tag_filter" ;;
    'api repos/owner/project/actions/workflows/release.yml/runs?'*)
      jq -n '{path:".github/workflows/release.yml",event:"workflow_dispatch",repository:{id:45},
        head_repository:{id:45},head_branch:"main",head_sha:env.GITHUB_SHA,id:123,
        run_attempt:1,status:"completed",conclusion:"success",created_at:(now|todateiso8601)}' |
        jq "$run_filter" | jq -s '{workflow_runs:.}' ;;
    'run download 123 --name prepared-release --dir proof')
      [[ $fault != expired ]] || return 1
      mkdir proof && cp "$RUNNER_TEMP/receipt.txt" proof/
      if [[ $fault == swapped ]]; then sed -i 's/ 123 / 124 /' proof/receipt.txt; fi ;;
    'attestation verify proof/receipt.txt '*)
      [[ $fault != unsigned && $* == *"--repo owner/project "* && $* == *"--deny-self-hosted-runners"* &&
         $* == *"--signer-workflow owner/project/.github/workflows/release.yml "* &&
         $* == *"--signer-digest $GITHUB_SHA "* && $* == *"--source-ref refs/heads/main "* &&
         $* == *"--source-digest $GITHUB_SHA"* ]] ;;
    'run download 123 --pattern release-* --pattern sbom')
      cp -R "$RUNNER_TEMP/artifacts" release-one
      cp -R "$RUNNER_TEMP/sbom" .
      mkdir release-two
      mv release-one/package-30 release-two/
      case "$fault" in
        missing) rm release-one/package-01 ;;
        extra) touch release-one/stray ;;
        duplicate) cp release-two/package-30 release-one/ ;;
        modified) echo different >release-two/package-30 ;;
        sbom) echo different >sbom/manifest.json ;;
        absent) rm sbom/manifest.json ;;
      esac ;;
    *) echo "Unexpected request $1" >&2; return 2 ;;
  esac
}
export -f gh
export ref_filter=. tag_filter=. run_filter=. fault=none
bash "$script"
printf 'run=123\ndigest=%s\ntag=%s\n' "$digest" "$object" | cmp - "$GITHUB_OUTPUT"
test -s checked/artifacts/package-30
test -s checked/sbom/manifest.json
mv checked accepted

reject() {
  : >"$GITHUB_OUTPUT"
  if bash "$script" >log 2>&1 || [[ -s $GITHUB_OUTPUT || -e checked ]]; then
    echo "Unexpected reuse with $1" >&2
    exit 1
  fi
}
GITHUB_EVENT_NAME=workflow_dispatch reject dispatch
GITHUB_REF=refs/heads/main reject main
GITHUB_RUN_ATTEMPT=2 reject rerun
BUILD_DATE=2026-12-02 reject previous-day
ref_filter='.object.type="commit"' reject lightweight
for change in '.verification.verified=false' '.verification.reason="unknown_key"' '.tag="v1.2.4"' '.object.sha="other"'; do
  tag_filter="$change" reject "$change"
done
for change in '.event="push"' '.path="other"' '.repository.id=8' '.head_repository.id=9' \
    '.head_branch="topic"' '.head_sha="other"' '.run_attempt=2' '.conclusion="failure"' \
    '.status="in_progress"' '.created_at=((now-86401)|todateiso8601)' '.created_at=((now+3600)|todateiso8601)'; do
  run_filter="$change" reject "$change"
done
for fault in expired unsigned swapped missing extra duplicate modified sbom absent; do reject "$fault"; done
