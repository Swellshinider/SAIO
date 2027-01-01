#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config_mcp;
mod defaults;
mod error;
mod flow;
mod i18n;
mod instructions;
mod memory;
mod model;
mod project;
mod providers;
mod run;
mod saio_help;
mod secrets;
mod skills;
mod store;
mod subagents;
mod theme;
mod ui;
mod update;

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::{Root, TitleBar};
use gpui_kit::*;

use i18n::Locale;
use project::Registry;

#[derive(Debug, PartialEq, Eq)]
enum Cli {
    /// Open this project, or restore the last window's projects.
    Open(Option<PathBuf>),
    Help,
    Version,
    /// Serve the memory tools of this project over standard input and output. Clients start
    /// it from their MCP configuration, so it is not in the usage text.
    MemoryMcp(PathBuf),
    /// Serve the SAIO configuration tools over standard input and output. Clients start it
    /// from their MCP configuration during `/config` sessions, so it is not in the usage text.
    ConfigMcp {
        config_dir: PathBuf,
        project_root: PathBuf,
    },
    /// Serve the subagent tools of one live parent thread over standard input and output.
    SubagentMcp {
        project_root: PathBuf,
        thread_id: String,
        token: String,
    },
}

/// `saio`, `saio <path>`, `saio --version`, `saio --help`, `saio --memory-mcp <path>`,
/// `saio --config-mcp <config_dir> <project_root>`, or
/// `saio --subagent-mcp <project_root> <thread_id> <token>`. Anything else is a usage error.
fn parse_args(args: &[String]) -> Option<Cli> {
    match args {
        [] => Some(Cli::Open(None)),
        [flag, path] if flag == "--memory-mcp" => Some(Cli::MemoryMcp(PathBuf::from(path))),
        [flag, config_dir, project_root] if flag == "--config-mcp" => Some(Cli::ConfigMcp {
            config_dir: PathBuf::from(config_dir),
            project_root: PathBuf::from(project_root),
        }),
        [flag, project_root, thread_id, token] if flag == "--subagent-mcp" => {
            Some(Cli::SubagentMcp {
                project_root: PathBuf::from(project_root),
                thread_id: thread_id.clone(),
                token: token.clone(),
            })
        }
        [flag] if flag == "--help" || flag == "-h" => Some(Cli::Help),
        [flag] if flag == "--version" || flag == "-V" => Some(Cli::Version),
        [flag] if flag.starts_with('-') => None,
        [path] => Some(Cli::Open(Some(PathBuf::from(path)))),
        _ => None,
    }
}

