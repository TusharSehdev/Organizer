import { useEffect, useRef } from "react";

interface PathPreviewBarProps {
  destinationDir: string;
  filename: string;
  existingFolders: string[];
  isEditingFilename: boolean;
  onStartFilenameEdit: () => void;
  onFilenameChange: (name: string) => void;
  onFinishFilenameEdit: () => void;
  actionHint: string;
}

function middleTruncate(text: string, maxLen: number): string {
  if (text.length <= maxLen) return text;
  const keep = Math.floor((maxLen - 3) / 2);
  return `${text.slice(0, keep)}...${text.slice(text.length - keep)}`;
}

export function PathPreviewBar({
  destinationDir,
  filename,
  existingFolders,
  isEditingFilename,
  onStartFilenameEdit,
  onFilenameChange,
  onFinishFilenameEdit,
  actionHint,
}: PathPreviewBarProps) {
  const renameInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (isEditingFilename) {
      renameInputRef.current?.focus();
      const dot = filename.lastIndexOf(".");
      if (dot > 0) {
        renameInputRef.current?.setSelectionRange(0, dot);
      } else {
        renameInputRef.current?.select();
      }
    }
  }, [isEditingFilename]);

  const segments = destinationDir
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean);

  // Determine which prefix folders do not exist yet in Archive Root
  const segmentItems = segments.map((seg, i) => {
    const prefix = segments.slice(0, i + 1).join("/");
    const exists = existingFolders.some(
      (f) => f.toLowerCase() === prefix.toLowerCase()
    );
    return { seg, isNew: !exists };
  });

  const dirSummary = segmentItems.map((s) => s.seg).join(" / ");
  const hasNewFolder = segmentItems.some((s) => s.isNew);

  return (
    <footer className="h-[34px] px-3 flex items-center justify-between gap-2 bg-[var(--fold-footer)] border-t border-[var(--fold-divider)] rounded-b-[14px]">
      <div className="flex items-center gap-1 min-w-0 flex-1 font-mono-path text-[11px] text-[var(--fold-text-muted)]">
        <span className="shrink-0 text-[var(--fold-text-dim)]">Archive</span>
        {segmentItems.length > 0 && (
          <>
            <span className="shrink-0 text-[var(--fold-text-dim)]">/</span>
            {dirSummary.length > 16 ? (
              <span className="truncate" title={dirSummary}>
                {middleTruncate(dirSummary, 16)}
              </span>
            ) : (
              <span className="flex items-center gap-1 truncate">
                {segmentItems.map((item, idx) => (
                  <span key={`${idx}-${item.seg}`} className="inline-flex items-center gap-1">
                    {idx > 0 && <span className="text-[var(--fold-text-dim)]">/</span>}
                    <span
                      className={
                        item.isNew
                          ? "text-[var(--fold-text)]"
                          : "text-[var(--fold-text-muted)]"
                      }
                    >
                      {item.seg}
                    </span>
                    {item.isNew && (
                      <span
                        title="New folder will be created"
                        className="px-1 rounded text-[9.5px] leading-tight bg-[var(--fold-accent-soft)] text-[var(--fold-accent)]"
                      >
                        +
                      </span>
                    )}
                  </span>
                ))}
              </span>
            )}
            {dirSummary.length > 16 && hasNewFolder && (
              <span
                title="New folder will be created"
                className="px-1 rounded text-[9.5px] leading-tight bg-[var(--fold-accent-soft)] text-[var(--fold-accent)] shrink-0"
              >
                +
              </span>
            )}
          </>
        )}
        <span className="shrink-0 text-[var(--fold-text-dim)]">/</span>

        {isEditingFilename ? (
          <input
            ref={renameInputRef}
            type="text"
            value={filename}
            onChange={(e) => onFilenameChange(e.target.value)}
            onBlur={onFinishFilenameEdit}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === "Tab") {
                e.preventDefault();
                e.stopPropagation();
                onFinishFilenameEdit();
              }
            }}
            className="min-w-[90px] flex-1 bg-[var(--fold-pill)] border border-[var(--fold-accent)]/60 rounded px-1 py-0.5 text-[11px] font-mono-path text-[var(--fold-text)] outline-none"
          />
        ) : (
          <button
            type="button"
            onClick={onStartFilenameEdit}
            title="Click or press Tab to rename"
            className="truncate text-left text-[var(--fold-text)] hover:text-[var(--fold-accent)] transition-colors cursor-text"
          >
            {middleTruncate(filename, 18)}
          </button>
        )}
      </div>

      <div className="flex items-center gap-1.5 shrink-0 text-[10.5px] text-[var(--fold-text-dim)]">
        <span className="inline-flex items-center gap-1">
          <span className="keycap">↵</span>
          <span>{isEditingFilename ? "Save" : actionHint}</span>
        </span>
        <span className="keycap">Esc</span>
      </div>
    </footer>
  );
}
