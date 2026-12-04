import {
  File,
  FileArchive,
  FileCode,
  FileSpreadsheet,
  FileText,
  Film,
  Image,
  Music,
  Settings,
} from "lucide-react";
import type { FileMetadata } from "../types";

interface FileHeaderProps {
  file: FileMetadata | null;
  currentIndex: number;
  totalFiles: number;
  isThinking: boolean;
  isOfflineMode: boolean;
  ollamaReady: boolean;
  titleOverride?: string;
  subtitleOverride?: string;
  onOpenSettings: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${Math.round(kb)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

function renderFileIcon(ext: string | null) {
  const lower = (ext || "").toLowerCase();
  const cls = "w-4 h-4 shrink-0 text-[var(--fold-text-muted)]";

  if (["png", "jpg", "jpeg", "webp", "gif", "svg", "heic"].includes(lower)) {
    return <Image className={cls} strokeWidth={1.5} />;
  }
  if (["csv", "xlsx", "xls", "ods", "numbers"].includes(lower)) {
    return <FileSpreadsheet className={cls} strokeWidth={1.5} />;
  }
  if (["zip", "tar", "gz", "7z", "rar", "dmg"].includes(lower)) {
    return <FileArchive className={cls} strokeWidth={1.5} />;
  }
  if (["mp4", "mov", "mkv", "avi", "webm"].includes(lower)) {
    return <Film className={cls} strokeWidth={1.5} />;
  }
  if (["mp3", "wav", "flac", "m4a", "aac"].includes(lower)) {
    return <Music className={cls} strokeWidth={1.5} />;
  }
  if (
    ["ts", "tsx", "js", "rs", "py", "json", "toml", "yaml", "yml", "md"].includes(lower)
  ) {
    return <FileCode className={cls} strokeWidth={1.5} />;
  }
  if (["pdf", "doc", "docx", "txt", "rtf", "pages"].includes(lower)) {
    return <FileText className={cls} strokeWidth={1.5} />;
  }
  return <File className={cls} strokeWidth={1.5} />;
}

export function FileHeader({
  file,
  currentIndex,
  totalFiles,
  isThinking,
  isOfflineMode,
  ollamaReady,
  titleOverride,
  subtitleOverride,
  onOpenSettings,
}: FileHeaderProps) {
  const statusColor = isThinking
    ? "bg-[var(--fold-accent)] animate-pulse"
    : !isOfflineMode && ollamaReady
      ? "bg-[#30d158]"
      : "bg-[#ff9f0a]";

  const statusTitle = isThinking
    ? "Local LLM thinking..."
    : !isOfflineMode && ollamaReady
      ? "Ollama ready"
      : "Offline Fuzzy Mode";

  return (
    <header
      data-tauri-drag-region
      className="h-[38px] px-3 flex items-center justify-between gap-2 border-b border-[var(--fold-divider)]"
    >
      <div
        data-tauri-drag-region
        className="flex items-center gap-2 min-w-0 flex-1"
      >
        {file ? (
          renderFileIcon(file.extension)
        ) : (
          <File className="w-3.5 h-3.5 shrink-0 text-[var(--fold-text-muted)]" strokeWidth={1.5} />
        )}
        <span className="text-[12.5px] font-medium truncate text-[var(--fold-text)]">
          {titleOverride ?? file?.file_name ?? "Fold"}
        </span>
        {(file || subtitleOverride) && (
          <span className="shrink-0 px-1.5 py-0.5 rounded-full text-[10.5px] bg-[var(--fold-pill)] text-[var(--fold-text-muted)]">
            {subtitleOverride ?? formatBytes(file!.size_bytes)}
          </span>
        )}
      </div>

      <div className="flex items-center gap-2 shrink-0">
        {totalFiles > 1 && (
          <span className="px-1.5 py-0.5 rounded-full text-[10.5px] font-medium bg-[var(--fold-pill)] text-[var(--fold-text-muted)]">
            {currentIndex + 1}/{totalFiles}
          </span>
        )}

        <span
          title={statusTitle}
          className={`w-2 h-2 rounded-full transition-colors ${statusColor}`}
        />

        <button
          type="button"
          onClick={onOpenSettings}
          title="Preferences"
          className="p-1 rounded-md text-[var(--fold-text-dim)] hover:text-[var(--fold-text)] hover:bg-[var(--fold-pill)] transition-colors cursor-pointer"
        >
          <Settings className="w-3.5 h-3.5" strokeWidth={1.5} />
        </button>
      </div>
    </header>
  );
}
