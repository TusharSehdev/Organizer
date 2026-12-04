pub mod commands;
pub mod config;
pub mod db;
pub mod llm;
pub mod router;
pub mod sanitizer;
pub mod tree_indexer;
pub mod watcher;

use commands::{
    check_ollama_health, confirm_move, get_config, get_current_session, get_folder_tree,
    get_watcher_status, hide_spotlight, open_settings, open_settings_window, pick_file_to_organize,
    pick_folder, refresh_tray_undo_label, refresh_watcher_status, resize_spotlight, save_config,
    show_spotlight_window, skip_file, start_session_for_files, submit_llm_answer, undo_last_move,
    AppState, TrayHandles,
};
use config::{default_config_path, default_db_path, load_config_from};
use db::MoveDb;
use llm::{warm_up_ollama, LlmRouter, OllamaProvider};
use router::{undo_last_move as run_undo, RecentlyMovedCache};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tree_indexer::TreeCache;
use watcher::WatcherManager;

fn toggle_spotlight(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        if win.is_visible().unwrap_or(false) {
            let _ = win.hide();
        } else {
            show_spotlight_window(app);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let config_path = default_config_path().expect("failed to resolve config dir");
    let config = load_config_from(&config_path).unwrap_or_default();
    let db_path = default_db_path().expect("failed to resolve data dir");
    let db = Arc::new(MoveDb::open(&db_path).expect("failed to open sqlite undo db"));

    let tree_cache = Arc::new(TreeCache::new());
    let recent_cache = Arc::new(RecentlyMovedCache::new());
    let llm_router = Arc::new(LlmRouter::new(Arc::new(OllamaProvider::new())));

    let shortcut_str = config.shortcut.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--background"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        toggle_spotlight(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // Apply native macOS vibrancy to the Spotlight popup; on Windows, rely on WebView2
            // per-pixel alpha transparency so 16px rounded corners have zero grey DWM rectangle.
            if let Some(main_win) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                {
                    use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                    let _ = apply_vibrancy(
                        &main_win,
                        NSVisualEffectMaterial::HudWindow,
                        None,
                        Some(16.0),
                    );
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = &main_win;
                }
            }

            // Hide settings window on close instead of terminating the background daemon.
            if let Some(settings_win) = app.get_webview_window("settings") {
                let win_clone = settings_win.clone();
                settings_win.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win_clone.hide();
                    }
                });
            }

            // Start the zero-read filesystem watcher daemon inside Tauri's Tokio runtime.
            let app_handle = app.handle().clone();
            let watcher = tauri::async_runtime::block_on(async {
                WatcherManager::start(&config, Arc::clone(&recent_cache), move |batch| {
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        start_session_for_files(&handle, batch).await;
                    });
                })
            });

            // Register global shortcut.
            if !shortcut_str.trim().is_empty() {
                let _ = app.global_shortcut().register(shortcut_str.as_str());
            }

            // Build monochrome system tray icon with 5 exact items.
            let pause_item = MenuItem::with_id(app, "pause", "Pause Watcher", true, None::<&str>)?;
            let open_label = format!("Open Organizer ({})", shortcut_str);
            let open_item = MenuItem::with_id(app, "open", open_label, true, None::<&str>)?;
            let undo_label = match db.latest_undoable_filename().ok().flatten() {
                Some(name) => format!("Undo Last Move ({})", name),
                None => "Undo Last Move".to_string(),
            };
            let has_undo = db.latest_undoable().ok().flatten().is_some();
            let undo_item = MenuItem::with_id(app, "undo", undo_label, has_undo, None::<&str>)?;
            let prefs_item = MenuItem::with_id(app, "prefs", "Preferences...", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

            let tray_menu = Menu::with_items(
                app,
                &[&pause_item, &open_item, &undo_item, &prefs_item, &quit_item],
            )?;

            let tray_icon_img = Image::from_bytes(include_bytes!("../icons/tray.png"))?;

            TrayIconBuilder::with_id("fold-tray")
                .icon_templated(tray_icon_img)
                .tooltip("Fold — Local File Organizer")
                .menu(&tray_menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_spotlight(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "pause" => {
                        let state = app.state::<AppState>();
                        state.watcher.toggle_paused();
                        refresh_watcher_status(app);
                    }
                    "open" => {
                        show_spotlight_window(app);
                    }
                    "undo" => {
                        let state = app.state::<AppState>();
                        let _ = run_undo(&state.db, &state.tree_cache, &state.recent_cache);
                        refresh_tray_undo_label(app);
                    }
                    "prefs" => {
                        open_settings_window(app);
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            let needs_first_run = config.needs_onboarding();
            let warmup_cfg = config.clone();

            app.manage(AppState {
                config: Mutex::new(config),
                config_path,
                db,
                tree_cache,
                recent_cache,
                llm_router,
                watcher,
                session: Mutex::new(None),
                tray: Mutex::new(Some(TrayHandles {
                    pause_item,
                    undo_item,
                })),
            });

            if warmup_cfg.ollama_enabled {
                tauri::async_runtime::spawn(async move {
                    warm_up_ollama(&warmup_cfg.ollama_url, &warmup_cfg.ollama_model).await;
                });
            }

            // On very first launch when unconfigured, surface the 2-step onboarding popup automatically.
            if needs_first_run {
                show_spotlight_window(app.handle());
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            pick_folder,
            pick_file_to_organize,
            submit_llm_answer,
            confirm_move,
            skip_file,
            undo_last_move,
            get_folder_tree,
            check_ollama_health,
            get_current_session,
            get_watcher_status,
            resize_spotlight,
            hide_spotlight,
            open_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Fold");
}
