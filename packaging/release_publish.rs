// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Check a drafted GitHub release and publish it: the checks a person made by hand before.
//!
//! Build it with `rustc --edition=2024 -D warnings packaging/release_publish.rs -o release-publish`,
//! then run `release-publish [--dry-run] <owner/repo> <tag> <commit> <work-dir> [previous-tag]`.
//! It needs `gh` (signed in, or `GH_TOKEN`) and `sha256sum`, and stops at the first failed check:
//!
//! 1. `<tag>` is an annotated tag whose signature GitHub verified, on `<commit>`.
//! 2. The release for `<tag>` is a draft (`--dry-run` also takes a published one).
//! 3. Its files are the previous release's with the version changed, none missing and none extra.
//!    The previous release is `previous-tag`, or the latest published one.
//! 4. Every file downloads to `<work-dir>`, which keeps a file already there, so a rerun downloads
//!    only what is missing; a stale or damaged copy then fails the next 2 checks.
//! 5. `SHA256SUMS.txt` lists every package once, and `sha256sum --strict -c` passes.
//! 6. `gh attestation verify` passes for every file, signed by release.yml on the tag, and every
//!    package has the SBOM attestation as well.
//!
//! When `release-notes/<tag>.md` exists on `<commit>`, its text and a blank line go before the
//! generated notes. One PATCH then sends `tag_name`, `draft=false` and `make_latest` together:
//! `draft=false` alone once renamed a release to `untagged-…` and made a stray tag of that name.
//! `--dry-run` prints the PATCH instead. Afterwards it reads back that the release is published
//! under the tag, is the latest unless it is a pre-release, and that no `untagged-…` tag exists.
//! It never deletes anything: a failure leaves the release as it was, draft or published, for a
//! person to look at.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "usage: release-publish [--dry-run] <owner/repo> <tag> <commit> <work-dir> [previous-tag]";
const SUMS: &str = "SHA256SUMS.txt";
const PROVENANCE: &str = "https://slsa.dev/provenance/v1";
const SBOM: &str = "https://spdx.dev/Document/v2.3";

#[derive(Debug)]
struct Args {
    dry_run: bool,
    repo: String,
    tag: String,
    commit: String,
    work: PathBuf,
    previous: Option<String>,
}

#[derive(Debug, PartialEq)]
struct Release {
    id: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Debug, PartialEq)]
struct Asset {
    id: String,
    name: String,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args).and_then(|args| run(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("::error::{e}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(args: &[String]) -> Result<Args> {
    let (dry_run, rest) = match args.split_first() {
        Some((flag, rest)) if flag == "--dry-run" => (true, rest),
        _ => (false, args),
    };
    let (repo, tag, commit, work, previous) = match rest {
        [r, t, c, w] => (r, t, c, w, None),
        [r, t, c, w, p] => (r, t, c, w, Some(p.clone())),
        _ => return Err(USAGE.into()),
    };
    let names = |s: &str| s.split('/').filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))).count();
    if names(repo) != 2 || repo.matches('/').count() != 1 {
        return Err(format!("'{repo}' is not owner/repo").into());
    }
    for t in std::iter::once(tag).chain(previous.as_ref()) {
        version(t)?;
    }
    if previous.as_deref() == Some(tag.as_str()) {
        return Err(format!("the previous release can't be {tag} itself").into());
    }
    if commit.len() != 40 || !commit.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        return Err(format!("'{commit}' is not a full lowercase commit SHA").into());
    }
    Ok(Args { dry_run, repo: repo.clone(), tag: tag.clone(), commit: commit.clone(), work: PathBuf::from(work), previous })
}

/// The version in a tag like `v1.2.3-rc.1`. The tag goes into jq filters and API paths, so it may
/// hold nothing but letters, digits, dots and hyphens.
fn version(tag: &str) -> Result<&str> {
    match tag.strip_prefix('v') {
        Some(v) if v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') => Ok(v),
        _ => Err(format!("'{tag}' is not a tag like v1.2.3").into()),
    }
}

