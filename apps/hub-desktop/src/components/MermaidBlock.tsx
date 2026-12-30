import { memo, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  Check,
  Copy,
  Download,
  Loader2,
  Maximize2,
  Minus,
  Plus,
  RotateCw,
  Workflow,
  X,
} from "lucide-react";
import { HighlightedCodeBlock } from "../lib/codeHighlight";
import { useI18n } from "../lib/i18n";
import {
  detectMermaidDiagramKind,
  downloadMermaidPng,
  downloadMermaidSvg,
  getMermaidThemeContext,
  parseSanitizedSvgElement,
  renderMermaidDiagram,
} from "../lib/mermaidRuntime";

async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    document.body.removeChild(ta);
  }
}

function summarizeErrorLine(errMessage: string, isVi: boolean): string {
  const firstLine = errMessage.split("\n").find((l) => l.trim().length > 0)?.trim() || "";
  const lineMatch = /line\s+(\d+)/i.exec(errMessage);
  if (lineMatch) {
    return isVi
      ? `Lỗi cú pháp tại dòng ${lineMatch[1]} — đã chuyển sang hiển thị mã nguồn.`
      : `Syntax error on line ${lineMatch[1]} — switched to source view.`;
  }
  if (firstLine && firstLine.length <= 96) {
    return isVi
      ? `${firstLine} — đã chuyển sang hiển thị mã nguồn.`
      : `${firstLine} — switched to source view.`;
  }
  return isVi
    ? "Không thể dựng biểu đồ — đã chuyển sang hiển thị mã nguồn."
    : "Unable to render diagram — switched to source view.";
}

