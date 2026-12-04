import type { RefObject } from "react";
import type { FolderSuggestion, LlmDecision } from "../types";

interface QuestionPanelProps {
  decision: Extract<LlmDecision, { mode: "ask" | "route" }>;
  inputValue: string;
  onInputChange: (val: string) => void;
  inputRef: RefObject<HTMLInputElement | null>;
  isThinking: boolean;
  totalFiles: number;
  currentIndex: number;
  applyToBatch: boolean;
  onToggleBatchMode: (applyAll: boolean) => void;
  onSelectPill: (index: number) => void;
  onPreviewFolder?: (folder: string) => void;
  onOpenManualPicker: () => void;
}

export function QuestionPanel({
  decision,
  inputValue,
  onInputChange,
  inputRef,
  isThinking,
  totalFiles,
  currentIndex,
  applyToBatch,
  onToggleBatchMode,
  onSelectPill,
  onPreviewFolder,
  onOpenManualPicker,
}: QuestionPanelProps) {
  const isAsk = decision.mode === "ask";
  const routeSuggestions: FolderSuggestion[] = !isAsk
    ? decision.suggestions.length > 0
      ? decision.suggestions.slice(0, 3)
      : [{ path: decision.destination_dir, is_new: decision.create_new_folder }]
    : [];

  const headline = isAsk
    ? decision.question
    : "Move to suggested folder";

  return (
    <div className="px-3.5 py-2.5 flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <p className="text-[13px] font-medium leading-snug text-[var(--fold-text)] truncate">
          {headline}
        </p>
        {isAsk ? (
          <button
            type="button"
            onClick={onOpenManualPicker}
            className="shrink-0 text-[10.5px] text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] cursor-pointer"
          >
            {decision.turn}/2 · Folders
          </button>
        ) : (
          <button
            type="button"
            onClick={onOpenManualPicker}
            className="shrink-0 text-[10.5px] text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] cursor-pointer"
          >
            Other...
          </button>
        )}
      </div>

      {isAsk && decision.options.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {decision.options.slice(0, 4).map((opt, idx) => (
            <button
              key={`${idx}-${opt}`}
              type="button"
              disabled={isThinking}
              onClick={() => onSelectPill(idx)}
              className="group inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[12px] bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[var(--fold-text)] transition-colors cursor-pointer disabled:opacity-50"
            >
              <span className="keycap">{idx + 1}</span>
              <span className="truncate max-w-[140px]">{opt}</span>
            </button>
          ))}
        </div>
      )}

      {!isAsk && routeSuggestions.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {routeSuggestions.map((sug, idx) => {
            const isPrimary = idx === 0;
            return (
              <button
                key={`${idx}-${sug.path}`}
                type="button"
                disabled={isThinking}
                onMouseEnter={() => onPreviewFolder?.(sug.path)}
                onClick={() => onSelectPill(idx)}
                className={`group inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[12px] transition-colors cursor-pointer disabled:opacity-50 ${
                  isPrimary
                    ? "bg-[var(--fold-accent-soft)] border border-[var(--fold-accent)]/40 text-[var(--fold-text)]"
                    : "bg-[var(--fold-pill)] border border-[var(--fold-border)] hover:bg-[var(--fold-pill-hover)] text-[var(--fold-text)]"
                }`}
              >
                <span className="keycap">{idx + 1}</span>
                <span className="font-mono-path text-[11.5px] truncate max-w-[165px]">
                  {sug.path || "Archive Root"}
                </span>
                {sug.is_new && (
                  <span className="px-1 rounded text-[9.5px] font-medium bg-[var(--fold-accent-soft)] text-[var(--fold-accent)]">
                    +new
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}

      <input
        ref={inputRef}
        type="text"
        value={inputValue}
        disabled={isThinking}
        onChange={(e) => onInputChange(e.target.value)}
        placeholder={
          isAsk
            ? "Answer or rename..."
            : "Refine with AI, or press Enter to move..."
        }
        className="w-full bg-transparent border-0 outline-none text-[12.5px] text-[var(--fold-text)] placeholder:text-[var(--fold-text-dim)] py-0.5"
      />

      {totalFiles > 1 && (
        <BatchToggle
          totalFiles={totalFiles}
          currentIndex={currentIndex}
          applyToBatch={applyToBatch}
          onToggle={onToggleBatchMode}
        />
      )}
    </div>
  );
}

interface BatchToggleProps {
  totalFiles: number;
  currentIndex: number;
  applyToBatch: boolean;
  onToggle: (applyAll: boolean) => void;
}

export function BatchToggle({
  totalFiles,
  currentIndex,
  applyToBatch,
  onToggle,
}: BatchToggleProps) {
  const remaining = Math.max(1, totalFiles - currentIndex);
  return (
    <div className="flex items-center gap-1 pt-0.5">
      <div className="inline-flex p-0.5 rounded-lg bg-[var(--fold-pill)] border border-[var(--fold-border)] text-[10.5px]">
        <button
          type="button"
          onClick={() => onToggle(true)}
          className={`px-2 py-0.5 rounded-md transition-colors cursor-pointer ${
            applyToBatch
              ? "bg-[var(--fold-accent-soft)] text-[var(--fold-text)] font-medium"
              : "text-[var(--fold-text-muted)] hover:text-[var(--fold-text)]"
          }`}
        >
          All {remaining}
        </button>
        <button
          type="button"
          onClick={() => onToggle(false)}
          className={`px-2 py-0.5 rounded-md transition-colors cursor-pointer ${
            !applyToBatch
              ? "bg-[var(--fold-pill-hover)] text-[var(--fold-text)] font-medium"
              : "text-[var(--fold-text-muted)] hover:text-[var(--fold-text)]"
          }`}
        >
          Step ({currentIndex + 1}/{totalFiles})
        </button>
      </div>
    </div>
  );
}
