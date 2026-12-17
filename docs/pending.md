# Known gaps

Behaviour that is present in the app and does not work completely yet.

- **Session recovery profile.** Providers shows **Prepare recovery profile** and a
  **Use recovery profile** toggle for Claude Code and Codex. No client build is verified
  (`VERIFIED` in `src/run/recovery_profile.rs` is empty), so the toggle never turns on. The
  button only creates the private profile folder and shows a login command.
