//! `SKILL.md` import and export (YAML frontmatter + Markdown body).

use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::model::{Skill, SkillActivation, SkillInput};

use super::MAX_IMPORT_BYTES;

/// Parses a `SKILL.md` document (with optional YAML frontmatter) into a `SkillInput`.
pub fn parse_skill_markdown(raw: &str, fallback_name: Option<&str>) -> Result<SkillInput> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation("skill_import_invalid"));
    }

    let (frontmatter, body) = split_frontmatter(&normalized);
    let mut name = String::new();
    let mut description = String::new();
    let mut category = String::new();
    let mut tags: Vec<String> = Vec::new();
    let mut activation_mode: Option<String> = None;
    let mut roles: Vec<String> = Vec::new();
    let mut priority: i32 = 0;

    if let Some(fm) = frontmatter {
        #[derive(Clone, Copy)]
        enum BlockStyle {
            Folded,
            Literal,
        }
        struct BlockScalar {
            key: String,
            style: BlockStyle,
            lines: Vec<String>,
        }

        let flush_block = |block: Option<BlockScalar>,
                           name: &mut String,
                           description: &mut String,
                           category: &mut String| {
            let Some(b) = block else {
                return;
            };
            let min_indent = b
                .lines
                .iter()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.len() - l.trim_start().len())
                .min()
                .unwrap_or(0);
            let dedented: Vec<&str> = b
                .lines
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        ""
                    } else {
                        // `min_indent` counts bytes and can fall inside a wider space.
                        l.get(min_indent..).unwrap_or_else(|| l.trim_start())
                    }
                })
                .collect();
            let text = match b.style {
                BlockStyle::Literal => dedented.join("\n").trim().to_owned(),
                BlockStyle::Folded => {
                    let mut out = String::new();
                    for line in dedented {
                        if line.is_empty() {
                            if !out.ends_with('\n') && !out.is_empty() {
                                out.push('\n');
                            }
                        } else {
                            if !out.is_empty() && !out.ends_with('\n') {
                                out.push(' ');
                            }
                            out.push_str(line.trim());
                        }
                    }
                    out.trim().to_owned()
                }
            };
            match b.key.as_str() {
                "name" | "title" => *name = text,
                "description" | "summary" => *description = text,
                "category" | "group" => *category = text,
                _ => {}
            }
        };

        let is_block_indicator = |val: &str| -> Option<BlockStyle> {
            let first = val.chars().next()?;
            let style = match first {
                '>' => BlockStyle::Folded,
                '|' => BlockStyle::Literal,
                _ => return None,
            };
            let rest = &val[first.len_utf8()..];
            // Valid YAML block header suffix: optional chomp (`-`/`+`) and/or indent digit,
            // optionally followed by whitespace + `# comment`.
            let header = rest.split('#').next().unwrap_or("").trim();
            if header.chars().all(|c| matches!(c, '-' | '+' | '1'..='9')) && header.len() <= 2 {
                Some(style)
            } else {
                None
            }
        };

        let mut active_list: Option<&str> = None;
        let mut active_block: Option<BlockScalar> = None;
        let mut skip_nested = false;

        for line in fm.lines() {
            let indented = line.starts_with([' ', '\t']);
            let trimmed_line = line.trim();

            if let Some(block) = active_block.as_mut() {
                if trimmed_line.is_empty() || indented {
                    block.lines.push(line.to_owned());
                    continue;
                }
                flush_block(
                    active_block.take(),
                    &mut name,
                    &mut description,
                    &mut category,
                );
            }

            if trimmed_line.is_empty() || trimmed_line.starts_with('#') {
                continue;
            }

            if indented {
                if skip_nested {
                    continue;
                }
                if let Some(item) = trimmed_line.strip_prefix("- ") {
                    let val = unquote(item.trim());
                    if !val.is_empty() {
                        match active_list {
                            Some("tags") => tags.push(val),
                            Some("roles") => roles.push(val),
                            _ => {}
                        }
                    }
                }
                // Indented lines outside an active list/block are never top-level metadata keys.
                continue;
            }

            // Column-0 line: list items only apply to the active list; otherwise start a new key.
            if let Some(item) = trimmed_line.strip_prefix("- ") {
                let val = unquote(item.trim());
                if !val.is_empty() {
                    match active_list {
                        Some("tags") => tags.push(val),
                        Some("roles") => roles.push(val),
                        _ => {}
                    }
                }
                continue;
            }

            active_list = None;
            skip_nested = false;
            let Some((key, rest)) = trimmed_line.split_once(':') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let val = rest.trim();

            if let Some(style) = is_block_indicator(val) {
                active_block = Some(BlockScalar {
                    key,
                    style,
                    lines: Vec::new(),
                });
                continue;
            }

            match key.as_str() {
                "name" | "title" => name = unquote(val),
                "description" | "summary" => description = unquote(val),
                "category" | "group" => category = unquote(val),
                "activation" | "scope" => activation_mode = Some(unquote(val).to_ascii_lowercase()),
                "priority" => {
                    if let Ok(p) = unquote(val).parse::<i32>() {
                        priority = p.clamp(-100, 1000);
                    }
                }
                "tags" => {
                    if val.is_empty() {
                        active_list = Some("tags");
                    } else {
                        tags.extend(parse_inline_list(val));
                    }
                }
                "roles" => {
                    if val.is_empty() {
                        active_list = Some("roles");
                    } else {
                        roles.extend(parse_inline_list(val));
                    }
                }
                _ => {
                    if val.is_empty() {
                        skip_nested = true;
                    }
                }
            }
        }
        flush_block(active_block, &mut name, &mut description, &mut category);
    }

    let mut content = body.trim().to_owned();
    if name.trim().is_empty() {
        // Fallback: first `# Heading` in the Markdown body, or filename stem.
        if let Some(first_line) = content.lines().next()
            && let Some(heading) = first_line.trim().strip_prefix("# ")
        {
            let heading = heading.trim();
            if !heading.is_empty() {
                name = heading.to_owned();
                let rest = content
                    .split_once('\n')
                    .map(|(_, r)| r.trim_start())
                    .unwrap_or("");
                if !rest.is_empty() {
                    content = rest.to_owned();
                }
            }
        }
    }
    if name.trim().is_empty()
        && let Some(stem) = fallback_name
    {
        name = stem.trim().replace(['_', '-'], " ");
    }

    if name.trim().is_empty() || content.trim().is_empty() {
        return Err(Error::Validation("skill_import_invalid"));
    }

    let activation = match activation_mode.as_deref() {
        Some("global" | "always") => SkillActivation::Global,
        Some("by_role" | "role" | "roles") => {
            if roles.is_empty() {
                SkillActivation::Assigned
            } else {
                SkillActivation::ByRole { roles }
            }
        }
        _ if !roles.is_empty() => SkillActivation::ByRole { roles },
        _ => SkillActivation::Assigned,
    };

    Ok(SkillInput {
        name,
        description,
        category,
        tags,
        content,
        activation,
        priority,
    })
}

