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

use i18n::Locale;
use project::Registry;

#[derive(Debug, PartialEq, Eq)]
enum Cli {
    /// Open the project at this path, or in the current folder.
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
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = project::canonical(&requested.unwrap_or(current)).unwrap_or_else(|e| fail(&e));
    // An initialized folder opens straight into its project; a new one starts at setup.
    let workspace = if project::is_initialized(&root) {
        Some(project::open(&root).unwrap_or_else(|e| fail(&e)))
    } else {
        None
    };

    // The real backend runs Git and the native clients of the project at `root`.
    let backend: app::BackendFactory =
        Box::new(|root| Arc::new(run::backend::RealBackend::new(root)));
    let app = app::App::new(root, workspace, locale, registry, backend);
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(app.window_title())
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([800.0, 520.0]),
        ..Default::default()
    };
    if eframe::run_native(
        "SAIO",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .is_err()
    {
        eprintln!("{}", locale.text("cli.startup"));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
