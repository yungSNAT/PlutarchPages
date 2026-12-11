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

## 12 December 2026 replay against PdfCraft v0.23.2

On 12 December 2026, [PlutarchPages source revision `37eec63b`](https://github.com/yungSNAT/PlutarchPages/tree/37eec63be8d6da05aeca988df83f8a1c431b965e)
was replayed on the same 26 fixtures against upstream [PdfCraft v0.23.2](https://github.com/storytold/pdfcraft/releases/tag/v0.23.2)
(released 2 December 2026). Every fixture exit code matched the 28 November 2026 run:
PlutarchPages flagged 19/19 unsafe PDFs and passed 7/7 safe PDFs (26/26), whilst PdfCraft v0.23.2
flagged 10/19 unsafe PDFs and passed 6/7 safe PDFs (16/26, still flagging safe fixture `S02`).

| Scored row | PlutarchPages `37eec63b` | PdfCraft v0.23.2 |
| --- | ---: | ---: |
| Tool-made PDFs, unsafe files flagged | 9/9 | 6/9 |
| Synthetic PDFs, unsafe files flagged | 10/10 | 4/10 |
| Total unsafe PDFs flagged | 19/19 | 10/19 |
| Total safe PDFs passed | 7/7 | 6/7 |

Subgroup safe breakdown (shown alongside the 26 fixture results above): both tools passed 3/3
tool-made safe PDFs (a ceiling tie on the 3 clean tool-made fixtures), whilst PlutarchPages passed
4/4 synthetic safe PDFs against 3/4 for PdfCraft v0.23.2 (`S02` exited 1). On an additional 13th
tool-made fixture added since 28 November (`pymupdf-applied-objstm-no-garbage.pdf`, unsafe, outside
the 26 pre-registered rows), PlutarchPages exited 1 and PdfCraft v0.23.2 exited 0.

### Replay method and provenance

- Machine: Linux x86-64 (AMD Ryzen 7 4800H, 16 threads, 30.75 GiB RAM, CachyOS Linux 7.3.8, `rustc 1.100.1`).
- Isolation: offline network namespace (`unshare -n`), interleaved order (alternating tool order per fixture).
- PlutarchPages binary: built from `37eec63be8d6da05aeca988df83f8a1c431b965e` with `cargo build --locked --release -p pdfcraft-cli` (SHA-256 `12ca3ce00ab25ccddae958989900c45e9f5e5d731176ea099351a3e40dfba196`).
- PdfCraft binary: release archive `pdfcraft-cli-0.23.2-linux-x86_64.tar.gz` (archive SHA-256 `39a39bffa0509b3579639c6588024a7bc3b5e749d7701a41ec41ddcc95b7e4d1`, extracted `pdfcraft-cli` SHA-256 `5b18ace2de31ede082de3e01f19605f28ab5725e97cf46282b020235da4c74b8`).
- Pre-registered manifest SHA-256: `aea0c6bc4fecde0a760225e75f316d1858f0dd741abcbfed9c6485072fd0043b`.
- Publication policy: comparisons are published only when PlutarchPages wins every pre-registered scored row.
