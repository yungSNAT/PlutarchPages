use std::collections::HashMap;

use super::super::error::{Result, ToolError, failed};
use super::super::json::Args;
use super::super::paths::{MAX_INPUT, read_input_bytes_within};
use super::super::{Arc, Automation, CombineSource, PathBuf, Value, json};
use super::MAX_TOTAL_INPUT_BYTES;

pub(super) const MAX_COMBINE_PATHS: usize = 10_000;

impl Automation {
    pub(crate) fn doc_combine(&mut self, a: &Args) -> Result<Value> {
        self.combine_with_budget(a, MAX_TOTAL_INPUT_BYTES)
    }

    pub(super) fn combine_with_budget(&mut self, a: &Args, mut remaining: u64) -> Result<Value> {
        let paths = a.strs("paths")?;
        if paths.len() < 2 || paths.len() > MAX_COMBINE_PATHS {
            return Err(ToolError::InvalidArgs(format!("combine needs between 2 and {MAX_COMBINE_PATHS} files")));
        }
        let ranges: Vec<Option<String>> = match a.get("pages") {
            None | Some(Value::Null) => vec![None; paths.len()],
            Some(Value::Array(v)) if v.len() == paths.len() => v
                .iter()
                .enumerate()
                .map(|(index, value)| match value {
                    Value::Null => Ok(None),
                    Value::String(range) => Ok(Some(range.clone())),
                    _ => Err(ToolError::InvalidArgs(format!("pages[{index}] must be a range string or null"))),
                })
                .collect::<Result<_>>()?,
            Some(_) => return Err(ToolError::InvalidArgs("pages must list a range (or null) for each path".into())),
        };
        let passwords: Vec<Option<String>> = match a.get("passwords") {
            None | Some(Value::Null) => vec![None; paths.len()],
            Some(Value::Array(v)) if v.len() == paths.len() && v.iter().all(|x| x.is_string() || x.is_null()) => {
                v.iter().map(|x| x.as_str().map(str::to_owned)).collect()
            }
            Some(_) => return Err(ToolError::InvalidArgs("passwords must list a password (or null) for each path".into())),
        };
        // Entries sharing a group number are one file split into parts placed apart.
        let groups: Option<Vec<Option<u64>>> = match a.get("groups") {
            None | Some(Value::Null) => None,
            Some(Value::Array(v)) if v.len() == paths.len() && v.iter().all(|x| x.is_u64() || x.is_null()) => {
                Some(v.iter().map(Value::as_u64).collect())
            }
            Some(_) => return Err(ToolError::InvalidArgs("groups must list a number (or null) for each path".into())),
        };
        let field_conflicts = match a.opt_str("field_conflicts")? {
            None | Some("rename") => pdfcraft_organize::FieldConflicts::Rename,
            Some("merge") => pdfcraft_organize::FieldConflicts::Merge,
            Some(other) => {
                return Err(ToolError::InvalidArgs(format!("field_conflicts must be \"rename\" or \"merge\", not {other:?}")));
            }
        };
        let mut sources: Vec<CombineSource> = Vec::new();
        let mut firsts: HashMap<u64, (PathBuf, usize)> = HashMap::new();
        for (i, (p, range)) in paths.into_iter().zip(ranges).enumerate() {
            let path = self.resolve(p, false)?;
            let group = groups.as_ref().and_then(|g| g.get(i).copied().flatten());
            let bytes = match group.and_then(|g| firsts.get(&g).map(|f| (g, f))) {
                Some((g, (first_path, at))) => {
                    if *first_path != path {
                        return Err(ToolError::InvalidArgs(format!("groups[{i}]: group {g} is {}, not {}", first_path.display(), path.display())));
                    }
                    sources.get(*at).map(|s| s.1.clone()).ok_or_else(|| failed("group source missing"))?
                }
                None => {
                    if let Some(g) = group {
                        firsts.insert(g, (path.clone(), sources.len()));
                    }
                    let bytes = read_input_bytes_within(&path, remaining.min(MAX_INPUT), "input exceeds 512 MiB, or the combined files exceed 1 GiB")
                        .map_err(|e| failed(format!("{}: {e}", path.display())))?;
                    // Images and text files are made into PDFs first (#569), as in the Combine files tab.
                    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let input_len = bytes.len();
                    let pdf = self.session.as_pdf(&file_name, &Arc::new(bytes)).map_err(failed)?;
                    // Charge the larger representation once. Other parts of this group share the PDF.
                    remaining = remaining
                        .checked_sub(input_len.max(pdf.len()) as u64)
                        .ok_or_else(|| failed("combined files exceed 1 GiB after conversion"))?;
                    pdf
                }
            };
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            sources.push((name, bytes, range));
        }
        let passwords: Vec<Option<&str>> = passwords.iter().map(Option::as_deref).collect();
        let combined = match groups {
            None => self.session.combine_unlocked_reporting(&sources, &passwords, field_conflicts),
            Some(groups) => {
                // A path without a group is a file of its own: give it a key no group uses.
                let mut next = groups.iter().flatten().max().map_or(Some(0), |m| m.checked_add(1));
                let mut keys = Vec::with_capacity(groups.len());
                for g in &groups {
                    keys.push(match g {
                        Some(g) => *g,
                        None => {
                            let own = next.ok_or_else(|| ToolError::InvalidArgs("group numbers are too large".into()))?;
                            next = own.checked_add(1);
                            own
                        }
                    });
                }
                self.session.combine_grouped_reporting(&sources, &keys, &passwords, field_conflicts)
            }
        }
        .map_err(failed)?;
        let mut result = self.deliver(a, "Combined", combined.bytes)?;
        if !combined.renamed_fields.is_empty() {
            result["renamed_fields"] = json!(combined.renamed_fields.iter().map(|(old, new)| json!([old, new])).collect::<Vec<_>>());
        }
        Ok(result)
    }
}
