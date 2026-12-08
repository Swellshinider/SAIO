mod app;
mod defaults;
mod error;
mod flow;
mod i18n;
mod model;
mod project;
mod providers;
mod run;
mod store;
mod theme;
mod ui;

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
}

/// `saio`, `saio <path>` or `saio --help`. Anything else is a usage error.
fn parse_args(args: &[String]) -> Option<Cli> {
    match args {
        [] => Some(Cli::Open(None)),
        [flag] if flag == "--help" || flag == "-h" => Some(Cli::Help),
        [flag] if flag.starts_with('-') => None,
        [path] => Some(Cli::Open(Some(PathBuf::from(path)))),
        _ => None,
    }
}

fn main() {
    let registry = Registry::load();
    let locale = registry
        .locale
        .as_deref()
        .map_or_else(Locale::from_environment, Locale::from_name);
    std::panic::set_hook(Box::new(move |_| {
        eprintln!("{}", locale.text("cli.internal"))
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();
    let requested = match parse_args(&args) {
        Some(Cli::Open(path)) => path,
        Some(Cli::Help) => {
            println!("{}", locale.text("cli.usage"));
            return;
        }
        None => {
            eprintln!("{}", locale.text("cli.usage"));
            std::process::exit(2);
        }
    };

    let fail = |error: &error::Error| -> ! {
        eprintln!("{}", ui::error_text(locale, error));
        std::process::exit(1);
    };
    let requested = requested.map(|path| project::canonical(&path).unwrap_or_else(|e| fail(&e)));

    // The real backend runs Git and the native clients of the project at `root`.
    let backend: app::BackendFactory =
        Arc::new(|root| Arc::new(run::backend::RealBackend::new(root)));

    let initial_theme = registry.theme;

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            theme::install(initial_theme, cx);
            app::bind_keys(cx);

            let mut options = TitleBar::window_options();
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.0), px(820.0)),
                cx,
            )));
            options.window_min_size = Some(size(px(800.0), px(520.0)));

            let opened = cx.open_window(options, move |window, cx| {
                let app_view = cx.new(|cx| {
                    app::SaioApp::launch(
                        requested,
                        locale,
                        registry,
                        backend,
                        // An empty path never opens, so providers stay unavailable.
                        project::app_db_path().unwrap_or_default(),
                        cx,
                    )
                });
                let title = app_view.read(cx).window_title();
                window.set_window_title(&title);
                let focus = app_view.read(cx).focus_handle();
                window.focus(&focus, cx);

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
                eprintln!("{}", locale.text("cli.startup"));
                std::process::exit(1);
            }
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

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
    }

    #[test]
    fn unknown_flags_and_extra_arguments_are_usage_errors() {
        assert_eq!(parse_args(&args(&["--nope"])), None);
        assert_eq!(parse_args(&args(&["a", "b"])), None);
    }
}
