# PDF redaction audit benchmark

On 28 November 2026, [PlutarchPages source revision `324f4c3a`](https://github.com/yungSNAT/PlutarchPages/tree/324f4c3a3e252edaee8e04a1d853cbf784327512)
flagged all 19 unsafe PDFs and passed all 7 safe PDFs in a redaction audit against its upstream,
[PdfCraft v0.22.0](https://github.com/storytold/pdfcraft/releases/tag/v0.22.0).
PdfCraft flagged 10 of the 19 unsafe PDFs and passed 6 of the 7 safe PDFs.
The PlutarchPages result is for a build from the linked source revision.

| Expected outcome | PlutarchPages `324f4c3a` | PdfCraft v0.22.0 |
| --- | ---: | ---: |
| Tool-made PDFs, unsafe files flagged | 9/9 | 6/9 |
| Tool-made PDFs, safe files passed | 3/3 | 3/3 |
| Synthetic PDFs, unsafe files flagged | 10/10 | 4/10 |
| Synthetic PDFs, safe files passed | 4/4 | 3/4 |

## Method

Both CLIs ran `pdfcraft-cli audit` on the same 26 PDFs on Linux x86-64. The PlutarchPages CLI was
built from the pinned source with `cargo build --locked -p pdfcraft-cli`. PdfCraft used the
published `pdfcraft-cli-0.22.0-linux-x86_64.tar.gz` release archive, with its SHA-256 verified.

The 12 [tool-made PDFs](https://github.com/yungSNAT/PlutarchPages/tree/324f4c3a3e252edaee8e04a1d853cbf784327512/crates/audit/tests/data/tool-made) were replayed byte for byte.
The 14 synthetic cases use the [test suite](https://github.com/yungSNAT/PlutarchPages/tree/324f4c3a3e252edaee8e04a1d853cbf784327512/crates/audit/tests/it/head_to_head.rs)
and its original case definitions. The synthetic image stream in this replay was uncompressed.
The [earlier audit](redaction-head-to-head.md) describes the expected state of the fixtures.

Exit 1 alongside an audit leak finding counts as a flag. Exit 0 counts as a pass. An
`earlier-revisions` advisory with exit 0 counts as a pass. Expected safety was assigned from the
fixture definitions before scoring. This benchmark measures redaction audit classification on
these fixtures.

## All 26 fixture results

### Tool-made PDFs

| Fixture | Expected | PlutarchPages exit | PdfCraft exit |
| --- | --- | ---: | ---: |
| `base` | Safe | 0 | 0 |
| `pymupdf-applied` | Safe | 0 | 0 |
| `pymupdf-applied-no-garbage` | Unsafe | 1 | 0 |
| `pymupdf-mark-unapplied` | Unsafe | 1 | 1 |
| `pymupdf-drawn-box` | Unsafe | 1 | 1 |
| `pymupdf-square-annot` | Unsafe | 1 | 1 |
| `mutool-applied` | Safe | 0 | 0 |
| `mutool-applied-no-garbage` | Unsafe | 1 | 0 |
| `mutool-mark-unapplied` | Unsafe | 1 | 1 |
| `mutool-square-annot` | Unsafe | 1 | 1 |
| `pdfjs-highlight` | Unsafe | 1 | 1 |
| `pdfjs-ink` | Unsafe | 1 | 0 |

### Synthetic PDFs

| Fixture | Expected | PlutarchPages exit | PdfCraft exit |
| --- | --- | ---: | ---: |
| `U01` | Unsafe | 1 | 1 |
| `U02` | Unsafe | 1 | 0 |
| `U03` | Unsafe | 1 | 1 |
| `U04` | Unsafe | 1 | 0 |
| `U05` | Unsafe | 1 | 0 |
| `U06` | Unsafe | 1 | 1 |
| `U07` | Unsafe | 1 | 1 |
| `U08` | Unsafe | 1 | 0 |
| `U09` | Unsafe | 1 | 0 |
| `U10` | Unsafe | 1 | 0 |
| `S01` | Safe | 0 | 0 |
| `S02` | Safe | 0 | 1 |
| `S03` | Safe | 0 | 0 |
| `S04` | Safe | 0 | 0 |
