use std::cmp::Ordering;

use crate::i18n::Locale;

use super::*;

/// Parsed Semantic Version (`major.minor.patch[-prerelease]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Strip optional build metadata (`+build`) per SemVer 2.0.
        let core_and_pre = without_v.split('+').next()?;
        let (core, prerelease) = match core_and_pre.split_once('-') {
            Some((c, pre)) => {
                if pre.is_empty()
                    || !pre
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                    || pre.split('.').any(|seg| seg.is_empty())
                {
                    return None;
                }
                (c, Some(pre.to_owned()))
            }
            None => (core_and_pre, None),
        };
        let mut parts = core.split('.');
        let major = parse_numeric_part(parts.next()?)?;
        let minor = parse_numeric_part(parts.next()?)?;
        let patch = parse_numeric_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
        return None;
    }
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Release stage rank: `dev < alpha < beta < rc < stable`. Unknown labels rank as `dev`.
pub(super) fn stage_rank(prerelease: Option<&str>) -> u8 {
    match prerelease.map(|p| p.split('.').next().unwrap_or("")) {
        None => 4,
        Some("rc") => 3,
        Some("beta") => 2,
        Some("alpha") => 1,
        Some(_) => 0,
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    // Plain SemVer sorts `dev` after `rc`; rank the known stages first.
    let by_stage = stage_rank(Some(a)).cmp(&stage_rank(Some(b)));
    if by_stage != Ordering::Equal {
        return by_stage;
    }
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let cmp = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if cmp != Ordering::Equal {
                    return cmp;
                }
            }
        }
    }
}

/// Returns true when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Formats `CURRENT_VERSION` + `CURRENT_COMMIT` (omitting commit when unknown).
pub fn current_version_label() -> String {
    format_version_with_sha(CURRENT_VERSION, Some(CURRENT_COMMIT))
}

/// Formats `<version> (<sha>)` when a short hex SHA is present, else `<version>`.
pub fn format_version_with_sha(version: &str, sha: Option<&str>) -> String {
    let clean = version.trim().trim_start_matches(['v', 'V']);
    match sha.map(str::trim) {
        Some(s) if !s.is_empty() && s != "unknown" => format!("{clean} ({s})"),
        _ => clean.to_owned(),
    }
}

/// Formats an ISO-8601 date (`YYYY-MM-DD...`) for the active locale.
pub fn format_release_date(iso: &str, locale: Locale) -> String {
    let prefix = iso.trim().get(..10).unwrap_or("");
    let mut parts = prefix.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return iso.trim().to_owned();
    };
    let (Ok(year), Ok(month), Ok(day)) = (y.parse::<u32>(), m.parse::<usize>(), d.parse::<u32>())
    else {
        return iso.trim().to_owned();
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return iso.trim().to_owned();
    }
    const MONTHS_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const MONTHS_PT: [&str; 12] = [
        "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.",
        "dez.",
    ];
    const MONTHS_ES: [&str; 12] = [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ];
    match locale {
        Locale::English => format!("{} {}, {}", MONTHS_EN[month - 1], day, year),
        Locale::PortugueseBrazil => format!("{day} de {} de {year}", MONTHS_PT[month - 1]),
        Locale::Spanish => format!("{day} {} {year}", MONTHS_ES[month - 1]),
    }
}

/// Enforces HTTPS and exact host membership in [`ALLOWED_HOSTS`].
pub fn is_allowed_update_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 {
        return false;
    }
    if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    ALLOWED_HOSTS.contains(&host.as_str())
}

/// Validates a GitHub release page URL belonging to this repository.
pub fn is_allowed_release_page_url(url: &str) -> bool {
    url.len() <= 256
        && url.starts_with(RELEASE_PAGE_PREFIX)
        && !url.bytes().any(|b| b.is_ascii_control() || b == b' ')
}
