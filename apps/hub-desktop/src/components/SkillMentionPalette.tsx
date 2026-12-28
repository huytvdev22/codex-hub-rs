import { useEffect, useRef } from "react";
import { Box, Plug } from "lucide-react";
import { McpServer, SkillsSnapshot } from "../lib/api";

export type SkillMentionItem = SkillsSnapshot["skills"][number];

export type DollarMentionEntry =
  | {
      kind: "skill";
      id: string;
      name: string;
      description: string;
      badge: string;
      skill: SkillMentionItem;
    }
  | {
      kind: "mcp";
      id: string;
      name: string;
      description: string;
      badge: string;
      server: McpServer;
    };

export type InlineMentionSegment =
  | { kind: "text"; value: string }
  | { kind: "skill"; value: string; canonicalName: string }
  | { kind: "mcp"; value: string; canonicalName: string };

export interface ActiveSkillMention {
  start: number;
  end: number;
  query: string;
}

function foldVi(input: string): string {
  return input
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d");
}

/**
 * Phát hiện token `$...` đang gõ ngay trước con trỏ (ở đầu dòng hoặc sau khoảng trắng).
 */
export function findActiveSkillMention(
  text: string,
  caretPos: number,
): ActiveSkillMention | null {
  const safeCaret = Math.max(0, Math.min(caretPos, text.length));
  const before = text.slice(0, safeCaret);
  const match = before.match(/(?:^|\s)\$([^\s$]*)$/);
  if (!match) return null;
  const query = match[1] ?? "";
  const start = safeCaret - query.length - 1;
  return { start, end: safeCaret, query };
}

/**
 * Lọc danh sách skill đã bật theo tên, mô tả hoặc nguồn (bỏ dấu Tiếng Việt).
 */
export function filterSkillMentions(
  skills: SkillMentionItem[],
  query: string,
): SkillMentionItem[] {
  const q = foldVi(query.trim());
  if (!q) return skills;
  const starts: SkillMentionItem[] = [];
  const contains: SkillMentionItem[] = [];
  for (const sk of skills) {
    const nameFold = foldVi(sk.name);
    const descFold = foldVi(sk.description || "");
    const srcFold = foldVi(sk.source || "");
    if (nameFold.startsWith(q)) {
      starts.push(sk);
    } else if (nameFold.includes(q) || descFold.includes(q) || srcFold.includes(q)) {
      contains.push(sk);
    }
  }
  return [...starts, ...contains];
}

/**
 * Quét tất cả token `$skill-name` hợp lệ trong tin nhắn để gửi `skillNames` xuống backend.
 */
export function extractMentionedSkills(
  text: string,
  enabledSkills: SkillMentionItem[],
): string[] {
  if (!text.includes("$") || enabledSkills.length === 0) return [];
  const byLower = new Map<string, string>();
  for (const sk of enabledSkills) {
    byLower.set(sk.name.toLowerCase(), sk.name);
  }
  const found: string[] = [];
  const seen = new Set<string>();
  const re = /(?:^|\s)\$([A-Za-z0-9._-]+)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const token = m[1]?.toLowerCase();
    if (!token) continue;
    const canonical = byLower.get(token);
    if (canonical && !seen.has(canonical)) {
      seen.add(canonical);
      found.push(canonical);
    }
  }
  return found;
}

export function formatSkillSourceLabel(sk: SkillMentionItem): string {
  const src = (sk.source || "").toLowerCase();
  if (sk.bundled || src.includes("bundled")) return "Built-in";
  if (src === "project" || src.includes("project")) return "Project";
  if (src.includes("workspace")) return "Workspace";
  return "Local file";
}

export function buildDollarMentionEntries(
  skills: SkillMentionItem[],
  mcpServers: McpServer[],
): DollarMentionEntry[] {
  const out: DollarMentionEntry[] = skills.map((sk) => ({
    kind: "skill",
    id: `skill:${sk.id}`,
    name: sk.name,
    description: sk.description || "",
    badge: formatSkillSourceLabel(sk),
    skill: sk,
  }));
  for (const srv of mcpServers) {
    if (!srv.enabled || srv.policy === "deny") continue;
    out.push({
      kind: "mcp",
      id: `mcp:${srv.name}`,
      name: srv.name,
      description: srv.url || srv.command || srv.transport,
      badge: srv.transport === "http" ? "MCP · HTTP" : "MCP · stdio",
      server: srv,
    });
  }
  return out;
}

/**
 * Lọc danh sách `$skill` & `$mcp` theo tên, mô tả hoặc badge (bỏ dấu Tiếng Việt).
 */
export function filterDollarMentions(
  entries: DollarMentionEntry[],
  query: string,
): DollarMentionEntry[] {
  const q = foldVi(query.trim());
  if (!q) return entries;
  const starts: DollarMentionEntry[] = [];
  const contains: DollarMentionEntry[] = [];
  for (const entry of entries) {
    const nameFold = foldVi(entry.name);
    const descFold = foldVi(entry.description);
    const badgeFold = foldVi(entry.badge);
    if (nameFold.startsWith(q)) {
      starts.push(entry);
    } else if (nameFold.includes(q) || descFold.includes(q) || badgeFold.includes(q)) {
      contains.push(entry);
    }
  }
  return [...starts, ...contains];
}