fn run(args: &Args) -> Result {
    let (repo, tag) = (args.repo.as_str(), args.tag.as_str());
    check_tag(repo, tag, &args.commit)?;
    let release = find_release(repo, tag)?;
    if !release.draft && !args.dry_run {
        return Err(format!("{tag} is already published; nothing was changed").into());
    }
    let previous = previous_tag(repo, args.previous.as_deref())?;
    let previous_names = gh_lines(&["api", "--paginate", &previous_assets_path(repo, &previous)?, "--jq", ".[].name"])?;
    let expected = expected_names(&previous_names, version(&previous)?, version(tag)?);
    let assets = parse_assets(&gh(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/releases/{}/assets?per_page=100", release.id),
        "--jq",
        ".[] | [.id, .state, .name] | @tsv",
    ])?)?;
    compare_names(&expected, &assets)?;
    println!("{} files match {previous}'s with the version changed", assets.len());
    download(repo, &assets, &args.work)?;
    let listed = parse_sums(&fs::read_to_string(args.work.join(SUMS))?)?;
    check_sums_cover(&listed, &assets)?;
    let sums = Command::new("sha256sum").args(["--strict", "--quiet", "-c", SUMS]).current_dir(&args.work).status()?;
    if !sums.success() {
        return Err(format!("sha256sum -c {SUMS} failed ({sums})").into());
    }
    println!("{} files match {SUMS}", listed.len());
    for asset in &assets {
        attest(repo, tag, PROVENANCE, &args.work.join(&asset.name))?;
    }
    println!("{} files have release.yml's attestation", assets.len());
    let packages: Vec<_> = listed.iter().filter(|name| !name.ends_with(".spdx.json")).collect();
    for name in &packages {
        attest(repo, tag, SBOM, &args.work.join(name))?;
    }
    println!("{} packages have the SBOM attestation", packages.len());
    let body = match notes(repo, tag, &args.commit)? {
        Some(notes) => compose_body(&notes, &gh_text(&["api", &format!("repos/{repo}/releases/{}", release.id), "--jq", ".body // \"\""])?)?,
        None => None,
    };
    let payload = patch_payload(tag, !release.prerelease, body.as_deref());
    let path = format!("repos/{repo}/releases/{}", release.id);
    if args.dry_run {
        println!("dry run: would send PATCH {path}\n{payload}");
        return Ok(());
    }
    let file = args.work.join("publish.json");
    fs::write(&file, &payload)?;
    gh(&["api", "-X", "PATCH", &path, "--input", &file.to_string_lossy(), "--jq", ".html_url"])?;
    read_back(repo, tag, &args.commit, release.prerelease)
}

