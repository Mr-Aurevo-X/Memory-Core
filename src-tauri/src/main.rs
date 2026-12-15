#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod code;
mod commands;
mod mascot;
mod live;
mod nav;
mod tray;
mod web;

use std::sync::Arc;
use tauri::Manager;
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_global_shortcut::ShortcutState;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    let launch = cli::parse_launch(&args).expect("checked by cli::run");
    let mut builder = tauri::Builder::default();
    // One app per data folder: a second launch hands its arguments to the running app and exits.
    // An instance on its own data folder (`MEMCORE_DATA`, tests and development) stays separate.
    if std::env::var_os("MEMCORE_DATA").is_none_or(|v| v.is_empty()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            on_second_launch(app, &argv);
        }));
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(nav::guard())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        tray::on_shortcut(app);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![tray::COMPACT_ARG])))
        .setup(move |app| {
            mascot::set_ui_dir(app.path().resource_dir().ok().as_deref());
            let paths = live::Paths::from_env().with_resource_dir(app.path().resource_dir().ok().as_deref());
            let (core, needs_backfill) = live::Core::open(paths)?;
            let live = live::Live::new(core, Arc::new(commands::TauriEmit(app.handle().clone())));
            app.manage(live.clone());
            app.manage(web::WebState::default());
            app.manage(launch.clone());
            live::start_all(&live, needs_backfill);
            tray::setup(app.handle(), &launch)?;
            if launch.browser {
                if let Err(e) = web::serve_and_open(app.handle(), launch.port, !launch.no_open) {
                    // No browser page to show: fall back to the window rather than an invisible app.
                    live::log(&e);
                    tray::show_mode(app.handle(), tray::Mode::Full);
                }
            }
            Ok(())
        })
        .on_window_event(tray::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::get_graph,
            commands::get_health,
            commands::get_memory,
            commands::run_backfill,
            commands::hooks_status,
            commands::hooks_info,
            commands::hooks_install,
            commands::hooks_uninstall,
            commands::open_in_editor,
            commands::get_settings,
            commands::set_hidden_projects,
            commands::set_code_roots,
            commands::set_mascot,
            commands::get_mascot,
            commands::list_mascots,
            commands::switch_mode,
            commands::brain_online,
            commands::search,
            commands::get_tree,
            commands::get_code_scan,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Memory Core");
}

/// A second launch: `--browser` makes this app serve (if not yet) and open the browser page;
/// anything else shows the current window.
fn on_second_launch(app: &tauri::AppHandle, argv: &[String]) {
    let args = argv.get(1..).unwrap_or_default();
    match cli::parse_launch(args) {
        Ok(l) if l.browser => {
            if let Err(e) = web::serve_and_open(app, l.port, !l.no_open) {
                live::log(&e);
                tray::show_mode(app, tray::current_mode(app));
            }
        }
        _ => tray::show_mode(app, tray::current_mode(app)),
    }
}
