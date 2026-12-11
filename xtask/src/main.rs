//! Project automation for PdfCraft, run via `cargo xtask <command>`.

use std::process::ExitCode;

mod assets;
mod corpus;
mod demo_pdf;
mod fork_check;
mod fuzz;
mod gates;
mod icons;
mod layers;
mod license_check;
mod macos_integration;
mod netcheck;
mod parity;
mod pdf_deps;
mod screenshots;
mod upstream_drift;
mod version;
mod web;

type Command = fn(&[String]) -> anyhow::Result<()>;

/// Every subcommand: name, one-line summary, entry point.
const COMMANDS: &[(&str, &str, Command)] = &[
    ("version", "Print the workspace version, or `version set X.Y.Z[-pre]` to change it and refresh Cargo.lock", version_cmd),
    ("layers", "Enforce the crate dependency layering (plan/architecture.md §3)", gates::layers),
    ("pdf-deps", "Check the pinned shared PDF reader, its backend and the local inspector", |_| {
        pdf_deps::run(&gates::root()).map_err(anyhow::Error::msg)
    }),
    ("wasm", "cargo check --target wasm32-unknown-unknown for every crate below L8, in one call", gates::wasm),
    ("deny", "Dependency licences, bans, sources and advisories (deny.toml; needs cargo-deny)", gates::deny),
    (
        "ci",
        "fmt --check, clippy -D warnings, the CLI without default features, test, i18n-report, layers, wasm, license-check, fork-check, deny, parity (stops at first failure)",
        gates::ci,
    ),
    ("test", "Workspace tests: cargo nextest (cargo test when it is missing), then doctests", gates::test),
    ("i18n-report", "Print missing interface translations (--fork for the fork's overlay keys only)", gates::i18n_report),
    ("license-check", "Offline source licence documents, attribution and metadata", license_check::run),
    ("assets", "Enforce the asset policy (AGENTS.md §1) against ATTRIBUTION.toml; --write regenerates ATTRIBUTION.md", assets::run),
    ("fork-check", "Fail when a merge undoes what PATCHES.md says the fork keeps; --write re-records the named-colour baseline", fork_check::run),
    (
        "upstream-drift",
        "Report ahead/behind counts and merge conflicts against upstream/main (or REF), without changing the checkout",
        upstream_drift::run,
    ),
    ("corpus", "Fetch the pinned pdf.js test corpus into corpus/ (git-ignored) and verify it; --update-pin re-records the pin", corpus::run_cmd),
    ("check", "Robustness sweep over corpus/ with pdfcraft-cli; fails on crashes or regressions vs xtask/baselines", gates::check),
    ("fuzz", "Mutation fuzzing of open/render/edit/save in child processes; findings in fuzz-out/ (--time 300)", fuzz::run),
    ("parity", "Validate parity/acrobat-features.toml against the registry, tools and tests; report progress (--json, --partial)", parity::run),
    (
        "netcheck",
        "Record which network-capable crates the batch crates can reach in Cargo.lock, and fail on any reachable pair not in xtask/baselines/network-crates.json",
        netcheck::run,
    ),
    (
        "macos-integration",
        "Report macOS bundle, Quick Look, Spotlight and PDF integration diagnostics without mutating system state",
        macos_integration::run,
    ),
    ("text-oracle", "Compare text extraction with pdftotext over corpus/ (word F1; target median ≥ 0.97)", gates::text_oracle),
    (
        "render-oracle",
        "Compare page rendering with Poppler over corpus/ (pixel disagreement rate; --dir, --dpi, --limit, --tolerance, --hide-annotations)",
        gates::render_oracle,
    ),
    (
        "icons",
        "Regenerate the app and PDF document icons in assets/app-icon/ from their master SVGs (needs resvg; iconutil on macOS for the .icns)",
        icons::run,
    ),
    ("screenshots", "Regenerate the README screenshots in docs/images/ and their ATTRIBUTION entries", screenshots::run),
    (
        "models",
        "Fetch the OCR models (ATTRIBUTION.toml kind = \"model\"; --arabic adds kind = \"arabic-model\") into assets/models/, verified by SHA-256",
        assets::models,
    ),
    ("demo-pdf", "Build dist/demo/pdfcraft-showcase.pdf (needs Google Chrome or Chromium)", demo_pdf::run),
    (
        "web-worker-link",
        "Hash the web build's OCR worker files and name the worker in index.html (a Trunk post-build hook runs it)",
        web::worker_link,
    ),
];

fn version_cmd(args: &[String]) -> anyhow::Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    version::run(&gates::root(), &args).map_err(anyhow::Error::msg)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    dispatch(&args)
}

fn dispatch(args: &[String]) -> ExitCode {
    let Some(name) = args.first() else {
        print_help();
        return ExitCode::FAILURE;
    };
    if matches!(name.as_str(), "help" | "-h" | "--help") {
        print_help();
        return ExitCode::SUCCESS;
    }
    let Some((_, _, command)) = COMMANDS.iter().find(|(n, _, _)| n == name) else {
        eprintln!("xtask: unknown command `{name}`\n");
        print_help();
        return ExitCode::FAILURE;
    };
    match command(&args[1..]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("xtask {name}: error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    eprintln!("Usage: cargo xtask <command> [args]\n\nCommands:");
    for (name, about, _) in COMMANDS {
        eprintln!("  {name:<12} {about}");
    }
    eprintln!("  {:<12} Show this list", "help");
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use super::dispatch;

    #[test]
    fn dispatch_handles_help_unknown_and_read_only_commands() {
        assert_eq!(dispatch(&[]), ExitCode::FAILURE);
        assert_eq!(dispatch(&["help".into()]), ExitCode::SUCCESS);
        assert_eq!(dispatch(&["--help".into()]), ExitCode::SUCCESS);
        assert_eq!(dispatch(&["no-such-command".into()]), ExitCode::FAILURE);
        assert_eq!(dispatch(&["version".into()]), ExitCode::SUCCESS);
        assert_eq!(dispatch(&["version".into(), "bogus".into()]), ExitCode::FAILURE);
        assert_eq!(dispatch(&["pdf-deps".into()]), ExitCode::SUCCESS);
    }
}