/// Runs `gh` with stderr shown, and returns stdout.
fn gh(args: &[&str]) -> Result<String> {
    let out = Command::new("gh").args(args).stderr(Stdio::inherit()).output()?;
    if !out.status.success() {
        return Err(format!("gh {} failed ({})", args.join(" "), out.status).into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn gh_lines(args: &[&str]) -> Result<Vec<String>> {
    Ok(gh(args)?.lines().map(str::to_owned).collect())
}

/// A string `--jq` printed: the text, without the newline jq adds.
fn gh_text(args: &[&str]) -> Result<String> {
    let out = gh(args)?;
    Ok(out.strip_suffix('\n').unwrap_or(&out).to_owned())
}

fn check_tag(repo: &str, tag: &str, commit: &str) -> Result {
    let jq = format!(".[] | select(.ref == \"refs/tags/{tag}\") | [.object.type, .object.sha] | @tsv");
    let tag_object = annotated_tag(&gh(&["api", &format!("repos/{repo}/git/matching-refs/tags/{tag}"), "--jq", &jq])?, tag)?;
    let jq = "[.object.type, .object.sha, .verification.verified] | @tsv";
    tag_target(&gh(&["api", &format!("repos/{repo}/git/tags/{tag_object}"), "--jq", jq])?, tag, commit)?;
    println!("{tag} is a verified signed tag on {commit}");
    Ok(())
}

/// The tag object's SHA, from the `type<TAB>sha` line of the one ref named exactly `tag`.
fn annotated_tag(out: &str, tag: &str) -> Result<String> {
    match out.lines().collect::<Vec<_>>().as_slice() {
        [line] => match line.split('\t').collect::<Vec<_>>().as_slice() {
            ["tag", sha] if !sha.is_empty() => Ok((*sha).to_owned()),
            _ => Err(format!("{tag} is a lightweight tag; publish needs a signed, annotated one").into()),
        },
        [] => Err(format!("there is no tag {tag}; push the signed tag first").into()),
        _ => Err(format!("{tag} names more than one ref").into()),
    }
}

fn tag_target(out: &str, tag: &str, commit: &str) -> Result {
    match out.trim_end().split('\t').collect::<Vec<_>>().as_slice() {
        ["commit", sha, verified] if *sha == commit => match *verified {
            "true" => Ok(()),
            _ => Err(format!("GitHub has not verified the signature on {tag}").into()),
        },
        _ => Err(format!("{tag} does not tag commit {commit}: {}", out.trim_end()).into()),
    }
}

fn find_release(repo: &str, tag: &str) -> Result<Release> {
    // Drafts have no releases/tags/<tag> entry, so look through the list.
    let jq = format!(".[] | select(.tag_name == \"{tag}\") | [.id, .draft, .prerelease] | @tsv");
    parse_release(&gh(&["api", "--paginate", &format!("repos/{repo}/releases?per_page=100"), "--jq", &jq])?, tag)
}

fn parse_release(out: &str, tag: &str) -> Result<Release> {
    let lines: Vec<_> = out.lines().collect();
    let [line] = lines.as_slice() else {
        return Err(format!("expected 1 release for {tag}, found {}", lines.len()).into());
    };
    let flag = |s: &str| match s {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("unexpected release fields: {line}")),
    };
    match line.split('\t').collect::<Vec<_>>().as_slice() {
        [id, draft, pre] if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) => {
            Ok(Release { id: (*id).to_owned(), draft: flag(draft)?, prerelease: flag(pre)? })
        }
        _ => Err(format!("unexpected release fields: {line}").into()),
    }
}

fn previous_tag(repo: &str, given: Option<&str>) -> Result<String> {
    let tag = match given {
        Some(tag) => tag.to_owned(),
        None => gh_text(&["api", &format!("repos/{repo}/releases/latest"), "--jq", ".tag_name"])?,
    };
    version(&tag)?;
    Ok(tag)
}

fn previous_assets_path(repo: &str, previous: &str) -> Result<String> {
    let id = gh_text(&["api", &format!("repos/{repo}/releases/tags/{previous}"), "--jq", ".id"])?;
    Ok(format!("repos/{repo}/releases/{id}/assets?per_page=100"))
}

fn expected_names(previous: &[String], previous_version: &str, version: &str) -> BTreeSet<String> {
    previous.iter().map(|name| name.replace(previous_version, version)).collect()
}

/// `id<TAB>state<TAB>name` lines. Every file must be fully uploaded, and its name must be safe to
/// use as a file name in the work directory.
fn parse_assets(out: &str) -> Result<Vec<Asset>> {
    let mut assets = Vec::new();
    for line in out.lines() {
        let [id, state, name] = line.split('\t').collect::<Vec<_>>()[..] else {
            return Err(format!("unexpected asset fields: {line}").into());
        };
        if state != "uploaded" {
            return Err(format!("{name} is {state}, not uploaded").into());
        }
        if name.starts_with('.') || !name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c)) {
            return Err(format!("unexpected asset name '{name}'").into());
        }
        assets.push(Asset { id: id.to_owned(), name: name.to_owned() });
    }
    Ok(assets)
}

fn compare_names(expected: &BTreeSet<String>, assets: &[Asset]) -> Result {
    let actual: BTreeSet<String> = assets.iter().map(|a| a.name.clone()).collect();
    let missing: Vec<_> = expected.difference(&actual).cloned().collect();
    let extra: Vec<_> = actual.difference(&expected).cloned().collect();
    if expected.is_empty() || !missing.is_empty() || !extra.is_empty() || actual.len() != assets.len() {
        return Err(format!("the release's files differ from the previous release's: missing {missing:?}, extra {extra:?}").into());
    }
    Ok(())
}

fn download(repo: &str, assets: &[Asset], work: &Path) -> Result {
    fs::create_dir_all(work)?;
    for asset in assets {
        let path = work.join(&asset.name);
        if path.exists() {
            continue;
        }
        let part = work.join(format!("{}.part", asset.name));
        let status = Command::new("gh")
            .args(["api", "-H", "Accept: application/octet-stream", &format!("repos/{repo}/releases/assets/{}", asset.id)])
            .stdout(fs::File::create(&part)?)
            .status()?;
        if !status.success() {
            return Err(format!("downloading {} failed ({status})", asset.name).into());
        }
        fs::rename(&part, &path)?;
    }
    println!("{} files are in {}", assets.len(), work.display());
    Ok(())
}

