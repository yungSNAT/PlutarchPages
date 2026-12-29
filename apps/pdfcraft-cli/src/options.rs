use super::CliError;

/// First value supplied for `name`, walking option specs so another option's value is never
/// mistaken for `name`.
pub(crate) fn flag_for<'a>(args: &'a [String], specs: &[OptionSpec], name: &str) -> Option<&'a str> {
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if let Some(spec) = specs.iter().find(|spec| spec.name == a.as_str())
            && spec.takes_value
        {
            let val = iter.next();
            if spec.name == name {
                return val.map(String::as_str);
            }
        }
    }
    None
}

/// Whether `name` was supplied as a boolean flag, walking option specs so another option's value
/// is never mistaken for `name`.
pub(crate) fn has_flag_for(args: &[String], specs: &[OptionSpec], name: &str) -> bool {
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        match specs.iter().find(|spec| spec.name == a.as_str()) {
            Some(spec) if spec.takes_value => {
                let _ = iter.next();
            }
            Some(spec) if spec.name == name => return true,
            _ => {}
        }
    }
    false
}

/// Collect every value supplied for `name`, walking option specs so another option's value is
/// never mistaken for `name`. Fails when `name` is given without a following value.
pub(crate) fn option_values<'a>(command: &str, args: &'a [String], specs: &[OptionSpec], name: &str) -> Result<Vec<&'a str>, CliError> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match specs.iter().find(|spec| spec.name == a.as_str()) {
            Some(spec) if spec.takes_value => {
                if spec.name == name {
                    let val = args.get(i + 1).map(String::as_str).ok_or_else(|| format!("{command}: {name} needs a value"))?;
                    out.push(val);
                }
                i += 2;
            }
            Some(_) | None => i += 1,
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
pub(crate) struct OptionSpec {
    pub(crate) name: &'static str,
    pub(crate) takes_value: bool,
}

/// The options whose value is a file or folder. Only these refuse a value that is another
/// option: a file named `--password` is never what was meant, while a password can be anything
/// (`--password --page` is a password of `--page`, which tests/text.rs pins), and so can a title.
/// The way to name a file that does start with `-` is `./--name`, as `--root` already offered.
const PATH_VALUE_OPTIONS: [&str; 6] = ["--out", "--out-dir", "--json", "--root", "--control", "--script"];

/// Whether a token can be the value of a path option. Another option cannot: `--out --password`
/// used to write the PDF to a file called `--password` and exit 0 (photocraft#6944).
pub(crate) fn can_be_path_value(name: &str, value: Option<&str>) -> bool {
    !PATH_VALUE_OPTIONS.contains(&name) || value.is_some_and(|v| !v.is_empty() && !v.starts_with("--"))
}

/// The complaint about a path option whose value is missing or is another option.
pub(crate) fn needs_value(command: &str, name: &str, value: Option<&str>) -> String {
    match value {
        Some(v) if !v.is_empty() => {
            format!("{command}: {name} needs a value and `{v}` is another option; write `./{v}` for a file of that name")
        }
        _ => format!("{command}: {name} needs a value"),
    }
}

/// Refuse unknown options and malformed confinement flags before any file is read.
pub(crate) fn validate_options(command: &str, args: &[String], specs: &[OptionSpec]) -> Result<(), CliError> {
    let mut root_seen = false;
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if let Some(name) = arg.strip_prefix("--") {
            let Some(spec) = specs.iter().find(|spec| spec.name == arg) else {
                return Err(format!("{command}: unknown option --{name}").into());
            };
            // A file's name is not another option, which also closes the gap the walk left for
            // those: an unknown option in that value position was skipped along with it. Other
            // values, missing or malformed, are left to the command, which reports them in its
            // own terms (`text` and `extract` explain what a page value must be).
            i += if spec.takes_value {
                let value = args.get(i + 1).map(String::as_str);
                if spec.name == "--root" {
                    if root_seen {
                        return Err(format!("{command}: --root may only be supplied once").into());
                    }
                    root_seen = true;
                    if !can_be_path_value(spec.name, value) {
                        return Err(format!("{command}: --root needs a directory value").into());
                    }
                }
                if !can_be_path_value(spec.name, value) {
                    return Err(needs_value(command, spec.name, value).into());
                }
                2
            } else {
                1
            };
        } else {
            i += 1;
        }
    }
    Ok(())
}

pub(crate) const INFO_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--password", takes_value: true }];

pub(crate) const AUDIT_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--password", takes_value: true },
    OptionSpec { name: "--before", takes_value: true },
    OptionSpec { name: "--before-password", takes_value: true },
    OptionSpec { name: "--report", takes_value: true },
    OptionSpec { name: "--forbid", takes_value: true },
];

pub(crate) const TEXT_OPTIONS: &[OptionSpec] =
    &[OptionSpec { name: "--page", takes_value: true }, OptionSpec { name: "--password", takes_value: true }];

pub(crate) const COMBINE_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--out", takes_value: true }];

pub(crate) const EXTRACT_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--out", takes_value: true },
    OptionSpec { name: "--pages", takes_value: true },
    OptionSpec { name: "--password", takes_value: true },
];

pub(crate) const SPLIT_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--every", takes_value: true },
    OptionSpec { name: "--before", takes_value: true },
    OptionSpec { name: "--out-dir", takes_value: true },
    OptionSpec { name: "--password", takes_value: true },
];

pub(crate) const RENDER_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--page", takes_value: true },
    OptionSpec { name: "--dpi", takes_value: true },
    OptionSpec { name: "--out", takes_value: true },
    OptionSpec { name: "--password", takes_value: true },
];

