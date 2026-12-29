# Writing documentation

SAIO's documentation describes what exists and how it works now. If something does not
exist, the text does not mention it. History lives in Git, and the reasoning for a change
lives in its pull request description.

## Rule

- Write in the present tense and describe the current state.
- Before stating that something exists or is handled (a file, folder, command, setting,
  error code, check or rule), confirm it in the workspace, for example with
  `rg -n "<name>"`.

## Scope

`AGENTS.md`, `README.md` and its translations, `CONTRIBUTING.md`, `docs/**`, `.github/**`,
code comments, commit messages and pull request descriptions.

A pull request description is the one place that explains what changed and why. Everything
else describes the result.

## Owning docs

Each topic has one owning doc.

| Topic | Owning doc |
| --- | --- |
| Installing SAIO | [installation.md](installation.md) |
| Using SAIO | [user-guide.md](user-guide.md) |
| Launch, setup, screens and settings UI | [agents/desktop-app.md](agents/desktop-app.md) |
| Conversation behaviour, run results in chat | [agents/conversations.md](agents/conversations.md) |
| `/config` and `/help` embedded reference and tools | `src/saio_help.rs`, `src/config_mcp/`, and [agents/conversations.md](agents/conversations.md) |
| Run engine | [agents/runner.md](agents/runner.md) |
| Dynamic nodes | [agents/dynamic-nodes.md](agents/dynamic-nodes.md) |
| Agent prompt, client arguments, permissions, custom tools, environment, logs, test commands | [agents/agent-execution.md](agents/agent-execution.md) |
| Security rules | [security.md](security.md) and [security/](security/) |
| Implementation internals | [architecture.md](architecture.md) |
| Versions, packaging and releases | [releasing.md](releasing.md) |
| Development commands and tests | [development.md](development.md) |
| Known gaps | [pending.md](pending.md) |
| Branches and commits | [CONTRIBUTING.md](../CONTRIBUTING.md) |

## Forbidden

1. **Change narrative**: "removed", "no longer", "used to", "previously", "now X" (meaning
   "X since a change"), "replaced", "migrated from", "as of version", "new" in the sense of
   recently created, "phase N delivered", "this slice".
   - Bad: *"The `folder_picker.rs` modal was removed; projects are now opened with the native
     dialog."*
   - Good: *"**Add project** opens the native folder dialog."*
2. **Warnings about things that do not exist**: "do not bring back X", "never reintroduce Y",
   when X or Y is not in the project. When the guard still protects against a plausible
   mistake, especially a security one, write it as a positive rule about the current state,
   without the history.
   - Bad: *"Never go back to passing the prompt as an argument like the first runner did."*
   - Good: *"The prompt goes on standard input, never as an argument."*
3. **Meta and process notes**: "align with the team", "check with X", "to be decided later",
   governance TODOs.
   - Bad: *"Signing certificates: discuss budget with the maintainer."*
   - Good: *"Release binaries are unsigned."* (and, if it is a real open question, an entry
     under the specification's open questions)
4. **Changelogs and decision history**: version histories, "decided on", "status:
   superseded", records of alternatives that were tried. Write a lasting decision into the
   doc that owns its area, in its current form. Keep a one-line "why" only when the reason is
   a constraint a future change must respect.
   - Bad: *"We switched from egui to GPUI in December because egui was too slow."*
   - Good: *"The UI is GPUI. The domain, store and runner code does not depend on the UI
     toolkit, so screens stay thin over `Store` and `Runner`."*

## Allowed

Current behavior that handles old data or formats, worded as current behavior and with as
few words as possible. Name the condition, not the time.

- Bad: *"Threads created before `base_branch` existed have none."*
- Good: *"A thread without `base_branch` refuses Merge with `base_branch_unknown`."*

Confirm with `rg` or in the source that the condition is still handled.

## Code comments

A comment documents a constraint the code does not show: why a check exists, what an
external client requires, which invariant a caller relies on. It does not narrate the
change that introduced the code and does not restate what the code says.

## Sweep

Run from the repository root:

```sh
rg -n -i "\bremoved\b|no longer|used to\b|previously|formerly|\breplaced\b|migrated from|as of (version|v[0-9])|\bphase [0-9]|\bdelivered\b|\blegacy\b|deprecated|superseded|earlier (version|design)|before .{0,30} existed|this slice|future work|\bcurrently\b|\btoday\b|for now|not yet|\bTODO\b|reintroduc|bring back|removemos|foi removid|foram removid|antes era|agora passa|n[aã]o [eé] mais|deixou de|o antigo|a antiga|substitu(iu|[ií]do)|migrad[oa] de|a partir da vers[aã]o|na vers[aã]o anterior|n[aã]o recrie|eliminamos|se elimin[oó]|fue eliminad|ya no\b|ahora pasa|dej[oó] de|el antiguo|la antigua|reemplaz[oó]|sustituy[oó]|migrad[oa] desde|a partir de la versi[oó]n|en la versi[oó]n anterior" AGENTS.md CONTRIBUTING.md README.md README.pt-BR.md README.es.md docs .github src -g "!docs/documentation.md" -g "!target/**" -g "!.git/**" -g "!.saio/**"
```

This file is excluded because it quotes the forbidden terms as examples. For every hit,
read the context and decide: **remove** it, **rewrite** it in the present tense, or **keep**
it (an allowed case, or a word with a current meaning such as "the folder is removed" or
"a session that no longer exists"). When in doubt between history and current behavior,
keep it and raise the doubt in the pull request.

The sweep cannot see "new" in the sense of recently created, or "now" in the sense of "since
a change". Read for both.

## Constraints when fixing

- Keep the meaning of every rule. Never delete a security rule: rewrite it in the present
  tense instead.
- Keep file, folder, tool, setting and error-code names exactly as they are.
- One topic has one [owning doc](#owning-docs). Other docs link to it with a sentence of context instead of
  repeating it.

## Final checklist

- [ ] No change narrative ("removed", "no longer", "used to", "now X", "new" as recent).
- [ ] No warning about something that does not exist without a positive rewrite.
- [ ] No meta or process note.
- [ ] No changelog or decision history; lasting decisions are in the owning doc.
- [ ] Behavior for old data or formats is kept, worded by condition, and checked in the
      source.
- [ ] File, tool and error-code names are intact, and every link and anchor resolves.
- [ ] `/config` (`src/config_mcp/`) and `/help` (`src/saio_help.rs`) reflect any changed screens,
      settings, shortcuts, commands, workflow steps, triggers, or configuration schemas.
- [ ] The sweep above has no unresolved hit.
