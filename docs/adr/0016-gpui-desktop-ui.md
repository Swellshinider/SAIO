# 0016. GPUI and GPUI Component desktop UI

- Status: Accepted (supersedes the egui/eframe UI toolkit choice in [ADR-0008](0008-native-rust-desktop-app.md) and the in-app folder picker in [ADR-0014](0014-multi-project-harness.md))
- Date: 2026-12-04

## Context

[ADR-0008](0008-native-rust-desktop-app.md) chose `eframe`/`egui` so SAIO could ship quickly as a single native Rust desktop binary without a browser, WebView, or local server. As SAIO grew into a multi-project workstation with a Kanban board, interactive workflow graph editor, live agent transcript viewer, and the upcoming multi-project Threads harness ([ADR-0014](0014-multi-project-harness.md), [ADR-0015](0015-interactive-sessions.md)), immediate-mode `egui` became the primary visual and ergonomic bottleneck:

- Native window chrome, custom title bars, crisp subpixel typography, layered surface elevation, responsive flexbox layouts, and smooth scrolling required heavy custom painting.
- Dense developer workflows (command palette, slide-in detail drawers, virtualized history lists, resizable panes, native OS folder picker) lacked first-class desktop components.
- The codebase already kept a strict architectural seam: ~25k lines of domain, SQLite store, workflow validation, security policy, and runner engine code (`src/model.rs`, `src/store.rs`, `src/flow.rs`, `src/run/*`) are completely independent of the UI toolkit.

## Decision

Replace `eframe`/`egui` with **GPUI** and **GPUI Component** via Longbridge's unified `gpui-kit` crate (Apache-2.0, default features with zero WebView):

1. **Pure native GPU UI, zero WebView.** Keep the single-binary, single-process, zero-network-listener guarantees of ADR-0008 and ADR-0014. All rendering stays native GPU-accelerated Rust via GPUI (DirectX 11/12 on Windows, Metal on macOS, Vulkan on Linux).
2. **Unified visual design system (`src/theme.rs`).** Adopt a modern developer-tool aesthetic (Zed/Linear-inspired): custom integrated `TitleBar`, Lucide SVG icons (`gpui-kit-assets`, replacing the bundled Phosphor font), layered neutral surfaces in custom SAIO Dark and SAIO Light themes with an indigo-cobalt accent, and a persisted `ThemePreference` (`System`, `Light`, `Dark`) in `Registry`.
3. **Ergonomic shell and screen redesign (`src/app.rs`, `src/ui/*`).**
   - Integrated `TitleBar` with sidebar toggle, context breadcrumb, clickable global Command Palette trigger (`Ctrl+K` / `Cmd+K`), live Fleet Status badge across open projects, theme switcher, and language switcher.
   - Multi-project resizable sidebar and collapsed icon rail, structured with a `Workspace` section so future ADR-0014/0015 Threads slot in without rewriting the shell.
   - Native OS folder dialog (`cx.prompt_for_paths`) for **Add project**, removing the legacy in-app `folder_picker.rs` tree modal.
   - Slide-in detail/edit drawer on the Kanban Tasks screen, GPU `PathBuilder` Bézier canvas on Workflows, and mission-control Runs view with `uniform_list` history virtualization and budget progress bars.
4. **Background runner bridge.** Keep `Runner::start` and worker threads completely off the UI thread. A zero-dependency `WakeSignal` wakes GPUI's foreground loop immediately when `Runner::on_notice` fires or a background shutdown thread finishes, with zero polling when idle.
5. **Security and localization invariants preserved.** Untrusted agent text (questions, plan items, reports, logs, transcripts) continues to render strictly as sanitized plain text—never Markdown, HTML, or clickable links. Headless GPUI tests (`#[gpui_kit::test]` with `TestAppContext`) verify screens across all locales and both themes without real providers.

## Consequences

- **Easier:** Delivering a crisp, responsive, keyboard-first desktop UI with native typography, SVG icons, native OS dialogs, GPU vector graphics for the workflow canvas, and rich components (`Resizable`, `TabBar`, `Progress`, `Input`, `Textarea`, `NumberInput`, `PopupMenu`, `Notification`) ready for the upcoming Threads harness.
- **Harder:** Minimum supported Rust toolchain bumps (`rust-version = "1.100"` in `Cargo.toml`), initial clean builds compile GPUI and its graphics stack, and Linux builds require Vulkan, fontconfig/freetype, X11/Wayland, and xkbcommon development headers.
- **What we owe:** Keep all UI screens thin over `Store` and `Runner`, never introduce WebView or embedded browser features into `gpui-kit`, and maintain headless GPUI test coverage alongside pure unit tests.
