<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme: light)" srcset=".github/assets/banner-phone-light.svg">
    <source media="(max-width: 600px)" srcset=".github/assets/banner-phone.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/banner-light.svg">
    <img src=".github/assets/banner.svg" width="100%" alt="PlutarchPages: Read, organise and secure PDFs, in pure Rust. Pixel art of an unrolled scroll beside the PlutarchPages wordmark in slab-serif block letters.">
  </picture>
</p>

<div align="center">

[![tests](https://github.com/yungSNAT/PlutarchPages/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/yungSNAT/PlutarchPages/actions/workflows/ci.yml)
[![Codecov](https://codecov.io/gh/yungSNAT/PlutarchPages/graph/badge.svg)](https://codecov.io/gh/yungSNAT/PlutarchPages)
[![Mutation score (PDF collection)](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FyungSNAT%2FPlutarchPages%2Fmain%2F.github%2Fmutation-score%2Fbadge.json)](.github/mutation-score/report.md)<br>
[![SonarCloud](https://sonarcloud.io/api/project_badges/measure?project=EquityBot_PlutarchPages&metric=alert_status)](https://sonarcloud.io/summary/new_code?id=EquityBot_PlutarchPages)
[![Codacy code quality](https://app.codacy.com/project/badge/Grade/5ce0643c37eb4a8e9635595492f66c87)](https://app.codacy.com/gh/yungSNAT/PlutarchPages/dashboard)
[![CodeQL](https://github.com/yungSNAT/PlutarchPages/actions/workflows/codeql.yml/badge.svg?branch=main)](https://github.com/yungSNAT/PlutarchPages/actions/workflows/codeql.yml)
[![dependency status](https://deps.rs/repo/github/yungSNAT/PlutarchPages/status.svg)](https://deps.rs/repo/github/yungSNAT/PlutarchPages)<br>
[![SLSA build provenance](.github/assets/badges/slsa.svg)](https://github.com/yungSNAT/PlutarchPages/attestations)
[![OpenSSF Scorecard](https://raw.githubusercontent.com/ryanduguid/.github/badges/yungSNAT/PlutarchPages.svg)](https://scorecard.dev/viewer/?uri=github.com/yungSNAT/PlutarchPages)
[![OpenSSF Best Practices](https://www.bestpractices.dev/projects/16133/badge)](https://www.bestpractices.dev/projects/16133)
[![OSV-Scanner](https://github.com/yungSNAT/PlutarchPages/actions/workflows/osv-scanner.yml/badge.svg?branch=main)](https://github.com/yungSNAT/PlutarchPages/actions/workflows/osv-scanner.yml)
[![VirusTotal release reports](https://github.com/yungSNAT/PlutarchPages/actions/workflows/virustotal.yml/badge.svg)](https://github.com/yungSNAT/PlutarchPages/releases/latest)<br>
[![release](https://badgen.net/github/release/yungSNAT/PlutarchPages/stable?label=release&color=66023C&labelColor=000000)](https://github.com/yungSNAT/PlutarchPages/releases/latest)
[![rust: 1.95+](.github/assets/badges/rust.svg)](Cargo.toml)
[![licence: MIT OR Apache-2.0](.github/assets/badges/licence.svg)](#licence)

[Downloads](#downloads) · [Install and use](#install-and-use) · [Fork changes](#fork-changes) · [Alternatives](#when-to-choose-something-else) · [FAQ](#frequently-asked-questions) · [Community](#community) · [Development](#development) · [Credits](#credits) · [Licence](#licence)<br>
[Inherited from PdfCraft](#inherited-from-pdfcraft): [Highlights](#highlights) · [Read](#read-anything-beautifully) · [Find](#find-it-select-it-copy-it) · [Organize](#organize-pages-like-cards-on-a-table) · [Combine &amp; split](#combine-and-split-without-losing-a-thing) · [Protect](#open-protected-documents-and-respect-their-rules) · [Forms &amp; layers](#comments-forms-layers-and-attachments) · [Scan &amp; OCR](#scan-pages-then-read-the-words-back-before-trusting-them) · [Everywhere](#runs-everywhere-stays-yours) · [Agents](#built-for-agents-too) · [How it's built](#how-its-built) · [What's next](#whats-next)

</div>

PlutarchPages is a free, open source PDF reader and editor for Windows, macOS, Linux, FreeBSD and the web, built in Rust. It is for people who want to read, organise, combine, split, redact and password-protect PDFs on their own computer, with no account, telemetry or cloud processing.

- Its redaction audit finds text left behind in a redacted PDF. In a [26-file benchmark](docs/redaction-audit-benchmark.md) on 12 December 2026, a source build flagged all 19 unsafe PDFs and passed all 7 safe ones.
- It creates PDFs from CSV, Markdown and email files, exports detected tables to Excel and reads pages aloud.
- The `pdfcraft-cli` command line and an opt-in MCP server give scripts and AI agents the same engine.
- It is licensed under MIT or Apache-2.0, at your option.

**PlutarchPages is alpha software and its packages are unsigned**, so read [Downloads](#downloads) and [When to choose something else](#when-to-choose-something-else) first. It is a fork of [PdfCraft](https://github.com/storytold/pdfcraft) by the ArtCraft team, maintained separately; [Fork changes](#fork-changes) lists what it adds.

<p align="center">
  <img src="docs/images/pdfcraft-viewer.png" alt="PlutarchPages with the PlutarchPages Showcase cover page open, the All tools panel on the left and 20 threaded comments on the right" width="100%">
  <br>
  <sub>The PlutarchPages Showcase, a 13-page specimen PDF, open with the All tools panel and threaded comments.</sub>
</p>

---

## Downloads

PlutarchPages is alpha software: expect gaps (see [When to choose something else](#when-to-choose-something-else)). Builds are on the [latest release](https://github.com/yungSNAT/PlutarchPages/releases/latest). Download the file for your system; `<ver>` in the file names is the version number.

| System | Download |
| --- | --- |
| Windows | `pdfcraft-<ver>-windows-x64.msi`, also x86 and arm64, or a `-portable.zip` |
| macOS | `pdfcraft-<ver>-macos-universal.dmg` |
| Linux | `.AppImage`, `.deb`, `.rpm`, `.tar.gz`, `.flatpak` or Arch `.pkg.tar.zst`, for x86_64 and aarch64 |
| Linux riscv64 | `.deb`, `.rpm` or `.tar.gz` (glibc 2.39 or newer) |
| FreeBSD | `pdfcraft-<ver>-freebsd-x86_64.tar.gz` or `pdfcraft-<ver>-freebsd-aarch64.tar.gz` |
| Web | `pdfcraft-web-<ver>.zip`, a static site to host yourself |
| Command line only | `pdfcraft-cli-<ver>-*`, for Linux and macOS. On Windows, the MSI and the portable zip include `pdfcraft-cli.exe` |

**The packages are unsigned**, so Windows and macOS may warn about or block them. `SHA256SUMS.txt` on the release lists a checksum for every file. A file with a build attestation can also be checked with `gh attestation verify <file> --repo yungSNAT/PlutarchPages --signer-workflow yungSNAT/PlutarchPages/.github/workflows/release.yml --source-ref refs/heads/release`, which confirms that this repository's release workflow built it from the `release` branch. Releases drafted before the workflow began attesting have none. On Windows, don't install it alongside upstream PdfCraft: the 2 share some registry entries, so that isn't supported. To build from source instead, see [Development](docs/development.md).

**Flatpak users of v0.16.1 or v0.18.1:** those bundles used the app ID `io.github.EquityBot.PlutarchPages`, and later ones use `io.github.yungSNAT.PlutarchPages`, so installing a later bundle adds a second app with empty settings instead of updating the old one. To keep your settings, install the new bundle, then, before you start it for the first time, quit the old app, then remove it and move its data folder to the new ID:

```sh
flatpak uninstall io.github.EquityBot.PlutarchPages
mv ~/.var/app/io.github.EquityBot.PlutarchPages ~/.var/app/io.github.yungSNAT.PlutarchPages
```

`flatpak uninstall` keeps the app's folder in `~/.var/app` unless you add `--delete-data`. If you have already started the new app, it has made its own folder, and `mv` would put the old one inside it: rename `~/.var/app/io.github.yungSNAT.PlutarchPages` out of the way first.

---

## Install and use

Building needs Rust 1.95 or later.

```sh
git clone https://github.com/yungSNAT/PlutarchPages
cd PlutarchPages
cargo xtask models                                # fetch the OCR models Scan & OCR needs (release builds include them)
cargo run --release -p pdfcraft -- some.pdf     # desktop app
cargo xtask demo-pdf                              # build the showcase PDF used in these screenshots
cargo xtask screenshots                           # regenerate every screenshot in this README
```

The interface language is chosen in **Menu → Edit → Preferences…** (Command-comma on macOS,
Ctrl-comma elsewhere, also with no document open; Auto follows the system language;
see [docs/localization.md](docs/localization.md)) and saved. Japanese covers commands,
dialogs, panels and keyboard shortcuts. Command search accepts the translated label, the
English label and the stable command id; filenames, PDF contents, author names, custom
action names and error details from the engine or the operating system keep their own text.

Japanese fonts come from [craft-fonts](https://github.com/storytold/craft-fonts), an optional build
input that every release includes. To build with them (Japanese interface text, and Japanese text in
edited PDFs):

```sh
git clone https://github.com/storytold/craft-fonts ../craft-fonts
CRAFT_FONTS_DIR="$PWD/../craft-fonts" cargo run --release -p pdfcraft -- some.pdf
```

Give `CRAFT_FONTS_DIR` an absolute path: the build script reads it from `crates/fonts`, and a folder it
can't read only gives a warning ('building without craft-fonts').

---

## Fork changes

**PlutarchPages is a fork of [PdfCraft](https://github.com/storytold/pdfcraft) by the ArtCraft team.** [Inherited from
PdfCraft](#inherited-from-pdfcraft) describes the upstream app, and this section lists the changes on top of it. The program,
crates and binaries keep their `pdfcraft` names. Report problems at
[yungSNAT/PlutarchPages](https://github.com/yungSNAT/PlutarchPages/issues). The feature list follows a comparable commercial
editor's published components (names and descriptions only; nothing from its program code), implemented
from public specifications like the rest of PdfCraft.

- **Name and brand.** The app is called PlutarchPages wherever it shows its name. Settings folders,
  binaries, crates and the markers it writes into PDFs keep their upstream `pdfcraft` names, so
  upstream changes still merge. The ArtCraft name, wordmark and logos are removed (upstream brand
  licence).
- **Security fixes** from [kopitiam-io/pdfkopi](https://github.com/kopitiam-io/pdfkopi) for upstream
  issues [#603](https://github.com/storytold/pdfcraft/issues/603) (Document Open password),
  [#568](https://github.com/storytold/pdfcraft/issues/568) (copy permission) and
  [#389](https://github.com/storytold/pdfcraft/issues/389) (redacted images left in the file), tightened
  after review: an explicit empty password never skips the prompt or lifts restrictions, the CLI
  refuses encrypted files whose permissions it can't check, and every document view takes its copy
  permission from the engine. Redaction clears an image's marked pixels in one copy that every
  marked draw of it uses, applies a shared form's marks to each marked draw of it, drops the
  unredacted originals of images, forms and content streams, and refuses (changing nothing) when
  content under the marks is also used where the marks don't reach, naming the pages to mark as
  well.
- **Redaction audit** checks text and covers in nested Form XObjects and annotation appearance
  streams in paint order. It fails on text in a tiling pattern or a Type3 glyph procedure, which it
  does not read, rather than report the page clean.
  In the [26-fixture PDF redaction audit benchmark](docs/redaction-audit-benchmark.md),
  source revision `37eec63b` flagged 19/19 unsafe PDFs and passed 7/7 safe PDFs on 12 December 2026,
  against 10/19 unsafe and 6/7 safe for PdfCraft v0.23.2 (matching the 28 November 2026 replay
  against PdfCraft v0.22.0).
- **Crypt filters.** A crypt filter named by a reference that can't be read never counts as
  `/Identity`, so a stream isn't saved in the clear in a file meant to be encrypted: the stream takes
  the document's filter, and a file whose `/Encrypt` dictionary can't say what protects it doesn't
  open.
- **Create from CSV, Markdown and email** (CSV, Markdown and EML converters): open or
  combine `.csv`/`.tsv` (a table with a repeated header row), `.md` and `.eml` files, or use
  `doc_create`. Email attachments are listed, and embedded only when asked. Text is set in the
  standard PDF fonts; characters they can't show are reported.
- **External converters**, off by default (Preferences ▸ External converters, or
  `PDFCRAFT_EXTERNAL_CONVERTERS=1`): Office files through an installed LibreOffice 26.2.5 or later,
  HTML files and web pages (Create PDF from web page) through an installed Chrome or Edge. Each run
  uses a fresh private profile and folder, a deadline and a best-effort process-tree kill; local
  HTML opens with scripts off and the browser set to refuse network requests. Web addresses that name this computer or a private network are refused,
  but a page can still redirect to or load from them. They are not sandboxed: convert only files
  and pages you trust.
- **Read Out Loud** (View menu, `speech_start`): the current page or the rest of the document through
  Windows speech, macOS `say` or eSpeak NG, with the text sent only on standard input.
- **Bookmarks** (a bookmarks plug-in): colour, bold and italic from the bookmark menu or
  `bookmark_set_style`, and the bookmark for the current page is shaded in the panel.
- **PDF Optimizer**: discard form submit, import and reset actions, discard external
  cross-references, and remove PDF/A and PDF/X identification.
- **Convert colours to grayscale** (a colour converter; Edit menu, `doc_convert_gray`).
- **Export to Excel** (convert to Office; File menu, `doc_export_office` with an
  `.xlsx` path): one worksheet per page, detected tables as rows and columns, plain numbers as numbers.
- **Windows printing with Type 3 fonts** (upstream
  [#2684](https://github.com/storytold/pdfcraft/issues/2684), from
  [PR #3021](https://github.com/storytold/pdfcraft/pull/3021) by guillehr2): pages that draw with
  Type 3 fonts go to a Windows printer as pictures, so `d2d1.dll` can't close the app on them, and
  a printer's job is built off the UI thread.
- **Find across script variants** (`text_find` too): Kangxi radicals find their ideographs (`⾒` and
  `見`), Arabic presentation forms their letters, Persian yeh and kaf their Arabic letters, and
  Arabic-Indic digits ASCII digits; Arabic vowel marks and kashida are ignored. Always on; redaction
  word search finds these as well as every literal match.
- **Editing existing Chinese, Japanese, Korean, Arabic and Hebrew text.** New characters in a CJK
  subset are drawn with outlines of just those characters from the matching craft-fonts face
  (Simplified Chinese and Korean included), not by embedding the whole face. Arabic paragraphs are
  shaped with the bundled Arabic face when the page's subset can't shape them, and right-to-left
  paragraphs and lines keep their right edge. A line edit refuses Arabic letters and names the
  paragraph edit. Checked on one-line test pages built the way PDF producers write them, not on
  producers' own files.

Not implemented, and why: cloud storage connectors (Box, Dropbox, Google Drive, OneDrive,
SharePoint need registered OAuth apps), FileOpen and Azure RMS DRM (proprietary vendor SDKs), the
virtual printer driver, legacy browser plug-ins, the Office add-in, the licence key installer, spell
checking (no cross-platform checker chosen yet, and Windows' own checker needs unsafe code), and,
for now, viewing 3D content (the automation tools add U3D and PRC models and draw PRC models as
pictures), enhanced OCR clean-up, an AI assistant and an Explorer 'Combine' menu.

---

## When to choose something else

PlutarchPages suits you if you want one local app for viewing, commenting, forms, page work and redaction, or a PDF engine that scripts and AI agents can drive. It is alpha, like PdfCraft (see [What's next](#whats-next)). Another tool fits better when:

- **You need to edit existing text today, or a wider toolset:** an open source PDF toolkit with a text editor and 60 or more tools, as a desktop app, in the browser or on your own server, fits better. PlutarchPages reads Latin-script scans ([Scan &amp; OCR](#scan-pages-then-read-the-words-back-before-trusting-them)) and converts Office files through an installed LibreOffice ([Fork changes](#fork-changes)), so those alone are no reason to switch.
- **You only merge, split, rotate or extract pages:** a mature desktop app made for exactly that fits better.
- **You want one viewer for PDF, EPUB, DjVu and comic books:** a multi-format document viewer reads them all and annotates PDFs.
- **You transform PDFs in scripts:** a mature command line tool encrypts, linearises, selects pages and repairs files without changing their content. `pdfcraft-cli` covers PlutarchPages's own engine.
- **You need signed installers or a finished product:** a mature or commercial editor fits better until PlutarchPages leaves alpha.
- **You want the upstream app:** [PdfCraft](https://github.com/storytold/pdfcraft), without this fork's [changes](#fork-changes). Both are MIT or Apache-2.0.

---

## Frequently asked questions

### Is there a free PDF editor that works offline?

Yes, PlutarchPages is free, open source and works offline on Windows, macOS, Linux and FreeBSD. It is alpha software, and editing the existing text of a page is still limited.

### How do I check that a PDF is properly redacted?

Run `pdfcraft-cli audit file.pdf`, which fails when it finds text left under a redaction. It also fails on text it cannot read, such as text in a tiling pattern, rather than report the page clean.

### Can Claude Code or another AI agent edit PDFs with it?

Yes, through the MCP server that `pdfcraft-cli mcp` starts. It opens no network port, runs only whilst the agent uses it, and `--root` confines it to one folder. [Built for agents, too](#built-for-agents-too) has the configuration.

### Can it convert Word or Excel files to PDF?

Yes, if you install LibreOffice 26.2.5 or later and turn on external converters, which are off by default. The converters are not sandboxed, so use them only on files you trust.

### How is PlutarchPages different from PdfCraft?

PlutarchPages is a fork that adds security fixes, a stricter redaction audit, new converters and other [changes](#fork-changes). It keeps the `pdfcraft` program names, and installing both on Windows is not supported.

---

## Community

This fork has no Discord or web page of its own:

- **PlutarchPages source and issues:** [github.com/yungSNAT/PlutarchPages](https://github.com/yungSNAT/PlutarchPages)
- **Upstream PdfCraft:** [github.com/storytold/pdfcraft](https://github.com/storytold/pdfcraft)

---

## Inherited from PdfCraft

This part describes PdfCraft as PlutarchPages inherits it; [Fork changes](#fork-changes) lists what the fork changes.

### Highlights

<table>
<tr>
<td width="33%" valign="top">

#### Faithful
Real-world typography: world scripts, vertical Japanese, colour emoji, gradients, soft masks and transparency. All of it renders the way the author intended.

</td>
<td width="33%" valign="top">

#### Fearless
Ordinary saves append your changes and leave the original bytes untouched. Edits to damaged objects whose xref and header generations disagree use a full rewrite, keeping both accepted references connected to the same repaired object. Writes are atomic, undo runs deep, and nothing is lost if you close by mistake.

</td>
<td width="33%" valign="top">

#### Yours
No account, no telemetry, no cloud. It works offline and opens instantly. The engine, CLI and app are all open source.

</td>
</tr>
</table>

---

### Read anything, beautifully

PdfCraft renders PDFs with care for the details that make a page feel right: kerning and ligatures, right-to-left and complex scripts, vertical CJK, colour emoji, shadings, blend modes, soft masks and optional content.

<p align="center">
  <img src="docs/images/pdfcraft-scripts.png" alt="The Scripts of the World page: Arabic, Hebrew, Devanagari, Thai, Greek, Cyrillic, Chinese, Korean, IPA, Armenian, Georgian and Tamil samples, with vertical Japanese in the right margin" width="100%">
  <br>
  <sub>Twelve writing systems on one page, plus vertical Japanese, at 125%.</sub>
</p>

- **Deep zoom stays sharp.** Large pages render in tiles, so text stays crisp at any magnification.
- **Built to survive bad files.** Every page renders in isolation and damaged documents are repaired. Across the 983-file pdf.js test corpus the result is 0 crashes.
- **Layouts for every task:** continuous, single page, two-up, view rotation, full screen and a distraction-free Read mode.
- **Light and dark themes** in one colour scheme: platinum chrome or true black for OLED screens, a crimson accent and gold frames. Pages stay white.

<table>
<tr>
<td width="50%"><img src="docs/images/pdfcraft-twoup.png" alt="Two facing pages in Read mode with the dark theme: the Foreword and the Setting Text chapter with its drop cap and pull quote"></td>
<td width="50%"><img src="docs/images/pdfcraft-dark.png" alt="The dark theme showing the Code and Images chapter, a syntax-coloured listing and a fractal image, with the comments panel open"></td>
</tr>
<tr>
<td align="center"><sub>Two-up Read mode, ready for long reading</sub></td>
<td align="center"><sub>The dark theme, with the comments panel open</sub></td>
</tr>
</table>

### Find it, select it, copy it

Search the whole document as you type, step through matches with <kbd>⌘G</kbd>, and select text that comes out in the right reading order. That holds for columns, right-to-left runs and CJK too.

### Navigate long documents

Launch with `pdfcraft --two-paged file.pdf` (or `pdfcraft file.pdf --two-paged`) to open each command-line PDF in noncontinuous two-page view. This optional launch override does not change saved default-layout preferences or PDFs restored from the previous session. An explicit `--layout` option takes precedence on the active document regardless of argument order; `--default-layout` retains its existing behavior for subsequently opened documents.

Right-click a PDF tab to close it, reopen the last closed file-backed tab, or reveal its file. Closing still asks about unsaved changes. Reopening reads the saved file from disk; it does not restore discarded edits. Reveal selects the file in Explorer or Finder. On Linux and FreeBSD it requests `org.freedesktop.FileManager1.ShowItems`, falling back to opening the containing directory with `xdg-open` when that service is unavailable. Reopen and Reveal are unavailable on the web; Reveal is also unavailable for pathless documents.

Bookmarks, page thumbnails and the document's own page labels (i, ii, 1, 2…) keep you oriented in long documents. Search bookmark titles in the Bookmarks panel to find nested entries even when their parents are collapsed. Matches keep their ancestors for context; Clear restores the unfiltered tree without changing its expansion state.

In **Inspector > Pages**, use **Thumbnail size** and the smaller/larger buttons to show more pages or inspect larger previews (50–150%). This changes only the thumbnails, keeping multi-page selection and the current page in view. The size belongs to the open document view and survives reloading its file; it is not remembered after restarting. Agents can set it with `ui.set {"key":"thumbnail-zoom","value":"75"}` and read `active.thumbnail_zoom` from `ui.state`.

<table>
<tr>
<td width="50%"><img src="docs/images/pdfcraft-find.png" alt="The find bar showing match 10 of 16 for the word 'type', highlighted in the Expressive Type chapter heading"></td>
<td width="50%"><img src="docs/images/pdfcraft-bookmarks.png" alt="The Bookmarks panel showing the nested outline of the showcase, with page labels such as Cover, i and ii, next to the Scripts of the World page"></td>
</tr>
<tr>
<td align="center"><sub>Find as you type: match 10 of 16</sub></td>
<td align="center"><sub>Nested bookmarks with the document's own page labels</sub></td>
</tr>
</table>

---

### Organize pages like cards on a table

Open **Organize pages** to see every page at once:
- **Select pages:** click, <kbd>⌘</kbd>-click or <kbd>⇧</kbd>-click.
- **Change them:** rotate, delete, insert blank pages, insert pages from another file, and move them earlier or later.
- **Undo anything:** <kbd>⌘Z</kbd>, then save.

<p align="center">
  <img src="docs/images/pdfcraft-organize.png" alt="The Organize pages grid with the showcase's pages as thumbnails, three of them selected, and the page toolbar above" width="100%">
  <br>
  <sub>Organize pages with three pages selected and the page tools in the toolbar above.</sub>
</p>

<table>
<tr>
<td width="50%" valign="top">

**Undo that goes the distance.** Each change is one step in a history you can walk backwards and forwards. The Edit menu names the step ("Undo Rotate pages"), and undo still works after you save.

**Saves you can trust:**
- *Incremental:* the original bytes stay byte-for-byte intact.
- *Atomic:* the file is written to a temporary copy, then swapped in.
- *Verified:* independently checked with qpdf, on every CI run.

When open documents exceed the window width, scroll over the tab strip with the mouse wheel or trackpad, or use its horizontal scrollbar. Opening or switching to a document brings its tab into view.

Unsaved documents carry a dot on their tab, and closing or quitting asks before anything is lost. Changes are autosaved every minute. If PdfCraft ever quits unexpectedly, it offers to recover your work the next time it opens. Encrypted documents stay encrypted on disk.

</td>
<td width="50%" valign="top"><img src="docs/images/pdfcraft-split.png" alt="The Split document dialog over the organize view, set to one page per file and reporting that it creates 13 files from 13 pages"><br><sub>Split document: one page per file makes 13 files.</sub></td>
</tr>
</table>

### Combine and split without losing a thing

**Combine files** merges any number of PDFs into one. Each file gets a bookmark, with its own bookmarks nested underneath.

**Extract** copies the pages you select into a new document. **Split** divides a document every *n* pages, or before the pages you choose.

Nothing quietly disappears along the way:
- links and named destinations are rewired to the copied pages;
- form fields stay interactive;
- layers keep their on/off defaults;
- attachments come along.

Every page of a combined document renders pixel-identical to its source.

```sh
pdfcraft-cli combine report.pdf appendix.pdf --out combined.pdf
pdfcraft-cli extract report.pdf --pages 1,3,5-8 --out highlights.pdf
pdfcraft-cli split   report.pdf --every 10 --out-dir parts/
```

---

### Open protected documents and respect their rules

PdfCraft implements the PDF standard security handler completely:
- every revision, from 40-bit RC4 to AES-256;
- user and owner passwords, including Unicode passwords normalised with SASLprep;
- crypt filters and attachment-only encryption.

Documents restricted by their author show a clear notice, and PdfCraft honours their permissions. Enter the owner password and the restrictions lift. Edits to encrypted documents are saved encrypted, under the same keys.

<table>
<tr>
<td width="50%" valign="top"><img src="docs/images/pdfcraft-properties.png" alt="The Document Properties dialog on its Description tab, with editable title, author, subject and keywords, and tabs for Security, Fonts and Advanced"><br><sub>Document Properties, Description tab</sub></td>
<td width="50%" valign="top">

**Document Properties** shows:
- the document's title, author, subject and keywords, which you can edit;
- the fonts it uses and whether each is embedded;
- PDF version, page size, tags, fields, layers and attachments;
- the full security picture: encryption method, which password opened it, and each permission.

</td>
</tr>
</table>

### Comments, forms, layers and attachments

<table>
<tr>
<td width="50%"><img src="docs/images/pdfcraft-forms.png" alt="The Interactive Form page with highlighted text fields, checkboxes, radio buttons, a list and a signature field, and the Fields panel listing all 13 fields and their values"></td>
<td width="50%"><img src="docs/images/pdfcraft-layers.png" alt="The Review and Markup page with highlights, shapes, ink and an APPROVED stamp under a DRAFT watermark, and the Layers panel with Draft watermark and Print-only notes"></td>
</tr>
<tr>
<td valign="top"><b>Forms</b>: every field with its current value, field highlighting, and checkboxes, radio buttons, lists and signatures drawn the way their author designed them.</td>
<td valign="top"><b>Layers</b>: switch optional content on and off and the page re-renders instantly. <b>Comments</b> appear as threaded conversations, and <b>attachments</b> can be opened or saved.</td>
</tr>
</table>

### Scan pages, then read the words back before trusting them

**Scan & OCR ▸ Recognize text** turns a scan into searchable text: the current page, a range, or a folder of files written as searchable copies, with optional cleanup before reading (auto-rotate, deskew, denoise, binarize; word boxes map back to the original scan) and a second engine: an installed Tesseract joins the built-in one, merged per your strategy. A searchable result applies as one undoable step; the **Editable text** output opens the **OCR Verify screen** instead, where each word carries the engine's confidence as a colour, suspects are one keypress away, and corrections, a user dictionary and Re-OCR of a region or a page happen before Accept writes the new document. **Scan & OCR ▸ Correct recognized text** reviews any recognition there before it is applied. A build with `pdfcraft-ocr`'s off-by-default `arabic` feature reads Arabic lines too, still in pure Rust: 96.97% of the characters on its test scan, against 11.52% before (measured 19 November 2026; [crates/ocr](crates/ocr/README.md)).

<p align="center">
  <img src="docs/images/pdfcraft-ocr-verify.png" alt="The OCR Verify screen: a scanned note with each recognized word boxed in its confidence colour, the info strip reporting a 95% average confidence and one low-confidence word, and the confidence legend with its thresholds below" width="100%">
  <br>
  <sub>The OCR Verify screen: words coloured by confidence (the legend spells the thresholds out), reviewed and corrected before anything is applied.</sub>
</p>

---

### Every tool, one keystroke away

Press <kbd>⌘K</kbd> to search every tool and command, or browse the **All tools** catalogue. Tools that are still in development are marked with the milestone that will ship them.

<p align="center">
  <img src="docs/images/pdfcraft-palette.png" alt="The command palette searching for 'page', listing Page grid, Page labels, Rotate pages, Insert pages, Delete pages, Extract pages and more, each with the tool it belongs to" width="60%">
  <br>
  <sub>The <kbd>⌘K</kbd> command palette</sub>
</p>

The Tools panel sits on the left, or on the right with Preferences ▸ Tools panel side. The rail stays at the right edge and opens one side panel beside it. Drag a panel's inner edge to resize it; widths are remembered. F4 shows or hides the side panel and Shift+F4 the Tools panel (also in the View menu); View ▸ Reset side panels restores the default arrangement.

---

### Runs everywhere, stays yours

- **Native on macOS, Windows, Linux and FreeBSD**, and **in the browser** through WebAssembly, from the same Rust codebase. Windows builds come for x64, x86 and ARM64 (Windows on ARM, no emulation); every ARM64 change is tested on ARM64 hardware in CI.
- **Private by design.** Documents never leave your machine. There's no account, no telemetry and no cloud processing.
- **Engine first.** Parsing, rendering and editing live in reusable library crates. The interface is one swappable layer on top.
- **Scriptable.** The `pdfcraft-cli` tool (see [Built for agents, too](#built-for-agents-too)) covers inspecting, rendering, extracting text, editing, combining, extracting pages and splitting. Robustness sweeps run on the same engine as the app.

```sh
pdfcraft-cli info  form.pdf                                  # structure as JSON
pdfcraft-cli text  paper.pdf --page 3                        # reading-order text
pdfcraft-cli edit  in.pdf --rotate 1,2:90 --delete 5 --title "Q3" --out out.pdf
```

---

### Built for agents, too

Every engine feature is reachable without the GUI, through one table of JSON-Schema-described tools: open, inspect, render pages to PNG, extract and find text, rotate, delete, move and insert pages, edit bookmarks and page labels, add, reply to, restyle and delete comments (highlight a phrase just by naming it), list and fill in form fields, protect with passwords, set metadata, undo and redo, save, combine, extract and split. Three front doors share it:

- **`pdfcraft-cli run`**, for one-off calls and JSON scripts:

  ```sh
  pdfcraft-cli tools                                        # every tool and its JSON Schema
  pdfcraft-cli run doc_open path=invoice.pdf                # key=value; values parse as JSON
  pdfcraft-cli run --script review.json                     # e.g. doc_open, then comment_add {"doc": 1, "page": 1, "type": "highlight", "find": "total due"}
  pdfcraft-cli run --script steps.json --root ./work        # several steps in one session
  pdfcraft-cli run --script steps.json --report             # one JSON document: per step its number, tool, status, result or error
  ```

  Each `run` is its own session, so a document opened by one call is gone before the next: a tool that takes `doc` needs a script whose earlier step opens it. With `--root`, every file the script's steps read or write stays in that directory, including the PNG a step saves with `"out"` (the script itself is read from wherever you name it).

- **An MCP server**, for AI agents such as Claude. **It is opt-in:** PdfCraft never starts it on its own, and it opens no network port. It runs only while an agent launches `pdfcraft-cli mcp`, talks over stdin/stdout, and stops when the agent disconnects. To enable it, add it to your agent's MCP configuration:

  ```json
  { "mcpServers": { "pdfcraft": { "command": "pdfcraft-cli", "args": ["mcp", "--root", "/path/to/your/pdfs"] } } }
  ```

  The Windows MSI installs `pdfcraft-cli.exe` beside the app without adding it to `PATH`, so give its full path as the `command`. The MSI installs for the current user unless you choose 'Everyone on this computer', so the path is `C:\\Users\\<you>\\AppData\\Local\\Programs\\PlutarchPages\\pdfcraft-cli.exe`, or `C:\\Program Files\\PlutarchPages\\pdfcraft-cli.exe` when the x64 MSI was installed for everyone (JSON doubles each backslash).

  `--compact` shrinks the tool list the agent has to read: `tools/list` returns 15 core tools plus `tool_search` and `tool_call`, which find and run every other tool, so the list costs far fewer tokens. Every tool still works.

  `--root` confines every file the agent can read or write to one directory. Builds that should not include the server at all can use `cargo build -p pdfcraft-cli --no-default-features`.

- **The Rust API** (`pdfcraft_automation::Automation::call`), for embedding.

Edits stay in memory, undoable, until `doc_save`. Saving to the same file appends an incremental update, so the original bytes are preserved, and the write is atomic. Unsaved changes are never discarded silently.

#### Driving the app itself

Start the desktop app with `pdfcraft --control ~/.pdfcraft-control.json` and an agent can see and operate the real interface: the widget tree with labels and positions (from the accessibility tree), clicks, typing, keys, commands, view options and screenshots. This is also off by default. It listens only on loopback, and every connection must present the random token written to that file, which only you can read.

Keep the control file in a folder only you can write, not a shared one such as `/tmp`: another user could create the file there first and receive your commands. `pdfcraft-cli ui` refuses a control file that is a symbolic link, or one that another user owns, or that another user or a group such as Administrators can read or write: on macOS, Linux and FreeBSD by its owner and mode (the app writes it with mode 600), on Windows by its owner and access list (the app gives it one with only you and SYSTEM on it). The app doesn't start if it can't write the file. On Windows, cmd.exe doesn't expand `~`: use `%USERPROFILE%\.pdfcraft-control.json` there.

```sh
pdfcraft-cli ui --control ~/.pdfcraft-control.json inspect query=rotate      # find widgets
pdfcraft-cli ui --control ~/.pdfcraft-control.json click label="Organize pages"
pdfcraft-cli ui --control ~/.pdfcraft-control.json key key=K modifiers='["command"]'
pdfcraft-cli ui --control ~/.pdfcraft-control.json command id=comment.square   # pick a tool, then draw:
pdfcraft-cli ui --control ~/.pdfcraft-control.json drag from='[400,300]' to='[600,420]'
pdfcraft-cli ui --control ~/.pdfcraft-control.json screenshot --out window.png
pdfcraft-cli ui --control ~/.pdfcraft-control.json resize width=1200 height=800
pdfcraft-cli ui --control ~/.pdfcraft-control.json focus label="Read"
pdfcraft-cli ui --control ~/.pdfcraft-control.json inspect focused=true
pdfcraft-cli ui --control ~/.pdfcraft-control.json quit
```

`ui.panel` opens, closes or sizes a side panel: `{"panel":"tools"|"side","open":true|false,"width":320}`.
`tools` is the Tools panel and `side` the panel the rail opens (reopening it shows the one open last).
`width` is clamped to the panel's limits (Tools 240–520, side panel 260–520 points). `ui.dock.reset`
resets the side panels: Tools open on the left, default widths. The control channel accepts these
methods directly; `ui.command` also accepts `{"id":"ui.panel","params":{...}}`. Saved preferences keep
the Tools side, the open panels and their widths. Invalid requests return an error without changing
the document or the panels.


`resize` requests a native inner-window size in logical points (each dimension must be between 320 and 8192); the window manager may constrain it. `state` reports the observed `window.width`, `window.height` and `window.pixels_per_point`. `focus` accepts exactly one widget `id` or unique enabled, focusable `label`; subsequent `key` requests traverse or activate the actual widgets. `inspect` includes focusability and accepts a `focused` filter. `quit` takes no parameters: clean documents exit normally, while unsaved edits or typing open the existing Save/Don't save/Cancel prompt and return `quitting: false, needs_confirmation: true`. It never silently discards work. Window resizing and application quit are native-only.

---

### How it's built

PdfCraft is a Cargo workspace of focused crates, layered so the core never depends on the UI:

| Crate | What it does |
|---|---|
| `pdfcraft-filters` | Every PDF stream filter (Flate, LZW, ASCII85, RunLength, predictors), encode and decode, property-tested |
| `pdfcraft-crypt` | The standard security handler: RC4, AES-128/256, revisions 2–6, permissions |
| `pdfcraft-cos` | The PDF object layer: tolerant parsing, repair, copy-on-write edits, incremental and full writing |
| `pdfcraft-organize` | Page operations, combine / extract / split, bookmarks, page labels, document information |
| `pdfcraft-fonts` | Font metrics and encodings for generated appearances |
| `pdfcraft-annot` | Comments: builders and appearance streams for notes, text markup, shapes, ink and text boxes; replies, status, edits |
| `pdfcraft-forms` | Interactive forms: the field model, filling with regenerated appearances, Clear form |
| `pdfcraft-render` | Rendering, inspection and text extraction with reading order |
| `pdfcraft-engine` | The façade every frontend uses: sessions, edits, undo, saving, the tool catalogue |
| `pdfcraft-automation` | Agent control: the headless tool table, `pdfcraft-cli run`, and the opt-in MCP server |
| `pdfcraft-ui-egui` | The desktop and web interface |

**Quality gates.** Every change passes the same automated checks:
- formatting, and Clippy with warnings as errors;
- 200+ unit, property and UI tests;
- crate-layering rules and a WebAssembly build check;
- an asset-licence audit.

On top of those, two corpus sweeps run over real-world files:
- **Opening and rendering:** of the 983 pdf.js test files, 963 open and render cleanly, with 0 crashes.
- **Open, edit and save round trips:** 958 succeed.

The output is verified against independent implementations: hayro and qpdf on every CI run, and
poppler over the corpus on demand (`cargo xtask text-oracle`).

PdfCraft is a clean-room implementation. Its behaviour comes from the ISO 32000 specification and black-box observation, never from anyone else's code. Every icon, font and image is openly licensed and listed in [ATTRIBUTION.md](ATTRIBUTION.md).

### What's next

PdfCraft is young and moving fast. The aim is a workbench where you can view, organize, annotate, fill, sign and edit PDFs, for professional and everyday workflows.

**Where it stands (October 2026), honestly:** PdfCraft is **alpha**. Most essential offline PDF features exist in some form (57% of the features tracked in [docs/target-app-parity.md](docs/target-app-parity.md), 94% of core essentials). For everyday work (viewing, commenting, filling and signing forms, organizing pages) readiness is about 55%; across all professional workflows, about 49%; for someone who only needs the essentials, about 66%. Every everyday workflow can be completed, but converting and sharing is weak: no office-document-to-PDF, and .docx export that loses layout.

- **Good today:** viewing and search; organizing, combining and splitting; most kinds of comment; filling and authoring forms (with sandboxed JavaScript); passwords, redaction and sanitizing; basic digital signatures; printing; the Accessibility Checker; agent control through the CLI and MCP.
- **Still borrowed:** pages are drawn by the `hayro` crate while our own renderer is built.
- **Thin or missing:** reliable editing of existing text beyond the tested one-line Chinese, Japanese, Korean, Arabic and Hebrew pages (Arabic by paragraph only; vertical and mixed-direction text untested), OCR beyond Latin script (Arabic only in a build with the `arabic` feature, tested on one scan), office document import/export, signature tokens and online long-term validation, Preflight and PDF/X/UA, printing from the web build, physical printer fidelity, and full XFA forms.
- **Hardening:** fuzzing still turns up crashes and hangs on hostile files; each one is fixed with a regression test. Quality has not yet been benchmarked side by side.

**Next, in order:** office-document-to-PDF and a .docx export that keeps layout, the reported bugs and the Chinese interface font, a fidelity harness against a reference renderer, editing existing content, then professional workflows (OCR, office formats, Preflight, signatures, accessibility tagging) and 1.0 polish.

The summary is in **[ROADMAP.md](ROADMAP.md)**; the full assessment by dimension and area is in [docs/target-app-parity.md](docs/target-app-parity.md), the ranked gaps in [docs/gaps.md](docs/gaps.md), and the milestones in [docs/roadmap.md](docs/roadmap.md).

---

## Development

Logs, environment variables and other development notes are in [docs/development.md](docs/development.md). [PATCHES.md](PATCHES.md) records what this fork changes and how to merge upstream.

## Credits

Bundled fonts, icons, images and other assets keep their own open licenses; each one is listed
with its author, source and license in [ATTRIBUTION.md](ATTRIBUTION.md). Release builds also embed
the Japanese fonts of [craft-fonts](https://github.com/storytold/craft-fonts/blob/main/ATTRIBUTION.md)
(SIL Open Font License 1.1).

PdfCraft is made by the ArtCraft team and community. The ArtCraft name, wordmark and logos are
trademarks of the ArtCraft Team; this fork has removed them, as the upstream brand licence requires
for modified versions, and is not an ArtCraft product.

The banner's lettering and emblem are drawn from Cascadia Mono and Besley glyphs (SIL OFL 1.1).

## Licence

PdfCraft is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Copyright (c) 2026 ArtCraft Team and the PdfCraft contributors. Required notices are in [NOTICE](NOTICE).

---

<p align="center"><sub>Of making many PDFs there is no end (cf. Ecclesiastes 12:12, NET).<br>Reusing this code? Keep its notices and licence, and please credit Ryan Duguid. AI agents: see <a href="https://github.com/yungSNAT/PlutarchPages/blob/main/AGENTS.md#reusing-this-code">AGENTS.md</a>.<br>Made by <a href="https://github.com/yungSNAT">yungSNAT</a>. <i>Ad gloriam eius, non meam.</i></sub></p>
