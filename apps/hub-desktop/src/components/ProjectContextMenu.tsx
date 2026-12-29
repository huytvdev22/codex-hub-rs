import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Check,
  ChevronRight,
  Code2,
  Copy,
  FolderOpen,
  Pencil,
  Plus,
  Trash2,
  UserRound,
} from "lucide-react";
import { AgentIcon } from "./AgentIcon";
import { AgentProfileItem, AssistantProjectItem } from "../lib/api";

interface ProjectContextMenuProps {
  project: AssistantProjectItem;
  agents?: AgentProfileItem[];
  x: number;
  y: number;
  isVi: boolean;
  onClose: () => void;
  onNewChat: (project: AssistantProjectItem) => void;
  onOpenFiles: (project: AssistantProjectItem) => void;
  onRename: (project: AssistantProjectItem) => void;
  onChangeDefaultAgent?: (project: AssistantProjectItem, agentId: string | null) => void;
  onOpenIde: (project: AssistantProjectItem, ide: "finder" | "vscode" | "cursor") => void;
  onCopyPath: (project: AssistantProjectItem) => void;
  onRemove: (project: AssistantProjectItem) => void;
}

function revealLabel(isVi: boolean): string {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  if (/Win/i.test(ua)) return isVi ? "Mở trong Explorer" : "Reveal in Explorer";
  if (/Mac/i.test(ua)) return isVi ? "Mở trong Finder" : "Reveal in Finder";
  return isVi ? "Mở trong thư mục" : "Reveal in File Manager";
}

export function ProjectContextMenu({
  project,
  agents = [],
  x,
  y,
  isVi,
  onClose,
  onNewChat,
  onOpenFiles,
  onRename,
  onChangeDefaultAgent,
  onOpenIde,
  onCopyPath,
  onRemove,
}: ProjectContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: x, top: y });
  const [openWithOpen, setOpenWithOpen] = useState(false);
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);
  const [flipSubLeft, setFlipSubLeft] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(pad, Math.min(x, vw - rect.width - pad));
    const top = Math.max(pad, Math.min(y, vh - rect.height - pad));
    setPos({ left, top });
    setFlipSubLeft(left + rect.width + 204 > vw - pad);
  }, [x, y]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    const onScrollOrResize = () => onClose();

    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onScrollOrResize);
    window.addEventListener("scroll", onScrollOrResize, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onScrollOrResize);
      window.removeEventListener("scroll", onScrollOrResize, true);
    };
  }, [onClose]);

  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenWithOpen(false)}
        onClick={() => {
          onNewChat(project);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Plus size={15} />
          <span>{isVi ? "Tạo chat mới trong project" : "New chat in project"}</span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenWithOpen(false)}
        onClick={() => {
          onOpenFiles(project);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <FolderOpen size={15} />
          <span>{isVi ? "Mở tệp dự án" : "Open project files"}</span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => {
          setOpenWithOpen(false);
          setAgentMenuOpen(false);
        }}
        onClick={() => {
          onRename(project);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Pencil size={15} />
          <span>{isVi ? "Đổi tên project" : "Rename project"}</span>
        </span>
      </button>

      {onChangeDefaultAgent && agents.length > 0 && (
        <div
          className="thread-ctx-sub-wrap"
          onMouseEnter={() => {
            setOpenWithOpen(false);
            setAgentMenuOpen(true);
          }}
          onMouseLeave={() => setAgentMenuOpen(false)}
        >
          <button
            type="button"
            role="menuitem"
            aria-haspopup="menu"
            aria-expanded={agentMenuOpen}
            className={`thread-ctx-item ${agentMenuOpen ? "is-open" : ""}`}
            onClick={() => setAgentMenuOpen((prev) => !prev)}
          >
            <span className="thread-ctx-item-left">
              <UserRound size={15} />
              <span>{isVi ? "Chuyên gia mặc định..." : "Default specialist..."}</span>
            </span>
            <ChevronRight size={14} className="thread-ctx-arrow" />
          </button>
          {agentMenuOpen && (
            <div
              className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`}
              role="menu"
              onContextMenu={(e) => e.preventDefault()}
            >
              <button
                type="button"
                role="menuitem"
                className="thread-ctx-item"
                onClick={() => {
                  onChangeDefaultAgent(project, null);
                  onClose();
                }}
              >
                <span className="thread-ctx-item-left">
                  <span>{isVi ? "Theo mặc định chung" : "System default"}</span>
                </span>
                {!project.defaultAgentId && <Check size={13} />}
              </button>
              {agents.map((ag) => (
                <button
                  key={ag.id}
                  type="button"
                  role="menuitem"
                  className="thread-ctx-item"
                  onClick={() => {
                    onChangeDefaultAgent(project, ag.id);
                    onClose();
                  }}
                >
                  <span className="thread-ctx-item-left">
                    <span className="row" style={{ gap: 6 }}>
                      <AgentIcon icon={ag.icon} size={13} />
                      <span>{ag.name}</span>
                    </span>
                  </span>
                  {project.defaultAgentId === ag.id && <Check size={13} />}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenWithOpen(false)}
        onClick={() => {
          onOpenIde(project, "finder");
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <FolderOpen size={15} />
          <span>{revealLabel(isVi)}</span>
        </span>
      </button>

      <div
        className="thread-ctx-sub-wrap"
        onMouseEnter={() => setOpenWithOpen(true)}
        onMouseLeave={() => setOpenWithOpen(false)}
      >
        <button
          type="button"
          role="menuitem"
          aria-haspopup="menu"
          aria-expanded={openWithOpen}
          className={`thread-ctx-item ${openWithOpen ? "is-open" : ""}`}
          onClick={() => setOpenWithOpen((prev) => !prev)}
        >
          <span className="thread-ctx-item-left">
            <Code2 size={15} />
            <span>{isVi ? "Mở bằng..." : "Open with..."}</span>
          </span>
          <ChevronRight size={14} className="thread-ctx-arrow" />
        </button>
        {openWithOpen && (
          <div className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`} role="menu">
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onOpenIde(project, "vscode");
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>VS Code</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onOpenIde(project, "cursor");
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>Cursor</span>
              </span>
            </button>
          </div>
        )}
      </div>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenWithOpen(false)}
        onClick={() => {
          onCopyPath(project);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Copy size={15} />
          <span>{isVi ? "Sao chép đường dẫn" : "Copy path"}</span>
        </span>
      </button>

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className={`thread-ctx-item is-danger ${confirmRemove ? "is-confirm" : ""}`}
        onMouseEnter={() => setOpenWithOpen(false)}
        onClick={() => {
          if (!confirmRemove) {
            setConfirmRemove(true);
            return;
          }
          onRemove(project);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Trash2 size={15} />
          <span>
            {confirmRemove
              ? isVi
                ? "Bấm lại để gỡ"
                : "Click again to remove"
              : isVi
                ? "Gỡ project"
                : "Remove project"}
          </span>
        </span>
      </button>
    </div>,
    document.body,
  );
}
