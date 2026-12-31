use super::*;

// ---- Path confinement, normalization, symlinks, denied & allowed paths -----

pub(crate) fn check_file_path(
    raw: &str,
    workdir: &Path,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.chars().any(char::is_control) {
        return Err("outside_workspace");
    }

    // Reject Windows device paths (`\\?\`, `\\.\`), drive-relative paths (`C:foo`), and any UNC
    // path unless the workspace itself is a UNC share and the path stays strictly inside it.
    let slashed = trimmed.replace('\\', "/");
    let work_slash = normal_workdir_slash(workdir);
    let is_unc_in_workdir = if slashed.starts_with("//") {
        // Still check denied_paths on collapsed form so `//etc/passwd` reports denied_path.
        let collapsed = clean_abs_unix(&slashed);
        if is_denied_path_clean(&collapsed, &policy.denied_paths) {
            return Err("denied_path");
        }
        if clean_unc_lexical(&work_slash).is_some()
            && !has_parent_traversal(&slashed)
            && clean_unc_lexical(&slashed).is_some()
        {
            true
        } else {
            return Err("outside_workspace");
        }
    } else {
        false
    };
    let bytes = slashed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if has_drive && bytes.get(2) != Some(&b'/') {
        // Drive-relative path like `C:.git/HEAD`: ambiguous and unsafe.
        return Err("outside_workspace");
    }

    let is_abs = is_unc_in_workdir || slashed.starts_with('/') || has_drive;
    let rel_clean = if is_abs {
        let abs_clean = clean_absolute_lexical(&slashed);
        if is_denied_path_clean(&abs_clean, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_parent_traversal(&slashed) {
            return Err("outside_workspace");
        }
        let work_clean = clean_absolute_lexical(&work_slash);
        // A worktree lives under `.saio/`, so only the part below the workdir can be protected.
        match strip_workdir_prefix(&abs_clean, &work_clean) {
            Some(rel) => rel,
            None if has_saio_segment(&abs_clean) => return Err("protected_path"),
            None => return Err("outside_workspace"),
        }
    } else {
        let rel = clean_relative_lexical(&slashed).ok_or("outside_workspace")?;
        if is_denied_path_clean(&rel, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_saio_segment(&rel) {
            return Err("protected_path");
        }
        // Reject ANY `..` segment even when lexical collapsing stays inside the workspace,
        // because an intermediate symlink (`docs/link/../passwd` where `docs/link -> /etc/nginx`)
        // would be skipped by lexical collapse while the OS resolves the symlink first.
        if has_parent_traversal(&slashed) {
            return Err("outside_workspace");
        }
        rel
    };

    if rel_clean.is_empty() {
        return Err("outside_workspace");
    }
    if has_saio_segment(&rel_clean) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&rel_clean, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Also check full resolved path against denied_paths (e.g., `/home/user/.ssh/...`).
    let full_abs = format!(
        "{}/{}",
        clean_absolute_lexical(&normal_workdir_slash(workdir)).trim_end_matches('/'),
        rel_clean
    );
    if is_denied_path_clean(&full_abs, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Verify no existing path component is a symlink escaping `workdir` or pointing into `.saio`.
    check_symlinks_inside_workdir(workdir, &rel_clean, &policy.denied_paths)?;

    // Enforce `profile.permissions.filesystem.allowed_paths` fail-closed.
    if !is_allowed_path(&rel_clean, allowed_paths) {
        return Err("path_not_allowed");
    }
    Ok(())
}

/// Maximum character length allowed for an operator-attached workspace file path.
pub(crate) const MAX_ATTACHMENT_PATH_CHARS: usize = 300;

/// True when `s` contains control, NUL, line/paragraph separator, or invisible bidi/format chars.
pub(crate) fn has_unsafe_path_char(s: &str) -> bool {
    s.chars().any(|c| {
        c == '\0' || c.is_control() || is_format_char(c) || matches!(c, '\u{2028}' | '\u{2029}')
    })
}

/// Pure lexical + policy validation for a workspace-relative attachment path.
/// Can run before a worktree is created so invalid attachments fail fast without touching Git.
pub(crate) fn check_read_attachment_lexical(
    raw: &str,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_ATTACHMENT_PATH_CHARS
        || has_unsafe_path_char(trimmed)
    {
        return Err("outside_workspace");
    }

    let slashed = trimmed.replace('\\', "/");
    if slashed.starts_with("//") {
        let collapsed = clean_abs_unix(&slashed);
        if is_denied_path_clean(&collapsed, &policy.denied_paths) {
            return Err("denied_path");
        }
        return Err("outside_workspace");
    }
    let bytes = slashed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if has_drive || slashed.starts_with('/') {
        let abs_clean = clean_absolute_lexical(&slashed);
        if is_denied_path_clean(&abs_clean, &policy.denied_paths) {
            return Err("denied_path");
        }
        if has_protected_segment(&abs_clean) {
            return Err("protected_path");
        }
        return Err("outside_workspace");
    }
    if has_parent_traversal(&slashed) {
        return Err("outside_workspace");
    }

    let mut display_segs: Vec<&str> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg.contains(':') {
            return Err("outside_workspace");
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned != raw_seg {
            return Err("outside_workspace");
        }
        display_segs.push(raw_seg);
    }
    if display_segs.is_empty() {
        return Err("outside_workspace");
    }
    let display_rel = display_segs.join("/");
    let check_rel = clean_relative_lexical(&display_rel).ok_or("outside_workspace")?;

    if has_protected_segment(&check_rel) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&check_rel, &policy.denied_paths) {
        return Err("denied_path");
    }
    if !is_allowed_path(&check_rel, allowed_paths) {
        return Err("path_not_allowed");
    }
    Ok(display_rel)
}

/// Validates and opens a workspace-relative path for reading an operator-attached file (`@file`).
///
/// Enforces fail-closed confinement inside `workdir`: lexical + policy checks, non-symlink
/// component walk, canonicalization re-verification (preventing Windows 8.3 short-name and
/// case-folding bypasses), and symlink/FIFO-safe opening via `O_NOFOLLOW | O_NONBLOCK` (Unix)
/// or `FILE_FLAG_OPEN_REPARSE_POINT` (Windows) with handle metadata re-check.
pub(crate) fn open_read_attachment(
    raw: &str,
    workdir: &Path,
    policy: &ToolPolicy,
    allowed_paths: &[String],
) -> Result<(String, fs::File), &'static str> {
    let display_rel = check_read_attachment_lexical(raw, policy, allowed_paths)?;
    let check_rel = clean_relative_lexical(&display_rel).ok_or("outside_workspace")?;
    let work_abs = clean_absolute_lexical(&normal_workdir_slash(workdir));
    let full_abs = format!("{}/{}", work_abs.trim_end_matches('/'), check_rel);
    if is_denied_path_clean(&full_abs, &policy.denied_paths) {
        return Err("denied_path");
    }

    // Walk every component without following symlinks and verify the leaf is a regular file.
    let segs: Vec<&str> = display_rel.split('/').collect();
    let mut current = workdir.to_path_buf();
    let last_idx = segs.len() - 1;
    for (idx, seg) in segs.iter().enumerate() {
        current.push(seg);
        let meta = fs::symlink_metadata(&current).map_err(|_| "attachment_not_found")?;
        if is_link_meta(&meta) {
            return Err("unsafe_path");
        }
        if idx < last_idx {
            if !meta.is_dir() {
                return Err("attachment_not_found");
            }
        } else if !meta.is_file() {
            return Err("unsafe_path");
        }
    }

    // Canonicalize and re-verify against workdir + protected/denied/allowed rules so Windows
    // 8.3 short names (e.g. `SAIO~1`, `GIT~1`) or reserved device names cannot bypass checks.
    let work_real = normal(workdir);
    let canon = fs::canonicalize(&current).map_err(|_| "attachment_not_found")?;
    let canon_norm = normal(&canon);
    let rel_canon = canon_norm
        .strip_prefix(&work_real)
        .map_err(|_| "outside_workspace")?;
    let rel_canon_str = rel_canon.to_string_lossy().replace('\\', "/");
    let canon_check = clean_relative_lexical(&rel_canon_str).ok_or("outside_workspace")?;
    if canon_check.is_empty() {
        return Err("outside_workspace");
    }
    if has_protected_segment(&canon_check) {
        return Err("protected_path");
    }
    if is_denied_path_clean(&canon_check, &policy.denied_paths) {
        return Err("denied_path");
    }
    let canon_abs = clean_absolute_lexical(&canon_norm.to_string_lossy().replace('\\', "/"));
    if is_denied_path_clean(&canon_abs, &policy.denied_paths) {
        return Err("denied_path");
    }
    if !is_allowed_path(&canon_check, allowed_paths) {
        return Err("path_not_allowed");
    }

    // Open immediately without following reparse points / symlinks and without blocking on FIFOs.
    let file = open_regular_nofollow(&current)?;
    let handle_meta = file.metadata().map_err(|_| "attachment_not_found")?;
    if !handle_meta.is_file() || is_link_meta(&handle_meta) {
        return Err("unsafe_path");
    }

    Ok((display_rel, file))
}

fn open_regular_nofollow(path: &Path) -> Result<fs::File, &'static str> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT (0x0020_0000): open the link itself rather than its target
        // so `is_link_meta(&file.metadata())` catches any TOCTOU swap to a symlink/junction.
        opts.custom_flags(0x0020_0000);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW (0x20000) | O_NONBLOCK (0x800)
        opts.custom_flags(0x20000 | 0x800);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW (0x0100) | O_NONBLOCK (0x0004)
        opts.custom_flags(0x0100 | 0x0004);
    }
    opts.open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            "attachment_not_found"
        } else {
            "unsafe_path"
        }
    })
}

