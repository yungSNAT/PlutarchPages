# craft-pdf, vendored

Base: `9eb02be84f21898e247daeb2af5827c9fe85a3a0` (storytold/craft-libs `crates/pdf`, MIT OR Apache-2.0).

Upstream PdfCraft moved its object layer (`pdfcraft-cos`, `-crypt`, `-filters` and `-content`)
into craft-pdf, and those 4 crates became one-line facades over it. This fork had fixed that code
first, so craft-pdf is vendored here with the fixes applied, and the root `Cargo.toml` swaps it in
with `[patch."https://github.com/storytold/craft-libs"]`. `cargo xtask fork-check` fails when the
craft-pdf revision `Cargo.toml` names is not the base above, since Cargo would otherwise keep
building this copy after a revision bump.

## What differs from the base

- `Cargo.toml`: the workspace-inherited fields, lints and dependencies are written out from the
  craft-libs workspace at the base, `publish = false` is added, and the sibling
  `craft-stream-codecs` and `craft-svg` path dependencies become git dependencies at the base. The
  base's manifest is `Cargo.toml.orig`.
- `LICENSE-APACHE`, `LICENSE-MIT` and `NOTICE` are craft-libs' own, from its root at the base.
- `patches/0001-pdfcraft-object-layer.patch` carries the original object layer changes.
- `patches/0002-integer-reads.patch` adds bounded reads for image dimensions.

