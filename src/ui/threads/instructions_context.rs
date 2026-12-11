use super::*;

pub(super) fn instruction_selected(
    overrides: &ThreadSkillOverrides,
    id: &str,
    inherited: bool,
) -> bool {
    !overrides.exclude.iter().any(|entry| entry == id)
        && (inherited || overrides.include.iter().any(|entry| entry == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn selection_is_independent_of_context_omissions_and_exclusions_win() {
        let mut overrides = ThreadSkillOverrides::default();
        assert!(instruction_selected(&overrides, "omitted-inherited", true));
        overrides.set_active("omitted-inherited", true, false);
        assert!(!instruction_selected(&overrides, "omitted-inherited", true));
        overrides.include.push("omitted-inherited".into());
        assert!(!instruction_selected(&overrides, "omitted-inherited", true));
        overrides.clear();
        overrides.set_active("assigned", false, true);
        assert!(instruction_selected(&overrides, "assigned", false));
    }
}
