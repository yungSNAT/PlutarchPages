# Releasing PdfCraft

A release is made from a signed annotated tag (`v<version>`), enforced by maintainer policy and
repository rulesets rather than the workflow script. Pushing a `v*` tag runs
`.github/workflows/release.yml` on `refs/tags/v<version>`. It builds and tests the packages for
macOS, Windows, Linux, FreeBSD and the web, generates a validated repository source-tree `SPDX-2.3`
SBOM (`pdfcraft-v<version>.spdx.json`; excludes optional build inputs fetched separately such as
`craft-fonts`, `craft-i18n` and OCR models), signs every file with Sigstore, records build
provenance and SBOM attestations bound to `refs/tags/v<version>`, and creates a **draft** GitHub
Release named `PlutarchPages v<version>`. The `publish` job then checks the draft and publishes it.

The workflow builds the packages without platform certificates (no Authenticode or Developer ID
signing, no notarisation). What it adds is a Sigstore bundle per file, a validated SPDX-2.3 SBOM,
tag-bound build provenance and SBOM attestations and `SHA256SUMS.txt`.

The pipeline was ported from PhotoCraft's. User-facing names say **PdfCraft**; files, binaries and
ids stay lowercase (`pdfcraft-<version>-<platform>-<arch>.<ext>`, `ai.storyteller.pdfcraft`).

## Cutting a release

This is the sequence for cutting a release.

1. **Open a version-bump pull request.** It changes only `Cargo.toml` and `Cargo.lock` (see #418).
   The version lives only in `[workspace.package] version` in the root `Cargo.toml`:

   ```sh
   cargo xtask version                 # prints the current version
   cargo xtask version set 0.3.0       # or 0.3.0-rc.1; updates Cargo.toml and Cargo.lock
   ```

   Before merging, its hosted checks must pass and so must a release dry run. A push to a
   `ryan/release-*` branch is a dry run (see **Test runs** below).
2. **Merge it and wait for `ci.yml` on `main`.** The run for the merge commit must pass. The
   workflow's `version` job refuses a `v*` tag whose commit has no passing `ci.yml` run on `main`,
   or whose tag name does not match `Cargo.toml`.
3. **Tag the merge commit and push the tag.** Set `merge_sha` to the full commit ID from the
   passing run in step 2. Use the release version in place of `0.3.0` in these commands.

   ```sh
   git tag -s -a v0.3.0 -m "PdfCraft v0.3.0" "${merge_sha:?}"
   git push origin v0.3.0
   ```

   Optionally fast-forward the protected `release` branch pointer (`git push origin "${merge_sha:?}:refs/heads/release"`)
   afterwards for reference; pushing the tag itself triggers the workflow so attestations carry
   `refs/tags/v0.3.0`.
4. **Wait for the draft.** The workflow builds and tests every package and generates the SPDX-2.3
   SBOM, which takes about an hour. The `draft` job refuses a tag that sits on any other commit
   than the one built, and refuses a version that is already published. It writes `SHA256SUMS.txt`,
   signs it, the SBOM and every package, creates the draft `PlutarchPages v0.3.0` targeting the
   tagged commit with the notes generated from the merged PRs, then attests provenance and the SBOM.
   Versions with a pre-release suffix (`-rc.1`) are marked as pre-releases. The Windows x64 install
   test uploads `windows-install-stage-log` even on failure; re-run failed jobs if a runner flakes.
5. **The draft is checked and published.** The `publish` job runs `packaging/release_publish.rs`,
   which stops at the first failed check and leaves the draft unpublished:
   - the tag is annotated, signed and on the built commit;
   - the asset names match the previous release's, apart from the version (64 assets: 30 packages,
     `pdfcraft-v<v>.spdx.json`, `SHA256SUMS.txt` and their 32 `.sigstore.json` bundles);
   - `SHA256SUMS.txt` lists every package and the SBOM, and `sha256sum --strict -c` passes;
   - every file has `release.yml`'s provenance attestation for `refs/tags/v<v>`, and every package
     has the SBOM attestation.

   Immutable releases are on, so a published release keeps its files and tag. Make the dry run in
   'Test runs' below before you push the tag. To add notes, put `release-notes/v<version>.md` in the
   version bump pull request. Its text goes before the generated notes.
