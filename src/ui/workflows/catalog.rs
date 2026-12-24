//! Searchable grouped node catalog of the steps a workflow can add. An orchestrator decision is
//! left out: an `IF` with an AI decision covers it. So is `Join`: every step with several incoming
//! connections already waits for all of them.

use crate::i18n::Locale;
use crate::model::NodeKind;

pub struct CatalogGroup {
    pub title_key: &'static str,
    pub kinds: Vec<NodeKind>,
}

pub fn grouped_catalog() -> Vec<CatalogGroup> {
    vec![
        CatalogGroup {
            title_key: "workflows.catalog.agents",
            kinds: vec![
                NodeKind::Agent,
                NodeKind::HumanApproval,
                NodeKind::DynamicFanout,
            ],
        },
        CatalogGroup {
            title_key: "workflows.catalog.control",
            kinds: vec![NodeKind::TaskPicker, NodeKind::Condition, NodeKind::Loop],
        },
        CatalogGroup {
            title_key: "workflows.catalog.data",
            kinds: vec![
                NodeKind::File,
                NodeKind::Transform,
                NodeKind::Command,
                NodeKind::TestPipeline,
            ],
        },
        CatalogGroup {
            title_key: "workflows.catalog.integrations",
            kinds: vec![
                NodeKind::HttpRequest,
                NodeKind::GitHub,
                NodeKind::DiscordWebhook,
                NodeKind::Integration,
                NodeKind::SourceControl,
            ],
        },
    ]
}

/// One line on what a step of this kind does.
pub fn about_key(kind: NodeKind) -> String {
    format!("workflows.about.{}", kind.key())
}

pub fn filter_catalog(query: &str, loc: Locale) -> Vec<CatalogGroup> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return grouped_catalog();
    }
    grouped_catalog()
        .into_iter()
        .filter_map(|g| {
            let kinds: Vec<NodeKind> = g
                .kinds
                .into_iter()
                .filter(|k| {
                    let key = k.key();
                    let kind_label = loc
                        .text(&format!("workflows.kind.{key}"))
                        .to_ascii_lowercase();
                    key.contains(&needle) || kind_label.contains(&needle)
                })
                .collect();
            (!kinds.is_empty()).then_some(CatalogGroup {
                title_key: g.title_key,
                kinds,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_covers_the_node_kinds_and_filters() {
        let all: Vec<NodeKind> = grouped_catalog()
            .into_iter()
            .flat_map(|g| g.kinds)
            .collect();
        for kind in NodeKind::ALL {
            let shown = all.iter().filter(|k| **k == kind).count();
            let hidden = [NodeKind::OrchestratorDecision, NodeKind::Join];
            let expected = usize::from(!hidden.contains(&kind));
            assert_eq!(shown, expected, "{kind:?} in catalog");
        }
        let filtered = filter_catalog("discord", Locale::English);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].kinds, vec![NodeKind::DiscordWebhook]);

        for loc in Locale::ALL {
            for kind in [NodeKind::Integration, NodeKind::SourceControl] {
                let label = loc
                    .text(&format!("workflows.kind.{}", kind.key()))
                    .to_owned();
                let found = filter_catalog(&label, loc)
                    .into_iter()
                    .any(|g| g.kinds.contains(&kind));
                assert!(found, "{kind:?} {loc:?}");
            }
        }
    }
}
