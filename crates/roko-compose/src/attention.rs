//! Position-aware prompt placement.
//!
//! Models attend to the start and the end of their context more than to the
//! middle ("lost in the middle", Liu et al. 2023). [`dynamic_placement`]
//! moves the sections that matter most to the task toward those edges.
//! roko-cli's prompt assembly runs it over a plan task's sections before
//! composing them.

use std::collections::BTreeSet;

use crate::{Placement, PromptSection, SectionPriority};

/// Reassign non-critical sections toward higher-attention prompt edges.
///
/// Critical sections keep their existing placement. Remaining sections are
/// ranked by a cheap information-density proxy relative to the task query.
pub fn dynamic_placement(sections: &mut [PromptSection], query: &str) {
    let mut scored_indices = sections
        .iter()
        .enumerate()
        .filter(|(_, section)| section.priority != SectionPriority::Critical)
        .map(|(index, section)| (index, information_density(section, query)))
        .collect::<Vec<_>>();

    scored_indices.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });

    let total = scored_indices.len();
    for (rank, (index, _)) in scored_indices.into_iter().enumerate() {
        sections[index].placement = if rank < total.div_ceil(3) {
            Placement::Start
        } else if rank >= (2 * total) / 3 {
            Placement::End
        } else {
            Placement::Middle
        };
    }
}

fn information_density(section: &PromptSection, query: &str) -> f64 {
    let query_terms = tokenize(query);
    let section_terms = tokenize(&format!("{} {}", section.name, section.content));
    if section_terms.is_empty() {
        return 0.0;
    }

    let overlap = section_terms.intersection(&query_terms).count() as f64;
    let uniqueness = section_terms.len() as f64;
    let compactness = 1.0 / (section.content.len().max(1) as f64).sqrt();
    overlap * 0.7 + uniqueness.sqrt() * 0.2 + compactness * 10.0 * 0.1
}

fn tokenize(text: &str) -> BTreeSet<String> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_placement_preserves_critical_sections() {
        let mut sections = vec![
            PromptSection::new("critical", "must keep at start")
                .with_priority(SectionPriority::Critical)
                .with_placement(Placement::Start),
            PromptSection::new("dense", "query query query focused section"),
            PromptSection::new("sparse", "background context"),
        ];

        dynamic_placement(&mut sections, "query focused");

        assert_eq!(sections[0].placement, Placement::Start);
        assert_ne!(sections[1].placement, Placement::Middle);
    }
}
