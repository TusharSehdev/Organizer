use crate::config::{save_config_to, validate_config, FoldConfig, PopupPosition};
use crate::db::MoveDb;
use crate::llm::{
    check_ollama_health as probe_ollama, suggest_local_folders, warm_up_ollama, LlmDecision,
    LlmRouter, OllamaHealth,
};
use crate::router::{execute_move, undo_last_move as run_undo, RecentlyMovedCache, UndoOutcome};
use crate::tree_indexer::TreeCache;
use crate::watcher::{extract_file_metadata, FileMetadata, WatcherManager, WatcherStatusPayload};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::menu::MenuItem;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, Position, Size, LogicalSize, State, Wry};
use tauri_plugin_autostart::ManagerExt as AutostartExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::GlobalShortcutExt;

pub const EVENT_FILES_READY: &str = "fold://files-ready";
pub const EVENT_WATCHER_STATUS: &str = "fold://watcher-status";
const POPUP_WIDTH: f64 = 390.0;
const POPUP_MIN_HEIGHT: f64 = 132.0;
const POPUP_MAX_HEIGHT: f64 = 320.0;

#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub session_id: String,
    pub files: Vec<FileMetadata>,
    pub current_index: usize,
    pub qa_history: Vec<(String, String)>,
    pub last_question: Option<String>,
    pub decision: LlmDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPayload {
    pub session_id: String,
    pub files: Vec<FileMetadata>,
    pub current_index: usize,
    pub decision: LlmDecision,
    pub folders: Vec<String>,
    pub ollama_enabled: bool,
    pub archive_root: String,
    pub needs_onboarding: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveBatchResult {
    pub moved_count: usize,
    pub completed: bool,
    pub last_destination: Option<String>,
    pub next_session: Option<SessionPayload>,
}

pub struct TrayHandles {
    pub pause_item: MenuItem<Wry>,
    pub undo_item: MenuItem<Wry>,
}

pub struct AppState {
    pub config: Mutex<FoldConfig>,
    pub config_path: PathBuf,
    pub db: Arc<MoveDb>,
    pub tree_cache: Arc<TreeCache>,
    pub recent_cache: Arc<RecentlyMovedCache>,
    pub llm_router: Arc<LlmRouter>,
    pub watcher: Arc<WatcherManager>,
    pub session: Mutex<Option<ActiveSession>>,
    pub tray: Mutex<Option<TrayHandles>>,
}

impl AppState {
    pub fn snapshot_config(&self) -> FoldConfig {
        self.config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    pub fn build_session_payload(&self, sess: &ActiveSession) -> SessionPayload {
        let cfg = self.snapshot_config();
        let snap = self.tree_cache.get_or_refresh(Path::new(&cfg.archive_root));
        SessionPayload {
            session_id: sess.session_id.clone(),
            files: sess.files.clone(),
            current_index: sess.current_index,
            decision: sess.decision.clone(),
            folders: snap.flat_folders,
            ollama_enabled: cfg.ollama_enabled,
            archive_root: cfg.archive_root.clone(),
            needs_onboarding: cfg.needs_onboarding(),
        }
    }
}

/// Evaluates the active file at `index` using Ollama (if enabled) or immediate offline fallback.
pub async fn evaluate_file_for_session(
    cfg: &FoldConfig,
    tree_cache: &TreeCache,
    llm_router: &LlmRouter,
    file: &FileMetadata,
    qa_history: &[(String, String)],
    batch_count: usize,
) -> LlmDecision {
    let snap = tree_cache.get_or_refresh(Path::new(&cfg.archive_root));
    if !cfg.ollama_enabled {
        return LlmDecision::OfflineFallback {
            reason: "Ollama disabled in Preferences".to_string(),
            suggestions: suggest_local_folders(file, &snap.flat_folders),
        };
    }

    llm_router
        .evaluate(
            &cfg.ollama_url,
            &cfg.ollama_model,
            file,
            &snap.prompt_tree,
            &snap.flat_folders,
            qa_history,
            batch_count,
        )
        .await
}

/// Starts or replaces the active Spotlight session for newly stabilized files and shows the popup immediately.
pub async fn start_session_for_files(app: &AppHandle, files: Vec<FileMetadata>) {
    if files.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    let cfg = state.snapshot_config();

    let session_id = uuid::Uuid::new_v4().to_string();
    let lead_file = files[0].clone();
    let batch_count = files.len();

    let initial_decision = if cfg.needs_onboarding() {
        LlmDecision::OfflineFallback {
            reason: "Initial setup required".to_string(),
            suggestions: Vec::new(),
        }
    } else if cfg.ollama_enabled {
        LlmDecision::Thinking
    } else {
        let snap = state.tree_cache.get_or_refresh(Path::new(&cfg.archive_root));
        LlmDecision::OfflineFallback {
            reason: "Ollama disabled in Preferences".to_string(),
            suggestions: suggest_local_folders(&lead_file, &snap.flat_folders),
        }
    };

    let active = ActiveSession {
        session_id: session_id.clone(),
        files,
        current_index: 0,
        qa_history: Vec::new(),
        last_question: None,
        decision: initial_decision.clone(),
    };

    let initial_payload = state.build_session_payload(&active);
    if let Ok(mut guard) = state.session.lock() {
        *guard = Some(active);
    }

    let _ = app.emit(EVENT_FILES_READY, &initial_payload);
    show_spotlight_window(app);

    if !matches!(initial_decision, LlmDecision::Thinking) {
        return;
    }

    let decision = evaluate_file_for_session(
        &cfg,
        &state.tree_cache,
        &state.llm_router,
        &lead_file,
        &[],
        batch_count,
    )
    .await;

    let updated_payload = {
        let Ok(mut guard) = state.session.lock() else {
            return;
        };
        let Some(sess) = guard
            .as_mut()
            .filter(|s| s.session_id == session_id && s.current_index == 0)
        else {
            return;
        };
        sess.last_question = match &decision {
            LlmDecision::Ask { question, .. } => Some(question.clone()),
            _ => None,
        };
        sess.decision = decision;
        state.build_session_payload(sess)
    };

    let _ = app.emit(EVENT_FILES_READY, &updated_payload);
}

/// Updates the Tray "Undo Last Move" menu label to show the latest moved filename.
pub fn refresh_tray_undo_label(app: &AppHandle) {
    let state = app.state::<AppState>();
    let filename = state.db.latest_undoable_filename().ok().flatten();
    let has_undo = state.db.latest_undoable().ok().flatten().is_some();
    if let Ok(guard) = state.tray.lock() {
        if let Some(handles) = guard.as_ref() {
            let label = match filename {
                Some(name) => format!("Undo Last Move ({})", name),
                None => "Undo Last Move".to_string(),
            };
            let _ = handles.undo_item.set_text(label);
            let _ = handles.undo_item.set_enabled(has_undo);
        }
    };
}

/// Updates the Tray "Pause Watcher" check/label and notifies the frontend.
pub fn refresh_watcher_status(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paused = state.watcher.is_paused();
    let watched_count = state.watcher.watched_count();
    if let Ok(guard) = state.tray.lock() {
        if let Some(handles) = guard.as_ref() {
            let label = if paused {
                "Resume Watcher"
            } else {
                "Pause Watcher"
            };
            let _ = handles.pause_item.set_text(label);
        }
    }
    let _ = app.emit(
        EVENT_WATCHER_STATUS,
        WatcherStatusPayload {
            paused,
            watched_count,
        },
    );
}

/// Anchors the compact popup in the chosen screen corner (`BottomRight` or `TopRight`)
/// inside the monitor work area so it stays flush without overlapping the taskbar/dock.
fn position_spotlight_window(
    win: &tauri::WebviewWindow,
    app: &AppHandle,
    logical_height: f64,
    popup_position: PopupPosition,
) {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten());

    if let Some(mon) = monitor {
        let scale = mon.scale_factor();
        let work = mon.work_area();
        let margin = (14.0 * scale).round() as i32;
        let popup_w = (POPUP_WIDTH * scale).round() as i32;
        let popup_h = (logical_height * scale).round() as i32;

        let x = work.position.x + (work.size.width as i32 - popup_w - margin);
        let y = match popup_position {
            PopupPosition::BottomRight => {
                work.position.y + (work.size.height as i32 - popup_h - margin)
            }
            PopupPosition::TopRight => work.position.y + margin,
        };
        let _ = win.set_position(Position::Physical(PhysicalPosition { x, y }));
    }
}

/// Positions the compact corner popup and focuses it.
pub fn show_spotlight_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let state = app.state::<AppState>();
    let cfg = state.snapshot_config();
    let current_h = win
        .outer_size()
        .ok()
        .zip(win.scale_factor().ok())
        .map(|(sz, s)| (sz.height as f64) / s)
        .unwrap_or(220.0)
        .clamp(POPUP_MIN_HEIGHT, POPUP_MAX_HEIGHT);

    position_spotlight_window(&win, app, current_h, cfg.popup_position);
    let _ = win.show();
    let _ = win.set_focus();
}