/// Safely reads and parses a `SKILL.md` file from disk (no symlinks, bounded size, UTF-8).
pub fn load_skill_file(path: &Path) -> Result<SkillInput> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Validation("skill_import_invalid"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Error::Validation("skill_import_invalid"));
    }
    if meta.len() > MAX_IMPORT_BYTES {
        return Err(Error::Validation("skill_import_too_large"));
    }
    let bytes = fs::read(path).map_err(|_| Error::Validation("skill_import_invalid"))?;
    let raw = String::from_utf8(bytes).map_err(|_| Error::Validation("skill_import_invalid"))?;
    let fallback = path.file_stem().and_then(|s| s.to_str());
    parse_skill_markdown(&raw, fallback)
}

/// Serializes a `Skill` into a portable `SKILL.md` document with YAML frontmatter.
pub fn export_skill_markdown(skill: &Skill) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("name: {}\n", yaml_scalar(&skill.name)));
    if !skill.description.trim().is_empty() {
        out.push_str(&format!(
            "description: {}\n",
            yaml_scalar(&skill.description)
        ));
    }
    if !skill.category.trim().is_empty() {
        out.push_str(&format!("category: {}\n", yaml_scalar(&skill.category)));
    }
    if !skill.tags.is_empty() {
        let joined: Vec<String> = skill.tags.iter().map(|t| yaml_scalar(t)).collect();
        out.push_str(&format!("tags: [{}]\n", joined.join(", ")));
    }
    out.push_str(&format!("activation: {}\n", skill.activation.key()));
    if let SkillActivation::ByRole { roles } = &skill.activation
        && !roles.is_empty()
    {
        let joined: Vec<String> = roles.iter().map(|r| yaml_scalar(r)).collect();
        out.push_str(&format!("roles: [{}]\n", joined.join(", ")));
    }
    if skill.priority != 0 {
        out.push_str(&format!("priority: {}\n", skill.priority));
    }
    out.push_str("---\n\n");
    out.push_str(skill.content.trim());
    out.push('\n');
    out
}

fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let trimmed_start = text.trim_start_matches('\u{feff}');
    let Some(after_open) = trimmed_start
        .strip_prefix("---\n")
        .or_else(|| trimmed_start.strip_prefix("--- \n"))
    else {
        return (None, trimmed_start);
    };
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let stripped = line.trim();
        if stripped == "---" || stripped == "..." {
            let fm = &after_open[..offset];
            let rest = &after_open[offset + line.len()..];
            return (Some(fm), rest);
        }
        offset += line.len();
    }
    (None, trimmed_start)
}

fn unquote(val: &str) -> String {
    let val = val.trim();
    if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
        || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
    {
        val[1..val.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        val.to_owned()
    }
}

fn parse_inline_list(val: &str) -> Vec<String> {
    let inner = val
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(val);
    inner
        .split(',')
        .map(unquote)
        .filter(|s| !s.is_empty())
        .collect()
}

fn yaml_scalar(val: &str) -> String {
    let clean = val.replace(['\r', '\n'], " ");
    let clean = clean.trim();
    let needs_quotes = clean.is_empty()
        || clean.contains([
            ':', '#', '[', ']', ',', '"', '\'', '{', '}', '&', '*', '!', '|', '>',
        ])
        || clean.starts_with('-')
        || clean.starts_with(' ');
    if needs_quotes {
        format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        clean.to_owned()
    }
}