/// In Windows release builds (`windows_subsystem = "windows"`), attach to the parent terminal
/// only when stdout/stderr are not already redirected to a pipe or file, so `saio --version` and
/// `--help` work cleanly both interactively and when captured by scripts or CI.
fn attach_parent_console() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        use windows::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        };
        let has_redirected_io = unsafe {
            GetStdHandle(STD_OUTPUT_HANDLE)
                .map(|h| !h.is_invalid())
                .unwrap_or(false)
                || GetStdHandle(STD_ERROR_HANDLE)
                    .map(|h| !h.is_invalid())
                    .unwrap_or(false)
        };
        if !has_redirected_io {
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A client's tool server: no window, no registry, no project lock and no update cleanup.
    match parse_args(&args) {
        Some(Cli::MemoryMcp(root)) => std::process::exit(memory::mcp::run(&root)),
        Some(Cli::ConfigMcp {
            config_dir,
            project_root,
        }) => std::process::exit(config_mcp::mcp::run(&config_dir, &project_root)),
        Some(Cli::SubagentMcp {
            project_root,
            thread_id,
            token,
        }) => std::process::exit(subagents::mcp::run(&project_root, &thread_id, &token)),
        _ => {}
    }
    update::cleanup_old_binary();

    let registry = Registry::load();
    let locale = registry
        .locale
        .as_deref()
        .map_or_else(Locale::from_environment, Locale::from_name);
    std::panic::set_hook(Box::new(move |_| {
        attach_parent_console();
        let _ = writeln!(io::stderr(), "{}", locale.text("cli.internal"));
    }));

    let requested = match parse_args(&args) {
        Some(Cli::Open(path)) => path,
        Some(Cli::MemoryMcp(_)) | Some(Cli::ConfigMcp { .. }) | Some(Cli::SubagentMcp { .. }) => {
            return;
        }
        Some(Cli::Help) => {
            attach_parent_console();
            let _ = writeln!(io::stdout(), "{}", locale.text("cli.usage"));
            return;
        }
        Some(Cli::Version) => {
            attach_parent_console();
            let _ = writeln!(io::stdout(), "SAIO {}", update::current_version_label());
            return;
        }
        None => {
            attach_parent_console();
            let _ = writeln!(io::stderr(), "{}", locale.text("cli.usage"));
            std::process::exit(2);
        }
    };

    let fail = |error: &error::Error| -> ! {
        attach_parent_console();
        let _ = writeln!(io::stderr(), "{}", ui::error_text(locale, error));
        std::process::exit(1);
    };
    let requested = requested.map(|path| project::canonical(&path).unwrap_or_else(|e| fail(&e)));

    // The real backend runs Git and the native clients of the project at `root`.
    let backend: app::BackendFactory =
        Arc::new(|root| Arc::new(run::backend::RealBackend::new(root)));
    let updater: Arc<dyn update::UpdateBackend> = Arc::new(update::RealUpdateBackend::new());

    let initial_theme = registry.theme;

    gpui_kit::application()
        .with_assets(theme::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            theme::install(initial_theme, cx);
            app::bind_keys(cx);

            let mut options = TitleBar::window_options();
            let min_size = size(px(800.0), px(520.0));
            let displays = cx.displays();
            let bounds = if let Some((bounds, display)) = restored_window(
                &registry,
                min_size,
                displays.iter().map(|d| (d.id(), d.bounds())),
            ) {
                options.display_id = Some(display);
                bounds
            } else {
                WindowBounds::centered(None, size(px(1280.0), px(820.0)), cx)
            };
            options.window_bounds = Some(bounds);
            options.window_min_size = Some(min_size);

            let opened = cx.open_window(options, move |window, cx| {
                let app_view = cx.new(|cx| {
                    app::SaioApp::launch(
                        requested,
                        locale,
                        registry,
                        backend,
                        updater,
                        // An empty path never opens, so providers stay unavailable.
                        project::app_db_path().unwrap_or_default(),
                        cx,
                    )
                });
                let title = app_view.read(cx).window_title();
                window.set_window_title(&title);
                let focus = app_view.read(cx).focus_handle();
                window.focus(&focus, cx);
                app_view.update(cx, |app, cx| app.remember_window_placement(window, cx));

                let close_view = app_view.clone();
                window.on_window_should_close(cx, move |window, cx| {
                    close_view.update(cx, |app, cx| app.handle_window_close_request(window, cx))
                });

                let appear_view = app_view.clone();
                let appearance_sub = window.observe_window_appearance(move |window, cx| {
                    appear_view.update(cx, |app, cx| {
                        app.on_system_appearance_changed(window, cx);
                    });
                });
                app_view.update(cx, |app, _| {
                    app.hold_subscription(appearance_sub);
                });

                cx.new(|cx| Root::new(app_view, window, cx))
            });

            if opened.is_err() {
                attach_parent_console();
                let _ = writeln!(io::stderr(), "{}", locale.text("cli.startup"));
                std::process::exit(1);
            }
            cx.activate(true);
        });
}