function MermaidLightbox({
  open,
  onClose,
  title,
  kind,
  code,
  svg,
  bgHex,
  isVi,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  kind: string;
  code: string;
  svg: string;
  bgHex: string;
  isVi: boolean;
}) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const svgHostRef = useRef<HTMLDivElement | null>(null);
  const titleId = useId();
  const idPrefix = useMemo(() => `modal-${titleId.replace(/[^a-zA-Z0-9_-]/g, "")}`, [titleId]);

  const [mode, setMode] = useState<"preview" | "code">("preview");
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [isPanning, setIsPanning] = useState(false);
  const [copied, setCopied] = useState(false);

  const panStateRef = useRef({
    active: false,
    startX: 0,
    startY: 0,
    originX: 0,
    originY: 0,
  });
  const pressedOutsideRef = useRef(false);

  // Mở/đóng bằng API native <dialog>.showModal() để trình duyệt quản lý focus & Esc.
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      setMode("preview");
      setZoom(1);
      setPan({ x: 0, y: 0 });
      if (!dialog.open) {
        dialog.showModal();
      }
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open]);

  // Chèn SVG đã sanitize với tiền tố ID riêng tránh trùng <defs>/marker với bản inline.
  useEffect(() => {
    if (!open || mode !== "preview") return;
    const host = svgHostRef.current;
    if (!host) return;
    const el = parseSanitizedSvgElement(svg, idPrefix);
    if (!el) {
      host.replaceChildren();
      return;
    }
    el.style.maxWidth = "none";
    el.style.maxHeight = "none";
    host.replaceChildren(document.importNode(el, true));
  }, [open, mode, svg, idPrefix]);

  // Zoom bằng Ctrl/⌘ + wheel trên stage.
  useEffect(() => {
    if (!open || mode !== "preview") return;
    const stage = stageRef.current;
    if (!stage) return;
    const onWheel = (ev: WheelEvent) => {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      const delta = ev.deltaY < 0 ? 0.12 : -0.12;
      setZoom((prev) => Math.min(3, Math.max(0.4, Number((prev + delta).toFixed(2)))));
    };
    stage.addEventListener("wheel", onWheel, { passive: false });
    return () => stage.removeEventListener("wheel", onWheel);
  }, [open, mode]);

  const isOutsideBox = (ev: React.PointerEvent<HTMLDialogElement>) => {
    const box = boxRef.current;
    if (!box) return false;
    const r = box.getBoundingClientRect();
    return ev.clientX < r.left || ev.clientX > r.right || ev.clientY < r.top || ev.clientY > r.bottom;
  };

  const handleDialogPointerDown = (ev: React.PointerEvent<HTMLDialogElement>) => {
    pressedOutsideRef.current = isOutsideBox(ev);
  };

  const handleDialogPointerUp = (ev: React.PointerEvent<HTMLDialogElement>) => {
    if (pressedOutsideRef.current && isOutsideBox(ev)) {
      dialogRef.current?.close();
    }
    pressedOutsideRef.current = false;
  };

  const handleStagePointerDown = (ev: React.PointerEvent<HTMLDivElement>) => {
    if (ev.button !== 0) return;
    ev.currentTarget.setPointerCapture(ev.pointerId);
    panStateRef.current = {
      active: true,
      startX: ev.clientX,
      startY: ev.clientY,
      originX: pan.x,
      originY: pan.y,
    };
    setIsPanning(true);
  };

  const handleStagePointerMove = (ev: React.PointerEvent<HTMLDivElement>) => {
    if (!panStateRef.current.active) return;
    setPan({
      x: panStateRef.current.originX + (ev.clientX - panStateRef.current.startX),
      y: panStateRef.current.originY + (ev.clientY - panStateRef.current.startY),
    });
  };

  const handleStagePointerEnd = () => {
    if (!panStateRef.current.active) return;
    panStateRef.current.active = false;
    setIsPanning(false);
  };

  const handleCopy = async () => {
    await copyText(code);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  const filename = `codex-hub-mermaid-${kind}`;

  return createPortal(
    <dialog
      ref={dialogRef}
      className="md-mermaid-dialog"
      aria-labelledby={titleId}
      onClose={() => onClose()}
      onPointerDown={handleDialogPointerDown}
      onPointerUp={handleDialogPointerUp}
      onContextMenu={(ev) => ev.preventDefault()}
    >
      <div
        ref={boxRef}
        className="md-mermaid-modal"
        onClick={(ev) => ev.stopPropagation()}
      >
        <div className="md-mermaid-head is-modal-head">
          <div className="md-mermaid-head-left">
            <Workflow size={14} className="md-mermaid-icon" />
            <h1 id={titleId} className="md-mermaid-modal-title">
              {title}
            </h1>
            <span className="md-mermaid-badge">{kind}</span>
          </div>

          <div className="md-mermaid-head-right">
            <div className="md-mermaid-seg" role="tablist" aria-label={isVi ? "Chế độ hiển thị" : "View mode"}>
              <button
                type="button"
                role="tab"
                aria-selected={mode === "preview"}
                className={`md-mermaid-seg-btn${mode === "preview" ? " active" : ""}`}
                onClick={() => setMode("preview")}
              >
                {isVi ? "Biểu đồ" : "Diagram"}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === "code"}
                className={`md-mermaid-seg-btn${mode === "code" ? " active" : ""}`}
                onClick={() => setMode("code")}
              >
                {isVi ? "Mã nguồn" : "Source"}
              </button>
            </div>

            {mode === "preview" && (
              <div className="md-mermaid-zoom-group">
                <button
                  type="button"
                  className="md-mermaid-action-btn is-icon-only"
                  title={isVi ? "Thu nhỏ" : "Zoom out"}
                  aria-label={isVi ? "Thu nhỏ" : "Zoom out"}
                  onClick={() =>
                    setZoom((prev) => Math.max(0.4, Number((prev - 0.2).toFixed(2))))
                  }
                >
                  <Minus size={12} />
                </button>
                <span className="md-mermaid-zoom-label mono">{Math.round(zoom * 100)}%</span>
                <button
                  type="button"
                  className="md-mermaid-action-btn is-icon-only"
                  title={isVi ? "Phóng to" : "Zoom in"}
                  aria-label={isVi ? "Phóng to" : "Zoom in"}
                  onClick={() =>
                    setZoom((prev) => Math.min(3, Number((prev + 0.2).toFixed(2))))
                  }
                >
                  <Plus size={12} />
                </button>
                <button
                  type="button"
                  className="md-mermaid-action-btn"
                  title={isVi ? "Đưa về vừa khung" : "Fit to frame"}
                  onClick={() => {
                    setZoom(1);
                    setPan({ x: 0, y: 0 });
                  }}
                >
                  {isVi ? "Vừa khung" : "Fit"}
                </button>
              </div>
            )}

            <button
              type="button"
              className="md-mermaid-action-btn"
              onClick={() => void handleCopy()}
            >
              {copied ? <Check size={12} /> : <Copy size={12} />}
              <span>{copied ? (isVi ? "Đã chép" : "Copied") : isVi ? "Sao chép" : "Copy"}</span>
            </button>

            <button
              type="button"
              className="md-mermaid-action-btn"
              onClick={() => downloadMermaidSvg(svg, filename, bgHex)}
            >
              <Download size={12} />
              <span>{isVi ? "Tải SVG" : "SVG"}</span>
            </button>

            <button
              type="button"
              className="md-mermaid-action-btn"
              onClick={() => downloadMermaidPng(svg, bgHex, filename)}
            >
              <Download size={12} />
              <span>{isVi ? "Tải PNG" : "PNG"}</span>
            </button>

            <button
              type="button"
              className="md-mermaid-action-btn is-icon-only"
              title={isVi ? "Đóng (Esc)" : "Close (Esc)"}
              aria-label={isVi ? "Đóng" : "Close"}
              onClick={() => dialogRef.current?.close()}
            >
              <X size={15} />
            </button>
          </div>
        </div>

        {mode === "preview" ? (
          <div
            ref={stageRef}
            className={`md-mermaid-stage${isPanning ? " is-panning" : ""}`}
            onPointerDown={handleStagePointerDown}
            onPointerMove={handleStagePointerMove}
            onPointerUp={handleStagePointerEnd}
            onPointerCancel={handleStagePointerEnd}
          >
            <div
              ref={svgHostRef}
              className="md-mermaid-stage-inner"
              style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}
            />
            <div className="md-mermaid-stage-hint">
              {isVi
                ? "Kéo chuột để di chuyển · Ctrl/⌘ + Cuộn để phóng to / thu nhỏ · Esc để đóng"
                : "Drag to pan · Ctrl/⌘ + Scroll to zoom · Esc to close"}
            </div>
          </div>
        ) : (
          <pre className="md-code-pre mono md-mermaid-modal-code">
            <HighlightedCodeBlock code={code} langOrPath="mermaid" />
          </pre>
        )}
      </div>
    </dialog>,
    document.body,
  );
}

