//! Translations. Catalogs are flat `key -> text` JSON files embedded at build
//! time, one file per area and language: `i18n/<locale>/<area>.json`. A screen
//! owns its area's files, so screens can be written independently.

use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    English,
    PortugueseBrazil,
    Spanish,
}

macro_rules! area {
    ($name:literal) => {
        (
            $name,
            [
                include_str!(concat!("../i18n/en/", $name, ".json")),
                include_str!(concat!("../i18n/pt-BR/", $name, ".json")),
                include_str!(concat!("../i18n/es/", $name, ".json")),
            ],
        )
    };
}

/// Order matches `Locale::index`: English, Brazilian Portuguese, Spanish.
const AREAS: [(&str, [&str; 3]); 12] = [
    area!("common"),
    area!("setup"),
    area!("tasks"),
    area!("agents"),
    area!("workflows"),
    area!("providers"),
    area!("policies"),
    area!("runs"),
    area!("threads"),
    area!("skills"),
    area!("instructions"),
    area!("memory"),
];

type Catalog = HashMap<String, String>;

fn catalogs() -> &'static [Catalog; 3] {
    static CATALOGS: OnceLock<[Catalog; 3]> = OnceLock::new();
    CATALOGS.get_or_init(|| {
        let mut all: [Catalog; 3] = Default::default();
        for (_, files) in AREAS {
            for (catalog, text) in all.iter_mut().zip(files) {
                // A malformed file is caught by the catalog tests; at runtime it just adds nothing.
                catalog.extend(serde_json::from_str::<Catalog>(text).unwrap_or_default());
            }
        }
        all
    })
}

impl Locale {
    pub const ALL: [Locale; 3] = [Self::English, Self::PortugueseBrazil, Self::Spanish];

    fn index(self) -> usize {
        match self {
            Self::English => 0,
            Self::PortugueseBrazil => 1,
            Self::Spanish => 2,
        }
    }