/// The file names `sha256sum` wrote, one `<64 hex> <space or *><name>` line each.
fn parse_sums(text: &str) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for line in text.lines() {
        let (hash, rest) = line.split_at_checked(64).ok_or_else(|| format!("bad {SUMS} line: {line}"))?;
        let name = rest.strip_prefix("  ").or_else(|| rest.strip_prefix(" *")).unwrap_or_default();
        if !hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) || name.is_empty() {
            return Err(format!("bad {SUMS} line: {line}").into());
        }
        if !names.insert(name.to_owned()) {
            return Err(format!("{SUMS} lists {name} twice").into());
        }
    }
    Ok(names)
}

/// Every package must be listed, and nothing else: the list and the signature bundles aren't.
fn check_sums_cover(listed: &BTreeSet<String>, assets: &[Asset]) -> Result {
    let packages: BTreeSet<String> = assets.iter().map(|a| a.name.clone()).filter(|n| n != SUMS && !n.ends_with(".sigstore.json")).collect();
    if packages.is_empty() || *listed != packages {
        let unlisted: Vec<_> = packages.difference(listed).collect();
        let strays: Vec<_> = listed.difference(&packages).collect();
        return Err(format!("{SUMS} does not list exactly the packages: unlisted {unlisted:?}, not packages {strays:?}").into());
    }
    Ok(())
}

fn attest(repo: &str, tag: &str, predicate: &str, file: &Path) -> Result {
    let workflow = format!("{repo}/.github/workflows/release.yml");
    let source = format!("refs/tags/{tag}");
    let out = Command::new("gh")
        .args(["attestation", "verify", "--repo", repo, "--signer-workflow", &workflow])
        .args(["--source-ref", &source, "--predicate-type", predicate])
        .arg(file)
        .output()?;
    if !out.status.success() {
        eprintln!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        return Err(format!("gh attestation verify failed for {} ({predicate})", file.display()).into());
    }
    Ok(())
}

/// `release-notes/<tag>.md` on the tagged commit, or None when it has none.
fn notes(repo: &str, tag: &str, commit: &str) -> Result<Option<String>> {
    let path = format!("repos/{repo}/contents/release-notes/{tag}.md?ref={commit}");
    let out = Command::new("gh").args(["api", "-H", "Accept: application/vnd.github.raw+json", &path]).output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("HTTP 404") {
            println!("release-notes/{tag}.md is not on {commit}: the generated notes stay as they are");
            return Ok(None);
        }
        return Err(format!("reading release-notes/{tag}.md failed: {}", err.trim()).into());
    }
    println!("release-notes/{tag}.md goes before the generated notes");
    Ok(Some(String::from_utf8(out.stdout)?))
}

/// The notes, a blank line, then the generated body. None when the body already starts with the
/// notes, as after a rerun, so nothing is added twice.
fn compose_body(notes: &str, body: &str) -> Result<Option<String>> {
    let notes = notes.trim_end();
    if notes.trim_start().is_empty() {
        return Err("the release notes file is empty".into());
    }
    if body.starts_with(notes) {
        return Ok(None);
    }
    Ok(Some(format!("{notes}\n\n{body}")))
}