export const MermaidBlock = memo(function MermaidBlock({ code }: { code: string }) {
  const { lang } = useI18n();
  const isVi = lang === "vi";

  const rootRef = useRef<HTMLDivElement | null>(null);
  const inlineSvgRef = useRef<HTMLDivElement | null>(null);
  const kind = useMemo(() => detectMermaidDiagramKind(code), [code]);
  const isWideKind = kind === "sequence" || kind === "gantt" || kind === "timeline";

  const [inView, setInView] = useState(
    () => typeof IntersectionObserver === "undefined",
  );
  const [themeVersion, setThemeVersion] = useState(0);
  const [retryCount, setRetryCount] = useState(0);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [svg, setSvg] = useState("");
  const [bgHex, setBgHex] = useState("#141414");
  const [errorText, setErrorText] = useState("");
  const [showErrorDetail, setShowErrorDetail] = useState(false);
  const [viewMode, setViewMode] = useState<"preview" | "code">("preview");
  const [copied, setCopied] = useState(false);
  const [lightboxOpen, setLightboxOpen] = useState(false);

  // Lazy render khi khối biểu đồ gần đi vào khung nhìn.
  useEffect(() => {
    if (inView) return;
    const node = rootRef.current;
    if (!node || typeof IntersectionObserver === "undefined") {
      setInView(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setInView(true);
          observer.disconnect();
        }
      },
      { rootMargin: "240px 0px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [inView]);

  // Tự động render lại khi đổi Dark/Light, accent, surface hoặc font.
  useEffect(() => {
    if (typeof MutationObserver === "undefined") return;
    let timer: number | undefined;
    const observer = new MutationObserver(() => {
      if (timer !== undefined) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        setThemeVersion((v) => v + 1);
      }, 60);
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-accent", "data-surface", "data-font"],
    });
    return () => {
      if (timer !== undefined) window.clearTimeout(timer);
      observer.disconnect();
    };
  }, []);

  // Thực thi dựng biểu đồ Mermaid.
  useEffect(() => {
    if (!inView) return;
    let cancelled = false;
    const themeCtx = getMermaidThemeContext();
    setBgHex(themeCtx.bgSurface);
    setStatus((prev) => (prev === "ready" && svg ? prev : "loading"));

    void renderMermaidDiagram(code, themeCtx)
      .then((renderedSvg) => {
        if (cancelled) return;
        setSvg(renderedSvg);
        setErrorText("");
        setShowErrorDetail(false);
        setStatus("ready");
      })
      .catch((err) => {
        if (cancelled) return;
        const msg = err instanceof Error ? err.message : String(err);
        setErrorText(msg);
        setSvg("");
        setStatus("error");
      });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inView, code, themeVersion, retryCount]);

  // Đổ SVG đã sanitize trực tiếp vào container bằng replaceChildren (không dùng innerHTML).
  useEffect(() => {
    if (status !== "ready" || viewMode !== "preview") return;
    const host = inlineSvgRef.current;
    if (!host) return;
    const el = parseSanitizedSvgElement(svg);
    if (!el) {
      host.replaceChildren();
      return;
    }
    host.replaceChildren(document.importNode(el, true));
  }, [status, viewMode, svg]);

  const handleCopy = useCallback(async () => {
    await copyText(code);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  }, [code]);

  const handleRetry = useCallback(() => {
    setStatus("loading");
    setErrorText("");
    setRetryCount((c) => c + 1);
  }, []);

  const filename = `codex-hub-mermaid-${kind}`;
  const isError = status === "error";

  return (
    <div ref={rootRef} className="md-mermaid-card">
      <div className="md-mermaid-head">
        <div className="md-mermaid-head-left">
          <span className="md-mermaid-lang mono">
            {isError ? (
              <AlertTriangle size={13} className="md-mermaid-icon is-warning" />
            ) : (
              <Workflow size={13} className="md-mermaid-icon" />
            )}
            <span>mermaid</span>
          </span>
          <span className={`md-mermaid-badge${isError ? " warning" : ""}`}>
            {isError
              ? isVi
                ? "Lỗi cú pháp"
                : "Syntax error"
              : status === "loading" && !svg
                ? isVi
                  ? "đang tải"
                  : "loading"
                : kind}
          </span>
          {!isError && status === "ready" && isWideKind && (
            <span className="md-mermaid-scroll-hint">
              {isVi ? "↔ Cuộn ngang" : "↔ Scroll"}
            </span>
          )}
        </div>

        <div className="md-mermaid-head-right">
          {!isError ? (
            <>
              <div
                className="md-mermaid-seg"
                role="tablist"
                aria-label={isVi ? "Chế độ hiển thị Mermaid" : "Mermaid view mode"}
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === "preview"}
                  className={`md-mermaid-seg-btn${viewMode === "preview" ? " active" : ""}`}
                  onClick={() => setViewMode("preview")}
                >
                  {isVi ? "Biểu đồ" : "Diagram"}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === "code"}
                  className={`md-mermaid-seg-btn${viewMode === "code" ? " active" : ""}`}
                  onClick={() => setViewMode("code")}
                >
                  {isVi ? "Mã nguồn" : "Source"}
                </button>
              </div>

              <button
                type="button"
                className="md-mermaid-action-btn"
                title={isVi ? "Sao chép mã Mermaid" : "Copy Mermaid code"}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={12} /> : <Copy size={12} />}
                <span>{copied ? (isVi ? "Đã chép" : "Copied") : isVi ? "Sao chép" : "Copy"}</span>
              </button>

              {status === "ready" && svg && (
                <>
                  <button
                    type="button"
                    className="md-mermaid-action-btn"
                    title={isVi ? "Tải xuống SVG" : "Download SVG"}
                    onClick={() => downloadMermaidSvg(svg, filename, bgHex)}
                  >
                    <Download size={12} />
                    <span>{isVi ? "Tải SVG" : "SVG"}</span>
                  </button>
                  <button
                    type="button"
                    className="md-mermaid-action-btn"
                    title={isVi ? "Mở rộng toàn khung & Zoom/Pan" : "Expand & Zoom/Pan"}
                    onClick={() => setLightboxOpen(true)}
                  >
                    <Maximize2 size={12} />
                    <span>{isVi ? "Mở rộng" : "Expand"}</span>
                  </button>
                </>
              )}
            </>
          ) : (
            <>
              <button
                type="button"
                className="md-mermaid-action-btn"
                title={isVi ? "Thử vẽ lại biểu đồ" : "Retry rendering"}
                onClick={handleRetry}
              >
                <RotateCw size={12} />
                <span>{isVi ? "Thử vẽ lại" : "Retry"}</span>
              </button>
              <button
                type="button"
                className="md-mermaid-action-btn"
                title={isVi ? "Sao chép mã Mermaid" : "Copy Mermaid code"}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={12} /> : <Copy size={12} />}
                <span>{copied ? (isVi ? "Đã chép" : "Copied") : isVi ? "Sao chép" : "Copy"}</span>
              </button>
            </>
          )}
        </div>
      </div>

      {isError ? (
        <>
          <div className="md-mermaid-error-bar">
            <div className="md-mermaid-error-text">
              <strong>
                {isVi ? "Không thể dựng biểu đồ Mermaid:" : "Failed to render Mermaid:"}
              </strong>{" "}
              <span>{summarizeErrorLine(errorText, isVi)}</span>
            </div>
            {errorText && (
              <button
                type="button"
                className="md-mermaid-error-toggle"
                onClick={() => setShowErrorDetail((prev) => !prev)}
              >
                {showErrorDetail
                  ? isVi
                    ? "Ẩn chi tiết lỗi"
                    : "Hide details"
                  : isVi
                    ? "Xem chi tiết lỗi"
                    : "View details"}
              </button>
            )}
          </div>
          {showErrorDetail && errorText && (
            <pre className="md-mermaid-error-detail mono">{errorText}</pre>
          )}
          <pre className="md-code-pre mono">
            <HighlightedCodeBlock code={code} langOrPath="mermaid" />
          </pre>
        </>
      ) : viewMode === "code" ? (
        <pre className="md-code-pre mono">
          <HighlightedCodeBlock code={code} langOrPath="mermaid" />
        </pre>
      ) : status === "loading" && !svg ? (
        <div className="md-mermaid-skeleton">
          <div className="md-mermaid-skeleton-row">
            <div className="md-mermaid-shimmer is-node" />
            <div className="md-mermaid-shimmer is-edge" />
            <div className="md-mermaid-shimmer is-node" />
            <div className="md-mermaid-shimmer is-edge" />
            <div className="md-mermaid-shimmer is-node" />
          </div>
          <div className="md-mermaid-loading-label">
            <Loader2 size={13} className="spin" />
            <span>
              {isVi ? "Đang tải bộ vẽ Mermaid..." : "Loading Mermaid renderer..."}
            </span>
          </div>
        </div>
      ) : (
        <div
          ref={inlineSvgRef}
          className={`md-mermaid-canvas${isWideKind ? " is-wide" : ""}`}
          title={isVi ? "Nhấn đúp để mở rộng" : "Double-click to expand"}
          onDoubleClick={() => {
            if (svg) setLightboxOpen(true);
          }}
        />
      )}

      {lightboxOpen && svg && (
        <MermaidLightbox
          open={lightboxOpen}
          onClose={() => setLightboxOpen(false)}
          title={isVi ? `Biểu đồ Mermaid (${kind})` : `Mermaid diagram (${kind})`}
          kind={kind}
          code={code}
          svg={svg}
          bgHex={bgHex}
          isVi={isVi}
        />
      )}
    </div>
  );
});