/**
 * Tách chuỗi văn bản thành các đoạn text thường, `$skill` và `$mcp` hợp lệ.
 * Không bôi nhầm `$100`, `$HOME`, `$PATH`.
 */
export function tokenizeInlineMentions(
  text: string,
  skillNames: ReadonlyMap<string, string>,
  mcpNames: ReadonlyMap<string, string>,
): InlineMentionSegment[] {
  if (!text.includes("$") || (skillNames.size === 0 && mcpNames.size === 0)) {
    return [{ kind: "text", value: text }];
  }
  const out: InlineMentionSegment[] = [];
  const pushText = (chunk: string) => {
    if (!chunk) return;
    const prev = out[out.length - 1];
    if (prev && prev.kind === "text") {
      prev.value += chunk;
    } else {
      out.push({ kind: "text", value: chunk });
    }
  };
  const re = /(^|[\s([{"'“‘])\$([A-Za-z0-9._-]+)/g;
  let lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const prefix = m[1] ?? "";
    const tokenName = m[2] ?? "";
    const tokenStart = m.index + prefix.length;
    if (tokenStart > lastIndex) {
      pushText(text.slice(lastIndex, tokenStart));
    }
    const lower = tokenName.toLowerCase();
    const skillCanonical = skillNames.get(lower);
    const mcpCanonical = mcpNames.get(lower);
    const rawToken = `$${tokenName}`;
    if (skillCanonical) {
      out.push({ kind: "skill", value: rawToken, canonicalName: skillCanonical });
    } else if (mcpCanonical) {
      out.push({ kind: "mcp", value: rawToken, canonicalName: mcpCanonical });
    } else {
      pushText(rawToken);
    }
    lastIndex = tokenStart + rawToken.length;
  }
  if (lastIndex < text.length) {
    pushText(text.slice(lastIndex));
  }
  return out;
}

export function SkillMentionPalette({
  entries,
  activeIndex,
  query,
  isVi,
  onHover,
  onSelect,
}: {
  entries: DollarMentionEntry[];
  activeIndex: number;
  query: string;
  isVi: boolean;
  onHover: (idx: number) => void;
  onSelect: (entry: DollarMentionEntry) => void;
}) {
  const activeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);

  // Không chắn màn hình khi người dùng gõ `$100` hoặc `$HOME` không khớp skill/MCP nào.
  if (query.length > 0 && entries.length === 0) return null;

  const skillEntries: Array<{ entry: DollarMentionEntry; flatIndex: number }> = [];
  const mcpEntries: Array<{ entry: DollarMentionEntry; flatIndex: number }> = [];
  entries.forEach((entry, flatIndex) => {
    if (entry.kind === "skill") skillEntries.push({ entry, flatIndex });
    else mcpEntries.push({ entry, flatIndex });
  });

  const renderEntry = ({ entry, flatIndex }: { entry: DollarMentionEntry; flatIndex: number }) => {
    const isActive = flatIndex === activeIndex;
    const isSkill = entry.kind === "skill";
    return (
      <button
        key={entry.id}
        ref={isActive ? activeRef : null}
        type="button"
        role="option"
        aria-selected={isActive}
        className={`skill-mention-item ${isActive ? "active" : ""}`}
        onMouseEnter={() => onHover(flatIndex)}
        onMouseDown={(e) => {
          // Ngăn blur textarea trước khi chèn `$name`.
          e.preventDefault();
          onSelect(entry);
        }}
      >
        {isSkill ? (
          <Box size={14} className="skill-mention-icon is-skill" />
        ) : (
          <Plug size={14} className="skill-mention-icon is-mcp" />
        )}
        <span className="skill-mention-name">{entry.name}</span>
        {entry.description && <span className="skill-mention-desc">{entry.description}</span>}
        <span className="skill-mention-source">{entry.badge}</span>
      </button>
    );
  };

  return (
    <div
      className="skill-mention-palette"
      role="listbox"
      aria-label={isVi ? "Chọn kỹ năng hoặc MCP ($)" : "Mention skill or MCP ($)"}
    >
      {entries.length === 0 ? (
        <div className="skill-mention-empty">
          {isVi
            ? "Chưa có kỹ năng hoặc MCP nào được bật (Settings → Skills / MCP)"
            : "No enabled skills or MCP servers (Settings → Skills / MCP)"}
        </div>
      ) : (
        <div className="skill-mention-list">
          {skillEntries.length > 0 && (
            <>
              <div className="context-mention-group-label">
                {isVi ? "KỸ NĂNG (SKILLS)" : "SKILLS"}
              </div>
              {skillEntries.map(renderEntry)}
            </>
          )}
          {mcpEntries.length > 0 && (
            <>
              <div className="context-mention-group-label">
                {isVi ? "MÁY CHỦ MCP" : "MCP SERVERS"}
              </div>
              {mcpEntries.map(renderEntry)}
            </>
          )}
        </div>
      )}
    </div>
  );
}