| Fix | Files | Tests |
| --- | --- | --- |
| Reading an indirect integer skips unrelated containers | `src/cos/document.rs`, `src/cos/document/integer.rs` | `scalar_reads_leave_large_containers_out_of_the_cache` |
| A Document Open password is asked for rather than the file opened owner-first (#603, `45444a9b`, `7033a2e9`) | `src/crypt.rs`, `src/cos/document/open.rs` | `crypt::tests::a_non_empty_user_password_is_reported_as_mandatory`; `crates/cos/tests/it/encryption.rs` |
| A crypt filter named by a reference that can't be read is never `/Identity`, and a stream is never saved in the clear through a filter `/CF` doesn't hold (#63, #66, `4af80e92`, `68391f05`) | `src/cos/security.rs`, `src/cos/document/open.rs`, `src/cos/document/tests.rs` | `crates/cos/tests/it/encryption.rs` |
| `Document::try_resolve` keeps the error of a reference that can't be loaded, for the redaction audit (#76, `0e676540`) | `src/cos/document/objects.rs` | `crates/audit` tests |
| The weak-hash lines carry `NOSONAR` (#58) | `src/crypt.rs` | `cargo xtask fork-check` |
| Failed operands are read again a bounded number of times (#128, `f74779bb`): a backstop beside the base's depth limit, which bounds nested brackets only | `src/cos/content.rs` | `cos::content::tests::unclosed_dictionaries_and_arrays_are_read_a_bounded_number_of_times` |
| A written inline image ends where it was read, as the renderer reads it (#134, `9ab4f813`) | `src/cos/content.rs` | the `cos::content::tests` inline-image cases |
| An operator keyword holding `EI` is not written, so it can't end an inline image written before it (#198) | `src/cos/content.rs` | `cos::content::tests::an_operator_keyword_holding_ei_is_not_written` |
| `Document::scan_objects_where` judges an encrypted file's objects as stored and decrypts only those it keeps, so the signature list's search for document timestamps no longer decrypts the whole file (#160) | `src/cos/document/objects.rs`, `src/cos/document/tests.rs` | `cos::document::tests::a_refused_object_is_not_loaded_through_its_own_length`; `crates/cos/tests/it/encryption.rs`; `crates/sign` `discovery_does_not_decrypt_what_it_refuses` |
| Bound `ObjStm` header pre-allocation, reconstruction `ObjStm` deduplication, `/Filter` array length in `direct_parms`, `XrefIndex::Compact` linear scans, `revision_ends` single-pass `%%EOF` scan, checked xref offsets and content `over_budget` single-skip | `src/cos/document/{objects.rs, reader.rs, xref.rs, tests.rs}`, `src/cos/{parser.rs, content.rs, content/tests.rs}` | `cos::document::tests::{direct_parms_ignores_overlong_crypt_filter_arrays, objstm_large_n_does_not_preallocate_past_stream_bytes, compact_xref_multi_revision_and_revision_ends_stay_linear}`; `cos::content::tests::an_over_budget_operand_is_skipped_once` |
| A rebuild reads the object streams newest first, so the last compressed copy of an object is kept, counts every filter stage, pays for what unreadable ones decoded, and past 1 GiB in all fails with `CosError::RebuildLimit` rather than leave objects out | `src/cos.rs`, `src/cos/document/{objects.rs, reader.rs, tests.rs}` | `cos::document::tests::{a_rebuild_reads_its_whole_allowance_and_refuses_a_file_that_needs_more, a_rebuild_pays_for_what_unreadable_streams_decoded, a_rebuild_keeps_the_newest_compressed_copy_of_an_object}`; `crates/engine` `a_file_too_large_to_rebuild_opens_read_only_and_says_why` |
| A rebuild that finds the file encrypted is done again with the key, so what the object streams hold is kept (the catalog too). It asks for the password when only the trailer shows that a key is missing, keeps the `/Encrypt` and `/ID` its key came from, refuses a file whose `/Encrypt` it can't reach any more, decrypts only object streams, and forgets the object streams read before it | `src/cos/document/{open.rs, reader.rs, tests.rs}` | `cos::document::tests::{a_rebuild_finds_what_the_object_streams_of_an_encrypted_file_hold, a_rebuild_finds_a_catalog_in_an_encrypted_object_stream, a_rebuild_keeps_the_same_copies_in_an_encrypted_file, a_rebuild_reads_its_whole_allowance_with_the_key, a_rebuild_keeps_the_encryption_its_key_came_from, a_rebuild_takes_no_id_its_key_was_made_without, a_rebuild_uses_the_key_the_chain_gave, a_rebuild_reads_the_generation_of_encrypt_the_trailer_names, a_rebuild_takes_no_other_dictionary_for_encrypt, a_rebuild_forgets_the_object_streams_read_before_it}` |

Upstream security commits the fork took early (#67) are in the base already. At base `9eb02be8` the
base's `/CFM` reading (an unknown method is `Unsupported`, not `/Identity`) and its `/V 4` key
length (`v4_length_bits`) replaced the fork's own; the fork's error on a crypt filter or selector
given by a reference that can't be read stays. RC4 stays craft-pdf's
own: the fork's RustCrypto `rc4` (#37) was listed under 'Fixed differently upstream' in the root
`PATCHES.md`, and its property test against the replaced code still runs
(`crates/crypt/tests/it/proptests.rs`).

## Moving to another revision

1. Copy `crates/pdf` at the new revision over this folder, keeping `PATCHES.md` and `patches/`.
2. Write out its manifest as above, and save the new base manifest as `Cargo.toml.orig`.
3. From this folder, `git apply -3 patches/*.patch`; resolve any conflict, then regenerate the
   patch against the new base.
4. Set the `craft-pdf` revision in the root `Cargo.toml` and the base above to the new commit.
5. Run its unit tests, `cargo xtask fork-check` and `cargo xtask ci`.

## Its unit tests

Like the rest of `vendor/`, this crate is outside the workspace: as a member, every optional
dependency of its other features would join the root `Cargo.lock` and its licence, source and
advisory checks. `cargo xtask ci`'s `craft-pdf` step runs its unit tests, the fixes' among them, in
the gate instead. It copies the root `Cargo.lock` here (git-ignored) and lets Cargo add what the
`content` tests need, so the crates craft-pdf shares with the workspace build at the workspace's
versions. Cargo run from this folder takes the workspace's hayro-syntax and hayro-jbig2 from
`.cargo/config.toml`:

```sh
cp Cargo.lock vendor/craft-pdf/Cargo.lock
cd vendor/craft-pdf
CARGO_TARGET_DIR=../../target cargo test --features content --lib
```

What this does not cover: Cargo resolves the test-only crates the root lockfile lacks afresh, at
the newest versions their requirements allow, and no licence, source or advisory check reads them. Known on 19 November 2026:
ttf-parser, a dev-dependency built for these tests, is unmaintained (RUSTSEC-2026-0192), and
rustybuzz, which only craft-pdf's unbuilt `write` features reach, is too (RUSTSEC-2026-0206).
Without the network the step fails until `cargo fetch` in this folder has fetched those crates.