fn restored_window(
    registry: &project::Registry,
    min_size: Size<Pixels>,
    displays: impl IntoIterator<Item = (DisplayId, Bounds<Pixels>)>,
) -> Option<(WindowBounds, DisplayId)> {
    let saved = registry
        .window_bounds
        .filter(|_| registry.remember_window)?;
    let mut bounds = saved.bounds;
    bounds.size = size(
        bounds.size.width.max(min_size.width),
        bounds.size.height.max(min_size.height),
    );
    let center = bounds.center();
    // The display holding the center, else the one the saved window overlaps the most.
    let (display, display_bounds) = displays
        .into_iter()
        .filter(|(_, display)| saved.bounds.intersects(display))
        .max_by_key(|(_, display)| {
            let overlap = saved.bounds.intersect(display).size;
            let area = f32::from(overlap.width) * f32::from(overlap.height);
            (display.contains(&center), area as i64)
        })?;
    // A window far larger than its display is shrunk to it, never below the minimum.
    if bounds.size.width > display_bounds.size.width * 2.0 {
        bounds.size.width = display_bounds.size.width.max(min_size.width);
    }
    if bounds.size.height > display_bounds.size.height * 2.0 {
        bounds.size.height = display_bounds.size.height.max(min_size.height);
    }
    // GPUI replaces a placement whose center is off-screen, so move it onto the display.
    if !display_bounds.contains(&bounds.center()) {
        let fit = |at: Pixels, len: Pixels, start: Pixels, room: Pixels| {
            at.min(start + room - len).max(start)
        };
        bounds.origin = point(
            fit(
                bounds.origin.x,
                bounds.size.width,
                display_bounds.origin.x,
                display_bounds.size.width,
            ),
            fit(
                bounds.origin.y,
                bounds.size.height,
                display_bounds.origin.y,
                display_bounds.size.height,
            ),
        );
    }
    let window_bounds = if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    Some((window_bounds, display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn restores_window_bounds_only_on_a_connected_display_when_enabled() {
        let min_size = size(px(800.0), px(520.0));
        let saved = Bounds::new(point(px(-900.0), px(20.0)), size(px(700.0), px(400.0)));
        let mut registry = project::Registry::default();
        registry.window_bounds = Some(WindowBounds::Maximized(saved).into());
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let secondary = Bounds::new(point(px(-1920.0), px(0.0)), primary.size);
        let primary_id = DisplayId::new(1);
        let secondary_id = DisplayId::new(2);
        let displays = [(primary_id, primary), (secondary_id, secondary)];

        assert_eq!(
            restored_window(&registry, min_size, displays),
            Some((
                WindowBounds::Maximized(Bounds::new(saved.origin, min_size)),
                secondary_id,
            )),
        );
        assert_eq!(restored_window(&registry, min_size, [displays[0]]), None);

        registry.window_bounds = Some(WindowBounds::Windowed(saved).into());
        assert_eq!(
            restored_window(&registry, min_size, displays),
            Some((
                WindowBounds::Windowed(Bounds::new(saved.origin, min_size)),
                secondary_id,
            )),
        );
        registry.remember_window = false;
        assert_eq!(restored_window(&registry, min_size, displays), None);
    }

    #[test]
    fn restores_a_window_whose_center_is_off_screen_onto_the_display_it_overlaps() {
        let min_size = size(px(800.0), px(520.0));
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let primary_id = DisplayId::new(1);
        let secondary = Bounds::new(point(px(2400.0), px(0.0)), primary.size);
        let secondary_id = DisplayId::new(2);
        let displays = [(primary_id, primary), (secondary_id, secondary)];
        // The center (2200, 1260) is on no display, and the primary overlaps more.
        let saved = Bounds::new(point(px(1800.0), px(1000.0)), size(px(700.0), px(400.0)));
        let mut registry = project::Registry::default();

        registry.window_bounds = Some(WindowBounds::Windowed(saved).into());
        assert_eq!(
            restored_window(&registry, min_size, displays),
            Some((
                // The larger overlap wins, and the window keeps its size.
                WindowBounds::Windowed(Bounds::new(point(px(1120.0), px(560.0)), min_size)),
                primary_id,
            )),
        );
        registry.window_bounds = Some(WindowBounds::Maximized(saved).into());
        assert_eq!(
            restored_window(&registry, min_size, displays),
            Some((
                WindowBounds::Maximized(Bounds::new(point(px(1120.0), px(560.0)), min_size)),
                primary_id,
            )),
        );
        // A placement that is fully off-screen still falls back to the default window.
        let away = Bounds::new(point(px(9000.0), px(9000.0)), saved.size);
        registry.window_bounds = Some(WindowBounds::Windowed(away).into());
        assert_eq!(restored_window(&registry, min_size, displays), None);
    }

    #[test]
    fn shrinks_a_window_far_larger_than_its_display_and_keeps_its_center_visible() {
        let min_size = size(px(800.0), px(520.0));
        let display = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let id = DisplayId::new(1);
        let mut registry = project::Registry::default();

        // Oversized on both axes; the center (3000, 2000) is off the display.
        let huge = Bounds::new(point(px(-500.0), px(-400.0)), size(px(7000.0), px(4800.0)));
        registry.window_bounds = Some(WindowBounds::Windowed(huge).into());
        let (restored, display_id) = restored_window(&registry, min_size, [(id, display)]).unwrap();
        let WindowBounds::Windowed(fit) = restored else {
            panic!("a windowed placement stays windowed");
        };
        assert_eq!(display_id, id);
        assert_eq!(fit.size, display.size);
        assert!(display.contains(&fit.center()));

        // Only the oversized axis shrinks; up to twice the display is kept.
        let wide = Bounds::new(point(px(0.0), px(100.0)), size(px(3900.0), px(600.0)));
        registry.window_bounds = Some(WindowBounds::Windowed(wide).into());
        let (restored, _) = restored_window(&registry, min_size, [(id, display)]).unwrap();
        assert_eq!(restored.get_bounds().size, size(px(1920.0), px(600.0)));
        let kept = Bounds::new(point(px(0.0), px(100.0)), size(px(3840.0), px(600.0)));
        registry.window_bounds = Some(WindowBounds::Windowed(kept).into());
        let (restored, _) = restored_window(&registry, min_size, [(id, display)]).unwrap();
        assert_eq!(restored.get_bounds().size, kept.size);
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments_select_the_project() {
        assert_eq!(parse_args(&args(&[])), Some(Cli::Open(None)));
        assert_eq!(
            parse_args(&args(&["../demo"])),
            Some(Cli::Open(Some(PathBuf::from("../demo"))))
        );
        assert_eq!(parse_args(&args(&["--help"])), Some(Cli::Help));
        assert_eq!(parse_args(&args(&["-h"])), Some(Cli::Help));
        assert_eq!(parse_args(&args(&["--version"])), Some(Cli::Version));
        assert_eq!(parse_args(&args(&["-V"])), Some(Cli::Version));
        assert_eq!(
            parse_args(&args(&["--memory-mcp", "../demo"])),
            Some(Cli::MemoryMcp(PathBuf::from("../demo")))
        );
        assert_eq!(
            parse_args(&args(&["--config-mcp", "../cfg", "../demo"])),
            Some(Cli::ConfigMcp {
                config_dir: PathBuf::from("../cfg"),
                project_root: PathBuf::from("../demo"),
            })
        );
    }

    #[test]
    fn unknown_flags_and_extra_arguments_are_usage_errors() {
        assert_eq!(parse_args(&args(&["--nope"])), None);
        assert_eq!(parse_args(&args(&["a", "b"])), None);
        assert_eq!(parse_args(&args(&["--memory-mcp"])), None);
        assert_eq!(parse_args(&args(&["--memory-mcp", "a", "b"])), None);
        assert_eq!(parse_args(&args(&["--config-mcp"])), None);
        assert_eq!(parse_args(&args(&["--config-mcp", "a"])), None);
        assert_eq!(parse_args(&args(&["--config-mcp", "a", "b", "c"])), None);
    }

    /// A UI file that builds lengths with the pixels of `gpui_kit` would ignore the zoom.
    #[test]
    fn ui_files_use_the_zoomable_px() {
        fn walk(dir: &std::path::Path, missing: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, missing);
                    continue;
                }
                let test_file = path.components().any(|c| c.as_os_str() == "tests")
                    || path.file_stem().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        name.ends_with("tests") || name == "testkit"
                    });
                if test_file || path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let bare_px = source.match_indices("px(").any(|(at, _)| {
                    !source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == ':')
                });
                if bare_px && !source.contains("use crate::theme::px;") {
                    missing.push(path.display().to_string());
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = Vec::new();
        walk(&src.join("app"), &mut missing);
        walk(&src.join("ui"), &mut missing);
        assert!(missing.is_empty(), "import crate::theme::px: {missing:#?}");
    }

    /// Source files stay small enough to maintain; split a file into `foo/` children before it
    /// passes this limit (see docs/development.md).
    const MAX_SOURCE_LINES: usize = 1500;

    #[test]
    fn source_files_stay_under_the_line_limit() {
        fn walk(dir: &std::path::Path, over: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, over);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
                    if lines > MAX_SOURCE_LINES {
                        over.push(format!("{} ({lines} lines)", path.display()));
                    }
                }
            }
        }
        let mut over = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut over,
        );
        assert!(over.is_empty(), "over {MAX_SOURCE_LINES} lines: {over:#?}");
    }
}