pub fn hide_spotlight_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
}

pub fn open_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.center();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> Result<FoldConfig, String> {
    Ok(state.snapshot_config())
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: FoldConfig,
) -> Result<FoldConfig, String> {
    validate_config(&config).map_err(|e| e.to_string())?;
    let prev = state.snapshot_config();

    save_config_to(&state.config_path, &config).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = state.config.lock() {
        *guard = config.clone();
    }

    if prev.archive_root != config.archive_root {
        state.tree_cache.invalidate();
    }

    state.watcher.reconfigure(&config);

    if prev.autostart != config.autostart {
        let autolaunch = app.autolaunch();
        let res = if config.autostart {
            autolaunch.enable()
        } else {
            autolaunch.disable()
        };
        if let Err(err) = res {
            return Err(format!("Saved config, but autostart toggle failed: {}", err));
        }
    }

    if prev.shortcut != config.shortcut {
        let gs = app.global_shortcut();
        let _ = gs.unregister(prev.shortcut.as_str());
        if !config.shortcut.trim().is_empty() {
            if let Err(err) = gs.register(config.shortcut.as_str()) {
                return Err(format!("Saved config, but shortcut registration failed: {}", err));
            }
        }
    }

    if config.ollama_enabled
        && (prev.ollama_url != config.ollama_url
            || prev.ollama_model != config.ollama_model
            || !prev.ollama_enabled)
    {
        let warm_url = config.ollama_url.clone();
        let warm_model = config.ollama_model.clone();
        tauri::async_runtime::spawn(async move {
            warm_up_ollama(&warm_url, &warm_model).await;
        });
    }

    refresh_watcher_status(&app);
    Ok(config)
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |picked| {
        let path_str = picked.map(|fp| fp.to_string());
        let _ = tx.send(path_str);
    });
    rx.await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pick_file_to_organize(app: AppHandle) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_file(move |picked| {
        let path_str = picked.map(|fp| fp.to_string());
        let _ = tx.send(path_str);
    });
    let maybe_path = rx.await.map_err(|e| e.to_string())?;
    if let Some(raw) = maybe_path {
        if let Some(meta) = extract_file_metadata(Path::new(&raw)) {
            start_session_for_files(&app, vec![meta]).await;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn submit_llm_answer(
    state: State<'_, AppState>,
    session_id: String,
    answer_text: String,
) -> Result<SessionPayload, String> {
    let (cfg, file, mut qa_history, batch_count) = {
        let guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
        let sess = guard
            .as_ref()
            .filter(|s| s.session_id == session_id)
            .ok_or_else(|| "Session expired".to_string())?;
        let file = sess
            .files
            .get(sess.current_index)
            .cloned()
            .ok_or_else(|| "No active file in session".to_string())?;
        let q = sess
            .last_question
            .clone()
            .unwrap_or_else(|| "Question".to_string());
        let mut history = sess.qa_history.clone();
        history.push((q, answer_text.trim().to_string()));
        (state.snapshot_config(), file, history, sess.files.len())
    };

    let decision = evaluate_file_for_session(
        &cfg,
        &state.tree_cache,
        &state.llm_router,
        &file,
        &qa_history,
        batch_count,
    )
    .await;

    let payload = {
        let mut guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
        let sess = guard
            .as_mut()
            .filter(|s| s.session_id == session_id)
            .ok_or_else(|| "Session expired".to_string())?;
        sess.qa_history = std::mem::take(&mut qa_history);
        sess.last_question = match &decision {
            LlmDecision::Ask { question, .. } => Some(question.clone()),
            _ => None,
        };
        sess.decision = decision;
        state.build_session_payload(sess)
    };

    Ok(payload)
}

#[tauri::command]
pub async fn confirm_move(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    destination_dir: String,
    new_filename: String,
    apply_to_batch: bool,
) -> Result<MoveBatchResult, String> {
    let cfg = state.snapshot_config();
    if cfg.archive_root.trim().is_empty() {
        return Err("Archive Root is not configured".to_string());
    }
    let archive_root = PathBuf::from(cfg.archive_root.trim());

    let (targets, remaining_after_single) = {
        let guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
        let sess = guard
            .as_ref()
            .filter(|s| s.session_id == session_id)
            .ok_or_else(|| "Session expired".to_string())?;
        if sess.current_index >= sess.files.len() {
            return Err("No remaining files in session".to_string());
        }
        if apply_to_batch {
            (sess.files[sess.current_index..].to_vec(), None)
        } else {
            let single = vec![sess.files[sess.current_index].clone()];
            let next_idx = sess.current_index + 1;
            let next_file = sess.files.get(next_idx).cloned().map(|f| (next_idx, f, sess.files.len()));
            (single, next_file)
        }
    };

    let mut moved_count = 0usize;
    let mut last_destination = None;

    for (offset, file) in targets.iter().enumerate() {
        let chosen_name = if offset == 0 && !new_filename.trim().is_empty() {
            new_filename.trim()
        } else {
            file.file_name.as_str()
        };

        let outcome = execute_move(
            Path::new(&file.file_path),
            &archive_root,
            &destination_dir,
            chosen_name,
            false,
            &state.db,
            &state.tree_cache,
            &state.recent_cache,
        )
        .map_err(|e| e.to_string())?;

        moved_count += 1;
        last_destination = Some(outcome.destination_path);
    }

    refresh_tray_undo_label(&app);

    if let Some((next_idx, next_file, total_count)) = remaining_after_single {
        let decision = evaluate_file_for_session(
            &cfg,
            &state.tree_cache,
            &state.llm_router,
            &next_file,
            &[],
            total_count,
        )
        .await;

        let next_payload = {
            let mut guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
            if let Some(sess) = guard.as_mut().filter(|s| s.session_id == session_id) {
                sess.current_index = next_idx;
                sess.qa_history.clear();
                sess.last_question = match &decision {
                    LlmDecision::Ask { question, .. } => Some(question.clone()),
                    _ => None,
                };
                sess.decision = decision;
                Some(state.build_session_payload(sess))
            } else {
                None
            }
        };

        return Ok(MoveBatchResult {
            moved_count,
            completed: next_payload.is_none(),
            last_destination,
            next_session: next_payload,
        });
    }

    if let Ok(mut guard) = state.session.lock() {
        if guard
            .as_ref()
            .is_some_and(|s| s.session_id == session_id)
        {
            *guard = None;
        }
    }

    Ok(MoveBatchResult {
        moved_count,
        completed: true,
        last_destination,
        next_session: None,
    })
}

#[tauri::command]
pub async fn skip_file(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<MoveBatchResult, String> {
    let cfg = state.snapshot_config();
    let next_item = {
        let guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
        let sess = guard
            .as_ref()
            .filter(|s| s.session_id == session_id)
            .ok_or_else(|| "Session expired".to_string())?;
        let next_idx = sess.current_index + 1;
        sess.files
            .get(next_idx)
            .cloned()
            .map(|f| (next_idx, f, sess.files.len()))
    };

    if let Some((next_idx, next_file, total_count)) = next_item {
        let decision = evaluate_file_for_session(
            &cfg,
            &state.tree_cache,
            &state.llm_router,
            &next_file,
            &[],
            total_count,
        )
        .await;

        let next_payload = {
            let mut guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
            if let Some(sess) = guard.as_mut().filter(|s| s.session_id == session_id) {
                sess.current_index = next_idx;
                sess.qa_history.clear();
                sess.last_question = match &decision {
                    LlmDecision::Ask { question, .. } => Some(question.clone()),
                    _ => None,
                };
                sess.decision = decision;
                Some(state.build_session_payload(sess))
            } else {
                None
            }
        };

        return Ok(MoveBatchResult {
            moved_count: 0,
            completed: next_payload.is_none(),
            last_destination: None,
            next_session: next_payload,
        });
    }

    if let Ok(mut guard) = state.session.lock() {
        if guard
            .as_ref()
            .is_some_and(|s| s.session_id == session_id)
        {
            *guard = None;
        }
    }

    Ok(MoveBatchResult {
        moved_count: 0,
        completed: true,
        last_destination: None,
        next_session: None,
    })
}

#[tauri::command]
pub fn undo_last_move(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UndoOutcome, String> {
    let outcome = run_undo(&state.db, &state.tree_cache, &state.recent_cache)
        .map_err(|e| e.to_string())?;
    refresh_tray_undo_label(&app);
    Ok(outcome)
}

#[tauri::command]
pub fn get_folder_tree(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let cfg = state.snapshot_config();
    let snap = state.tree_cache.refresh(Path::new(&cfg.archive_root));
    Ok(snap.flat_folders)
}

#[tauri::command]
pub async fn check_ollama_health(
    state: State<'_, AppState>,
    url: Option<String>,
    model: Option<String>,
) -> Result<OllamaHealth, String> {
    let cfg = state.snapshot_config();
    let target_url = url.unwrap_or(cfg.ollama_url);
    let target_model = model.unwrap_or(cfg.ollama_model);
    Ok(probe_ollama(&target_url, &target_model).await)
}

#[tauri::command]
pub fn get_current_session(state: State<'_, AppState>) -> Result<Option<SessionPayload>, String> {
    let guard = state.session.lock().map_err(|_| "Session lock poisoned")?;
    Ok(guard.as_ref().map(|s| state.build_session_payload(s)))
}

#[tauri::command]
pub fn get_watcher_status(state: State<'_, AppState>) -> Result<WatcherStatusPayload, String> {
    Ok(WatcherStatusPayload {
        paused: state.watcher.is_paused(),
        watched_count: state.watcher.watched_count(),
    })
}

#[tauri::command]
pub fn resize_spotlight(
    app: AppHandle,
    state: State<'_, AppState>,
    height: f64,
) -> Result<(), String> {
    let Some(win) = app.get_webview_window("main") else {
        return Ok(());
    };
    let clamped_h = height.clamp(POPUP_MIN_HEIGHT, POPUP_MAX_HEIGHT);
    win.set_size(Size::Logical(LogicalSize {
        width: POPUP_WIDTH,
        height: clamped_h,
    }))
    .map_err(|e| e.to_string())?;
    let cfg = state.snapshot_config();
    position_spotlight_window(&win, &app, clamped_h, cfg.popup_position);
    Ok(())
}

#[tauri::command]
pub fn hide_spotlight(app: AppHandle) -> Result<(), String> {
    hide_spotlight_window(&app);
    Ok(())
}

#[tauri::command]
pub fn open_settings(app: AppHandle) -> Result<(), String> {
    open_settings_window(&app);
    Ok(())
}
