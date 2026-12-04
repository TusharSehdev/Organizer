export interface FileMetadata {
  file_path: string;
  file_name: string;
  extension: string | null;
  size_bytes: number;
  created_at: string;
  source_folder: string;
}

export interface FolderSuggestion {
  path: string;
  is_new: boolean;
}

export type PopupPosition = "bottom_right" | "top_right";

export type LlmDecision =
  | {
      mode: "thinking";
    }
  | {
      mode: "ask";
      question: string;
      options: string[];
      turn: number;
    }
  | {
      mode: "route";
      destination_dir: string;
      new_filename: string;
      create_new_folder: boolean;
      suggestions: FolderSuggestion[];
    }
  | {
      mode: "offline_fallback";
      reason: string;
      suggestions: FolderSuggestion[];
    };

export interface SessionPayload {
  session_id: string;
  files: FileMetadata[];
  current_index: number;
  decision: LlmDecision;
  folders: string[];
  ollama_enabled: boolean;
  archive_root: string;
  needs_onboarding: boolean;
}

export interface MoveBatchResult {
  moved_count: number;
  completed: boolean;
  last_destination: string | null;
  next_session: SessionPayload | null;
}

export interface UndoOutcome {
  restored_path: string;
  restored_filename: string;
  removed_dirs: string[];
}

export interface FoldConfig {
  watched_folders: string[];
  archive_root: string;
  ignore_patterns: string[];
  ollama_url: string;
  ollama_model: string;
  ollama_enabled: boolean;
  autostart: boolean;
  shortcut: string;
  popup_position: PopupPosition;
}

export interface OllamaHealth {
  connected: boolean;
  model_available: boolean;
  available_models: string[];
  error: string | null;
}

export interface WatcherStatusPayload {
  paused: boolean;
  watched_count: number;
}
