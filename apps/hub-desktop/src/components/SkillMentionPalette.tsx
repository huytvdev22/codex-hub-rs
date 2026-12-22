import { useEffect, useRef } from "react";
import { Box } from "lucide-react";
import { SkillsSnapshot } from "../lib/api";

export type SkillMentionItem = SkillsSnapshot["skills"][number];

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
  if (src.includes("project") || src.includes("workspace")) return "Workspace";
  return "Local file";
}

export function SkillMentionPalette({
  skills,
  activeIndex,
  query,
  isVi,
  onHover,
  onSelect,
}: {
  skills: SkillMentionItem[];
  activeIndex: number;
  query: string;
  isVi: boolean;
  onHover: (idx: number) => void;
  onSelect: (skill: SkillMentionItem) => void;
}) {
  const activeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);

  // Không chắn màn hình khi người dùng gõ `$100` hoặc `$HOME` không khớp skill nào.
  if (query.length > 0 && skills.length === 0) return null;

  return (
    <div
      className="skill-mention-palette"
      role="listbox"
      aria-label={isVi ? "Chọn kỹ năng ($)" : "Mention skill ($)"}
    >
      {skills.length === 0 ? (
        <div className="skill-mention-empty">
          {isVi
            ? "Chưa có kỹ năng nào được bật (Settings → Skills)"
            : "No enabled skills (Settings → Skills)"}
        </div>
      ) : (
        <div className="skill-mention-list">
          {skills.map((sk, idx) => {
            const isActive = idx === activeIndex;
            return (
              <button
                key={sk.id}
                ref={isActive ? activeRef : null}
                type="button"
                role="option"
                aria-selected={isActive}
                className={`skill-mention-item ${isActive ? "active" : ""}`}
                onMouseEnter={() => onHover(idx)}
                onMouseDown={(e) => {
                  // Ngăn blur textarea trước khi chèn `$skill-name`.
                  e.preventDefault();
                  onSelect(sk);
                }}
              >
                <Box size={14} className="skill-mention-icon" />
                <span className="skill-mention-name">{sk.name}</span>
                {sk.description && (
                  <span className="skill-mention-desc">{sk.description}</span>
                )}
                <span className="skill-mention-source">{formatSkillSourceLabel(sk)}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
