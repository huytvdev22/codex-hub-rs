import { memo } from "react";

interface FileIconMeta {
  bg?: string;
  fg: string;
  label?: string;
  glyph?:
    | "html"
    | "css"
    | "json"
    | "markdown"
    | "shell"
    | "image"
    | "rust"
    | "python"
    | "react"
    | "sql"
    | "git"
    | "config"
    | "text"
    | "lock"
    | "docker"
    | "pdf"
    | "yaml"
    | "swift"
    | "java"
    | "kotlin"
    | "go"
    | "xml";
}

function resolveFileIconMeta(rawName: string): FileIconMeta {
  const base = (rawName.trim().split(/[\\/]/).pop() ?? rawName).toLowerCase();

  // Nhận diện tệp đặc thù theo tên đầy đủ
  if (base === "cargo.toml" || base === "cargo.lock") {
    return { fg: "#de5d2b", glyph: "rust" };
  }
  if (base === "package.json" || base === "package-lock.json" || base === "tsconfig.json") {
    return { fg: "#d97706", glyph: "json" };
  }
  if (base === ".gitignore" || base === ".gitattributes" || base === ".gitmodules") {
    return { fg: "#f05032", glyph: "git" };
  }
  if (base === "dockerfile" || base.startsWith("dockerfile.") || base === "docker-compose.yml") {
    return { fg: "#2496ed", glyph: "docker" };
  }
  if (base === "makefile" || base === "cmakelists.txt") {
    return { fg: "#16a34a", glyph: "shell" };
  }
  if (base === ".env" || base.startsWith(".env.")) {
    return { fg: "#ca8a04", glyph: "config" };
  }
  if (base === "readme.md" || base === "changelog.md") {
    return { fg: "#2563eb", glyph: "markdown" };
  }

  const dotIdx = base.lastIndexOf(".");
  const ext = dotIdx !== -1 && dotIdx < base.length - 1 ? base.slice(dotIdx + 1) : "";

  switch (ext) {
    case "html":
    case "htm":
      return { fg: "#e34f26", glyph: "html" };
    case "xml":
      return { fg: "#ea580c", glyph: "xml" };
    case "svg":
      return { fg: "#d97706", glyph: "image" };
    case "css":
      return { fg: "#2563eb", glyph: "css" };
    case "scss":
    case "sass":
    case "less":
      return { fg: "#cf649a", glyph: "css" };
    case "js":
    case "mjs":
    case "cjs":
      return { bg: "#f7df1e", fg: "#1e1e1e", label: "JS" };
    case "jsx":
      return { fg: "#06b6d4", glyph: "react" };
    case "ts":
    case "mts":
    case "cts":
      return { bg: "#3178c6", fg: "#ffffff", label: "TS" };
    case "tsx":
      return { fg: "#0ea5e9", glyph: "react" };
    case "rs":
      return { fg: "#de5d2b", glyph: "rust" };
    case "java":
      return { fg: "#e76f00", glyph: "java" };
    case "kt":
    case "kts":
      return { fg: "#7f52ff", glyph: "kotlin" };
    case "go":
      return { fg: "#00add8", glyph: "go" };
    case "py":
      return { fg: "#3776ab", glyph: "python" };
    case "c":
    case "h":
      return { bg: "#5c6bc0", fg: "#ffffff", label: "C" };
    case "cpp":
    case "cc":
    case "cxx":
    case "hpp":
    case "hh":
      return { bg: "#00599c", fg: "#ffffff", label: "C+" };
    case "swift":
      return { fg: "#f05138", glyph: "swift" };
    case "json":
    case "jsonc":
      return { fg: "#d97706", glyph: "json" };
    case "toml":
      return { fg: "#64748b", glyph: "config" };
    case "yml":
    case "yaml":
      return { fg: "#e11d48", glyph: "yaml" };
    case "sql":
    case "db":
    case "sqlite":
      return { fg: "#0891b2", glyph: "sql" };
    case "sh":
    case "zsh":
    case "bash":
    case "ps1":
    case "bat":
    case "cmd":
      return { fg: "#16a34a", glyph: "shell" };
    case "md":
    case "mdx":
      return { fg: "#3b82f6", glyph: "markdown" };
    case "png":
    case "jpg":
    case "jpeg":
    case "webp":
    case "gif":
    case "ico":
    case "bmp":
      return { fg: "#a855f7", glyph: "image" };
    case "pdf":
      return { fg: "#dc2626", glyph: "pdf" };
    case "lock":
      return { fg: "#64748b", glyph: "lock" };
    default:
      return { fg: "currentColor", glyph: "text" };
  }
}

