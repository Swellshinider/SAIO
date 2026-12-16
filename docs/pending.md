# Known gaps

Behaviour that is present in the app and does not work completely yet.

- **Session recovery profile.** Providers shows **Prepare recovery profile** and a
  **Use recovery profile** toggle for Claude Code and Codex. No client build is verified
  (`VERIFIED` in `src/run/recovery_profile.rs` is empty), so the toggle never turns on. The
  button only creates the private profile folder and shows a login command.
- **`TestReport.v1`.** The runner produces it as the test report, but `report::known()` in
  `src/run/report.rs` does not list it, so a node cannot ask an agent for it.
- **Agent token estimate.** The estimate adds the profile's instructions and its skills. It
  does not count the fixed runtime text of the agent prompt, so it is lower than the real
  prompt.
- **`agents.skills_overhead`.** The i18n key is defined in every catalog and no screen uses it.
- **Role names that differ only by case.** Opening the app store lowercases every role name. Two
  existing roles whose names differ only by case in non-ASCII letters (older uniqueness checks
  compared ASCII case only) both become the same lowercase name.