pub(crate) fn normal_workdir_slash(workdir: &Path) -> String {
    let resolved = normal(workdir);
    resolved.to_string_lossy().replace('\\', "/")
}

fn has_parent_traversal(slashed: &str) -> bool {
    slashed
        .split('/')
        .any(|seg| seg == ".." || seg.trim() == "..")
}

/// Strips trailing dots and spaces from a path segment (Windows silently strips them, so
/// `.git.` and `.env ` refer to `.git` and `.env`). Applied on all platforms for fail-closed parity.
fn clean_segment(seg: &str) -> &str {
    seg.trim_end_matches(['.', ' '])
}

fn clean_relative_lexical(slashed: &str) -> Option<String> {
    let mut stack: Vec<String> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            stack.pop()?;
            continue;
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return None;
        }
        let norm = if cfg!(windows) {
            cleaned.to_ascii_lowercase()
        } else {
            cleaned.to_owned()
        };
        stack.push(norm);
    }
    Some(stack.join("/"))
}

fn clean_abs_unix(slashed: &str) -> String {
    let mut stack: Vec<String> = Vec::new();
    for raw_seg in slashed.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            stack.pop();
            continue;
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() {
            continue;
        }
        stack.push(if cfg!(windows) {
            cleaned.to_ascii_lowercase()
        } else {
            cleaned.to_owned()
        });
    }
    format!("/{}", stack.join("/"))
}