export const FileTypeIcon = memo(function FileTypeIcon({
  name,
  size = 14,
  className = "",
}: {
  name: string;
  size?: number;
  className?: string;
}) {
  const meta = resolveFileIconMeta(name);
  const cls = `file-type-icon ${className}`.trim();

  if (meta.label && meta.bg) {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className={cls}
        aria-hidden="true"
        style={{ flexShrink: 0 }}
      >
        <rect x="1" y="1" width="14" height="14" rx="2.5" fill={meta.bg} />
        <text
          x="8"
          y="11.4"
          textAnchor="middle"
          fontSize={meta.label.length > 1 ? "7.4" : "8.8"}
          fontWeight="800"
          fontFamily="ui-sans-serif, system-ui, -apple-system, sans-serif"
          fill={meta.fg}
        >
          {meta.label}
        </text>
      </svg>
    );
  }

  switch (meta.glyph) {
    case "html":
    case "xml":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M5.4 4.2 2 8l3.4 3.8M10.6 4.2 14 8l-3.4 3.8M9 3.2 7 12.8" stroke={meta.fg} strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "css":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M6.3 2.5 4.9 13.5M11.1 2.5 9.7 13.5M3 5.8h10.4M2.6 10.2H13" stroke={meta.fg} strokeWidth="1.6" strokeLinecap="round" fill="none" />
        </svg>
      );
    case "json":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M5.6 2.8c-1.4 0-1.6.9-1.6 2v1.6c0 .8-.5 1.3-1.4 1.6.9.3 1.4.8 1.4 1.6v1.6c0 1.1.2 2 1.6 2M10.4 2.8c1.4 0 1.6.9 1.6 2v1.6c0 .8.5 1.3 1.4 1.6-.9.3-1.4.8-1.4 1.6v1.6c0 1.1-.2 2-1.6 2" stroke={meta.fg} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "react":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="1.4" fill={meta.fg} />
          <ellipse cx="8" cy="8" rx="6.2" ry="2.4" stroke={meta.fg} strokeWidth="1.1" fill="none" />
          <ellipse cx="8" cy="8" rx="6.2" ry="2.4" transform="rotate(60 8 8)" stroke={meta.fg} strokeWidth="1.1" fill="none" />
          <ellipse cx="8" cy="8" rx="6.2" ry="2.4" transform="rotate(120 8 8)" stroke={meta.fg} strokeWidth="1.1" fill="none" />
        </svg>
      );
    case "rust":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="5.3" stroke={meta.fg} strokeWidth="1.8" fill="none" strokeDasharray="2.1 1.4" />
          <circle cx="8" cy="8" r="2.7" fill={meta.fg} />
          <text x="8" y="9.8" textAnchor="middle" fontSize="5.2" fontWeight="800" fill="#ffffff" fontFamily="ui-sans-serif, system-ui">R</text>
        </svg>
      );
    case "python":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M8 2C5.7 2 5.4 3 5.4 4.2V6h4.2v.8H4.2C2.9 6.8 2 7.8 2 9.4s.9 2.6 2.2 2.6H5V10.4c0-1.2.9-2.1 2.2-2.1h2.9c1 0 1.7-.7 1.7-1.7V4.2C11.8 3 10.6 2 8 2Z" fill="#3776ab" />
          <path d="M8 14c2.3 0 2.6-1 2.6-2.2V10H6.4v-.8h5.4c1.3 0 2.2-1 2.2-2.6S13.1 4 11.8 4H11v1.6c0 1.2-.9 2.1-2.2 2.1H5.9c-1 0-1.7.7-1.7 1.7v2.4C4.2 13 5.4 14 8 14Z" fill="#ffd43b" />
          <circle cx="6.7" cy="3.9" r="0.6" fill="#ffffff" />
          <circle cx="9.3" cy="12.1" r="0.6" fill="#1e293b" />
        </svg>
      );
    case "java":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M4 7.5h7v2.8a3.2 3.2 0 0 1-3.2 3.2H7.2A3.2 3.2 0 0 1 4 10.3V7.5Z" stroke={meta.fg} strokeWidth="1.4" fill="none" />
          <path d="M11 8.2h1.3a1.6 1.6 0 0 1 0 3.2H11M6.3 5.2c.5-.7.5-1.4 0-2.1M8.8 5.2c.5-.7.5-1.4 0-2.1" stroke={meta.fg} strokeWidth="1.3" strokeLinecap="round" fill="none" />
        </svg>
      );
    case "kotlin":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M2.5 2.5h11L8 8l5.5 5.5h-11v-11Z" fill={meta.fg} />
        </svg>
      );
    case "go":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="1" y="2.5" width="14" height="11" rx="3" fill={meta.fg} />
          <text x="8" y="10.4" textAnchor="middle" fontSize="6.7" fontWeight="800" fill="#ffffff" fontFamily="ui-sans-serif, system-ui">GO</text>
        </svg>
      );
    case "swift":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="1.5" y="1.5" width="13" height="13" rx="3" fill={meta.fg} />
          <path d="M4.2 10.6c2.2 1.2 4.9 1.2 6.8-.4-1.3.1-2.5-.5-3.4-1.5 1.3.3 2.5.1 3.5-.5-1.7-1.1-3-2.7-3.7-4.5.9 1.3 2.2 2.4 3.6 3.1-1.3-1.8-2.2-2.7-2.2-2.7" stroke="#ffffff" strokeWidth="1.1" strokeLinecap="round" fill="none" />
        </svg>
      );
    case "markdown":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="1" y="3" width="14" height="10" rx="2" stroke={meta.fg} strokeWidth="1.3" fill="none" />
          <path d="M3.6 10.3V5.7L5.6 8l2-2.3v4.6M10.8 5.7v4.4M9.4 8.7l1.4 1.5 1.4-1.5" stroke={meta.fg} strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "shell":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke={meta.fg} strokeWidth="1.3" fill="none" />
          <path d="M4.5 6.2 7 8l-2.5 1.8M8.3 10h3" stroke={meta.fg} strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "sql":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <ellipse cx="8" cy="4.2" rx="4.8" ry="1.8" stroke={meta.fg} strokeWidth="1.3" fill="none" />
          <path d="M3.2 4.2v7.6c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8V4.2M3.2 8c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8" stroke={meta.fg} strokeWidth="1.3" fill="none" />
        </svg>
      );
    case "yaml":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M3 4.2h4M5 4.2v7.6M9.2 4.2l1.8 3.6 1.8-3.6M11 7.8v4" stroke={meta.fg} strokeWidth="1.45" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "image":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="2" y="2.5" width="12" height="11" rx="2" stroke={meta.fg} strokeWidth="1.3" fill="none" />
          <circle cx="5.6" cy="6" r="1.2" fill={meta.fg} />
          <path d="M2.8 12 6.5 8.5l2.3 2.2 2.1-2 2.3 2.6" stroke={meta.fg} strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </svg>
      );
    case "git":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="3.5" y="3.5" width="9" height="9" rx="1.6" transform="rotate(45 8 8)" fill={meta.fg} />
          <circle cx="8" cy="6" r="1" fill="#fff" />
          <circle cx="8" cy="10.2" r="1" fill="#fff" />
          <path d="M8 6v4.2" stroke="#fff" strokeWidth="1.1" />
        </svg>
      );
    case "docker":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="3" y="6" width="2.2" height="2" fill={meta.fg} rx="0.3" />
          <rect x="5.8" y="6" width="2.2" height="2" fill={meta.fg} rx="0.3" />
          <rect x="8.6" y="6" width="2.2" height="2" fill={meta.fg} rx="0.3" />
          <rect x="5.8" y="3.6" width="2.2" height="2" fill={meta.fg} rx="0.3" />
          <path d="M2 8.7h11.3c-.4 2.5-2.1 4.1-5.2 4.1-3.3 0-5.4-1.4-6.1-4.1Z" fill={meta.fg} />
        </svg>
      );
    case "pdf":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="2" y="1.5" width="12" height="13" rx="2" fill={meta.fg} />
          <text x="8" y="10.3" textAnchor="middle" fontSize="5.4" fontWeight="800" fill="#fff" fontFamily="ui-sans-serif, system-ui">PDF</text>
        </svg>
      );
    case "lock":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <rect x="3.5" y="7" width="9" height="6.5" rx="1.5" stroke={meta.fg} strokeWidth="1.3" fill="none" />
          <path d="M5.5 7V5.2a2.5 2.5 0 0 1 5 0V7" stroke={meta.fg} strokeWidth="1.3" fill="none" />
        </svg>
      );
    case "config":
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="2.2" stroke={meta.fg} strokeWidth="1.4" fill="none" />
          <path d="M8 2v1.8M8 12.2V14M2 8h1.8M12.2 8H14M3.8 3.8 5 5M11 11l1.2 1.2M12.2 3.8 11 5M5 11l-1.2 1.2" stroke={meta.fg} strokeWidth="1.3" strokeLinecap="round" />
        </svg>
      );
    default:
      return (
        <svg width={size} height={size} viewBox="0 0 16 16" className={cls} aria-hidden="true" style={{ flexShrink: 0 }}>
          <path d="M4 2.2h5.2L12.5 5.5V13.2a.8.8 0 0 1-.8.8H4a.8.8 0 0 1-.8-.8V3a.8.8 0 0 1 .8-.8Z" stroke={meta.fg} strokeWidth="1.25" fill="none" opacity="0.75" />
          <path d="M5.5 7.5h5M5.5 10h3.6" stroke={meta.fg} strokeWidth="1.2" strokeLinecap="round" opacity="0.75" />
        </svg>
      );
  }
});