6. **If the `publish` job fails,** fix the cause and re-run it. If the attestation step failed,
   re-run the `draft` job first. A deliberate change to the package list fails the name check, so
   make the other checks by hand and publish that release yourself. Through the API, send `tag_name`
   with `draft=false` in the same request. Sending `draft=false` alone renamed the v0.24.0 release to
   `untagged-…` and created a stray tag of that name. If the job fails after publishing, the release
   is already public.
7. **VirusTotal.** `release.yml` starts `.github/workflows/virustotal.yml` once the release is
   published, and so does publishing by hand. It uploads each file and links the reports in the
   release notes. To run it by hand for a published tag, use
   *Actions ▸ VirusTotal ▸ Run workflow* with the `tag` input.

Re-running the tag workflow whilst the release is still a draft rebuilds it and replaces its assets.
Once it is published, the workflow refuses to touch that version again, so bump it first.

**Test runs:** a push to a `ryan/release-*` branch, a manual run (*Actions ▸ Release ▸ Run workflow*)
on any branch and the nightly schedule are **dry runs**. They build and test the same packages but
skip the CI-on-`main` check and the `draft` job, so nothing is signed or published. A full run takes
300 to 700 runner-minutes (macOS counted at 10), so make one full dry run of the commit before
tagging a release: a push to `ryan/release-*`, or a manual run with `targets` empty. The optional
`targets` input (`windows linux macos riscv64 freebsd web`; `linux` includes Flatpak and Arch) limits
a manual run to the packages being worked on; the package-list check is skipped for such a run. The
optional `version` input (such as `0.3.0-rc.1`) overrides `Cargo.toml` for that run only; each job
applies it with `cargo xtask version set` before building, so the binaries report it too
(`gh workflow run release.yml --ref <branch>`). The nightly run on `main` builds all targets,
including macOS.

## What gets built

| Platform | Artifacts | Built on |
|---|---|---|
| macOS 11+ (universal: Apple silicon + Intel) | `pdfcraft-<v>-macos-universal.dmg`, `pdfcraft-cli-<v>-macos-universal.zip` | `macos-15` |
| Windows 10+ x64 | `pdfcraft-<v>-windows-x64.msi`, `pdfcraft-<v>-windows-x64-portable.zip` | `windows-latest` |
| Windows 10+ x86 (32-bit) | `pdfcraft-<v>-windows-x86.msi`, `pdfcraft-<v>-windows-x86-portable.zip` | `windows-latest` |
| Windows 11 on ARM64 | `pdfcraft-<v>-windows-arm64.msi`, `pdfcraft-<v>-windows-arm64-portable.zip` | `windows-latest` (cross-compiled) |
| Linux x86_64 | `pdfcraft-<v>-linux-x86_64.{AppImage,AppImage.zsync,deb,rpm,tar.gz}`, `pdfcraft-cli-<v>-linux-x86_64.tar.gz` | `ubuntu-22.04` |
| Linux aarch64 | `pdfcraft-<v>-linux-aarch64.{AppImage,AppImage.zsync,deb,rpm,tar.gz}`, `pdfcraft-cli-<v>-linux-aarch64.tar.gz` | `ubuntu-22.04-arm` |
| Linux riscv64 | `pdfcraft-<v>-linux-riscv64.{deb,rpm,tar.gz}` (glibc 2.39+) | `ubuntu-24.04` (cross-compiled; CLI smoke-tested under QEMU) |
| Flatpak x86_64 | `pdfcraft-<v>-linux-x86_64.flatpak` | `ubuntu-24.04` (repackages the Linux tarball) |
| Flatpak aarch64 | `pdfcraft-<v>-linux-aarch64.flatpak` | `ubuntu-24.04-arm` (repackages the Linux tarball) |
| Arch Linux x86_64, aarch64 | `pdfcraft-<v>-linux-{x86_64,aarch64}.pkg.tar.zst` | `archlinux:base-devel` container on `ubuntu-24.04` (repackages the Linux tarball) |
| FreeBSD 15 x86_64, aarch64 | `pdfcraft-<v>-freebsd-{x86_64,aarch64}.tar.gz` | x86_64 FreeBSD VM on `ubuntu-latest` (aarch64 cross-compiled) |
| Web | `pdfcraft-web-<v>.zip` (a static site; see [`packaging/web/README.md`](../packaging/web/README.md)) | `ubuntu-latest` |

The ARM64 Windows build is cross-compiled on the x64 runner, so signing and WiX work as for the
other Windows builds; `.github/workflows/windows-arm64.yml` installs and runs it on ARM64 hardware.

