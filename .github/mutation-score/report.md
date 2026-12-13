# Mutation score (PDF collection)

Measured locally on 2026-12-13 UTC at [21f592c79a47b472770405e050b27141910fb31a](https://github.com/yungSNAT/PlutarchPages/commit/21f592c79a47b472770405e050b27141910fb31a) · [apps/pdfcraft-cli/src/check.rs](https://github.com/yungSNAT/PlutarchPages/blob/21f592c79a47b472770405e050b27141910fb31a/apps/pdfcraft-cli/src/check.rs).

**22.8%** from 8 caught, 27 missed and 0 timed out. Excluded for compilation errors in the mutated source · 1.

Selected tests passed in both the clean run and the baseline · 2.

| Mutation | Outcome |
| --- | --- |
| `apps/pdfcraft-cli/src/check.rs:10:5: replace audit -> Result<(), CliError> with Ok(())` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:59:17: replace == with != in audit` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:65:5: replace leaks -> usize with 0` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:65:5: replace leaks -> usize with 1` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:66:74: replace == with != in leaks` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:67:118: replace + with - in leaks` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:67:118: replace + with * in leaks` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:72:5: replace check_one -> Result<(), CliError> with Ok(())` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:101:109: replace / with % in check_one` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:101:109: replace / with * in check_one` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:115:30: replace == with != in check_one` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:127:5: replace edit_round_trip with ()` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:137:13: replace && with \|\| in edit_round_trip` | Unviable |
| `apps/pdfcraft-cli/src/check.rs:145:33: delete field object_streams from struct SaveOptions expression in edit_round_trip` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:157:5: replace short -> String with String::new()` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:157:5: replace short -> String with "xyzzy".into()` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:157:23: delete ! in short` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:157:56: delete ! in short` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:161:5: replace collect -> Vec<PathBuf> with vec![]` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:161:5: replace collect -> Vec<PathBuf> with vec![Default::default()]` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:168:5: replace collect_with -> Vec<PathBuf> with vec![]` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:168:5: replace collect_with -> Vec<PathBuf> with vec![Default::default()]` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:181:16: delete ! in collect_with` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:196:5: replace check -> Result<(), CliError> with Ok(())` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:205:34: replace > with == in check` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:205:34: replace > with < in check` | CaughtMutant |
| `apps/pdfcraft-cli/src/check.rs:205:34: replace > with >= in check` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:220:89: replace += with -= in check` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:220:89: replace += with *= in check` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:221:19: replace != with == in check` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:244:5: replace run_child -> serde_json::Value with Default::default()` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:264:25: replace match guard start.elapsed() > timeout with true in run_child` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:264:25: replace match guard start.elapsed() > timeout with false in run_child` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:264:41: replace > with == in run_child` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:264:41: replace > with < in run_child` | MissedMutant |
| `apps/pdfcraft-cli/src/check.rs:264:41: replace > with >= in run_child` | MissedMutant |

Rust mutation score v1 uses 100 × caught / (caught + missed + timed out), rounded down to one decimal place. No viable mutants gives N/A. Only the named production file is in scope. No extra exclusions.

## Reproduce the measurement

Use a disposable checkout of the measured commit on Linux x86-64 with Rust 1.100.1 and cargo-mutants 27.1.0. The run used default features and offline dependencies. The command temporarily changes the selected source file.

~~~sh
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_TERM_COLOR=never RUST_TEST_THREADS=1
cargo test --locked -p pdfcraft-cli --bin=pdfcraft-cli check::tests::collect_
cargo mutants --no-config --no-shuffle --package pdfcraft-cli --file apps/pdfcraft-cli/src/check.rs --cargo-arg=--locked --cargo-arg=--bin=pdfcraft-cli --cargo-test-arg=check::tests::collect_ --in-place --timeout 90
~~~

## Updates

This is the last verified result for the scope above. To refresh it, run the manual mutation workflow on the default branch, check the evidence and submit the report and badge together for review. A failed run leaves the last verified result in place.
