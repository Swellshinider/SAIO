//! Searchable grouped node catalog covering all 16 `NodeKind`s.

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
                NodeKind::OrchestratorDecision,
                NodeKind::DynamicFanout,
            ],
        },
        CatalogGroup {
            title_key: "workflows.catalog.control",
            kinds: vec![NodeKind::Condition, NodeKind::Loop, NodeKind::Join],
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

pub fn display_label_key(kind: NodeKind) -> String {
    match kind {
        NodeKind::Integration => "workflows.add.integration".to_owned(),
        NodeKind::SourceControl => "workflows.add.source_control".to_owned(),
        other => format!("workflows.kind.{}", other.key()),
    }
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
                    let shown_label = loc.text(&display_label_key(*k)).to_ascii_lowercase();
                    key.contains(&needle)
                        || kind_label.contains(&needle)
                        || shown_label.contains(&needle)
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
    fn catalog_covers_all_16_node_kinds_and_filters() {
        let all: Vec<NodeKind> = grouped_catalog()
            .into_iter()
            .flat_map(|g| g.kinds)
            .collect();
        assert_eq!(all.len(), NodeKind::ALL.len());
        for kind in NodeKind::ALL {
            assert!(all.contains(&kind), "missing {kind:?} in catalog");
        }
        let filtered = filter_catalog("discord", Locale::English);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].kinds, vec![NodeKind::DiscordWebhook]);

        for loc in Locale::ALL {
            let int_key = display_label_key(NodeKind::Integration);
            let int_label = loc.text(&int_key);
            let int_hits: Vec<NodeKind> = filter_catalog(int_label, loc)
                .into_iter()
                .flat_map(|g| g.kinds)
                .collect();
            assert!(int_hits.contains(&NodeKind::Integration), "{loc:?}");

            let sc_key = display_label_key(NodeKind::SourceControl);
            let sc_label = loc.text(&sc_key);
            let sc_hits: Vec<NodeKind> = filter_catalog(sc_label, loc)
                .into_iter()
                .flat_map(|g| g.kinds)
                .collect();
            assert!(sc_hits.contains(&NodeKind::SourceControl), "{loc:?}");
        }
    }
}
