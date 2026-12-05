# What this fork carries

PlutarchPages is upstream [PdfCraft](https://github.com/storytold/pdfcraft) plus the changes below.
[Fork changes](README.md#fork-changes) describes them for users; this file is for whoever merges
upstream next.

Last upstream merge: `97d53c47` (23 November 2026), upstream's UI port onto its craft framework
(#8160). Upstream's `main` after it is the next merge.

Upstream drift is checked every Monday at 04:43 UTC, and on demand through the
**Upstream drift** workflow. It records the exact revisions, ahead/behind counts (every commit, and
first-parent only, which counts each merged upstream pull request once) and merge-tree
conflicts in the job summary and the standing **Upstream drift report** issue. It changes no branch.
Run `cargo xtask upstream-drift` after fetching upstream to preview locally. A clean preview still
needs `cargo xtask fork-check` and the normal checks before a reviewed merge.

## Stricter than upstream on purpose

Upstream's tests for these were changed to assert the fork's behaviour. Keep them that way.

- **Redaction** refuses when content under the marks is also used where the marks don't reach.
  Upstream goes ahead. Tests in `crates/redact` and `crates/automation`. This check runs before
  upstream's pattern guard, so 2 upstream tests in `crates/redact/tests/pattern_redaction.rs`
  expect its `StillUsed` refusal where both would refuse, and so does upstream's
  `an_xobject_of_unknown_subtype_under_a_mark_goes` in `crates/redact/src/tests.rs`. A page whose
  drawn content is too large or can't be read to check refuses with `Unchecked` instead. An inline widget under a mark is
  removed with its field, as upstream does (`an_inline_widget_under_a_mark_takes_its_field`).
- **Copy-restricted documents** refuse text extraction through the tools, including `text_find`.
- **`app.alert` replies** must be one of the alert's own button ids (1 OK, 2 Cancel, 3 No, 4 Yes).
  Upstream turns a reply of 1 (OK) on a Yes/No or Yes/No/Cancel alert into 2 (Cancel), which a
  Yes/No alert cannot return; here it is an invalid alert response, as any other id outside the
  set is (`alert` in `crates/js/src/globals.rs`; test
  `ok_on_an_alert_without_an_ok_button_is_an_invalid_answer` in `crates/js/src/globals/fork_tests.rs`).
- **An empty password** never skips the Document Open prompt or lifts restrictions. `pdfcraft-cli
  check-one` checks before it renders.
- **CSV exports** write formula-like cells as text, and import doesn't strip the apostrophe, so a
  neutralised cell doesn't round-trip back into a formula. A signed number stays a number, including
  an amount with thousands commas or a `$` (`-1,234.56`, `-$50.00`); `runs_as_formula` in
  `crates/xfdf/src/lib.rs` holds the rule and `FORMULA_CELLS` in `crates/xfdf/src/tests.rs` its cases. Tab-delimited
  export guards the same way and its import keeps the apostrophe too, so upstream's
  `tab_delimited_export_guards_formula_cells_and_round_trips` expects `'=SUM(A1:A9)` back.
- **Crypt filters** named by a reference that can't be read are never `/Identity`. Upstream reads
  the reference as absent, which saves the stream in the clear. Here a stream's `/DecodeParms` or
  `/Name`, or a `/Name` that `/CF` doesn't hold, takes the document's filter, and a save drops its
  `/Crypt`; `/StmF`, `/StrF`, `/EFF`, `/CF`
  or `/CFM` from `/V 4` on refuses the file, as does a selector naming a filter `/CF` doesn't hold
  or an `/Encrypt` and `/ID` referring to more than
  4,096 objects. `crypt_name` and `encrypt_dict` in `vendor/craft-pdf/src/cos/security.rs` and
  `encryption_members` in `vendor/craft-pdf/src/cos/document/open.rs` hold this, with tests in
  `crates/cos/tests/it/encryption.rs`. The cos
  part of upstream's `9203e4a6b` (#5548) came in ahead of the next merge; its hayro-syntax patch 30
  and renderer tests didn't.
- **Saving after Apply Redactions** refuses, writing nothing, while the document about to be
  written still holds the removed text in a place the user can clear: bookmarks, attachments and
  their text data, comments, `/Info` and XMP, links, actions and scripts, form field values, XFA
  data, signers' names and other applications' private data. Upstream only counts some of these
  places. The refusal lists each place by kind, page and object, never by its text. Every route
  that writes the edited document checks before the writer stamps its date and ID
  (`Session::refuse_redacted`: Save, Save As, signing, timestamps, LTV, Optimize, Reduce File Size,
  Extract and Split), and a file that keeps an earlier revision refuses too. A save refuses only
  for a whole removed run of 4 or more letters or digits at word edges, or a value of 2 or more
  words part of a run (`Search::whole`, linear in what it searches). Told when applying, never
  refused: a form's own wording (field names, tooltips, choice options, the XFA template),
  name-tree names, single words, a run joined to other letters, attachment data that isn't text
  and objects past the sweep's first 4,000,000. Not searched at all: page content (the
  redaction's own check), appearance streams, form XObjects, images and marked content. The engine holds each apply's removed text with its undo
  step until a save (`Editor::held`). Code in `crates/redact/src/elsewhere.rs` and `metadata.rs`
  and `crates/engine/src/session/save.rs`; tests in both crates' `tests/fork_tests.rs`. Upstream's
  `crates/redact/src/tests/elsewhere.rs` expects the new counts' fields as zero.
- **Auto-tag running text** fails towards content when a line may hold an amount. A band line on
  every page is a header or footer only if it holds no currency sign of any script (Unicode
  category Sc) and no digits other than years: 4 ASCII digits from 1900 to 2099 with no `-`
  (U+002D), `−` (U+2212) or `(` directly before them and no `)` directly after
  (`Annual report 2026`, `(c) 2026 Firm` run; `300`, `(500)`, `-2026`, `(2026)`, `AUD 500`,
  `GST 10%` don't; other scripts' digits never read as a year). Known limit: an amount from 1900
  to 2099 repeated on every page without those marks reads as a year and runs, whether unsigned
  (`Total 2000`) or signed another way (`[2026]`, `（2026）`, `–2026`, `- 2026`, `2026-`,
  `Balance 2000 CR`). A line whose numbers change runs only if it
  reads as a page number with no other label (`3`, `iv`, `Page 3`, `3 of 9`, `- 3 -`) and the
  number steps by one a page (any start, unnumbered pages skipped). Round brackets and a dash or
  minus (`-`, `−`, `–` or `—`) on one side only, inside square brackets or not (`(3)`, `-3`,
  `3-`, `–3`, `[-3]`), mark an amount, so such a changing number stays content; `[3]`, `- 3 -`
  and `– 3 –` run. Known limit: a bare number in square brackets or between paired dashes
  that steps by one a page runs as a page number whatever its size (`[500]`, `[501]`;
  `- 500 -`, `- 501 -`), as neither shape marks an amount
  (`page_numbers_that_step_with_the_page_are_still_artifacts` pins both shapes). The pair may
  mix `-`, `–` and `—` (`– 500 -`; a `−` keeps the number content), and a minus inside it is
  read as decoration (`- -3 -`).
  Upstream matches any digits, so `Total 1,234.56` and `Total 7,890.12`, or `Amount due` on every
  page, become footer artifacts that screen readers skip. A page number beside other words
  (`Annual report, page 3`) stays content here. Code `repeats` in
  `crates/a11y/src/autotag_running.rs`, with tests `differing_amounts_at_the_same_height_stay_content`,
  `the_same_line_without_an_amount_still_repeats`, `total_2000_on_every_page_runs_as_a_year` and
  `page_numbers_that_step_with_the_page_are_still_artifacts` in
  `crates/a11y/src/autotag_running/tests/fork_tests.rs`.
- **FormCalc text** promotes to a number only when all of it, bar surrounding spaces, is one, and
  2 strings compare as text even when both hold numbers (XFA 3.3 pp. 1061, 1063). Upstream reads
  a numeric prefix (`"12abc" > 5` is 1) and compares numeric strings as numbers (`"10" > "9"` is
  1); here they give 0, so a text field holding digits compares with another as text, whilst a
  numeric field's value is a number. `whole_num` in `crates/js/src/formcalc/value.rs`, used by
  `to_num`, `truthy` and `node_value` (`access.rs`) and the comparison in `eval.rs`; `parse_num`
  keeps the prefix for `UnitValue` and `Parse`. Tests `two_strings_compare_as_text_even_when_they_hold_numbers`
  and `text_promotes_to_a_number_only_when_all_of_it_is_one` in `crates/js/src/formcalc/eval/fork_tests.rs`.
  Locale-sensitive ordering is a known gap, upstream's too: strings compare by code point.

## Only here

- The fork uses the Apache-2.0 licence for `constant_time_eq` 0.6.2, a dependency of `zip` 9.9.0.
  The distribution includes [the Apache licence](LICENSE-APACHE).
- Upstream's object layer is craft-pdf (storytold/craft-libs), with `crates/cos`, `crypt`, `filters`
  and `content` as facades over it. The fork's fixes to that code are applied to a vendored copy,
  `vendor/craft-pdf`, which the root `Cargo.toml` patches in;
  `vendor/craft-pdf/PATCHES.md` lists the fixes and how to move to another revision, and
  `cargo xtask fork-check` fails when the revision `Cargo.toml` names isn't the vendored base. The
  detached fuzz workspaces of the facades repeat the patch, and the PRC fuzz target moved to
  `crates/prc-render/fuzz` when the PRC reader became craft-prc.
- craft-ui-widgets (storytold/craft-libs) is vendored at the shared revision with 2 fixes, each marked
  `PdfCraft patch:` (`vendor/README.md`): an AccessKit click on a tab that isn't shown shows it, which
  the mode tabs' German and Japanese control tests rely on, and shortcuts name their modifiers from the
  catalogue (`Strg+Umschalt+S` in German), which
  `commands::localized_shortcuts_update_immediately_and_keep_command_ids_and_key_bindings` checks.
- `pdfcraft-cli audit --before <original>` (and `--before-password`) audits the original as
  well and adds `leaks` and `before` to the JSON line and `leaks: N before -> M after` to stderr
  (`apps/pdfcraft-cli/src/check.rs`, `options.rs`); without `--before` the output is upstream's.
- Search & Redact has 2 more patterns, `tfn` (Australian tax file numbers) and `abn` (Australian
  Business Numbers), matched by format alone, in `crates/redact/src/patterns.rs`; tests in
  `crates/redact/src/patterns/tests/fork_tests.rs`. Keep both variants when a merge changes `Pattern`.
- Remove Hidden Information follows owners, outlines, name trees, optional content `/Order`
  arrays and nested inline streams iteratively, as deep as a parsed file nests, so it and a save
  after Apply Redactions work on a 1 MiB thread stack (a Windows main thread's). An outline nested
  in place past `MAX_DIRECT_DEPTH` (256) levels refuses rather than being skipped (#212). Code in
  `crates/redact/src/sanitize.rs`; tests in `crates/redact/src/tests.rs` (upstream's file),
  `crates/redact/src/tests/fork_tests.rs`, `crates/engine/src/tests/fork_tests.rs` and
  `crates/cos/tests/it/deep_nesting.rs`.
- Redaction audit checks text and covers in nested Form XObjects and annotation appearance streams
  in paint order. Keep this path when merging upstream. Text in a tiling pattern or a Type3 glyph
  procedure fails the audit, which does not read it. Both text readings (`glyph_text` and the
  editor's) read the font an ExtGState's `/Font` sets (the `gs` arm of `interpret` in
  `crates/edit/src/text/interp.rs`), and the editor refuses to edit text in one. Words of
  block characters drawn over text are covers, placed by `TextLine::run_paint_orders` (each run's
  operator, kept in `TextLine::modes`), and translucent covers count as opaque. Upstream's #2408
  covers (thick strokes, black Highlight annotations, `hidden-under-white`) are merged with the
  fork's rules kept: an opaque cover hides text whatever its colour (upstream's `0.9 g` shading
  test reads `covered-text` here), a stroke is read only under a CTM that keeps the axes, and a
  stroke read as a band keeps the backdrop, so a translucent one is judged as a translucent fill.
- Text extraction and search flag possible differences between a page's text and what it shows.
  `near_background` covers near-white solid fills over an otherwise white backdrop, with bounded
  checks for overlapping glyphs. Paths, images and complex paint leave the backdrop unknown.
  `actual_text_differs` compares an ASCII replacement with the glyph text it replaces.
  `font_mapping_differs` compares a standard Type 1 font's ASCII outline encoding with its
  extraction mapping, using the fork's `OutlineGlyph::standard_encoding_char` accessor in hayro.
  Upstream builds hayro from craft-libs, so `vendor/hayro-interpret` is craft-libs' own copy at
  the shared revision with that accessor added (`vendor/README.md`), and `cargo xtask pdf-deps`
  accepts it and the vendored craft-pdf as local copies (`VENDORED` in `xtask/src/pdf_deps.rs`).
  `source_order_differs` marks reversed content order within a simple horizontal ASCII line.
  These are review signals. Accessible replacements and different writing orders can be intentional.
- The converters, speech, bookmark, optimiser, colour and Excel features.
- `program_is_executable` in `crates/ocr/src/tesseract.rs` has no early `return false` before its
  `cfg(not(unix))` block, so Clippy's `needless_bool` (from Rust 1.100) passes on Windows. Upstream's
  copy, from #977, fails the Windows gate on it. Take upstream's version at the next merge only if
  it has fixed this; otherwise keep this one.
- Mermaid colour scheme: `crates/ui-egui/src/theme.rs` holds every interface colour, and
  `chrome_literals_stay_in_the_theme` fails when a merge brings a colour literal back. The catalogue
  hues in `crates/engine/src/catalog.rs`, the app icon and `UPDATE_APP`'s accent follow it. The test
  only sees hexadecimal literals: decimal ones such as `from_rgb(230, 126, 34)` on chrome need
  searching by hand when upstream moves or adds a control. `cargo xtask fork-check` flags a line with
  a named colour, such as `Color32::WHITE`, that `xtask/baselines/named-colours.txt` doesn't list; a
  line it lists can still move onto chrome, so look at the controls upstream moves. Text over a page
  sits on `ON_PAGE_LABEL` (St Patrick's blue) chips, not the lavender selection colour, so
  `crates/ui-egui/tests/it/prepare.rs` expects that fill on a selected name tag; keep it at a merge.
- Brand: no ArtCraft name or logos (`AGENTS.md` section 1.2). Upstream merges add them back, in new
  files too. `cargo xtask fork-check` finds the name in paths, app code, packaging, `.github/` and
  the xtask; trademark-licensed assets still need a search.
  `LICENSES.toml` has no `docs/brand/LICENSE-brand.txt` document, and its `NOTICE` hash is the
  fork's `NOTICE`.
- The app menu: `APP_NAME` in `crates/ui-egui/src/menus.rs` is `PlutarchPages`, which titles the
  macOS app menu. Tests draw the in-window bar, which shares the mode tabs' row, so on macOS the
  longer title moves the tabs right and folds menus into "…" sooner. The Preferences test in
  `crates/ui-egui/tests/it/control.rs` looks for that title, the 2 `mode_tabs_keep_the_hand_over_*`
  tests in `editing.rs` use a 1600 pt window and `long_view_menu_fits_a_short_window` in `view.rs`
  a 1100 pt one. Keep them when a merge changes those tests: only Nightly macOS runs them on macOS.
- `non_active_comparison_document_completes_native_script` in `crates/ui-egui/src/script_dialog.rs`
  pins the session clock after creating its source and expects a fresh realm after Save As, as
  `mark_saved` gives a full rewrite. Upstream's copy expects the realm to survive, which holds only
  when the source is created and saved in the same second (about 1 run in 30 failed). Keep the
  fork's version when a merge changes that test.
- `buttons_take_presses_as_the_scripts_show_them` in `crates/ui-egui/tests/it/view.rs` waits up to
  about 6 s for the page's open action before pressing (`6a0b7055b`). Upstream's copy runs a fixed
  2 frames, which failed 2 of 3 Windows gates when the action had not yet run. Keep the fork's wait
  when a merge changes that test.
- Update check and repository links point at yungSNAT. `new_updater` in
  `crates/ui-egui/src/platform/updates.rs` ignores ArtCraft Launcher's version pins, which are keyed
  by the `pdfcraft` id. Don't give `UPDATE_APP` another id to avoid them: it also names the packages
  and binaries the updater installs. `PDFCRAFT_NS` in `crates/xfdf/src/xfdf.rs` keeps upstream's
  URL: it is the XFDF namespace of PdfCraft's own attributes, so XFDF files interchange with PdfCraft.
- Update results: `crates/ui-egui/src/platform/updates.rs` keeps the fork's themed, translated dialog
  over `craft_update`'s `CheckResultDialog`, which is English only with its own colours. Upstream
  merges change `crates/ui-egui/tests/it/updates.rs`, so keep the fork's tests there. Its strings
  are overlay rows (Translations).
- Translations: the interface catalogues are craft-i18n's, at `craft-i18n.rev`, as upstream's are.
  [Translating PlutarchPages](TRANSLATING.md) explains how to report and fill the fork's gaps.
  [docs/translation-gaps.md](docs/translation-gaps.md) (fork only) holds the last fork report, and
  `the_translation_gaps_document_is_current` in `crates/ui-egui/src/i18n/fork_tests.rs` fails when
  a merge moves it: run `cargo xtask i18n-report --fork` then, replace the document's block and
  update the commit and craft-i18n revision it names (the test checks only the block).
  The fork's rows that craft-i18n doesn't have are in `crates/ui-egui/i18n-fork/<locale>.tsv`, and
  `crates/ui-egui/build_i18n_fork.rs` embeds each before craft-i18n's `pdfcraft.tsv`; 2 calls in
  `build.rs` reach it, so keep them when a merge changes `craft_i18n` or `locales`.
  `the_fork_overlay_is_embedded_and_served` fails when an overlay row stops being served or
  craft-i18n gains one: delete that row from the overlay then, and update the file's `sha256` in
  `ATTRIBUTION.toml`, where each overlay is an `[[asset]]`. A build with `CRAFT_I18N_REQUIRED=1`
  fails when an overlay listed there is missing. Every release build job checks out craft-i18n at
  that commit.
- Flatpak manifests don't carry upstream's `--filesystem=xdg-data/ArtCraft/versions:ro` grant, which
  lets an upstream launcher's version choices reach the app.
- Shared CI: workflows from `storytold/craft-common-actions` are pinned to a commit. Upstream merges
  restore `@main`, so reapply the pins. `.github/workflows/house-rules.yml` isn't carried: it runs
  craft-common-actions at `@main` and checks `AGENTS.md` against craft-contrib's, which this fork's
  departs from on purpose. Nor is `.github/workflows/sonarcloud.yml`: SonarQube Cloud analyses this
  fork automatically (`.sonarcloud.properties`), so the workflow's scan was always skipped. Delete
  either when a merge brings it back.
- Releases: `.github/workflows/release.yml` is this fork's own and uses nothing from
  `craft-common-actions`. It builds unsigned packages, tests an installed MSI and an upgrade from the
  latest published release with `packaging/windows/test-install.ps1`, and only drafts the release. The
  draft job also records a GitHub build provenance attestation for every draft file with
  `actions/attest`; releases drafted before that step was added have none. Keep it over
  upstream's. Its FreeBSD, riscv64, web and Flatpak jobs are ported from that repository's
  `release.yml` at `2b3fb9dc`, without the FreeBSD Cargo cache action, and
  `packaging/linux/arch-package.rs` replaces its `arch-package` action. Run as root, it drops privileges,
  then stages the payload and runs `makepkg` with `arch.PKGBUILD`. The release job builds the helper for
  the container host, independently of the package architecture. All are first included in the
  release after v0.15.0, and the `assets` job fails unless all 30 packages are there.
- VirusTotal: `.github/workflows/virustotal.yml` is this fork's own. When a release is published, it
  calls `virustotal-release.yml` from `ryanduguid/release-policy`, pinned to a commit, which uploads
  the release's files to VirusTotal and links each report in the release notes. It needs the
  `VT_API_KEY` repository secret.
- Linux identity: the Flatpak's id is `io.github.yungSNAT.PlutarchPages` and the Arch package is `plutarchpages`, so
  neither updates or replaces upstream's. The id names the repository's owner because Flathub verifies
  `io.github.<owner>` ids against it; the v0.16.1 and v0.18.1 bundles were
  `io.github.EquityBot.PlutarchPages`, from before the account was renamed, and README's Downloads
  section tells their users how to move to the new id with their settings. If a merge brings back
  `packaging/linux/flatpak/ai.storyteller.pdfcraft*.yml`, move its changes across and delete it. The
  other packages still use `ai.storyteller.pdfcraft` and the `pdfcraft` package name, which v0.15.0
  shipped, so they can't be installed alongside upstream's either.
- `packaging/linux/flatpak-oci.sh` is deleted: nothing here called or documented it, and the
  releases publish no OCI image (`flatpak-bundle.sh --oci` still builds the layout). Delete it
  when a merge brings it back.
- `packaging/linux/nfpm.yaml` takes its glibc floors from `package.sh`, because riscv64 builds on Ubuntu
  24.04 and needs 2.39. Upstream hard-codes 2.35, which understates it there.
- `cargo xtask icons` (`xtask/src/icons.rs`) replaces upstream's `packaging/icons.sh` and writes
  the same files. If a merge changes or brings back the script, port the change to `icons.rs` and
  delete it. The icon licence notes and ATTRIBUTION rows name the command.
- `packaging/windows/win_checks.rs` (with `win_checks_{json,policy,tests}.rs`) replaces the PowerShell font-notice
  validation and installer policy fixture logic in `font-notices.ps1`, `test-font-notices.ps1` and
  `test-install-policy.ps1`, which compile the standalone Rust helper on demand with `rustc --edition=2024 -D warnings`.
  `xtask/tests/packaging_helpers.rs` compiles it, `package.rs` and `unix_package.rs` with `--test` and runs their
  unit tests, so the workspace tests (the CI gate and coverage) run them.
- `packaging/windows/package.rs` (with `package_{pe,fs,meta,sign,tests}.rs`) replaces the build, PE header checks,
  staging, model/font notice bundling, WiX invocation, portable staging/ZIP orchestration and CLI smoke
  test in `package.ps1` (still delegating `Compress-Archive` to PowerShell), which keeps only its thin shim,
  and the Authenticode signing of upstream's `sign.ps1` (`package_sign.rs`: the same signtool arguments,
  with the Azure Trusted Signing client fetched by `curl.exe`, checked against its pinned SHA-256 and
  unpacked by `tar.exe`). If a merge changes or brings back `sign.ps1`, port the change to
  `package_sign.rs` and delete it.
  A signing secret that is set but blank counts as unset, so the files are left unsigned with the
  warning. `check-install-policy.ps1`, `test-msi.ps1` and `test-install.ps1` stay PowerShell: they use
  the Windows Installer API (`WindowsInstaller.Installer`: a safe-mode package session with condition
  evaluation and type-51 actions in the first 2, `RelatedProducts` in `test-install.ps1`), no safe Rust
  binding covers those calls (msica 0.4.1 and msi 0.11.1 checked on 27 November 2026), and FFI would
  need `unsafe`, which the workspace forbids. `security-audit.ps1`, a read-only Authenticode/YARA
  inspector, stays PowerShell too: it reports `Get-AuthenticodeSignature`'s status with the signer and
  the timestamper for any signed file (executables, MSI packages, catalog-signed files), also when the
  signature is not trusted. The safe wrappers (codesign-verify 0.2.0, verifysign 1.1.2, checked on 27
  November 2026) give a signer only for a trusted signature and no timestamper, and `WinVerifyTrust`
  through `windows-sys` needs `unsafe`. Parsing the signature in safe Rust (the authenticode crate for
  the signer, `cms` for the timestamp countersignature, a wrapper's error code for the status) would
  cover executables only, not MSI or catalog-signed files, so it is not taken.
- `packaging/unix_package.rs` (with `unix_package_{env,fs,linux,freebsd,macos,flatpak,web,cert,tests}.rs`)
  replaces the Unix and web packaging orchestration in `packaging/linux/package.sh`,
  `packaging/linux/flatpak-bundle.sh`, `packaging/freebsd/package.sh`, `packaging/macos/package.sh`,
  `packaging/macos/import-cert.sh` and `packaging/web/package.sh`, compiling on demand via
  `run_unix_packager` in `packaging/env.sh`. `packaging/env.sh` keeps its pure shell variable setup for
  workflow steps without a Rust toolchain (`release.yml`'s `version` job); `packaging/linux/postinst.sh`
  remains a dpkg/rpm maintainer scriptlet (constraint 1); `packaging/macos/dmg/generate.py` stays Python
  for Pillow/LittleCMS/`ds_store`/`mac_alias` asset generation (constraint 2).
- Schedules: GitHub runs a scheduled workflow as the account that last changed its `cron` line, and
  stops it when that account can no longer run workflows. `fuzz.yml` runs at 03:18 UTC, a minute
  after upstream's, so that this repository's account is its actor. Taking upstream's line in a
  merge is fine: the merging account becomes the actor.
- Windows registration: `PlutarchPages.*` names and its own context-menu component GUIDs, so it doesn't
  share registry state with an upstream install. `pdfcraft.exe` stays, so `App Paths\pdfcraft.exe` and
  `Applications\pdfcraft.exe` are still shared: installing it alongside upstream isn't supported.
- CodeQL: `.github/codeql/codeql-config.yml` excludes tests and `vendor/`.
- Dependabot: `.github/dependabot.yml` doesn't list `/crates/filters/fuzz`. That crate is its own workspace and
  depends on `crates/filters`, which inherits from the root workspace. Dependabot fetches it without
  the root, so the cargo job failed. Remove it again if a merge restores it. It also ignores minor
  and major updates of `skrifa` and `harfrust`, which `pdfcraft-fonts` keeps on egui's versions so
  both share one `read-fonts`: a grouped update that raised them alone failed to build (#211, #220).
- Post-merge CI: `freebsd.yml` and `windows-arm64.yml` run on a push to `main` only when it changes
  their pull request paths, and each also runs weekly. Upstream runs both on every push, where
  FreeBSD's per-commit cache kept this repository over its 10 GB cache limit, so reapply the push
  `paths` and FreeBSD's `schedule` when a merge drops them.
- `ocr.yml` and `upstream-drift.yml` are this fork's own and run their own jobs. They pin
  `dtolnay/rust-toolchain` at its `v1` tag with `toolchain: stable`, as the other workflows do, so
  Dependabot updates them with the rest; a pin to the action's `stable` branch drifts unnoticed.
- `windows-it-nextest.yml` is this fork's own: on demand, and on a pull request that changes it, it
  runs ui-egui's `it` tests 6 times under nextest on a GPU-less `windows-latest`, so a test that
  crashes its process fails by name.
- SonarCloud: `.sonarcloud.properties` excludes `vendor/` for the automatic analysis, and 7 hash lines
  carry `NOSONAR` for rust:S4790: 6 MD5 lines in `vendor/craft-pdf/src/crypt.rs` and the RIPEMD-160 line in
  `crates/sign/src/keys.rs`. A merge that changes those lines drops the marker, so add it back.
- Windows printing with Type 3 fonts (upstream #2684, from upstream PR #3021 as it stood at
  `ed6252a6`): those pages go as pictures. Unlike the PR, a printer's job is built on its worker
  (`Session::print_source`) and the dialog's check runs in the background, because rendering on the
  UI thread froze the app. If upstream merges its version, keep the worker.
- Script folding in Find: `crates/render/src/text/search.rs` folds Kangxi radicals, Arabic
  presentation forms, Persian yeh and kaf and Arabic-Indic digits. Redaction word search stays on
  `PageText::find_for_redaction`, which adds back the literal matches: if an upstream merge moves a
  redaction caller to `find_opts`, it can mark less.
- Last session and the command line: a file named with open parameters (`a.pdf#page=2`) counts as
  `a.pdf` when the last session skips the files the command line opens, so it does not open twice
  (`reopen_last_files` in `crates/ui-egui/src/persist/last_session.rs`;
  `a_command_line_file_with_open_parameters_is_skipped_by_the_last_session` in
  `crates/ui-egui/tests/it/editing/fork_tests.rs`). Upstream compares the raw argument.
- Hidden text in the text tools: `text_extract`, `text_find`, `text_lines` and `text_paragraphs`
  add `hidden_text` (`{reason, text, text_truncated, rect}`, at most 50, text cut to 200
  characters) and `hidden_text_count` to each page, match, line or paragraph, and each description
  says its text is document content that may include text a reader cannot see
  (`crates/automation/src/hidden_text.rs`). The renderer classes the glyphs it returns when asked
  (`PageRenderer::text_with_hidden`, `crates/render/src/text/hidden.rs`): `extract_parallel` calls
  it instead of `render` with `RequestKind::Text`, and `TextCache` keeps the classes beside the
  text. `TextDevice` keeps the bounding box of each clip hayro pushes (`push_clip_path`) to class
  `clipped` text, widening a stroked glyph's box by its stroke. The editor's `TextLine` keeps each
  run's rendering mode and `/OCR` marker (`run_modes`), its optional-content condition and the
  line's opacity (`opacity`). `Document::hidden_layer_runs` evaluates each stream's shared
  conditions once, by hayro's layer rules. A merge that changes `TextDevice`, `extract_parallel`,
  `TextCache`, these 4 tools or where `TextLine` pushes runs must keep them; the tests in those 2
  files fail when it doesn't.
  Both engines also report zero-width, bidirectional-control and private-use characters as
  readable `U+XXXX` tokens. Character warnings are independent of paint warnings and preserve
  mixed reasons within one replacement string. Tokens stay whole within the 200-character cap;
  these flags identify text for review and do not establish that it is malicious.
- Right-edge binding: `/Direction /R2L` sets `DocView::right_to_left`, whatever the default view, and
  `DocView::layout` mirrors each two-page row. Upstream's open PR #4239 adds a command for the same
  layout: if it lands, keep the file's `/Direction` deciding how a document opens.
- `text_edit` doesn't offer `aligns`: upstream lists it and then refuses every use, as existing
  paragraphs can't keep a row's alignment yet. Its test expects the unknown-argument refusal.
- `publish = false` in every crate and app: `pdfcraft`, `pdfcraft-cos`, `craft-ui` and other names
  this workspace uses belong to unrelated crates on crates.io. Give any crate upstream adds the
  same line.
- Redaction drops an image's original XObject when it removes or clears the image under a mark
  (`734deb02`, for upstream issue #389, still open), clears an image partly under the marks once
  for every draw of it, through any resource name (`23005ebd`), and redacts an image or form that
  several pages draw with the marks of all of them (`ac75a54f`). Keep these in
  `crates/redact/src/interp.rs` and `lib.rs`; the tests are in `crates/redact/src/tests.rs`.
- When a redaction rewrites content at or after an inline image and the streams as written would
  not read back as the operators it kept, it re-encodes every copied stream from that image on that
  holds `EI`. A copied `EI`, even inside a token (`FOOEI`, `/BEI`), could otherwise end the image
  in the renderer and swallow the operators before it. Re-encoding leaves out unknown operators
  holding `EI` (#198), unreported, and keeps an added item's `/PCAdded`. `process_from` and
  `reads_back` in `crates/redact/src/interp.rs`; tests in `crates/redact/src/tests/fork_tests.rs`.
- Reduce File Size saves its copy only when it is smaller by more than a new `/ModDate` can
  explain (`reduce_saves` in `crates/engine/src/optimizer.rs`, `2b56095f`, for upstream issue
  #490, still open). The app and automation both call it.
- `text_paragraphs` and `Document::text_lines` read lines and blocks from one cached pass
  (`e522af08`, #77): `PageTextCache` in `crates/engine/src/history.rs` and `text_lines_and_blocks`
  in `crates/edit/src/text/blocks.rs` and `crates/engine/src/document.rs`, with smaller edits to
  `crates/edit/src/lib.rs` and `crates/engine/src/open.rs`. Keep it unless upstream caches the same
  pass. The change is generic, so it could go upstream.
- Filling a form once per data row: the `form_fill_batch` tool and `pdfcraft-cli form-fill-batch`
  write one filled PDF for each row of a CSV, tab-delimited or JSON file, each row all or nothing
  (`crates/automation/src/form_fill_batch.rs`, `apps/pdfcraft-cli/src/form_fill.rs`,
  `docs/cli-form-fill-batch.md`; tests in `crates/automation/tests/it/form_fill_batch.rs` and
  `apps/pdfcraft-cli/tests/it/form_fill_batch.rs`). `table_records` in `crates/xfdf/src/lib.rs`
  reads records up to a limit, and `import_table` shares its CSV reader (`csv_records`), now
  stopping after the names and first row it takes (`crates/xfdf/src/tests/fork_tests.rs`). When upstream changes `import_table`'s CSV
  reading, make the change in `csv_records`.
- Batch output through the folder as opened: `publish` in `crates/automation/src/batch.rs` (used by
  `doc_batch` and `form_fill_batch`) opens the output folder one name at a time from the root,
  refusing links, and makes and names each file relative to it, so a folder swapped for a link
  after the path check cannot redirect the write. Unix uses `rustix` `openat`. Windows has no
  handle-relative create in std and the workspace forbids `unsafe`, so it uses `fs_at` (made
  relative to a held folder, deleted by handle) and `winx` (`GetFinalPathNameByHandleW`,
  `ReOpenFile`): each folder is held without `FILE_SHARE_DELETE`; each file and folder made is
  checked by its own handle to be in its held parent and deleted by that handle if not; an anchor
  file held without delete sharing keeps the output folder non-empty (a folder with an entry cannot
  become a reparse point) whilst the temporary file, written through a handle that shares no
  delete or write and read back under one that shares no write, is renamed by path. An empty
  output is refused, as only a file with data refuses a symbolic link. Not covered: an empty
  file or folder made through a relative symbolic link before it is deleted by handle, which
  stays if another process fills or holds it; a file another process puts at the temporary name,
  which can take the output name (that output then fails and the file is left alone); and
  network folders. This closes the link escapes the
  tests demonstrate; it is not a by-construction guarantee, which would need `OBJ_DONT_REPARSE` on
  every relative open and a rename by handle. Tests in the same file. Keep it over upstream's
  `create_dir_all` and `tempfile` unless upstream makes publishing handle-relative.
- LibreOffice has one route, `crates/external`: off until the user turns on External converters,
  with a version floor, a cancel flag and a process-tree kill. Its folder is owner-only on Unix and
  it stops LibreOffice once the files it writes anywhere in that folder pass the size limit (or
  outnumber what the watcher measures cheaply), as upstream's runner did for its output folder. Upstream's v0.21.1 added its own
  runner in `crates/create/src/office.rs`; here that file keeps only the detection (`is_office`,
  `OFFICE_EXTENSIONS`), and its fresh-profile settings (no macros, no link updates) moved to
  `profile_arg` in `crates/external/src/lib.rs`. File ▸ Open converts through
  `OpenContext::office_to_pdf`, which uses the session's converters; upstream's
  `pdfcraft_engine::office_to_pdf` and `pdfcraft_create::{office_to_pdf, libreoffice}` are gone.
  Upstream's Office tests expect the converters-off message, and `crates/automation/tests/it/office.rs`
  turns them on. `source_kind` takes an Office file only when its bytes look like one and its
  extension is in `OFFICE_FILES` (no macro-enabled or template formats).
- Flatpak: no `--talk-name=org.freedesktop.Flatpak`, which upstream added so its update helper can
  run `flatpak-spawn --host`; that is a way out of the sandbox. `crates/ui-egui/tests/flatpak_updates.rs`
  checks the fork's 2 manifests for it. Flatpak users install a new bundle by hand.
- The redaction audit's glyph reading keeps text a clip hides: upstream's #3503 skips it in
  `FormWalk::walk` (`crates/edit/src/text/lines.rs`), which here applies only when
  `logical_text` is set, as the text is still in the file.
- Optimizer: Discard form actions and Discard external cross-references are upstream's
  (`form_actions.rs`, `external_refs.rs`). External cross-references then also runs this fork's
  sweep (`crates/optimize/src/actions.rs`), which removes `GoToR` and `Launch` actions upstream
  keeps: form fields, pages and the catalog's open action and triggers (`report.external_refs`).
  Remove PDF/A and PDF/X identification (`standards.rs`) is this fork's.
- Convert to gray (`doc_convert_gray`, `crates/optimize/src/colors.rs`) predates upstream's Convert
  colours (`doc_convert_colours`), which also converts to gray. Both are kept; retiring the fork's
  tool changes the automation interface, so it needs its own review.
- Signing a field that locks others (FieldMDP: `/Lock`, read-only and `/SV` reasons) is the
  fork's, in `crates/sign/src/pdf/field_lock.rs`. Validating a lock is upstream's #6757
  (`locks.rs`); the fork's own validation and its `locked form fields` kind were retired at the
  `b192e36f` merge. A form too large to compare whole now reads as Unknown (upstream's
  `Locked::Unchecked`), not Invalid; it is still never Valid. Signing refuses a lock it can't
  read, so upstream's `an_unreadable_lock_leaves_a_later_fill_unknown` (`crates/sign/tests/it/field_locks.rs`)
  is `an_unreadable_lock_is_refused_at_signing` here.
- XFA's XML tree (`crates/xfa/src/xml.rs`, upstream's since it left roxmltree) keeps one copy of
  each element name and namespace (`intern`). With a copy for each element, merging a prototype
  with 20,000 children took 3.4 times the CPU time and failed
  `prototype_children_that_write_nothing_still_count_against_a_budget` under coverage. Upstream
  moved to craft-xfa's tree, which does not intern; the `b192e36f` merge keeps this one.
- A 16-bit PNG becomes 8-bit samples in one buffer asked for fallibly (`png_image` in
  `crates/create/src/lib.rs`), so too little memory is an error, not an abort. Upstream copies the
  samples twice with allocations that can't fail: about 3 GiB more for a 2 MB file of 16384 × 16384
  pixels.
- Font metrics: a page's walk reads each font once by `FontKey` (`select_font` in
  `crates/edit/src/text/interp.rs`). Upstream's v0.21.1 shares metrics between aliases of one font
  object its own way (`by_font`, `METRICS_BUILT`); its test counts `FONT_READS` here.
- Editing existing Chinese, Japanese, Korean, Arabic and Hebrew text, checked by
  `crates/edit/src/script_edit_tests.rs`. The Type 3 fallback (`type3_faces` in
  `crates/edit/src/text/fallback.rs`) also holds the craft-fonts Simplified Chinese and Korean
  faces, the Chinese one first for text only it draws (`is_chinese`). A matching bundled CJK face
  completes a subset with outlines of the new characters, not embedded whole (`encodable_font` and
  `FallbackBuilder::prepare` in `crates/edit/src/text_regions/styled.rs`). An Arabic span keeps
  the first program of its face on the page, a subset's too, whose own cmap and GSUB give its
  letters a joining form wherever the bundled Arabic face does (`joins_arabic`, comparing the 2
  shapings glyph by glyph), whose GPOS places every mark and dot glyph (`places_marks`) and stacks marks where the
  bundled face does (`stacks_marks`), whose codes are its glyph ids and which draws the span only
  in forms the page itself drew with it, shaping the page's own words as the page drew them
  (`drawn_like_page` on the page's words, `drawn_words`), and
  that shapes each row and word with every glyph
  inked (`arabic_span` in `crates/edit/src/text_regions/styled/scripts.rs`, `draws_every_glyph`
  in `crates/fonts/src/source_shaping.rs`), shown in that font's own codes where they are glyph
  ids its ToUnicode names (`arabic_program_run`); other Arabic spans use the bundled Arabic
  outlines (`outline_glyph_resources` in `crates/edit/src/added/draw.rs`). `shape_with_program`
  refuses, on every path, a shaping that reaches a glyph with no outline outside white space. Right-to-left styled paragraphs
  are right-aligned and a single row grows to the left (`paragraph_geometry`). `replace_line`
  refuses Arabic letters and keeps a right-to-left line's right edge (`right_edge_gap` in
  `crates/edit/src/text/rewrite.rs`). A line edit that needs Type 3 outlines keeps the line's font for the
  characters it draws, and the next edit reads the line back in that font (`adopt_source_font`). `japanese_replacement_missing_a_glyph_after_240_changes_nothing`
  picks a character no bundled face draws. Keep these at the next merge unless upstream covers the
  same pages.
- The control channel's transport tests live in
  `crates/ui-egui/src/control/transport/transport_tests.rs`, not inline in `transport.rs`, so
  CodeQL's test exclusion (`.github/codeql/codeql-config.yml`) covers them: their clients parse the
  server's replies, which `rust/unsafe-deserialization` flagged. Upstream's changes to those tests
  go into that file at the next merge.
- Windows first starts wgpu with Direct3D 12 alone, on a GPU that drives a display, when nothing
  chose the renderer or adapter (`dx12_first`, `hardware_dx12_only` and `dx12_alone_may_use` in
  `apps/pdfcraft/src/main.rs`): listing OpenGL adapters too starts an OpenGL context on every
  launch. If that run fails before the app starts, upstream's run (Direct3D 12 and OpenGL) and then
  eframe's OpenGL follow, and the `dx12-alone-failed` file in the settings folder skips the first
  run on later launches with the same display GPUs. Keep these runs at the next merge.
- `pdfcraft-cli completions <bash|zsh|fish|powershell>` prints zero-dependency shell completion
  scripts matching the CLI subcommands and options (`apps/pdfcraft-cli/src/completions.rs`, wired
  into `apps/pdfcraft-cli/src/main.rs` and `apps/pdfcraft-cli/src/batch.rs`; tests in
  `apps/pdfcraft-cli/tests/it/completions.rs`). Keep this when upstream changes `pdfcraft-cli`.
- XFA `instanceManager.moveInstance(from, to)` moves a row in JavaScript and FormCalc, where
  upstream's is a stub that moves nothing: `XHost::move_instance` (`crates/js/src/xfa/instances.rs`)
  records `XfaEffect::MoveInstance`, and the engine applies it as `DataOp::Move`, which moves the
  data element in the datasets packet (`crates/xfa/src/data/merge.rs`). A move is an effect
  barrier, as an add or a remove is (`crates/js/src/xfa/host.rs`, upstream's file); it moves
  pending focus and the script's presence and access overrides with their rows, does nothing on a
  subform that does not repeat, and charges the SOMs it renumbers to the run's byte budget. Both
  languages take exactly 2 places, each a number or numeric text at least 0, as Adobe's XML Form
  Object Model reference gives one 2-integer syntax for both. Tests in the
  fork test files of `crates/js/src/xfa/instances`, `crates/js/src/formcalc/eval`,
  `crates/xfa/src/data`, `crates/engine/src/tests` and `crates/engine/src/xfa`
  (`crates/engine/src/xfa/fork_tests.rs`). Keep this at the next merge unless upstream's move
  does the same. A `removeInstance` likewise drops the presence and access overrides of the
  removed row and moves those of later rows up one, as a SOM index counts same-named siblings
  (XFA 3.3 p. 92, 'Repeated Elements'; the instance manager 'can delete instances', p. 353);
  upstream leaves them keyed by their old SOMs (test
  `xfa_remove_instance_moves_the_overrides_of_later_rows_up`). A presence, access or value written
  through a reference a script kept to a removed row, or to anything under it, does nothing
  (`XHost::removed` in `crates/js/src/xfa/host.rs`; test `writes_through_a_removed_row_change_nothing`):
  the removed row keeps its old SOM, which now names the row that moved up into its place. Known
  gaps, upstream's too: no `indexChange` script runs when an add, a remove or a move changes an
  instance's index (XFA 3.3 p. 395); `removeInstance` keeps the last instance even under
  `occur min="0"`, and a remove it refuses (below the minimum or out of range) does nothing and
  raises no error (`XHost::remove_instance`); and the host does not read `mergeMode`, so an add,
  a remove or a move goes ahead on a subform under `mergeMode="matchTemplate"`, which Adobe's
  reference says disables them.
- Command-line options that act on documents (`--page`, `--zoom`, panels, tools, dialogs) wait until
  the startup opens settle (`PdfCraftApp::set_launch_option`, run in order by `apply_launch_options`, called from `apps/pdfcraft/src/main.rs`); upstream
  applies them straight after scheduling the opens, so they reach the tab already in front or none.
  Window preferences (`--theme`, `--language` and the like) still apply at once. Tests:
  `platform/open_worker/tests/launch_options.rs`.
- Last-session restore keeps the user's choice (#197). A restored file opens behind unless it is the
  saved active one; if that one fails (not a PDF, password cancelled), the last restored tab takes
  focus rather than Home (`settle_session_restore_focus`); choosing Home, Combine or a tab while a
  restore is still opening keeps it behind (`suppress_session_restore_activation`); naming such a file
  again brings it to the front; a file the session lists twice opens once, at the first page.
  Upstream restores the saved active file in front whatever the user did meanwhile. Tests:
  `platform/open_worker/tests/session_restore.rs`. The fork's older startup tests
  (`platform/open_worker/tests/fork_tests.rs` and its `focus.rs`, `precedence.rs`) stay behind
  `#[cfg(port_pending)]`; PORT-LIST names which of them the new tests replace.

## Fixed differently upstream

The fork fixed these before upstream did. Upstream's `main` now has its own fix: at the next merge,
take upstream's side, keep only the fork's tests that upstream's don't cover, then delete the entry.

- Variation selectors stay with their character when text is edited (`fa90fd89`, #51). Upstream's
  `98b47619` (#4899, in v0.21.1) fixes the same in `crates/edit/src/text/fallback.rs`; both
  `is_variation_selector`s are still here, and `linebreak::between` keeps the fork's check. Not
  retired at the `b192e36f` merge: whether upstream's fix covers line breaking and bidi is unproven.
- Import Data reads a CSV whose header holds a quoted tab as CSV (`472a0d99`, #23). Upstream's
  `crates/xfdf/src/lib.rs` has its own quoted-tab check. The same commit's Indexed colour space
  part is upstream's `4aad36cf1`, already merged. Not retired at the `b192e36f` merge, which kept
  both checks: retiring the fork's needs its test run against upstream's alone.

## Taken ahead of the next merge

These upstream commits are cherry-picked unchanged unless an entry names a fork change. The next
merge brings the same lines; where an entry names a conflict, keep the fork's lines there, and any
upstream change inside the hunk, as the pick's lines are already in it. Delete the entry then.

- A redaction refusal names its page: upstream #7009 (`10d0e155`, 26 November 2026), picked as one
  commit against its first parent. Its lines are upstream's; the one conflict, in
  `crates/redact/src/interp.rs`, was 2 sides adding functions at the same place, so both are kept
  (the fork's `record_form_draw` and `marks_of_other_draws`, upstream's `form_data`). The
  following merge brings #8160 too (R4915), and conflicts in 2 places it otherwise would not:
  `crates/redact/src/lib.rs` at `redact_page_content(...).map_err(|e| e.on_page(pi + 1))` beside
  the fork's collecting pass, and `crates/redact/src/interp.rs` at the `error` field of `Output` beside
  the fork's `Shared` and `Cleared`. In both, keep the fork's lines and any upstream change
  inside the hunk.
- Auto-tag marks running headers, footers and page numbers as pagination artifacts: upstream
  #7810 (`6f1c601a`, 26 November 2026), picked as one commit against its first parent. Its lines
  are upstream's apart from the fork change 'Auto-tag running text' above (in
  `crates/a11y/src/autotag_running.rs`: keep it when the merge brings upstream's version); the
  following merge brings #8160 too (R4915).

- Snapshot tests on the tests' recording clipboard: the test file's harness line from upstream
  `0cee4164` (23 November 2026, 'use deterministic native UI fixtures in CI'), taken alone. At
  `97d53c47` `tests/it/snapshot_tabs.rs` builds its app on the system clipboard, which a runner
  with no display cannot reach ('the system clipboard can't be reached'); upstream's own CI runs
  no virtual display for its tests and fixed the test instead. The rest of that commit (editing,
  pickers, print) comes with the next merge.
- The update check's dialog closes when a check finds a release, so the release's prompt can open:
  `crates/ui-egui/src/platform/updates.rs` from upstream `3d0e75c9` (26 November 2026), with the
  fork's `RELEASES_PAGE`. At `97d53c47` the check dialog stays open over the queued prompt, saying
  'Updates have not been checked yet.', and a dialog closed by Escape reopened whilst the status
  was not idle (the commit's own reason). The fork test
  `a_launcher_pin_on_the_shared_id_does_not_stop_update_offers` needs the prompt. The rest of that
  commit (pickers, text selection, open worker tests) comes with the next merge.
- The script prompt test settles the prompt before clicking OK: upstream #8247 (`8668de71`, 27
  November 2026), unchanged. At `97d53c47` `native_button_popup_and_response_resume_without_replaying_the_script`
  clicks OK on the first frame the prompt shows, whilst it is still recentring, so the click can
  miss and the field stays empty (upstream #8222).

## Dropped at the `97d53c47` merge

Upstream's UI port onto its craft framework (#8160) removed the code these fork changes sat on.

- Comments panel in screen-reader mode laid every card out (`virtual_list` in
  `panels/comments_panel.rs`). The panel is now craft's `CommentsPanel`, whose list builds only
  the rows in view and offers no public way to build them all; each row carries its position and
  the list's size for AccessKit, and the lead card stays built. The fork test
  `screen_reader_mode_lays_out_every_comment_card` stays gated (`tests/it/comments/fork_tests.rs`)
  until craft offers that hook.
- Protect's password strength colours from theme tokens: upstream's Protect dialog no longer has a
  strength meter.
- The shared page-range controls of Enhance scanned file and Recognize Text (`OcrPages::controls`,
  with accessible names): both dialogs now use craft's `PageRangeOptions` parameter.
- The image crop drag's clamp on bounds that round (`clamp_crop`, which could panic in `f32::clamp`) and
  its test `crop_drag_survives_bounds_that_round`: upstream's crop is craft's `CropOverlay` with
  `min_side`, and neither the app's crop path nor craft's crop geometry (rev `0a6e42b8`) calls
  `clamp` with bounds that come from the picture.
- `external_ui::stem` and its test: converted files are named by upstream's `open_converted_pdf`
  (`a_finished_conversion_opens_as_a_pdf_named_after_its_source` covers the name).
- The platinum + by the pointer while files are dragged over the Organize grid: the grid is now
  craft's tile grid, which marks the insert gap in the accent and draws no + by the pointer. The
  fork test `files_dragged_over_the_grid_show_a_plus_by_the_pointer` stays, ignored with that reason.

- The old menu's labelled 'Scroll menu up' and 'Scroll menu down' arrows: the View menu is now craft's,
  so the fork's `view::long_view_menu_fits_a_short_window` checks that its last row, then Side
  panels, scroll inside the 400 pt window.
- 6 tests upstream deleted in its title bar port (`f06e027f`: the 5 macOS mirrored title bar tests
  and `narrow_tab_strips_accept_vertical_wheel_scrolling`) and the merge had kept: upstream's
  bodies, unchanged in the fork, for the title bar and tab strip craft now draws. Deleted as upstream did.

## Parity evidence taken from upstream

The port left 158 `parity/acrobat-features.toml` evidence entries pointing at tests it removed or renamed, so the
`parity` step failed. Upstream's fix `f4e722029` ('parity: point evidence at the craft-port UI tests') is taken whole:
62 entries repointed to the port's tests and 96 dropped, each drop named in its feature's notes as 'still to replace'
(`comment.connector-lines` and `misc.ui-screenshots` fall from shipped to partial). It conflicted in 2 features, resolved by hand:

- `organize.bookmark-appearance`: the fork's tools and notes kept; its 2 lost UI tests (`bookmark_titles_take_their_style_and_colour`,
  `a_document_colour_is_kept_where_it_reads`) are dropped and named in the notes.
- `comment.edit-comment-text`: cites upstream's `panel_and_card_actions_become_engine_edits` (it edits a reply's text) and the fork's
  `undo_and_redo_keep_a_reply_draft_left_open`; `ctrl_enter_posts_a_highlight_comment_and_shift_enter_adds_a_line` and
  `double_clicking_a_cards_text_edits_it` are named as lost.

Also `create.export-docx` cites `word_names_plutarchpages_and_its_fonts` after the fork's rename.

## Theme colours measured as drawn

The dark accent is Crimson (`accent.solid` `#990024`), a fill behind platinum text: menu rows, checked
boxes. Craft also checks `accent.solid` as a mark on the panels (3:1), which Crimson on black (2.38:1)
cannot meet without leaving the palette, so `palette::tests::the_theme_resolves_with_no_contrast_warnings`
skips that one dark pair and measures platinum on each accent fill instead. The theme pins dark
`accent.hover` and `accent.pressed` to Tyrian purple (platinum 10.08:1) and `accent.border`, the outline
of a selected control, to Red (4.55:1 on black). Craft draws some marks on the background straight from
`accent.solid` (links, the tab underline, the drop mark), which stay at 2.38:1 until craft offers a
separate token for them. Dark `state.hover` is Onyx `#2A2727` (1.42:1 on black). Light `text.faint`
stays `#5c5b5a`, 4.27:1 on the chrome strip and pressed rows: no palette grey in that role reaches
4.5:1 there (`#5B5B63`, the neutral border, is 4.23:1 on `#cecdcb` and 4.01:1 on `state.selected`).
The theme test names that pair as a known gap, pinned at 4.27:1, awaiting the owner's decision; the
4.5:1 threshold stays for every other pair.

Canvas overlays (selection frames, their handles) are drawn in the theme's `overlay.line`, the
accent itself: Crimson in light mode, not upstream's blue. Tests that find a selection frame by
colour use that token (`support::overlay_line`): `fill_sign`'s handle check looks for it, and
`content` counts only the test picture's own red, as Crimson and its blends are red too.

## Page shadows

Craft draws the page drop shadow in `surface.shadow`, black with alpha, over `surface.canvas`. The
dark canvas here is true black, so in dark mode the shadow is invisible and the 'Show Page Edge
Shadows' preference changes no pixel. No colour is added for it: in `tests/page_shadows.rs` only the
dark-mode checks that the shadow shows (`viewer_shadows_follow_the_preference_without_moving_pages`,
`rendered_page_content_is_identical_with_and_without_decoration`) are skipped, through
`DARK_SHADOW_GATED`; every light-mode check and the dark checks that pages and their content stay put
still run. The dark shadow colour awaits the owner's decision.

## Tests upstream fails

- The XFA signing tests open a second tab. The click test waits for that page’s screen rectangle, and the
  cancellation test signs by field name as soon as the form opens. Waiting for every tab to finish rendering
  timed out on FreeBSD before the cancellation test reached signing. Both tests still check the script’s effects.

- `platform::open_worker::tests::startup_files_wait_for_absolute_link_consent_and_preparation` fails on
  Windows at upstream `97d53c47` (run of unmodified upstream with only the Windows compile fixes,
  4 December 2026: panic 'the link asks before the file is touched'). The likely cause, not confirmed: the test writes the target's
  Windows path into a PDF literal string, where each backslash starts an escape, so the link names
  another file. It is ignored on Windows only, with that reason.
- 20 integration tests in `crates/ui-egui/tests/it` fail on Linux at upstream `97d53c47`. Proof: a run
  of unmodified upstream on Ubuntu with the gate's environment (craft-fonts `b076417b`, craft-i18n
  `866aff71`), 4 December 2026, failed each with the same panic as this fork's Ubuntu gate. Upstream's
  own Ubuntu gate on that commit stopped at its PDF dependency step before any test ran. All 20 now
  run on Linux.

  - `control::japanese_dialogs_errors_and_custom_action_names`
  - `control::lithuanian_inspector_title_updates_through_the_control_channel`
  - `control::preferences_menu_and_shortcut_allow_switching_interface_languages`
  - `control::simplified_chinese_signature_prompts_and_errors_keep_document_state`
  - `control::ukrainian_preferences_and_search_keep_command_ids`
  - `date_format::a_date_the_pdf_cannot_hold_is_refused_with_a_warning_first`
  - `date_format::month_names_follow_the_date_language_or_else_the_interface_language`
  - `editing::a_custom_property_whose_name_the_tools_refuse_is_listed_and_left_alone`
  - `fonts::arabic_ui_text_uses_craft_fonts`
  - `fonts::devanagari_ui_text_uses_craft_fonts`
  - `fonts::japanese_ui_text_uses_craft_fonts`
  - `fonts::primary_ui_fonts_cover_latin_and_cyrillic_catalogs`
  - `forms::lithuanian_calendar_localizes_months_and_weekdays_without_changing_field_values`
  - `javascript::native_script_prompt_uses_the_german_catalog_when_available`
  - `pickers::attachment_save_preserves_bytes_metadata_and_selected_destination`
  - `print::print_is_disabled_while_the_page_range_is_invalid`
  - `ui::long_german_tool_labels_stay_within_the_sidebar`

- `xtask` `parity::tests::run_reports_default_partial_and_json_on_committed_manifest` (the fork's
  test of upstream's manifest) is ignored on every platform. Upstream's own
  `parity/acrobat-features.toml` at `97d53c47` cites 148 test functions and 6 files its tree no longer
  has: `cargo xtask parity` on unmodified upstream `97d53c47` (4 December 2026) exits 1 with 157
  parity errors, the same 156 distinct errors as this fork's gate. The fork's own manifest entries
  give none. The entries stay as upstream wrote them, so later merges take upstream's fixes cleanly.

Form detection and the tests that select the built-in recogniser check its own model files.

PP-OCRv6 Small is the default desktop and web recogniser. Its pinned detector, recogniser and
dictionary are listed in `ATTRIBUTION.toml` and staged by `cargo xtask models`. Instructions for
shipping the assets and their notices are in `docs/releasing.md` and `packaging/web/README.md`.
Model, geometry and worker format regressions live in `crates/ocr/src/paddle/`.
The Recognize Text dialog gives the shared page selector a zero-based index. Its integration test
checks that the current page on a one-page document is displayed as page 1.

The command palette can run its selected command whilst open. The menus remain gated whilst
the palette or a modal dialog holds the window. The keyboard selection regression is in
`crates/ui-egui/tests/it/commands/fork_tests.rs`.

## Upstream files outside the fork's size limits

Codacy's Lizard flags these upstream files at `97d53c47` against the fork's limits (500 non-comment
lines a file, 8 parameters a function). The fork does not split upstream's files, so `.codacy.yaml`
excludes exactly these paths from Lizard alone; every other Codacy tool still analyses them. Values
are Lizard's on the merged files, whose fork changes are a few lines at most.

| File | Metric | Value |
|---|---|---|
| `crates/ui-egui/src/app/control.rs` | non-comment lines | 525 |
| `crates/ui-egui/src/app/prefs.rs` | non-comment lines | 539 |
| `crates/ui-egui/src/app/settings.rs` | non-comment lines | 557 |
| `crates/ui-egui/src/canvas.rs` | non-comment lines | 1818 |
| `crates/ui-egui/src/canvas/page_menu.rs` | parameters of `arrange_row` | 9 |
| `crates/ui-egui/src/canvas/page_overlays.rs` | non-comment lines | 631 |
| `crates/ui-egui/src/canvas/page_tools.rs` | non-comment lines | 632 |
| `crates/ui-egui/src/canvas/signature_drag.rs` | non-comment lines | 505 |
| `crates/ui-egui/src/canvas/tests.rs` | non-comment lines | 568 |
| `crates/ui-egui/src/dialogs/comment_props.rs` | non-comment lines | 540 |

Remove a path once upstream's file falls within the limits.

## Lints upstream fails

Upstream at `97d53c47` fails `cargo clippy --workspace --all-targets --locked -- -D warnings` on
stable 1.100.1 (45 errors in `pdfcraft-ui-egui`'s lib test alone, before its other targets build).
Where every finding of a lint is upstream's own line, the root `Cargo.toml` allows the lint so
upstream's files stay unedited: `dead_code` (12, all in `ui-egui`'s `tests/it` and
`apps/pdfcraft/src/windows_manifest.rs`), `iter_cloned_collect` (8), `cmp_owned` (2),
`unnecessary_cast` (2), and one each of `clone_on_copy`, `cloned_ref_to_slice_refs`,
`derivable_impls`, `double_ended_iterator_last`, `err_expect`, `field_reassign_with_default`,
`items_after_test_module`, `needless_borrow`, `redundant_closure_call`, `single_range_in_vec_init`,
`type_complexity` and `unnecessary_map_or`. Remove each allow once upstream's lines pass.

Lints that guard production code were not allowed. Their upstream findings were fixed in place at
this merge, so take upstream's side of these at the next merge if upstream is clean by then: test
modules under `#[cfg(all(test, ..))]` split into `#[cfg(test)]` and a platform `cfg` so
`allow-*-in-tests` applies (`platform/open_worker.rs`, `menus/tab_context.rs`), unused imports and
variables in `ui-egui`, a duplicate `let ctx` in `script_dialog.rs` and `persist/recovery.rs`, and
an empty line after a doc comment in `notices.rs`.

Upstream at `97d53c47` also fails to build on Windows: Print's Page Setup calls a
`main_window_handle` that does not exist (`workflows/print_ui/dialog.rs`). Upstream's own fix in
`940c2b6b8` (parent the driver's dialog to the active window) is applied here word for word, so the
next merge takes upstream's side. Its Windows clippy also fails on an unused `RecoveryStore` import
in `persist/recovery.rs`'s tests (the one test that uses it is Unix-only); upstream's own fix in
`ffcb87b57` (the import moved into that test) is applied word for word.

## Merging upstream

No schedule sets when to merge. Upstream merges have landed 1 to 9 days apart since 30 October
2026 (#25, #32, #69, #136, #155), and `upstream-drift.yml` updates an 'Upstream drift report'
issue each Monday (cron 04:43 UTC) with how far `main` trails upstream.

1. `git merge --no-ff` upstream's `main` on a `ryan/` branch. Never rewrite history.
2. Run `cargo xtask fork-check`. It fails when the merge brings back an ArtCraft name, a
   `storytold/pdfcraft` reference in app code or packaging (other than `links::UPSTREAM` and
   `PDFCRAFT_NS`), an `UPDATE_APP` without the fork's
   `repo`, a named colour the baseline doesn't list, `@main` or `secrets: inherit` in a workflow, a
   crate without `publish = false`, a hash line without its `NOSONAR`, the Flatpak grant or an
   `ai.storyteller` Flatpak manifest. Once a build script reads
   `CRAFT_I18N_DIR`, it also fails when a `release.yml` build sets `CRAFT_FONTS_DIR` without
   `CRAFT_I18N_DIR` and `CRAFT_I18N_REQUIRED=1` beside it. When a flagged named colour colours a page
   rather than chrome, `cargo xtask fork-check --write` records it. Search by hand for
   trademark-licensed assets.
3. Run `cargo xtask ci`, which runs `fork-check` again. `cargo xtask assets --write` regenerates
   `ATTRIBUTION.md`.
4. A failure that also occurs on plain upstream isn't the merge's fault: check before patching it.
5. Update the commit above.

The fork's own tests of an upstream test module sit in a `fork_tests` child module, so a merge
meets the fork's tests only where it changed or removed upstream's own (those stay in upstream's
file, and an upstream edit to one still conflicts). The upstream file adds `mod fork_tests;` after
its `use` lines, and the tests live in `<file stem>/fork_tests.rs`: `crates/audit/src/tests.rs`
keeps them in `crates/audit/src/tests/fork_tests.rs`, and an inline `mod tests { }` in `foo.rs` in
`foo/tests/fork_tests.rs`. A file that owns no directory (an integration test's crate root such as
`tests/optimize.rs`, or a file loaded through `#[path]`) names the file:
`#[path = "<file stem>/fork_tests.rs"]`. Add new fork tests there, not among upstream's, and point
`parity/` evidence at them.

Upstream's `document_worker_capacity_is_bounded_and_reusable` in `crates/js/src/session.rs` is
changed in place without changing what it asserts: it waits for the freed worker slot with no
branch of its own, so every line runs and Codecov's project figure does not move with thread
timing. Where a merge edits that test, keep the fork's wait.
