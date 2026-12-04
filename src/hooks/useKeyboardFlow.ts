import { useEffect } from "react";

interface UseKeyboardFlowOptions {
  enabled: boolean;
  mode: "ask" | "route" | "fuzzy" | "idle" | "onboarding";
  inputValue: string;
  optionCount: number;
  isEditingFilename: boolean;
  fuzzyResultCount: number;
  onSelectPill: (index: number) => void;
  onToggleFilenameEdit: () => void;
  onConfirmOrSubmit: () => void;
  onEscape: () => void;
  onUndo: () => void;
  onMoveFuzzySelection: (delta: number) => void;
  onFocusMainInput: () => void;
}

export function useKeyboardFlow({
  enabled,
  mode,
  inputValue,
  optionCount,
  isEditingFilename,
  fuzzyResultCount,
  onSelectPill,
  onToggleFilenameEdit,
  onConfirmOrSubmit,
  onEscape,
  onUndo,
  onMoveFuzzySelection,
  onFocusMainInput,
}: UseKeyboardFlowOptions) {
  useEffect(() => {
    if (!enabled) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      // Cmd/Ctrl + Z triggers global Undo
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "z") {
        // Keep standard undo inside active text input if text is typed, otherwise trigger file undo
        const active = document.activeElement as HTMLElement | null;
        const isTypingNonEmpty =
          active?.tagName === "INPUT" && (active as HTMLInputElement).value.length > 0;
        if (!isTypingNonEmpty) {
          e.preventDefault();
          onUndo();
          return;
        }
      }

      if (e.key === "Escape") {
        e.preventDefault();
        onEscape();
        return;
      }

      if (e.key === "Tab") {
        if (mode === "ask" || mode === "route" || mode === "fuzzy") {
          e.preventDefault();
          onToggleFilenameEdit();
        }
        return;
      }

      if (e.key === "Enter") {
        if (mode !== "idle" && mode !== "onboarding") {
          e.preventDefault();
          onConfirmOrSubmit();
        }
        return;
      }

      if (isEditingFilename) {
        return;
      }

      if (mode === "fuzzy" && fuzzyResultCount > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          onMoveFuzzySelection(1);
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          onMoveFuzzySelection(-1);
          return;
        }
      }

      // 1-4 quick pill selection when the active text input is empty
      if (
        (mode === "ask" || mode === "route" || mode === "fuzzy") &&
        inputValue.length === 0 &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey
      ) {
        const idx = Number(e.key) - 1;
        if (idx >= 0 && idx < Math.min(optionCount, 4)) {
          e.preventDefault();
          onSelectPill(idx);
          return;
        }
      }

      // Auto-focus main input when user begins typing any printable character
      if (
        (mode === "ask" || mode === "route" || mode === "fuzzy") &&
        e.key.length === 1 &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey
      ) {
        const active = document.activeElement as HTMLElement | null;
        if (!active || active.tagName !== "INPUT") {
          onFocusMainInput();
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    enabled,
    mode,
    inputValue,
    optionCount,
    isEditingFilename,
    fuzzyResultCount,
    onSelectPill,
    onToggleFilenameEdit,
    onConfirmOrSubmit,
    onEscape,
    onUndo,
    onMoveFuzzySelection,
    onFocusMainInput,
  ]);
}