fn patch_payload(tag: &str, latest: bool, body: Option<&str>) -> String {
    let mut json = format!("{{\"tag_name\":{},\"draft\":false,\"make_latest\":\"{latest}\"", json_string(tag));
    if let Some(body) = body {
        json.push_str(&format!(",\"body\":{}", json_string(body)));
    }
    json.push('}');
    json
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn read_back(repo: &str, tag: &str, commit: &str, prerelease: bool) -> Result {
    let published = gh_text(&["api", &format!("repos/{repo}/releases/tags/{tag}"), "--jq", "[.tag_name, .draft] | @tsv"])?;
    let latest = gh_text(&["api", &format!("repos/{repo}/releases/latest"), "--jq", ".tag_name"])?;
    let untagged = gh_text(&["api", &format!("repos/{repo}/git/matching-refs/tags/untagged"), "--jq", "length"])?;
    let problems = read_back_problems(tag, &published, &latest, &untagged, prerelease);
    if !problems.is_empty() {
        return Err(format!("{tag} was sent for publishing, but {}; nothing was deleted", problems.join("; ")).into());
    }
    check_tag(repo, tag, commit)?;
    println!("{tag} is published and read back as expected");
    Ok(())
}

fn read_back_problems(tag: &str, published: &str, latest: &str, untagged: &str, prerelease: bool) -> Vec<String> {
    let mut problems = Vec::new();
    if published != format!("{tag}\tfalse") {
        problems.push(format!("releases/tags/{tag} reads '{published}', not a published release"));
    }
    if !prerelease && latest != tag {
        problems.push(format!("releases/latest is {latest}"));
    }
    if untagged != "0" {
        problems.push(format!("{untagged} untagged-… tag(s) exist"));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn assets(names: &[&str]) -> Vec<Asset> {
        names.iter().enumerate().map(|(i, n)| Asset { id: i.to_string(), name: (*n).to_owned() }).collect()
    }

    const SHA: &str = "dae929fa3adea0ce8117211ff3a7b5a3cabf5e43";

    #[test]
    fn arguments_are_checked() {
        let ok = parse_args(&strings(&["--dry-run", "o/r", "v0.24.0", SHA, "/tmp/w", "v0.23.0"])).unwrap();
        assert!(ok.dry_run);
        assert_eq!(ok.previous.as_deref(), Some("v0.23.0"));
        assert!(!parse_args(&strings(&["o/r", "v1.0.0-rc.1", SHA, "w"])).unwrap().dry_run);
        for bad in [
            &["o/r", "v1", SHA][..],
            &["o", "v1", SHA, "w"],
            &["o/r/x", "v1", SHA, "w"],
            &["o/r", "1.0.0", SHA, "w"],
            &["o/r", "v1\"|x", SHA, "w"],
            &["o/r", "v", SHA, "w"],
            &["o/r", "v1", "DAE929FA3ADEA0CE8117211FF3A7B5A3CABF5E43", "w"],
            &["o/r", "v1", "dae929f", "w"],
            &["o/r", "v1", SHA, "w", "v1"],
            &["--dry-run"],
            &[],
        ] {
            assert!(parse_args(&strings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_a_verified_annotated_tag_on_the_commit_passes() {
        assert_eq!(annotated_tag("tag\tabc\n", "v1").unwrap(), "abc");
        assert!(annotated_tag("commit\tabc\n", "v1").unwrap_err().to_string().contains("lightweight"));
        assert!(annotated_tag("", "v1").unwrap_err().to_string().contains("no tag"));
        assert!(annotated_tag("tag\ta\ntag\tb\n", "v1").is_err());
        assert!(tag_target(&format!("commit\t{SHA}\ttrue\n"), "v1", SHA).is_ok());
        assert!(tag_target(&format!("commit\t{SHA}\tfalse\n"), "v1", SHA).unwrap_err().to_string().contains("not verified"));
        assert!(tag_target("commit\t0000\ttrue\n", "v1", SHA).is_err());
        assert!(tag_target(&format!("tree\t{SHA}\ttrue\n"), "v1", SHA).is_err());
    }

    #[test]
    fn the_release_is_found_once() {
        assert_eq!(parse_release("7\ttrue\tfalse\n", "v1").unwrap(), Release { id: "7".into(), draft: true, prerelease: false });
        assert!(parse_release("", "v1").is_err());
        assert!(parse_release("7\ttrue\tfalse\n8\ttrue\tfalse\n", "v1").is_err());
        assert!(parse_release("7\tyes\tfalse\n", "v1").is_err());
        assert!(parse_release("x\ttrue\tfalse\n", "v1").is_err());
    }

    #[test]
    fn names_must_equal_the_previous_releases_with_the_version_changed() {
        let previous = strings(&["SHA256SUMS.txt", "pdfcraft-0.23.0-macos-universal.dmg", "pdfcraft-0.23.0-macos-universal.dmg.sigstore.json"]);
        let expected = expected_names(&previous, "0.23.0", "0.24.0");
        let good = ["SHA256SUMS.txt", "pdfcraft-0.24.0-macos-universal.dmg", "pdfcraft-0.24.0-macos-universal.dmg.sigstore.json"];
        assert!(compare_names(&expected, &assets(&good)).is_ok());
        let missing = compare_names(&expected, &assets(&good[..2])).unwrap_err().to_string();
        assert!(missing.contains("missing [\"pdfcraft-0.24.0-macos-universal.dmg.sigstore.json\"]"), "{missing}");
        let extra = compare_names(&expected, &assets(&[&good[..], &["stray.txt"]].concat())).unwrap_err().to_string();
        assert!(extra.contains("extra [\"stray.txt\"]"), "{extra}");
        assert!(compare_names(&expected, &assets(&[&good[..], &good[..1]].concat())).is_err(), "a name twice");
        assert!(compare_names(&BTreeSet::new(), &[]).is_err(), "no files at all");
    }

    #[test]
    fn assets_must_be_uploaded_with_plain_names() {
        assert_eq!(parse_assets("5\tuploaded\ta-1.0.zip\n").unwrap(), vec![Asset { id: "5".into(), name: "a-1.0.zip".into() }]);
        assert!(parse_assets("5\tstarter\ta.zip\n").is_err());
        for name in ["../a", "a/b", ".hidden", "a b"] {
            assert!(parse_assets(&format!("5\tuploaded\t{name}\n")).is_err(), "{name}");
        }
        assert!(parse_assets("5\tuploaded\n").is_err());
    }

    #[test]
    fn the_checksum_list_must_cover_exactly_the_packages() {
        let hash = "0".repeat(64);
        let listed = parse_sums(&format!("{hash}  a.dmg\n{hash} *b.msi\n")).unwrap();
        let files = assets(&["SHA256SUMS.txt", "SHA256SUMS.txt.sigstore.json", "a.dmg", "a.dmg.sigstore.json", "b.msi", "b.msi.sigstore.json"]);
        assert!(check_sums_cover(&listed, &files).is_ok());
        assert!(check_sums_cover(&listed, &assets(&["a.dmg", "b.msi", "c.rpm"])).unwrap_err().to_string().contains("c.rpm"));
        assert!(check_sums_cover(&listed, &assets(&["a.dmg"])).unwrap_err().to_string().contains("b.msi"));
        assert!(check_sums_cover(&BTreeSet::new(), &assets(&["SHA256SUMS.txt"])).is_err());
        for bad in [
            format!("{hash}  a\n{hash}  a\n"),
            format!("{hash}  \n"),
            "short  a\n".into(),
            format!("{}  a\n", "G".repeat(64)),
            format!("{hash}\ta\n"),
        ] {
            assert!(parse_sums(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn notes_go_first_with_a_blank_line_and_only_once() {
        let body = compose_body("## Changes you may notice\n\n- One.\n", "## What's Changed\n* x").unwrap().unwrap();
        assert_eq!(body, "## Changes you may notice\n\n- One.\n\n## What's Changed\n* x");
        assert_eq!(compose_body("## Changes you may notice\n\n- One.\n", &body).unwrap(), None);
        assert_eq!(compose_body("Notes", "").unwrap().unwrap(), "Notes\n\n");
        assert!(compose_body(" \n\n", "body").is_err());
    }

    #[test]
    fn one_patch_carries_the_tag_draft_and_latest_together() {
        assert_eq!(patch_payload("v0.24.0", true, None), r#"{"tag_name":"v0.24.0","draft":false,"make_latest":"true"}"#);
        assert_eq!(
            patch_payload("v1.0.0-rc.1", false, Some("a \"b\"\n\\c\t\u{1}é")),
            r#"{"tag_name":"v1.0.0-rc.1","draft":false,"make_latest":"false","body":"a \"b\"\n\\c\t\u0001é"}"#
        );
    }

    #[test]
    fn read_back_reports_each_problem() {
        assert!(read_back_problems("v1", "v1\tfalse", "v1", "0", false).is_empty());
        assert!(read_back_problems("v1", "v1\tfalse", "v0", "0", true).is_empty(), "a pre-release isn't latest");
        let all = read_back_problems("v1", "v1\ttrue", "v0", "1", false);
        assert_eq!(all.len(), 3, "{all:?}");
    }
}