pub(crate) const CHECK_ONE_OPTIONS: &[OptionSpec] =
    &[OptionSpec { name: "--dpi", takes_value: true }, OptionSpec { name: "--edit", takes_value: false }];

pub(crate) const CHECK_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--timeout", takes_value: true },
    OptionSpec { name: "--dpi", takes_value: true },
    OptionSpec { name: "--json", takes_value: true },
    OptionSpec { name: "--fail-on-error", takes_value: false },
];

pub(crate) const RUN_OPTIONS: &[OptionSpec] = &[
    OptionSpec { name: "--root", takes_value: true },
    OptionSpec { name: "--script", takes_value: true },
    OptionSpec { name: "--out", takes_value: true },
    OptionSpec { name: "--report", takes_value: false },
];

pub(crate) const UI_OPTIONS: &[OptionSpec] = &[OptionSpec { name: "--control", takes_value: true }, OptionSpec { name: "--out", takes_value: true }];

#[cfg(feature = "mcp")]
pub(crate) const MCP_OPTIONS: &[OptionSpec] =
    &[OptionSpec { name: "--root", takes_value: true }, OptionSpec { name: "--compact", takes_value: false }];

/// The arguments that are not options or their values. Which tokens are values is the spec's
/// answer: skipping the one after every option made `check-one --edit file.pdf` report "missing
/// file", the file having been read as `--edit`'s value.
pub(crate) fn positional<'a>(args: &'a [String], specs: &[OptionSpec]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match specs.iter().find(|spec| spec.name == a.as_str()) {
            Some(spec) if spec.takes_value => i += 2,
            // An option that takes no value, and an unknown one, which `validate_options` has
            // already refused by the time this runs.
            Some(_) => i += 1,
            None if a.starts_with("--") => i += 1,
            None => {
                out.push(a.as_str());
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_values_skips_flag_specs_and_other_option_values() {
        let specs = &[
            OptionSpec { name: "--edit", takes_value: false },
            OptionSpec { name: "--verbose", takes_value: false },
            OptionSpec { name: "--password", takes_value: true },
            OptionSpec { name: "--forbid", takes_value: true },
        ];
        let args: Vec<String> =
            ["--edit", "file.pdf", "--password", "--forbid", "--forbid", "--password", "--forbid", "secret"].into_iter().map(String::from).collect();
        assert_eq!(option_values("audit", &args, specs, "--forbid").unwrap(), vec!["--password", "secret"]);
        assert_eq!(option_values("audit", &args, specs, "--password").unwrap(), vec!["--forbid"]);
        let missing: Vec<String> = ["--edit", "--forbid"].into_iter().map(String::from).collect();
        let err = option_values("audit", &missing, specs, "--forbid").unwrap_err().to_string();
        assert_eq!(err, "audit: --forbid needs a value");

        // flag_for skips values of other options so `--password --forbid target` does not trigger `--forbid`,
        // whilst boolean flags (`takes_value: false`) do not swallow the option that follows them.
        let impersonated: Vec<String> = ["file.pdf", "--password", "--forbid", "target.png"].into_iter().map(String::from).collect();
        let after_flag: Vec<String> = ["--edit", "--forbid", "secret"].into_iter().map(String::from).collect();
        assert_eq!(flag_for(&impersonated, specs, "--password"), Some("--forbid"));
        assert_eq!(flag_for(&impersonated, specs, "--forbid"), None);
        assert_eq!(flag_for(&after_flag, specs, "--forbid"), Some("secret"));
        assert_eq!(flag_for(&after_flag, specs, "--edit"), None);
        assert_eq!(flag_for(&args, specs, "--forbid"), Some("--password"));
        assert_eq!(flag_for(&missing, specs, "--forbid"), None);

        // has_flag_for matches only boolean flags and skips values of other options.
        let hidden_flag: Vec<String> = ["--password", "--edit"].into_iter().map(String::from).collect();
        let other_flag: Vec<String> = ["--verbose"].into_iter().map(String::from).collect();
        let file_only: Vec<String> = ["file.pdf"].into_iter().map(String::from).collect();
        assert!(!has_flag_for(&hidden_flag, specs, "--edit"));
        assert!(!has_flag_for(&other_flag, specs, "--edit"));
        assert!(!has_flag_for(&file_only, specs, "--edit"));
        assert!(has_flag_for(&after_flag, specs, "--edit"));
    }

    /// A password of `--root` is a password, as [`flag_for`] reads it, whilst `--root` itself is still
    /// refused twice, without a folder, or as the value of a path option.
    #[test]
    fn root_is_checked_where_it_is_an_option_and_not_where_it_is_a_value() {
        let specs = &[
            OptionSpec { name: "--password", takes_value: true },
            OptionSpec { name: "--out-dir", takes_value: true },
            OptionSpec { name: "--root", takes_value: true },
        ];
        let check = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            validate_options("fill", &args, specs).map_err(|e| e.to_string())
        };
        assert_eq!(check(&["--password", "--root"]), Ok(()));
        assert_eq!(check(&["--password", "--root", "--root", "."]), Ok(()));
        assert_eq!(check(&["--root", ".", "--password", "--root"]), Ok(()));
        let once = Err("fill: --root may only be supplied once".to_owned());
        assert_eq!(check(&["--root", ".", "--root", "."]), once);
        assert_eq!(check(&["--password", "--root", "--root", ".", "--root"]), once);
        let folder = Err("fill: --root needs a directory value".to_owned());
        for args in [&["--root"][..], &["--root", ""], &["--root", "--out-dir", "out"], &["--password", "--root", "--root"]] {
            assert_eq!(check(args), folder, "{args:?}");
        }
        assert!(check(&["--out-dir", "--root"]).unwrap_err().contains("--out-dir needs a value"));
    }
}
