import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, Plus, RefreshCw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { FoldConfig, OllamaHealth } from "../types";

export function SettingsSheet() {
  const [config, setConfig] = useState<FoldConfig | null>(null);
  const [health, setHealth] = useState<OllamaHealth | null>(null);
  const [newIgnore, setNewIgnore] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [savedFlash, setSavedFlash] = useState(false);
  const [checkingHealth, setCheckingHealth] = useState(false);

  const probeHealth = useCallback(async (url: string, model: string) => {
    setCheckingHealth(true);
    try {
      const h = await invoke<OllamaHealth>("check_ollama_health", { url, model });
      setHealth(h);
    } catch {
      setHealth(null);
    } finally {
      setCheckingHealth(false);
    }
  }, []);

  useEffect(() => {
    invoke<FoldConfig>("get_config")
      .then((cfg) => {
        setConfig(cfg);
        void probeHealth(cfg.ollama_url, cfg.ollama_model);
      })
      .catch((e) => setError(String(e)));
  }, [probeHealth]);

  const persist = async (next: FoldConfig) => {
    setError(null);
    try {
      const saved = await invoke<FoldConfig>("save_config", { config: next });
      setConfig(saved);
      setSavedFlash(true);
      setTimeout(() => setSavedFlash(false), 1400);
      void probeHealth(saved.ollama_url, saved.ollama_model);
    } catch (e) {
      setError(String(e));
    }
  };

  if (!config) {
    return (
      <div className="h-screen w-screen bg-[var(--fold-settings-bg)] flex items-center justify-center text-[13px] text-[var(--fold-text-muted)]">
        Loading preferences...
      </div>
    );
  }

  const handleAddWatched = async () => {
    const picked = await invoke<string | null>("pick_folder");
    if (picked && !config.watched_folders.includes(picked)) {
      await persist({
        ...config,
        watched_folders: [...config.watched_folders, picked],
      });
    }
  };

  const handleRemoveWatched = async (dir: string) => {
    await persist({
      ...config,
      watched_folders: config.watched_folders.filter((d) => d !== dir),
    });
  };

  const handleChooseArchive = async () => {
    const picked = await invoke<string | null>("pick_folder");
    if (picked) {
      await persist({ ...config, archive_root: picked });
    }
  };

  const handleAddIgnore = async () => {
    const pat = newIgnore.trim();
    if (!pat || config.ignore_patterns.includes(pat)) return;
    setNewIgnore("");
    await persist({
      ...config,
      ignore_patterns: [...config.ignore_patterns, pat],
    });
  };

  const handleRemoveIgnore = async (pat: string) => {
    await persist({
      ...config,
      ignore_patterns: config.ignore_patterns.filter((p) => p !== pat),
    });
  };

  const statusPill = !config.ollama_enabled ? (
    <span className="px-2 py-0.5 rounded-full text-[11px] bg-[var(--fold-pill)] text-[var(--fold-text-muted)]">
      Fuzzy Fallback Only
    </span>
  ) : checkingHealth ? (
    <span className="px-2 py-0.5 rounded-full text-[11px] bg-[var(--fold-pill)] text-[var(--fold-text-muted)]">
      Checking...
    </span>
  ) : health?.connected && health.model_available ? (
    <span className="px-2 py-0.5 rounded-full text-[11px] bg-[#30d158]/15 text-[#30d158]">
      Connected · {config.ollama_model}
    </span>
  ) : health?.connected ? (
    <span className="px-2 py-0.5 rounded-full text-[11px] bg-[#ff9f0a]/15 text-[#ff9f0a]">
      Model missing · run ollama pull {config.ollama_model}
    </span>
  ) : (
    <span className="px-2 py-0.5 rounded-full text-[11px] bg-[#ff9f0a]/15 text-[#ff9f0a]">
      Offline · Fuzzy Fallback Ready
    </span>
  );

  return (
    <div className="h-screen w-screen overflow-y-auto bg-[var(--fold-settings-bg)] text-[var(--fold-text)] p-5 select-none">
      <div className="max-w-[590px] mx-auto flex flex-col gap-4">
        <div className="flex items-center justify-between">
          <div>
            <h1 className="text-[16px] font-semibold tracking-tight">
              Fold Preferences
            </h1>
            <p className="text-[12px] text-[var(--fold-text-muted)]">
              Zero-read local file organization · metadata only
            </p>
          </div>
          {savedFlash && (
            <span className="text-[11.5px] font-medium text-[#30d158]">
              Saved
            </span>
          )}
        </div>

        {error && (
          <div className="px-3.5 py-2 rounded-xl bg-[#ff453a]/15 border border-[#ff453a]/30 text-[12px] text-[#ff453a]">
            {error}
          </div>
        )}

        {/* Watched Folders */}
        <section className="rounded-xl bg-[var(--fold-settings-card)] border border-[var(--fold-border)] p-3.5 flex flex-col gap-2.5">
          <div className="flex items-center justify-between">
            <span className="text-[13px] font-medium">Watched Folders</span>
            <button
              type="button"
              onClick={() => void handleAddWatched()}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] hover:bg-[var(--fold-pill-hover)] border border-[var(--fold-border)] text-[12px] cursor-pointer"
            >
              <Plus className="w-3.5 h-3.5" strokeWidth={1.5} />
              <span>Add Folder</span>
            </button>
          </div>
          {config.watched_folders.length === 0 ? (
            <p className="text-[12px] text-[var(--fold-text-dim)]">
              No watched folders configured yet.
            </p>
          ) : (
            <div className="flex flex-col divide-y divide-[var(--fold-divider)]">
              {config.watched_folders.map((dir) => (
                <div
                  key={dir}
                  className="py-1.5 flex items-center justify-between gap-2"
                >
                  <span className="font-mono-path text-[12px] truncate text-[var(--fold-text-muted)]">
                    {dir}
                  </span>
                  <button
                    type="button"
                    onClick={() => void handleRemoveWatched(dir)}
                    className="p-1 rounded hover:bg-[var(--fold-pill)] text-[var(--fold-text-dim)] hover:text-[#ff453a] cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" strokeWidth={1.5} />
                  </button>
                </div>
              ))}
            </div>
          )}
        </section>

        {/* Archive Root */}
        <section className="rounded-xl bg-[var(--fold-settings-card)] border border-[var(--fold-border)] p-3.5 flex items-center justify-between gap-3">
          <div className="min-w-0 flex-1">
            <div className="text-[13px] font-medium">Archive Root</div>
            <div className="font-mono-path text-[12px] text-[var(--fold-text-muted)] truncate mt-0.5">
              {config.archive_root || "Not selected"}
            </div>
          </div>
          <button
            type="button"
            onClick={() => void handleChooseArchive()}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--fold-pill)] hover:bg-[var(--fold-pill-hover)] border border-[var(--fold-border)] text-[12px] shrink-0 cursor-pointer"
          >
            <FolderOpen className="w-3.5 h-3.5" strokeWidth={1.5} />
            <span>Choose...</span>
          </button>
        </section>

        {/* Local LLM (Ollama) */}
        <section className="rounded-xl bg-[var(--fold-settings-card)] border border-[var(--fold-border)] p-3.5 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-[13px] font-medium">Local LLM (Ollama)</span>
              {statusPill}
            </div>
            <label className="inline-flex items-center gap-2 cursor-pointer text-[12px]">
              <input
                type="checkbox"
                checked={config.ollama_enabled}
                onChange={(e) =>
                  void persist({ ...config, ollama_enabled: e.target.checked })
                }
                className="accent-[var(--fold-accent)]"
              />
              <span>Enabled</span>
            </label>
          </div>

          <div className="grid grid-cols-2 gap-2.5">
            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-[var(--fold-text-muted)]">
                Ollama Endpoint URL (Local / Tailscale)
              </span>
              <input
                type="text"
                value={config.ollama_url}
                onChange={(e) =>
                  setConfig({ ...config, ollama_url: e.target.value })
                }
                onBlur={() => void persist(config)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void persist(config);
                  }
                }}
                className="px-2.5 py-1.5 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[12px] font-mono-path outline-none focus:border-[var(--fold-accent)]"
              />
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-[var(--fold-text-muted)]">
                Model Name
              </span>
              <div className="flex items-center gap-1.5">
                <input
                  type="text"
                  list="ollama-models"
                  value={config.ollama_model}
                  onChange={(e) =>
                    setConfig({ ...config, ollama_model: e.target.value })
                  }
                  onBlur={() => void persist(config)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void persist(config);
                    }
                  }}
                  className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[12px] font-mono-path outline-none focus:border-[var(--fold-accent)]"
                />
                <datalist id="ollama-models">
                  <option value="qwen3.5:4b" />
                  <option value="qwen2.5:3b" />
                  {(health?.available_models ?? []).map((m) => (
                    <option key={m} value={m} />
                  ))}
                </datalist>
                <button
                  type="button"
                  title="Refresh Ollama health"
                  onClick={() =>
                    void probeHealth(config.ollama_url, config.ollama_model)
                  }
                  className="p-1.5 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] cursor-pointer"
                >
                  <RefreshCw className="w-3.5 h-3.5" strokeWidth={1.5} />
                </button>
              </div>
            </label>
          </div>
        </section>

        {/* Ignore Patterns */}
        <section className="rounded-xl bg-[var(--fold-settings-card)] border border-[var(--fold-border)] p-3.5 flex flex-col gap-2.5">
          <div className="text-[13px] font-medium">Ignore Patterns</div>
          <div className="flex flex-wrap gap-1.5">
            {config.ignore_patterns.map((pat) => (
              <span
                key={pat}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[11.5px] font-mono-path"
              >
                <span>{pat}</span>
                <button
                  type="button"
                  onClick={() => void handleRemoveIgnore(pat)}
                  className="text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] cursor-pointer"
                >
                  ×
                </button>
              </span>
            ))}
          </div>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={newIgnore}
              onChange={(e) => setNewIgnore(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleAddIgnore();
                }
              }}
              placeholder="Add glob pattern (e.g. *.log)..."
              className="flex-1 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[12px] font-mono-path outline-none focus:border-[var(--fold-accent)]"
            />
            <button
              type="button"
              onClick={() => void handleAddIgnore()}
              className="px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] hover:bg-[var(--fold-pill-hover)] border border-[var(--fold-border)] text-[12px] cursor-pointer"
            >
              Add
            </button>
          </div>
        </section>

        {/* System Startup, Popup Position & Shortcut */}
        <section className="rounded-xl bg-[var(--fold-settings-card)] border border-[var(--fold-border)] p-3.5 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-3">
            <span className="text-[13px] font-medium">Popup Screen Corner</span>
            <div className="inline-flex p-0.5 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[12px]">
              <button
                type="button"
                onClick={() =>
                  void persist({ ...config, popup_position: "bottom_right" })
                }
                className={`px-2.5 py-1 rounded-md transition-colors cursor-pointer ${
                  config.popup_position === "bottom_right"
                    ? "bg-[var(--fold-accent-soft)] text-[var(--fold-text)] font-medium"
                    : "text-[var(--fold-text-muted)] hover:text-[var(--fold-text)]"
                }`}
              >
                Bottom Right
              </button>
              <button
                type="button"
                onClick={() =>
                  void persist({ ...config, popup_position: "top_right" })
                }
                className={`px-2.5 py-1 rounded-md transition-colors cursor-pointer ${
                  config.popup_position === "top_right"
                    ? "bg-[var(--fold-accent-soft)] text-[var(--fold-text)] font-medium"
                    : "text-[var(--fold-text-muted)] hover:text-[var(--fold-text)]"
                }`}
              >
                Top Right
              </button>
            </div>
          </div>

          <div className="flex items-center justify-between gap-3 pt-1 border-t border-[var(--fold-divider)]">
            <label className="inline-flex items-center gap-2.5 cursor-pointer text-[13px]">
              <input
                type="checkbox"
                checked={config.autostart}
                onChange={(e) =>
                  void persist({ ...config, autostart: e.target.checked })
                }
                className="accent-[var(--fold-accent)]"
              />
              <span>Start Fold at Login</span>
            </label>
            <span className="text-[12px] text-[var(--fold-text-muted)]">
              Hotkey: <span className="keycap">{config.shortcut}</span>
            </span>
          </div>
        </section>
      </div>
    </div>
  );
}