    /// The tag stored in the user's settings.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::PortugueseBrazil => "pt-BR",
            Self::Spanish => "es",
        }
    }

    /// The language's own name, shown in the language menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::PortugueseBrazil => "Português (Brasil)",
            Self::Spanish => "Español",
        }
    }

    /// `pt`, `pt-BR`, `pt_BR.UTF-8` and friends. Anything unknown is English.
    pub fn from_name(name: &str) -> Self {
        let name = name.replace('_', "-").to_ascii_lowercase();
        if name.starts_with("pt") {
            Self::PortugueseBrazil
        } else if name.starts_with("es") {
            Self::Spanish
        } else {
            Self::English
        }
    }

    /// `SAIO_LOCALE`, then the usual POSIX variables. ponytail: Windows has no
    /// such variable, so it starts in English until the language is chosen once.
    pub fn from_environment() -> Self {
        ["SAIO_LOCALE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .map_or(Self::English, |value| Self::from_name(&value))
    }

    /// The text for `key`, English when this language lacks it, the key itself when nobody has it.
    pub fn text(self, key: &str) -> &str {
        let all = catalogs();
        all[self.index()]
            .get(key)
            .or_else(|| all[0].get(key))
            .map_or(key, String::as_str)
    }

    /// Like `text`, then replaces each `{name}` with its value.
    pub fn format(self, key: &str, values: &[(&str, &str)]) -> String {
        values
            .iter()
            .fold(self.text(key).to_owned(), |text, (name, value)| {
                text.replace(&format!("{{{name}}}"), value)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn parse(area: &str, locale: &str, text: &str) -> Catalog {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("i18n/{locale}/{area}.json: {e}"))
    }

    fn placeholders(text: &str) -> BTreeSet<String> {
        text.split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}'))
            .map(|(name, _)| name.to_owned())
            .collect()
    }

    #[test]
    fn every_area_has_the_same_keys_and_placeholders_in_all_languages() {
        let tags = ["en", "pt-BR", "es"];
        for (area, files) in AREAS {
            let parsed: Vec<Catalog> = files
                .iter()
                .zip(tags)
                .map(|(text, tag)| parse(area, tag, text))
                .collect();
            let english: BTreeSet<_> = parsed[0].keys().collect();
            for (catalog, tag) in parsed.iter().zip(tags) {
                let keys: BTreeSet<_> = catalog.keys().collect();
                assert_eq!(keys, english, "{area}: {tag} keys differ from en");
                for (key, text) in catalog {
                    assert!(!text.trim().is_empty(), "{area}/{tag}: {key} is empty");
                    assert_eq!(
                        placeholders(text),
                        placeholders(&parsed[0][key]),
                        "{area}/{tag}: {key} placeholders differ"
                    );
                }
            }
        }
    }

    #[test]
    fn keys_are_unique_across_areas_and_follow_their_area() {
        let mut seen = BTreeSet::new();
        for (area, files) in AREAS {
            for key in parse(area, "en", files[0]).keys() {
                assert!(seen.insert(key.clone()), "{key} is defined twice");
                let prefix = key.split('.').next().unwrap();
                // Shared prefixes (error, flow, network, ...) live in the area that owns them.
                let owns = |p: &str| area == "common" || prefix == p;
                assert!(
                    owns(area) || area == "workflows" && prefix == "flow",
                    "{area}: {key} belongs elsewhere"
                );
            }
        }
    }

    #[test]
    fn every_error_and_flow_issue_is_translated() {
        for code in crate::error::Error::ALL_CODES {
            let key = format!("error.{code}");
            assert_ne!(Locale::English.text(&key), key, "missing {key}");
        }
        for code in crate::flow::IssueCode::ALL {
            let key = format!("flow.issue.{}", code.key());
            assert_ne!(Locale::English.text(&key), key, "missing {key}");
        }
        for reason in crate::run::guide::GuideEligibility::ALL {
            let key = format!("workflows.guided.reason.{}", reason.key());
            assert_ne!(Locale::English.text(&key), key, "missing {key}");
        }
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// Every `"area.key"` literal in the source names a key that exists. Keys built with
    /// `format!` are covered by their own enum tests.
    #[test]
    fn every_literal_key_in_the_source_exists() {
        const PREFIXES: [&str; 17] = [
            "app",
            "nav",
            "settings",
            "header",
            "common",
            "network",
            "cli",
            "error",
            "tasks",
            "agents",
            "workflows",
            "flow",
            "setup",
            "providers",
            "runs",
            "threads",
            "memory",
        ];
        let is_key = |text: &str| {
            let mut parts = text.split('.');
            parts
                .next()
                .is_some_and(|first| PREFIXES.contains(&first) || first == "policies")
                && text.contains('.')
                && text.split('.').all(|p| {
                    !p.is_empty()
                        && p.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
        };
        let mut files = Vec::new();
        rust_files(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 5);
        let mut missing = Vec::new();
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            // Odd and even segments both: a stray quote in a comment cannot hide a key.
            for literal in source.split('"').filter(|s| is_key(s)) {
                let prefix = format!("{literal}.");
                let is_prefix = catalogs()[0].keys().any(|key| key.starts_with(&prefix));
                if Locale::English.text(literal) == literal && !is_prefix {
                    missing.push(format!(
                        "{}: {literal}",
                        file.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "keys used in the source but missing from i18n/en: {missing:#?}"
        );
    }

    #[test]
    fn locale_names_text_and_formatting() {
        assert_eq!(Locale::from_name("pt_BR.UTF-8"), Locale::PortugueseBrazil);
        assert_eq!(Locale::from_name("es-MX"), Locale::Spanish);
        assert_eq!(Locale::from_name("de"), Locale::English);
        assert_eq!(Locale::from_name(""), Locale::English);
        for locale in Locale::ALL {
            assert_eq!(Locale::from_name(locale.code()), locale);
        }
        assert_eq!(Locale::English.text("no.such.key"), "no.such.key");
        assert_eq!(Locale::PortugueseBrazil.text("nav.tasks"), "Tarefas");
        assert_eq!(
            Locale::English.format("app.window_title", &[("name", "demo")]),
            "demo · SAIO"
        );
    }
}
