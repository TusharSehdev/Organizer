import { useMemo, type RefObject } from "react";
import { Folder, FolderPlus } from "lucide-react";
import type { FolderSuggestion } from "../types";
import { BatchToggle } from "./QuestionPanel";

interface FuzzyFallbackProps {
  folders: string[];
  suggestions: FolderSuggestion[];
  query: string;
  selectedIndex: number;
  onQueryChange: (q: string) => void;
  onSelectFolder: (folder: string) => void;
  onConfirmFolder: (folder: string) => void;
  inputRef: RefObject<HTMLInputElement | null>;
  reason?: string;
  totalFiles: number;
  currentIndex: number;
  applyToBatch: boolean;
  onToggleBatchMode: (applyAll: boolean) => void;
}

export interface FuzzyMatchItem {
  path: string;
  isNew: boolean;
}

function fuzzyScore(query: string, candidate: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const c = candidate.toLowerCase();

  if (c === q) return 1000;
  if (c.startsWith(q)) return 600 - c.length;
  if (c.includes(q)) return 400 - c.indexOf(q);

  let qi = 0;
  let score = 0;
  let consecutive = 0;
  for (let ci = 0; ci < c.length && qi < q.length; ci++) {
    if (c[ci] === q[qi]) {
      qi++;
      consecutive++;
      score += 10 + consecutive * 4;
    } else {
      consecutive = 0;
    }
  }
  return qi === q.length ? score : -1;
}

export function computeFuzzyMatches(
  folders: string[],
  query: string,
  suggestions: FolderSuggestion[] = []
): FuzzyMatchItem[] {
  const trimmed = query.trim().replace(/^[/\\]+|[/\\]+$/g, "");

  if (trimmed.length === 0 && suggestions.length > 0) {
    const merged: FuzzyMatchItem[] = suggestions.map((s) => ({
      path: s.path,
      isNew: s.is_new,
    }));
    for (const f of folders) {
      if (!merged.some((m) => m.path.toLowerCase() === f.toLowerCase())) {
        merged.push({ path: f, isNew: false });
      }
      if (merged.length >= 6) break;
    }
    return merged;
  }

  const scored = folders
    .map((f) => ({ path: f, score: fuzzyScore(trimmed, f) }))
    .filter((item) => item.score >= 0)
    .sort((a, b) => b.score - a.score || a.path.localeCompare(b.path))
    .slice(0, 6)
    .map((item) => ({ path: item.path, isNew: false }));

  if (
    trimmed.length > 0 &&
    !folders.some((f) => f.toLowerCase() === trimmed.toLowerCase())
  ) {
    scored.push({ path: trimmed, isNew: true });
  }

  if (scored.length === 0 && trimmed.length === 0) {
    return [{ path: "", isNew: false }];
  }

  return scored;
}

export function FuzzyFallback({
  folders,
  suggestions,
  query,
  selectedIndex,
  onQueryChange,
  onSelectFolder,
  onConfirmFolder,
  inputRef,
  reason,
  totalFiles,
  currentIndex,
  applyToBatch,
  onToggleBatchMode,
}: FuzzyFallbackProps) {
  const matches = useMemo(
    () => computeFuzzyMatches(folders, query, suggestions),
    [folders, query, suggestions]
  );

  return (
    <div className="px-3.5 py-2.5 flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[10.5px] font-medium text-[#ff9f0a]">
          Suggested & Fuzzy Folders
        </span>
        {reason && (
          <span className="text-[10px] text-[var(--fold-text-dim)] truncate max-w-[190px]">
            {reason}
          </span>
        )}
      </div>

      <input
        ref={inputRef}
        type="text"
        value={query}
        onChange={(e) => onQueryChange(e.target.value)}
        placeholder="Search or type new folder (e.g. Finance/2026)..."
        className="w-full bg-transparent border-0 outline-none text-[12.5px] text-[var(--fold-text)] placeholder:text-[var(--fold-text-dim)] py-0.5"
      />

      <div className="max-h-[104px] overflow-y-auto scrollbar-none flex flex-col gap-1 pr-0.5">
        {matches.map((item, idx) => {
          const isSelected = idx === selectedIndex;
          const display = item.path || "Archive Root";
          return (
            <button
              key={`${item.isNew ? "new" : "dir"}-${item.path}`}
              type="button"
              onMouseEnter={() => onSelectFolder(item.path)}
              onClick={() => onConfirmFolder(item.path)}
              className={`w-full flex items-center justify-between px-2 py-1 rounded-lg text-[12px] text-left transition-colors cursor-pointer ${
                isSelected
                  ? "bg-[var(--fold-accent-soft)] text-[var(--fold-text)]"
                  : "hover:bg-[var(--fold-pill)] text-[var(--fold-text-muted)]"
              }`}
            >
              <span className="flex items-center gap-1.5 min-w-0">
                {query.length === 0 && idx < 4 && (
                  <span className="keycap shrink-0">{idx + 1}</span>
                )}
                {item.isNew ? (
                  <FolderPlus
                    className="w-3.5 h-3.5 shrink-0 text-[var(--fold-accent)]"
                    strokeWidth={1.5}
                  />
                ) : (
                  <Folder
                    className="w-3.5 h-3.5 shrink-0 text-[var(--fold-text-muted)]"
                    strokeWidth={1.5}
                  />
                )}
                <span className="truncate font-mono-path text-[11.5px]">
                  {display}
                </span>
              </span>
              {item.isNew && (
                <span className="ml-2 shrink-0 px-1.5 py-0.2 rounded text-[9.5px] font-medium bg-[var(--fold-accent-soft)] text-[var(--fold-accent)]">
                  + new
                </span>
              )}
            </button>
          );
        })}
      </div>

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