Every binary reports its version (`pdfcraft --version`, `pdfcraft-cli --version`, *Help ▸ About*).
The workflow sets `PDFCRAFT_BUILD_SHA` and `PDFCRAFT_BUILD_DATE` (`packaging/env.sh` fills them in
for local builds): the commit is recorded in the macOS `Info.plist` (`PdfCraftBuildCommit`) and the
date in the AppStream metadata. The binaries don't embed the commit yet.

**Fonts:** every job checks out [craft-fonts](https://github.com/storytold/craft-fonts) at the commit
pinned in `release.yml` and builds with `CRAFT_FONTS_DIR` and `CRAFT_FONTS_REQUIRED=1`, so releases
embed its Japanese fonts and fail rather than ship without them (docs/development.md "Fonts and attribution"). Bump the pin
deliberately.

**OCR models:** desktop packaging stages the Scan & OCR models (#103).
The packaging scripts call `stage_models` (`packaging/env.sh`; `package.ps1` on Windows), which runs `cargo xtask models` to fetch every `kind = "model"` file in `ATTRIBUTION.toml` and verify its SHA-256.
The current detection and recognition files are `text-detection.onnx` and `text-recognition.onnx`.
Each model ships with its licence text and the directory's `ATTRIBUTION.txt`, so packaging needs the network.
Upstream announced the legacy RTEN download URLs' brownout in [ocrs #282](https://github.com/robertknight/ocrs/issues/282) on 2026-10-27 and directs consumers to the ONNX models.

Runtime discovery prefers a complete ONNX detection/recognition pair within each directory, then a complete legacy `text-detection.rten` / `text-recognition.rten` pair.
An incomplete ONNX update can therefore use an intact RTEN pair in the same directory.
Discovery never combines model formats or files from different directories.
Discovery tries an explicit `$PDFCRAFT_MODELS` override first, then the release-package
locations beside the executable. Debug builds also try the source tree's `assets/models/`.
The first directory with a complete supported pair wins, even if an earlier legacy pair precedes a later ONNX pair.

The release-package locations are `models\` beside `pdfcraft.exe` (MSI, portable zip), `PlutarchPages.app/Contents/Resources/models` (macOS), and `share/pdfcraft/models` beside `bin/` (deb, rpm, tar.gz, AppImage, Flatpak, FreeBSD).
The web build does not include these models, and OCR remains limited to the Latin alphabet without accents.

A model entry may name a second HTTPS location in `mirror_url` for the exact same bytes.
The downloader uses it if the primary download fails and verifies the same SHA-256.
A hash mismatch stops packaging. The current model pair has no verified byte-identical
mirror configured.

### macOS

`packaging/macos/package.sh` builds both architectures, joins them with `lipo`, and assembles
`PlutarchPages.app` from `Info.plist.in` (bundle id `ai.storyteller.pdfcraft`, macOS 11+, PDF declared
as a document type with rank Alternate, so PlutarchPages is offered under Open With without taking over
from Preview). Files opened from Finder arrive as Apple events, which
`apps/pdfcraft/src/apple_events.rs` receives.

- **Signing** uses the hardened runtime and a secure timestamp, executable first, then the bundle.
  `packaging/macos/import-cert.sh` puts the certificate in a temporary keychain, deleted at the end
  of the job.
- **Notarization:** the app is zipped and sent with `xcrun notarytool submit --wait`, the ticket is
  stapled, and the result is checked with `codesign --verify`, `stapler validate` and `spctl`. The
  app ships on a drag-to-Applications DMG, which is signed and notarized too.
  Its Finder window (background, icon size and positions) comes from
  [`packaging/macos/dmg/`](../packaging/macos/dmg/README.md), and its volume is named `PlutarchPages`
  without the version, which the window's background needs; the DMG file name keeps the version.
- **CLI:** `pdfcraft-cli` is signed and notarized as a zip. A bare executable can't hold a stapled
  ticket, so Gatekeeper looks it up online the first time a downloaded copy runs.

Without certificates (locally) the script signs ad-hoc and skips notarization:

```sh
packaging/macos/package.sh --arch aarch64     # quicker, host-only; --arch universal needs both targets
```

### Windows

`packaging/windows/package.ps1 -Arch x64|x86|arm64` builds with `-C target-feature=+crt-static`, so
neither the MSI nor the portable zip needs the Visual C++ redistributable.

- Before packaging, it reads both executables' PE headers: the machine type must match `-Arch`, and
  `pdfcraft.exe` must be a GUI-subsystem program (no console window, #57) while `pdfcraft-cli.exe`
  stays a console program.
- `pdfcraft.wxs` (WiX v5) is a dual-scope package (per-user by default into
  `%LOCALAPPDATA%\Programs\PlutarchPages`, per-machine into `Program Files\PlutarchPages` (`Program Files (x86)` for the 32-bit build),
  see `packaging/windows/INSTALLATION.md`) with a Start Menu shortcut, a
  desktop shortcut (on by default) and an App Paths entry. Both shortcuts are plain links to
  `pdfcraft.exe`, not advertised MSI shortcuts (#107, #143). The MSI version is the numeric `X.Y.Z`
  (MSI has no pre-release field), and same-version upgrades are allowed so release candidates replace
  each other. Icon ids end in `.ico` or `.exe` (Windows Installer requires it); packaging-lint checks
  this.
- `installer-ui.wxs` supplies native welcome, maintenance, progress, files-in-use and outcome
  dialogs. Full UI confirms success with Finish; failures and cancellations have distinct messages.
  The welcome dialog has an "Install to" row (a `PathEdit`, and Browse… into `BrowseFolder`, a
  native folder browser: drive list, folder list, Up, New folder, typed path; #1139), a "Create a
  desktop shortcut" checkbox and an "Add Edit and Combine files to the right-click menu of PDF
  files" checkbox, both ticked by default. Install sets the folder (`SetTargetPath`) before the
  dialog closes. `INSTALLFOLDER` is secure, so the choice reaches the elevated install, and
  `INSTALLFOLDER=<path>` works on the command line. The row starts on the folder
  `install-policy.wxi` chose for the scope picked on the first page (the recorded folder on an
  update), and an update installs into the recorded folder unless the command line gives one
  (`INSTALLATION.md`). `/qn` and `/qb` stay unattended and create both unless
  `INSTALLDESKTOPSHORTCUT=0` or `INSTALLPDFCONTEXTMENU=0` is passed;
  `INSTALLIMAGECONTEXTMENU=0` (no checkbox) leaves out the image menu. An update (the launcher runs
  `msiexec /passive` with no properties) keeps the desktop shortcut only if `PdfCraft.lnk` is still
  on the all-users desktop, so deleting it once keeps it away (#1058), and keeps each menu only if
  its key path is still in HKLM (#305). Both are AppSearch results read before the old version is
  removed. An update from a release that didn't have a menu yet (before 0.7.1 for the PDF menu,
  before 0.4.0 for the image menu, found by `OnlyDetect` Upgrade rows) adds it like a first install.
  A value given on the command line wins.
- The PDF right-click entry (#682) is a classic verb under
  `HKLM\Software\Classes\SystemFileAssociations\.pdf\shell\PdfCraft.Edit`, so it shows whichever app
  is the default for `.pdf` and never changes that default. Several selected PDFs (up to 15, the
  limit for a `Document` verb) start one `pdfcraft.exe "<file>"` each, and the single-instance
  hand-off opens them as tabs. On Windows 11 it is under "Show more options"; a first-level entry
  needs an `IExplorerCommand` handler and package identity (a sparse MSIX package), which the MSI
  doesn't have. "Combine files in PdfCraft" (#585) is a second verb in the same component,
  `PdfCraft.Combine`, running `pdfcraft --combine "<file>"` once per selected file; the
  single-instance hand-off sends them with `"combine": true`, and the running app adds them to
  its Combine files tab (`OsEvent::Combine`). Both verbs come and go with `INSTALLPDFCONTEXTMENU`.
- The image right-click entry (#190) is the same kind of verb, `PdfCraft.CreatePdf`, for ten image
  types, in its own component (`PdfcraftImageContextMenu`) since it became optional. Its rows moved
  out of `PdfcraftApp`; that's safe because `MajorUpgrade` removes the old version before installing
  the new one (`afterInstallValidate`), which `test-msi.ps1` checks.
- `test-msi.ps1 <file.msi>` checks the compiled shortcut, context-menu and dialog tables, and
  evaluates the first-install and update conditions of the desktop shortcut and both menus. Packaging
  runs it in a child process before signing, so the MSI isn't held open when signtool runs. The ARM64 install
  smoke test checks that both all-users shortcuts point at the installed `pdfcraft.exe` and are
  removed on uninstall, and that `INSTALLDESKTOPSHORTCUT=0` skips the desktop one.
- The portable zip holds both executables, the README, the licences, the OFL licence of each
  embedded craft-fonts family, and `portable.txt`. That marker beside `pdfcraft.exe` keeps the
  settings, logs, crash recovery and new digital IDs in `PdfCraftData\` next to the exe instead of
  `%APPDATA%` and `%LOCALAPPDATA%` (`crates/ui-egui/src/platform/portable.rs`). The MSI carries the same
  OFL notices; `-SkipBuild` requires `CRAFT_FONTS_DIR` so they can be staged, or
  `-BuiltWithoutCraftFonts` for binaries built without that input, and `test-msi.ps1` checks that
  the compiled MSI has OFL notice rows when expected (and none for a no-font build).
  Before either package is created, `font-notices.ps1` validates every declared OFL notice in
  `fonts/manifest.txt` and the native `fonts/simplified-chinese-manifest.txt` when present
  (required when `CRAFT_FONTS_REQUIRED` is set). Missing or empty family notices fail packaging;
  one family's notice cannot cover another. The check conservatively includes declared faces
  omitted by build-time size caps. `test-font-notices.ps1` exercises these failures in CI.
  The supplied checkout must match the existing binaries when using `-SkipBuild`.
  That presence check does not establish byte-for-byte payload or installation coverage;
  final package qualification still checks all notices against the staged files.
- **Signing:** `packaging/windows/package_sign.rs` (run by `package.ps1`) signs both executables and the MSI with `signtool`
  (SHA-256, RFC 3161 timestamp), from a `.pfx` (`WINDOWS_CERTIFICATE`) or Azure Trusted Signing
  (`AZURE_*`), whichever is configured. It is the one place to change when signing changes.

Locally: `dotnet tool install -g wix --version 5.0.2`, then `pwsh packaging/windows/package.ps1 -Arch x64`.

### Linux

`packaging/linux/package.sh` stages one FHS tree (both binaries, the desktop entry, hicolor icons,
AppStream metainfo) and makes every format from it: an **AppImage** (any distribution, nothing to
install), a **.deb** and an **.rpm** (built with [nfpm](https://nfpm.goreleaser.com) from
`nfpm.yaml`; they integrate with the menu, MIME and icon caches), a **.tar.gz**, and a CLI-only
**`pdfcraft-cli-<v>-linux-<arch>.tar.gz`** (the stripped `pdfcraft-cli` plus the licences and
README, for servers, CI and agent sandboxes). `--formats` picks a subset (`appimage deb rpm tar cli`).

The binaries are built on Ubuntu 22.04, the oldest GitHub-hosted image, so they need only
**glibc ≥ 2.35**: Ubuntu 22.04+, Debian 12+, Fedora 36+, RHEL 10. Windowing (X11, Wayland,
xkbcommon) and the GPU (Vulkan, EGL) are loaded at runtime from the system; the .deb and .rpm declare
them as dependencies (see `nfpm.yaml`).

Each AppImage embeds update information
(`gh-releases-zsync|storytold|pdfcraft|latest|pdfcraft-*-linux-<arch>.AppImage.zsync`), and its
`.zsync` is published beside it, so AppImageUpdate and AppImageLauncher can update it in place,
downloading only the changed blocks. `latest` is the newest published, non-pre-release version.
`package.sh` writes the `.zsync` when `zsyncmake` (the `zsync` package) is installed and warns
otherwise; the release job checks both.

**Flatpak:** the `flatpak` job turns each arch's tarball into a single-file bundle with
`packaging/linux/flatpak-bundle.sh` and `flatpak/io.github.yungSNAT.PlutarchPages.bundle.yml` (no Rust build;
the same binaries), then installs it and runs `pdfcraft-cli --version` in the sandbox.
`flatpak/io.github.yungSNAT.PlutarchPages.yml` is the from-source manifest for a later Flathub submission;
packaging-lint keeps the runtime and sandbox permissions (`finish-args`) of the two identical.
Printing is not available in the Flatpak yet: it runs `lp`, which the freedesktop runtime lacks
(the job logs a note); it needs the print portal. Users install the bundle with `flatpak install --user pdfcraft-<v>-linux-<arch>.flatpak`; the
freedesktop runtime comes from Flathub.

Locally (on Linux, with nfpm): `packaging/linux/package.sh` or `--formats "deb tar"`; then
`packaging/linux/flatpak-bundle.sh` for the Flatpak.

### FreeBSD

GitHub has no FreeBSD runners, so the `freebsd` job runs `packaging/freebsd/package.sh` in a FreeBSD
VM with the packages from `.github/workflows/freebsd.yml`. The tarball is a `/usr/local`-style tree
with the same desktop entry, metainfo and icons as Linux. FreeBSD has no code signing for loose
binaries; check the tarball against `SHA256SUMS.txt`.

### Web

`packaging/web/package.sh` runs `trunk build --release` in `apps/pdfcraft-web` and zips the site
with sample `_headers` and `.htaccess` files. Hosting (MIME types, compression, caching, iframes) is
covered in [`packaging/web/README.md`](../packaging/web/README.md).

## Secrets

`release.yml` uses no repository secrets and no deployment environment. The `draft` job gets
`contents: write`, `id-token: write` and `attestations: write` from its own `permissions` block, and
`GITHUB_TOKEN` creates the release. Sigstore signing is keyless, using the job's OIDC identity.

The packaging scripts can sign with platform certificates, but the release workflow does not supply
any, so the packages it builds are unsigned (macOS ad-hoc signed). The macOS notarisation and
Windows `signtool` sections above describe what the scripts do when run with certificates, for
example locally. They are not part of the release. The VirusTotal workflow needs the repository
secret `VT_API_KEY`.

## Checks

`.github/workflows/packaging-lint.yml` runs on every pull request, and on pushes that change `packaging/`, `assets/app-icon/` or the workflows: actionlint, shellcheck,
a PowerShell parse, xmllint (WiX, plist, MIME), `desktop-file-validate`, `appstreamcli validate`, and
the MSI icon-id check. The FreeBSD and Windows ARM64 workflows also exercise their packaging before a
release does.

## Scanner detections

Antivirus and reputation scanners sometimes flag a released file. Check the facts before you change
code or answer publicly. The first report was [issue #747](https://github.com/storytold/pdfcraft/issues/747),
a match of the `CobaltStrikeBeacon` family rule.

1. **Confirm the file is the release.** Compare its SHA-256 with `SHA256SUMS.txt` on the GitHub
   Release. Only a file whose hash matches the release says anything about that release.
2. **Record the signature.** `packaging/windows/security-audit.ps1` prints the Authenticode status:
   - `Valid`: the signature verifies.
   - `NotSigned`: no signature, as in developer and test builds. Not evidence of compromise by itself.
   - `HashMismatch`: the file changed after it was signed. Investigate.
   - `NotTrusted` or `UnknownError`: a signature exists but did not validate on this machine. Compare
     the signer and the hash with the release.
3. **Extract the payloads without running them.** Scan the executables inside the MSI and the
   portable zip, not only the outer installer. `7z x -oDIR pdfcraft-<version>-windows-x64.msi`
   extracts them. The payload names are WiX-internal, so tell the executables apart by their file
   type. Don't install or run the MSI or the extracted files.
4. **Scan with YARA and keep every match.** Use your own copies of YARA and the rule. PdfCraft
   bundles neither, and the helper never runs in the app, the installer or CI:

   ```powershell
   pwsh packaging/windows/security-audit.ps1 -Path .\pdfcraft.exe, .\pdfcraft-cli.exe -YaraExe C:\tools\yara64.exe -YaraRule C:\rules\CobaltStrikeBeacon.yar
   ```

   The output lists each matched identifier with its offset, and the SHA-256 of the rule file.
   Record where the rule came from and its revision. For CAPEv2's `CobaltStrikeBeacon` rule, that is
   the commit that last changed `data/yara/CAPE/CobaltStrikeBeacon.yar`.
5. **Find the condition branch.** Family rules usually have alternative branches, such as
   `all of ($x*) or 2 of ($a*) or ...`. Copy the rule, make one rule per branch with only the strings
   it uses, and scan again to see which branch fired.
6. **Interpret with care.** A match on generic repeated-byte patterns says much less than a match on
   distinctive code or strings, and it does not show that the software belongs to the family. Rules
   change too: CAPEv2 commit `9b599185` (2024-12-05) lengthened this rule's two repeated-byte patterns
   from 4 to 16 bytes to reduce false positives, so an older rule revision can match files that the
   current one does not. Don't alter PdfCraft's binaries to change a scanner's result. That changes
   nothing about the software.
7. **Report.** To the scanner, send the file's SHA-256, the release URL, the rule name and revision,
   and the matched identifiers and offsets. Report PdfCraft problems at
   <https://github.com/storytold/pdfcraft/issues> with the same facts.