pub(crate) fn clean_unc_lexical(slashed: &str) -> Option<String> {
    let rest = slashed.strip_prefix("//")?;
    if rest.starts_with(['/', '?', '.']) {
        return None;
    }
    let mut parts = rest.split('/');
    let server = parts.next()?;
    let share = parts.next()?;
    let valid_root_part = |seg: &str| {
        !seg.is_empty()
            && clean_segment(seg) == seg
            && !matches!(seg, "." | "?" | "..")
            && !seg.contains(':')
            && !seg.chars().any(char::is_whitespace)
    };
    if !valid_root_part(server) || !valid_root_part(share) {
        return None;
    }
    let mut stack: Vec<String> = Vec::new();
    for raw_seg in parts {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            stack.pop();
            continue;
        }
        let cleaned = clean_segment(raw_seg);
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return None;
        }
        stack.push(if cfg!(windows) {
            cleaned.to_ascii_lowercase()
        } else {
            cleaned.to_owned()
        });
    }
    let (server, share) = if cfg!(windows) {
        (server.to_ascii_lowercase(), share.to_ascii_lowercase())
    } else {
        (server.to_owned(), share.to_owned())
    };
    if stack.is_empty() {
        Some(format!("//{server}/{share}"))
    } else {
        Some(format!("//{server}/{share}/{}", stack.join("/")))
    }
}

pub(crate) fn clean_absolute_lexical(slashed: &str) -> String {
    if slashed.starts_with("//")
        && let Some(unc) = clean_unc_lexical(slashed)
    {
        return unc;
    }
    let bytes = slashed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = &slashed[2..];
        let mut stack: Vec<String> = Vec::new();
        for raw_seg in rest.split('/') {
            if raw_seg.is_empty() || raw_seg == "." {
                continue;
            }
            if raw_seg == ".." {
                stack.pop();
                continue;
            }
            let cleaned = clean_segment(raw_seg);
            if cleaned.is_empty() {
                continue;
            }
            stack.push(cleaned.to_ascii_lowercase());
        }
        format!("{drive}:/{}", stack.join("/"))
    } else {
        clean_abs_unix(slashed)
    }
}

fn strip_workdir_prefix(abs_clean: &str, work_clean: &str) -> Option<String> {
    let work = work_clean.trim_end_matches('/');
    let rest = if cfg!(windows) {
        let abs_low = abs_clean.to_ascii_lowercase();
        let work_low = work.to_ascii_lowercase();
        if abs_low == work_low {
            return Some(String::new());
        }
        let prefix = format!("{work_low}/");
        abs_low.strip_prefix(&prefix)?.to_owned()
    } else {
        if abs_clean == work {
            return Some(String::new());
        }
        let prefix = format!("{work}/");
        abs_clean.strip_prefix(&prefix)?.to_owned()
    };
    Some(rest)
}

