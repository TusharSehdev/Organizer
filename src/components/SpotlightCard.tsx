import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { FolderOpen, FolderPlus, RotateCcw, Settings, Sparkles } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useKeyboardFlow } from "../hooks/useKeyboardFlow";
import type {
  FoldConfig,
  MoveBatchResult,
  OllamaHealth,
  SessionPayload,
  UndoOutcome,
} from "../types";
import { FileHeader } from "./FileHeader";
import { FuzzyFallback, computeFuzzyMatches } from "./FuzzyFallback";
import { PathPreviewBar } from "./PathPreviewBar";
import { QuestionPanel } from "./QuestionPanel";

export function SpotlightCard() {
  const cardRef = useRef<HTMLDivElement | null>(null);
  const mainInputRef = useRef<HTMLInputElement | null>(null);
  const fuzzyInputRef = useRef<HTMLInputElement | null>(null);

  const [session, setSession] = useState<SessionPayload | null>(null);
  const [config, setConfig] = useState<FoldConfig | null>(null);
  const [ollamaHealth, setOllamaHealth] = useState<OllamaHealth | null>(null);

  const [inputValue, setInputValue] = useState("");
  const [fuzzyQuery, setFuzzyQuery] = useState("");
  const [fuzzyIndex, setFuzzyIndex] = useState(0);
  const [manualFuzzyMode, setManualFuzzyMode] = useState(false);

  const [proposedDir, setProposedDir] = useState("");
  const [proposedFilename, setProposedFilename] = useState("");
  const [isEditingFilename, setIsEditingFilename] = useState(false);
  const [applyToBatch, setApplyToBatch] = useState(false);

  const [localThinking, setLocalThinking] = useState(false);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);

  // Setup onboarding state
  const [onboardingStep, setOnboardingStep] = useState<1 | 2>(1);
  const [draftWatched, setDraftWatched] = useState<string[]>([]);
  const [draftArchive, setDraftArchive] = useState("");
  const [onboardingError, setOnboardingError] = useState<string | null>(null);

  const syncSessionState = useCallback((payload: SessionPayload | null) => {
    setSession(payload);
    setInputValue("");
    setFuzzyQuery("");
    setFuzzyIndex(0);
    setIsEditingFilename(false);
    setStatusNotice(null);

    if (!payload) return;
    const currentFile = payload.files[payload.current_index];
    if (payload.decision.mode === "route") {
      setManualFuzzyMode(false);
      setProposedDir(
        payload.decision.destination_dir ||
          payload.decision.suggestions[0]?.path ||
          ""
      );
      setProposedFilename(payload.decision.new_filename);
    } else if (payload.decision.mode === "offline_fallback") {
      setManualFuzzyMode(true);
      setProposedDir(
        payload.decision.suggestions[0]?.path ?? payload.folders[0] ?? ""
      );
      setProposedFilename(currentFile?.file_name ?? "");
    } else {
      setManualFuzzyMode(false);
      setProposedDir(payload.folders[0] ?? "");
      setProposedFilename(currentFile?.file_name ?? "");
    }
  }, []);

  const refreshConfigAndHealth = useCallback(async () => {
    try {
      const cfg = await invoke<FoldConfig>("get_config");
      setConfig(cfg);
      setDraftWatched(cfg.watched_folders);
      setDraftArchive(cfg.archive_root);
      if (cfg.ollama_enabled) {
        const health = await invoke<OllamaHealth>("check_ollama_health", {
          url: cfg.ollama_url,
          model: cfg.ollama_model,
        });
        setOllamaHealth(health);
      } else {
        setOllamaHealth(null);
      }
    } catch {
      // Non-fatal
    }
  }, []);

  useEffect(() => {
    void refreshConfigAndHealth();
    invoke<SessionPayload | null>("get_current_session")
      .then((sess) => {
        if (sess) syncSessionState(sess);
      })
      .catch(() => {});

    const unlistenPromise = listen<SessionPayload>("fold://files-ready", (ev) => {
      syncSessionState(ev.payload);
      void refreshConfigAndHealth();
    });

    return () => {
      void unlistenPromise.then((u) => u());
    };
  }, [refreshConfigAndHealth, syncSessionState]);

  // Auto-resize Spotlight window cleanly when content height changes
  useEffect(() => {
    const el = cardRef.current;
    if (!el) return;
    const updateSize = () => {
      const h = Math.ceil(el.getBoundingClientRect().height);
      if (h > 0) {
        void invoke("resize_spotlight", { height: h });
      }
    };
    updateSize();
    const ro = new ResizeObserver(updateSize);
    ro.observe(el);
    return () => ro.disconnect();
  }, [session, manualFuzzyMode, isEditingFilename, onboardingStep, statusNotice]);

  // Auto-focus active input whenever mode changes
  useEffect(() => {
    if (isEditingFilename) return;
    if (manualFuzzyMode || session?.decision.mode === "offline_fallback") {
      setTimeout(() => fuzzyInputRef.current?.focus(), 20);
    } else if (session) {
      setTimeout(() => mainInputRef.current?.focus(), 20);
    }
  }, [session, manualFuzzyMode, isEditingFilename]);

  const activeFile = session ? session.files[session.current_index] ?? null : null;
  const backendThinking = session?.decision.mode === "thinking";
  const isThinking = localThinking || backendThinking;

  const needsOnboarding =
    Boolean(config && (config.archive_root.trim() === "" || config.watched_folders.length === 0)) ||
    Boolean(session?.needs_onboarding);

  const uiMode: "ask" | "route" | "fuzzy" | "idle" | "onboarding" = needsOnboarding
    ? "onboarding"
    : !session
      ? "idle"
      : manualFuzzyMode || session.decision.mode === "offline_fallback"
        ? "fuzzy"
        : session.decision.mode === "thinking"
          ? "idle"
          : session.decision.mode;

  const activeSuggestions = useMemo(() => {
    if (!session) return [];
    if (session.decision.mode === "route" || session.decision.mode === "offline_fallback") {
      return session.decision.suggestions;
    }
    return [];
  }, [session]);

  const fuzzyMatches = useMemo(
    () => computeFuzzyMatches(session?.folders ?? [], fuzzyQuery, activeSuggestions),
    [session?.folders, fuzzyQuery, activeSuggestions]
  );

  useEffect(() => {
    if (uiMode === "fuzzy" && fuzzyMatches[fuzzyIndex]) {
      setProposedDir(fuzzyMatches[fuzzyIndex].path);
    }
  }, [uiMode, fuzzyIndex, fuzzyMatches]);

  const handleSubmitAnswer = useCallback(
    async (answerText: string) => {
      if (!session || !answerText.trim()) return;
      setLocalThinking(true);
      setStatusNotice(null);
      try {
        const updated = await invoke<SessionPayload>("submit_llm_answer", {
          sessionId: session.session_id,
          answerText: answerText.trim(),
        });
        syncSessionState(updated);
      } catch (err) {
        setStatusNotice(String(err));
      } finally {
        setLocalThinking(false);
      }
    },
    [session, syncSessionState]
  );

  const handleConfirmMove = useCallback(
    async (overrideDir?: string) => {
      if (!session || !activeFile) return;
      const targetDir = overrideDir !== undefined ? overrideDir : proposedDir;
      const targetFilename = proposedFilename.trim() || activeFile.file_name;
      setLocalThinking(true);
      setStatusNotice(null);
      try {
        const res = await invoke<MoveBatchResult>("confirm_move", {
          sessionId: session.session_id,
          destinationDir: targetDir,
          newFilename: targetFilename,
          applyToBatch,
        });
        if (res.completed || !res.next_session) {
          setSession(null);
          await invoke("hide_spotlight");
        } else {
          syncSessionState(res.next_session);
        }
      } catch (err) {
        setStatusNotice(String(err));
      } finally {
        setLocalThinking(false);
      }
    },
    [session, activeFile, proposedDir, proposedFilename, applyToBatch, syncSessionState]
  );

  const handleSkip = useCallback(async () => {
    if (isEditingFilename) {
      setIsEditingFilename(false);
      return;
    }
    if (!session) {
      await invoke("hide_spotlight");
      return;
    }
    try {
      const res = await invoke<MoveBatchResult>("skip_file", {
        sessionId: session.session_id,
      });
      if (res.completed || !res.next_session) {
        setSession(null);
        await invoke("hide_spotlight");
      } else {
        syncSessionState(res.next_session);
      }
    } catch {
      await invoke("hide_spotlight");
    }
  }, [isEditingFilename, session, syncSessionState]);

  const handleUndo = useCallback(async () => {
    try {
      const res = await invoke<UndoOutcome>("undo_last_move");
      setStatusNotice(`Restored ${res.restored_filename}`);
    } catch (err) {
      setStatusNotice(String(err));
    }
  }, []);

  const handleSelectPill = useCallback(
    (idx: number) => {
      if (!session) return;
      if (uiMode === "fuzzy") {
        const picked = fuzzyMatches[idx];
        if (picked) void handleConfirmMove(picked.path);
        return;
      }
      if (session.decision.mode === "ask") {
        const opt = session.decision.options[idx];
        if (opt) void handleSubmitAnswer(opt);
      } else if (session.decision.mode === "route") {
        const sug =
          session.decision.suggestions[idx] ??
          (idx === 0
            ? { path: session.decision.destination_dir, is_new: session.decision.create_new_folder }
            : undefined);
        if (sug) {
          void handleConfirmMove(sug.path);
        }
      }
    },
    [session, uiMode, fuzzyMatches, handleSubmitAnswer, handleConfirmMove]
  );

  const handleConfirmOrSubmit = useCallback(() => {
    if (isEditingFilename) {
      setIsEditingFilename(false);
      return;
    }
    if (!session) return;

    if (uiMode === "ask") {
      if (inputValue.trim()) {
        void handleSubmitAnswer(inputValue);
      }
      return;
    }

    if (uiMode === "route") {
      if (inputValue.trim()) {
        void handleSubmitAnswer(inputValue);
      } else {
        void handleConfirmMove();
      }
      return;
    }

    if (uiMode === "fuzzy") {
      const picked = fuzzyMatches[fuzzyIndex]?.path ?? proposedDir;
      void handleConfirmMove(picked);
    }
  }, [
    isEditingFilename,
    session,
    uiMode,
    inputValue,
    fuzzyMatches,
    fuzzyIndex,
    proposedDir,
    handleSubmitAnswer,
    handleConfirmMove,
  ]);

  useKeyboardFlow({
    enabled: true,
    mode: uiMode,
    inputValue: uiMode === "fuzzy" ? fuzzyQuery : inputValue,
    optionCount:
      uiMode === "fuzzy"
        ? Math.min(4, fuzzyMatches.length)
        : session?.decision.mode === "ask"
          ? session.decision.options.length
          : session?.decision.mode === "route"
            ? Math.max(1, session.decision.suggestions.length)
            : 0,
    isEditingFilename,
    fuzzyResultCount: fuzzyMatches.length,
    onSelectPill: handleSelectPill,
    onToggleFilenameEdit: () => setIsEditingFilename((v) => !v),
    onConfirmOrSubmit: handleConfirmOrSubmit,
    onEscape: () => void handleSkip(),
    onUndo: () => void handleUndo(),
    onMoveFuzzySelection: (delta) =>
      setFuzzyIndex((prev) => {
        const max = Math.max(1, fuzzyMatches.length);
        return (prev + delta + max) % max;
      }),
    onFocusMainInput: () => {
      if (uiMode === "fuzzy") {
        fuzzyInputRef.current?.focus();
      } else {
        mainInputRef.current?.focus();
      }
    },
  });

  const handleAddOnboardingWatched = async () => {
    const picked = await invoke<string | null>("pick_folder");
    if (picked && !draftWatched.includes(picked)) {
      setDraftWatched((prev) => [...prev, picked]);
      setOnboardingError(null);
    }
  };

  const handlePickOnboardingArchive = async () => {
    const picked = await invoke<string | null>("pick_folder");
    if (picked) {
      setDraftArchive(picked);
      setOnboardingError(null);
    }
  };

  const handleFinishOnboarding = async () => {
    if (!config) return;
    const nextCfg: FoldConfig = {
      ...config,
      watched_folders: draftWatched,
      archive_root: draftArchive,
    };
    try {
      const saved = await invoke<FoldConfig>("save_config", { config: nextCfg });
      setConfig(saved);
      setOnboardingError(null);
      if (!session) {
        await invoke("hide_spotlight");
      }
    } catch (err) {
      setOnboardingError(String(err));
    }
  };

  const ollamaReady = Boolean(
    config?.ollama_enabled && ollamaHealth?.connected && ollamaHealth?.model_available
  );
  const isOffline =
    !config?.ollama_enabled ||
    manualFuzzyMode ||
    session?.decision.mode === "offline_fallback" ||
    !ollamaReady;

  return (
    <div ref={cardRef} className="spotlight-shell flex flex-col overflow-hidden">
      <FileHeader
        file={activeFile}
        currentIndex={session?.current_index ?? 0}
        totalFiles={session?.files.length ?? 0}
        isThinking={isThinking}
        isOfflineMode={isOffline}
        ollamaReady={ollamaReady}
        titleOverride={
          uiMode === "onboarding"
            ? "Welcome to Fold"
            : uiMode === "idle"
              ? "Fold Organizer"
              : undefined
        }
        subtitleOverride={
          uiMode === "onboarding"
            ? `Step ${onboardingStep} of 2`
            : uiMode === "idle"
              ? "Zero-read local daemon"
              : undefined
        }
        onOpenSettings={() => void invoke("open_settings")}
      />

      {isThinking && <div className="shimmer-bar" />}

      {statusNotice && (
        <div className="px-5 py-1.5 text-[11.5px] text-[var(--fold-accent)] bg-[var(--fold-accent-soft)]/50 border-b border-[var(--fold-divider)] flex items-center justify-between">
          <span className="truncate">{statusNotice}</span>
          <button
            type="button"
            onClick={() => setStatusNotice(null)}
            className="text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] ml-2 cursor-pointer"
          >
            Dismiss
          </button>
        </div>
      )}

      {uiMode === "onboarding" && (
        <div className="px-3.5 py-3 flex flex-col gap-2.5">
          {onboardingStep === 1 ? (
            <>
              <p className="text-[13px] font-medium text-[var(--fold-text)]">
                Choose folders to watch for new files
              </p>
              <div className="flex flex-wrap gap-1.5">
                {draftWatched.map((dir) => (
                  <span
                    key={dir}
                    className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[11px] font-mono-path"
                  >
                    <span className="truncate max-w-[260px]">{dir}</span>
                    <button
                      type="button"
                      onClick={() =>
                        setDraftWatched((prev) => prev.filter((d) => d !== dir))
                      }
                      className="text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] cursor-pointer"
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
              <div className="flex items-center justify-between pt-0.5">
                <button
                  type="button"
                  onClick={() => void handleAddOnboardingWatched()}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[12px] cursor-pointer"
                >
                  <FolderPlus className="w-3.5 h-3.5" strokeWidth={1.5} />
                  <span>Add Folder...</span>
                </button>
                <button
                  type="button"
                  disabled={draftWatched.length === 0}
                  onClick={() => setOnboardingStep(2)}
                  className="px-3 py-1 rounded-lg bg-[var(--fold-accent)] text-white text-[12px] font-medium disabled:opacity-40 cursor-pointer"
                >
                  Next
                </button>
              </div>
            </>
          ) : (
            <>
              <p className="text-[13px] font-medium text-[var(--fold-text)]">
                Choose your organized Archive Root
              </p>
              <div className="flex items-center gap-2">
                <div className="flex-1 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[11px] font-mono-path truncate text-[var(--fold-text-muted)]">
                  {draftArchive || "Not selected"}
                </div>
                <button
                  type="button"
                  onClick={() => void handlePickOnboardingArchive()}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[12px] cursor-pointer"
                >
                  <FolderOpen className="w-3.5 h-3.5" strokeWidth={1.5} />
                  <span>Choose...</span>
                </button>
              </div>
              {onboardingError && (
                <p className="text-[11px] text-[#ff453a]">{onboardingError}</p>
              )}
              <div className="flex items-center justify-between pt-0.5">
                <button
                  type="button"
                  onClick={() => setOnboardingStep(1)}
                  className="px-2.5 py-1 rounded-lg text-[12px] text-[var(--fold-text-muted)] hover:text-[var(--fold-text)] cursor-pointer"
                >
                  Back
                </button>
                <button
                  type="button"
                  disabled={!draftArchive}
                  onClick={() => void handleFinishOnboarding()}
                  className="px-3 py-1 rounded-lg bg-[var(--fold-accent)] text-white text-[12px] font-medium disabled:opacity-40 cursor-pointer"
                >
                  Start Watching
                </button>
              </div>
            </>
          )}
        </div>
      )}

      {uiMode === "idle" && backendThinking && session && (
        <>
          <div className="px-3.5 py-3 flex items-center justify-between gap-2">
            <p className="text-[12.5px] font-medium text-[var(--fold-text-muted)] truncate">
              Suggesting folders with {config?.ollama_model ?? "AI"}...
            </p>
            <button
              type="button"
              onClick={() => setManualFuzzyMode(true)}
              className="px-2 py-0.5 rounded-md bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[11px] text-[var(--fold-text-muted)] cursor-pointer shrink-0"
            >
              Folders
            </button>
          </div>
          <PathPreviewBar
            destinationDir={proposedDir}
            filename={proposedFilename}
            existingFolders={session.folders}
            isEditingFilename={isEditingFilename}
            onStartFilenameEdit={() => setIsEditingFilename(true)}
            onFilenameChange={setProposedFilename}
            onFinishFilenameEdit={() => setIsEditingFilename(false)}
            actionHint="Wait"
          />
        </>
      )}

      {uiMode === "idle" && !backendThinking && (
        <div className="px-3.5 py-3 flex flex-col gap-2.5">
          <p className="text-[13px] font-medium text-[var(--fold-text)]">
            Watching {config?.watched_folders.length ?? 0} folder
            {config?.watched_folders.length === 1 ? "" : "s"} · Drop or save a file
          </p>
          <div className="flex flex-wrap gap-1.5">
            <button
              type="button"
              onClick={() => void invoke("pick_file_to_organize")}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--fold-accent-soft)] border border-[var(--fold-accent)]/40 text-[12px] cursor-pointer"
            >
              <Sparkles className="w-3.5 h-3.5" strokeWidth={1.5} />
              <span>Organize file...</span>
            </button>
            <button
              type="button"
              onClick={() => void handleUndo()}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[12px] cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" strokeWidth={1.5} />
              <span>Undo</span>
            </button>
            <button
              type="button"
              onClick={() => void invoke("open_settings")}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[12px] cursor-pointer"
            >
              <Settings className="w-3.5 h-3.5" strokeWidth={1.5} />
              <span>Settings</span>
            </button>
          </div>
        </div>
      )}

      {(uiMode === "ask" || uiMode === "route") &&
        session &&
        (session.decision.mode === "ask" || session.decision.mode === "route") && (
          <>
            <QuestionPanel
              decision={session.decision}
              inputValue={inputValue}
              onInputChange={setInputValue}
              inputRef={mainInputRef}
              isThinking={isThinking}
              totalFiles={session.files.length}
              currentIndex={session.current_index}
              applyToBatch={applyToBatch}
              onToggleBatchMode={setApplyToBatch}
              onSelectPill={handleSelectPill}
              onPreviewFolder={(f) => setProposedDir(f)}
              onOpenManualPicker={() => setManualFuzzyMode(true)}
            />
            <PathPreviewBar
              destinationDir={proposedDir}
              filename={proposedFilename}
              existingFolders={session.folders}
              isEditingFilename={isEditingFilename}
              onStartFilenameEdit={() => setIsEditingFilename(true)}
              onFilenameChange={setProposedFilename}
              onFinishFilenameEdit={() => setIsEditingFilename(false)}
              actionHint={
                uiMode === "ask" && inputValue.trim().length > 0 ? "Ask" : "Move"
              }
            />
          </>
        )}

      {uiMode === "fuzzy" && session && (
        <>
          <FuzzyFallback
            folders={session.folders}
            suggestions={activeSuggestions}
            query={fuzzyQuery}
            selectedIndex={fuzzyIndex}
            onQueryChange={(q) => {
              setFuzzyQuery(q);
              setFuzzyIndex(0);
            }}
            onSelectFolder={(f) => setProposedDir(f)}
            onConfirmFolder={(f) => void handleConfirmMove(f)}
            inputRef={fuzzyInputRef}
            reason={
              session.decision.mode === "offline_fallback"
                ? session.decision.reason
                : undefined
            }
            totalFiles={session.files.length}
            currentIndex={session.current_index}
            applyToBatch={applyToBatch}
            onToggleBatchMode={setApplyToBatch}
          />
          <PathPreviewBar
            destinationDir={proposedDir}
            filename={proposedFilename}
            existingFolders={session.folders}
            isEditingFilename={isEditingFilename}
            onStartFilenameEdit={() => setIsEditingFilename(true)}
            onFilenameChange={setProposedFilename}
            onFinishFilenameEdit={() => setIsEditingFilename(false)}
            actionHint="Move"
          />
        </>
      )}
    </div>
  );
}