/// `.saio` or `.git`: an attached file never comes from either.
pub(crate) fn has_protected_segment(clean_path: &str) -> bool {
    has_saio_segment(clean_path)
        || clean_path
            .split('/')
            .any(|seg| clean_segment(seg).eq_ignore_ascii_case(".git"))
}

/// `.saio`, which an agent never writes or deletes. `.git` is left to `denied_paths`.
fn has_saio_segment(clean_path: &str) -> bool {
    clean_path
        .split('/')
        .any(|seg| clean_segment(seg).eq_ignore_ascii_case(".saio"))
}

pub(crate) fn is_link_meta(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || (meta.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn check_symlinks_inside_workdir(
    workdir: &Path,
    rel_clean: &str,
    denied_paths: &[String],
) -> Result<(), &'static str> {
    let work_real = normal(workdir);
    let mut current = workdir.to_path_buf();
    for seg in rel_clean.split('/') {
        current.push(seg);
        let Ok(meta) = fs::symlink_metadata(&current) else {
            break;
        };
        if is_link_meta(&meta) {
            let Ok(target) = fs::canonicalize(&current) else {
                return Err("outside_workspace");
            };
            let target_norm = normal(&target);
            if !target_norm.starts_with(&work_real) {
                return Err("outside_workspace");
            }
            let target_slash =
                clean_absolute_lexical(&target_norm.to_string_lossy().replace('\\', "/"));
            // The target is inside the workdir (checked above), so only its relative part is
            // checked for `.saio`: a worktree's own path contains `.saio`.
            if is_denied_path_clean(&target_slash, denied_paths) {
                return Err("denied_path");
            }
            // Check relative target segments against denied_paths too.
            if let Ok(rel_target) = target_norm.strip_prefix(&work_real) {
                let rel_str = rel_target.to_string_lossy().replace('\\', "/");
                if has_saio_segment(&rel_str) {
                    return Err("protected_path");
                }
                if is_denied_path_clean(&rel_str, denied_paths) {
                    return Err("denied_path");
                }
            }
        }
    }
    // Also double-check the full path does not contain any ParentDir component.
    if Path::new(rel_clean).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err("outside_workspace");
    }
    Ok(())
}

fn normalize_pattern(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let stripped = replaced.strip_prefix("./").unwrap_or(&replaced);
    if cfg!(any(windows, target_os = "macos")) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

pub(crate) fn is_denied_path_clean(clean_path: &str, denied: &[String]) -> bool {
    let p = if cfg!(any(windows, target_os = "macos")) {
        clean_path.to_ascii_lowercase()
    } else {
        clean_path.to_owned()
    };
    denied.iter().any(|pattern| {
        let pat = normalize_pattern(pattern);
        !pat.is_empty() && path_glob_match(&p, &pat)
    })
}

pub(crate) fn is_allowed_path(rel_clean: &str, allowed: &[String]) -> bool {
    let entries: Vec<String> = allowed
        .iter()
        .map(|e| normalize_pattern(e))
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty() {
        return false;
    }
    let p = if cfg!(any(windows, target_os = "macos")) {
        rel_clean.to_ascii_lowercase()
    } else {
        rel_clean.to_owned()
    };
    entries.iter().any(|pat| path_glob_match(&p, pat))
}

fn path_glob_match(path: &str, pattern: &str) -> bool {
    if pattern == "**" || pattern == "**/*" {
        return true;
    }
    if let Some(rest) = pattern.strip_prefix("**/") {
        if path_glob_match(path, rest) {
            return true;
        }
        return path
            .match_indices('/')
            .any(|(idx, _)| path_glob_match(&path[idx + 1..], rest));
    }
    if let Some(prefix) = pattern.strip_suffix("/**") {
        if path == prefix || path.starts_with(&format!("{prefix}/")) {
            return true;
        }
        if let Some(after_tilde) = prefix.strip_prefix("~/") {
            let needle = format!("/{after_tilde}");
            if path.ends_with(&needle) || path.contains(&format!("{needle}/")) {
                return true;
            }
        }
        return false;
    }
    wildcard_match(path, pattern)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return text == pattern;
    }
    let mut rest = text;
    if !parts[0].is_empty() {
        let Some(after) = rest.strip_prefix(parts[0]) else {
            return false;
        };
        rest = after;
    }
    let last = *parts.last().unwrap_or(&"");
    for mid in &parts[1..parts.len() - 1] {
        if mid.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(mid) else {
            return false;
        };
        rest = &rest[pos + mid.len()..];
    }
    if !last.is_empty() {
        rest.ends_with(last)
    } else {
        true
    }
}
