/**
 * Runtime lazy-load cho Mermaid trong khung chat (`MarkdownView`):
 * - Dynamic `import("mermaid")` chỉ khi thật sự có biểu đồ vào khung nhìn.
 * - Tuần tự hóa `initialize` + `render` để tránh race condition khi nhiều sơ đồ vẽ cùng lúc.
 * - Quy đổi toàn bộ CSS Color Level 4 (`rgb(r g b / a)`, `color-mix(...)`) về `#rrggbb`
 *   vì thư viện `khroma` bên trong Mermaid không hiểu cú pháp màu mới.
 * - Sanitize SVG qua `DOMParser` (không dùng `dangerouslySetInnerHTML`).
 */

type MermaidApi = typeof import("mermaid").default;

export interface MermaidThemeContext {
  signature: string;
  isDark: boolean;
  bgSurface: string;
  bgElevated: string;
  bgCode: string;
  bgMuted: string;
  textPrimary: string;
  textSecondary: string;
  textTertiary: string;
  primary: string;
  primarySoft: string;
  border: string;
  borderHeavy: string;
  fontFamily: string;
}

const MAX_CACHE_ENTRIES = 48;
const svgCache = new Map<string, string>();
let mermaidPromise: Promise<MermaidApi> | null = null;
let renderQueue: Promise<unknown> = Promise.resolve();
let renderSeq = 0;

function loadMermaid(): Promise<MermaidApi> {
  if (!mermaidPromise) {
    mermaidPromise = import("mermaid")
      .then((mod) => mod.default)
      .catch((err) => {
        mermaidPromise = null;
        throw err;
      });
  }
  return mermaidPromise;
}

function enqueueRender<T>(task: () => Promise<T>): Promise<T> {
  const next = renderQueue.then(task, task);
  renderQueue = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}

function toHexByte(n: number): string {
  const clamped = Math.max(0, Math.min(255, Math.round(n)));
  return clamped.toString(16).padStart(2, "0");
}

function rgbToHex(r: number, g: number, b: number): string {
  return `#${toHexByte(r)}${toHexByte(g)}${toHexByte(b)}`;
}

let colorCanvasCtx: CanvasRenderingContext2D | null | undefined;

function getColorCanvasCtx(): CanvasRenderingContext2D | null {
  if (colorCanvasCtx !== undefined) return colorCanvasCtx;
  if (typeof document === "undefined") {
    colorCanvasCtx = null;
    return null;
  }
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  colorCanvasCtx = canvas.getContext("2d", { willReadFrequently: true });
  return colorCanvasCtx;
}

/**
 * Flatten bất kỳ chuỗi màu CSS nào (`rgb(r g b / a)`, `color-mix(...)`, `#hex`)
 * lên trên nền `bgHex` thành chuỗi `#rrggbb` đặc an toàn cho Mermaid/`khroma`.
 */
export function resolveCssColorToHex(
  cssColor: string,
  bgHex: string,
  fallbackHex: string,
): string {
  const raw = cssColor.trim();
  if (!raw) return fallbackHex;
  if (/^#[0-9a-f]{6}$/i.test(raw)) return raw.toLowerCase();
  if (/^#[0-9a-f]{3}$/i.test(raw)) {
    const r = raw[1];
    const g = raw[2];
    const b = raw[3];
    return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
  }

  const ctx = getColorCanvasCtx();
  if (!ctx) return fallbackHex;

  try {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = bgHex;
    ctx.fillRect(0, 0, 1, 1);
    ctx.fillStyle = raw;
    ctx.fillRect(0, 0, 1, 1);
    const data = ctx.getImageData(0, 0, 1, 1).data;
    return rgbToHex(data[0], data[1], data[2]);
  } catch {
    return fallbackHex;
  }
}

export function getMermaidThemeContext(): MermaidThemeContext {
  const root = document.documentElement;
  const theme = root.dataset.theme === "light" ? "light" : "dark";
  const isDark = theme === "dark";
  const accent = root.dataset.accent || "emerald";
  const surface = root.dataset.surface || "default";
  const font = root.dataset.font || "system";

  const cs = window.getComputedStyle(root);
  const readVar = (name: string) => cs.getPropertyValue(name).trim();

  const fallbackBg = isDark ? "#141414" : "#ffffff";
  const fallbackElevated = isDark ? "#1e1e1e" : "#f8f8f9";
  const fallbackCode = isDark ? "#0f1011" : "#f5f6f7";
  const fallbackMuted = isDark ? "#262626" : "#f2f2f3";
  const fallbackText = isDark ? "#ededed" : "#171717";
  const fallbackText2 = isDark ? "#a3a3a3" : "#525252";
  const fallbackText3 = isDark ? "#7a7a7a" : "#737373";
  const fallbackPrimary = isDark ? "#28b561" : "#1a8f5a";
  const fallbackBorder = isDark ? "#2e2e2e" : "#e5e5e7";
  const fallbackBorderHeavy = isDark ? "#404040" : "#d4d4d8";

  const bgSurface = resolveCssColorToHex(readVar("--bg-surface"), fallbackBg, fallbackBg);
  const bgElevated = resolveCssColorToHex(
    readVar("--bg-elevated"),
    bgSurface,
    fallbackElevated,
  );
  const bgCode = resolveCssColorToHex(readVar("--bg-code"), bgSurface, fallbackCode);
  const bgMuted = resolveCssColorToHex(readVar("--bg-muted"), bgSurface, fallbackMuted);
  const textPrimary = resolveCssColorToHex(
    readVar("--text-primary"),
    bgSurface,
    fallbackText,
  );
  const textSecondary = resolveCssColorToHex(
    readVar("--text-secondary"),
    bgSurface,
    fallbackText2,
  );
  const textTertiary = resolveCssColorToHex(
    readVar("--text-tertiary"),
    bgSurface,
    fallbackText3,
  );
  const primary = resolveCssColorToHex(readVar("--primary"), bgSurface, fallbackPrimary);
  const primarySoft = resolveCssColorToHex(
    readVar("--primary-soft"),
    bgSurface,
    isDark ? "#1b2e23" : "#e8f4ee",
  );
  const border = resolveCssColorToHex(readVar("--border"), bgSurface, fallbackBorder);
  const borderHeavy = resolveCssColorToHex(
    readVar("--border-heavy"),
    bgSurface,
    fallbackBorderHeavy,
  );
  const fontFamily =
    readVar("--font-ui") ||
    '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", sans-serif';

  const signature = `${theme}|${accent}|${surface}|${font}|${bgSurface}|${primary}`;

  return {
    signature,
    isDark,
    bgSurface,
    bgElevated,
    bgCode,
    bgMuted,
    textPrimary,
    textSecondary,
    textTertiary,
    primary,
    primarySoft,
    border,
    borderHeavy,
    fontFamily,
  };
}

function buildThemeVariables(ctx: MermaidThemeContext): Record<string, string | boolean> {
  return {
    darkMode: ctx.isDark,
    background: ctx.bgSurface,
    fontFamily: ctx.fontFamily,
    fontSize: "13px",
    primaryColor: ctx.primarySoft,
    primaryTextColor: ctx.textPrimary,
    primaryBorderColor: ctx.primary,
    secondaryColor: ctx.bgElevated,
    secondaryTextColor: ctx.textPrimary,
    secondaryBorderColor: ctx.borderHeavy,
    tertiaryColor: ctx.bgMuted,
    tertiaryTextColor: ctx.textPrimary,
    tertiaryBorderColor: ctx.border,
    mainBkg: ctx.bgElevated,
    nodeBorder: ctx.borderHeavy,
    clusterBkg: ctx.bgCode,
    clusterBorder: ctx.border,
    defaultLinkColor: ctx.textSecondary,
    lineColor: ctx.textSecondary,
    textColor: ctx.textPrimary,
    titleColor: ctx.textPrimary,
    edgeLabelBackground: ctx.bgSurface,
    // Sequence diagram
    actorBkg: ctx.bgElevated,
    actorBorder: ctx.borderHeavy,
    actorTextColor: ctx.textPrimary,
    actorLineColor: ctx.borderHeavy,
    signalColor: ctx.textSecondary,
    signalTextColor: ctx.textPrimary,
    labelBoxBkgColor: ctx.bgElevated,
    labelBoxBorderColor: ctx.border,
    labelTextColor: ctx.textPrimary,
    loopTextColor: ctx.textSecondary,
    noteBkgColor: ctx.primarySoft,
    noteBorderColor: ctx.primary,
    noteTextColor: ctx.textPrimary,
    activationBkgColor: ctx.primarySoft,
    activationBorderColor: ctx.primary,
    sequenceNumberColor: ctx.bgSurface,
    // State / Class / ER / Gantt / Pie
    labelColor: ctx.textPrimary,
    altBackground: ctx.bgCode,
    classText: ctx.textPrimary,
    fillType0: ctx.primarySoft,
    fillType1: ctx.bgElevated,
    fillType2: ctx.bgMuted,
    fillType3: ctx.bgCode,
    pie1: ctx.primary,
    pie2: ctx.isDark ? "#38bdf8" : "#0284c7",
    pie3: ctx.isDark ? "#818cf8" : "#4f46e5",
    pie4: ctx.isDark ? "#fbbf24" : "#d97706",
    pie5: ctx.isDark ? "#fb7185" : "#e11d48",
    pie6: ctx.textSecondary,
    pieTitleTextColor: ctx.textPrimary,
    pieSectionTextColor: ctx.isDark ? "#141414" : "#ffffff",
    pieLegendTextColor: ctx.textPrimary,
    pieStrokeColor: ctx.bgSurface,
    pieOuterStrokeColor: ctx.border,
  };
}

function getCache(key: string): string | undefined {
  const hit = svgCache.get(key);
  if (hit !== undefined) {
    // LRU: đưa mục vừa đọc về cuối Map.
    svgCache.delete(key);
    svgCache.set(key, hit);
  }
  return hit;
}

function setCache(key: string, value: string): void {
  if (svgCache.has(key)) {
    svgCache.delete(key);
  } else if (svgCache.size >= MAX_CACHE_ENTRIES) {
    const oldestKey = svgCache.keys().next().value;
    if (oldestKey !== undefined) svgCache.delete(oldestKey);
  }
  svgCache.set(key, value);
}

/**
 * Nhận diện loại biểu đồ Mermaid để gắn nhãn phụ gọn trên header (`flowchart`, `sequence`...).
 */
export function detectMermaidDiagramKind(code: string): string {
  const lines = code.replace(/\r\n/g, "\n").split("\n");
  let first = "";
  let inDirective = false;
  for (const raw of lines) {
    const t = raw.trim();
    if (!t) continue;
    if (inDirective) {
      if (t.includes("}%%")) inDirective = false;
      continue;
    }
    if (t.startsWith("%%{")) {
      if (!t.includes("}%%")) inDirective = true;
      continue;
    }
    if (t.startsWith("%%")) continue;
    first = t;
    break;
  }

  if (/^(flowchart|graph)\b/i.test(first)) return "flowchart";
  if (/^sequenceDiagram\b/i.test(first)) return "sequence";
  if (/^classDiagram\b/i.test(first)) return "class";
  if (/^stateDiagram(?:-v2)?\b/i.test(first)) return "state";
  if (/^erDiagram\b/i.test(first)) return "er";
  if (/^gantt\b/i.test(first)) return "gantt";
  if (/^pie\b/i.test(first)) return "pie";
  if (/^mindmap\b/i.test(first)) return "mindmap";
  if (/^timeline\b/i.test(first)) return "timeline";
  if (/^gitGraph\b/i.test(first)) return "gitGraph";
  if (/^journey\b/i.test(first)) return "journey";
  if (/^quadrantChart\b/i.test(first)) return "quadrant";
  if (/^xychart(?:-beta)?\b/i.test(first)) return "xychart";
  if (/^sankey(?:-beta)?\b/i.test(first)) return "sankey";
  if (/^block(?:-beta)?\b/i.test(first)) return "block";
  if (/^architecture(?:-beta)?\b/i.test(first)) return "architecture";
  return "diagram";
}

function removeTempMermaidNodes(renderId: string): void {
  const tmp1 = document.getElementById(`d${renderId}`);
  if (tmp1) tmp1.remove();
  const tmp2 = document.getElementById(renderId);
  if (tmp2 && tmp2.parentElement === document.body) tmp2.remove();
}

export async function renderMermaidDiagram(
  code: string,
  themeCtx: MermaidThemeContext,
): Promise<string> {
  const normalizedCode = code.trim();
  const cacheKey = `${themeCtx.signature}\0${normalizedCode}`;
  const cached = getCache(cacheKey);
  if (cached) return cached;

  return enqueueRender(async () => {
    const cachedAgain = getCache(cacheKey);
    if (cachedAgain) return cachedAgain;

    const mermaid = await loadMermaid();
    renderSeq += 1;
    const renderId = `codex-mmd-${renderSeq}`;

    const config = {
      startOnLoad: false,
      securityLevel: "strict",
      suppressErrorRendering: true,
      theme: "base",
      htmlLabels: false,
      fontFamily: themeCtx.fontFamily,
      themeVariables: buildThemeVariables(themeCtx),
      flowchart: {
        htmlLabels: false,
        useMaxWidth: true,
        curve: "basis",
      },
      class: {
        htmlLabels: false,
      },
      sequence: {
        useMaxWidth: false,
      },
    } as Parameters<typeof mermaid.initialize>[0];

    try {
      mermaid.initialize(config);
      const result = await mermaid.render(renderId, normalizedCode);
      const svg = result.svg;
      if (!svg || !parseSanitizedSvgElement(svg)) {
        throw new Error("SVG output is empty or failed sanitization.");
      }
      setCache(cacheKey, svg);
      return svg;
    } finally {
      removeTempMermaidNodes(renderId);
    }
  });
}

const FORBIDDEN_SVG_TAGS = new Set([
  "script",
  "iframe",
  "object",
  "embed",
  "link",
  "meta",
  "base",
  "form",
  "input",
  "textarea",
  "button",
  "audio",
  "video",
]);

function isUnsafeUrl(value: string): boolean {
  const cleaned = value.replace(/[\s\u0000-\u001f]+/g, "").toLowerCase();
  return (
    cleaned.startsWith("javascript:") ||
    cleaned.startsWith("vbscript:") ||
    cleaned.startsWith("data:text/html")
  );
}

/**
 * Parse và sanitize SVG trả về từ Mermaid trước khi đưa vào DOM thật.
 * Không dùng `innerHTML` hay `dangerouslySetInnerHTML`.
 */
export function parseSanitizedSvgElement(
  svgString: string,
  idPrefix?: string,
): SVGSVGElement | null {
  if (typeof DOMParser === "undefined") return null;
  let source = svgString;
  if (idPrefix) {
    const idMatches = [...source.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]);
    const uniqueIds = [...new Set(idMatches)].sort((a, b) => b.length - a.length);
    for (const id of uniqueIds) {
      const nextId = `${idPrefix}-${id}`;
      source = source.replaceAll(`id="${id}"`, `id="${nextId}"`);
      source = source.replaceAll(`url(#${id})`, `url(#${nextId})`);
      source = source.replaceAll(`url('#${id}')`, `url('#${nextId}')`);
      source = source.replaceAll(`url("#${id}")`, `url("#${nextId}")`);
      source = source.replaceAll(`href="#${id}"`, `href="#${nextId}"`);
      source = source.replaceAll(`xlink:href="#${id}"`, `xlink:href="#${nextId}"`);
    }
  }

  const doc = new DOMParser().parseFromString(source, "image/svg+xml");
  if (doc.querySelector("parsererror")) return null;
  const root = doc.documentElement;
  if (!root || root.tagName.toLowerCase() !== "svg") return null;

  const allNodes = [...root.querySelectorAll("*")];
  for (const el of allNodes) {
    const tag = el.tagName.toLowerCase();
    if (FORBIDDEN_SVG_TAGS.has(tag)) {
      el.remove();
      continue;
    }
    const attrs = [...el.attributes];
    for (const attr of attrs) {
      const name = attr.name.toLowerCase();
      if (name.startsWith("on")) {
        el.removeAttribute(attr.name);
        continue;
      }
      if (
        (name === "href" || name === "xlink:href" || name === "src") &&
        isUnsafeUrl(attr.value)
      ) {
        el.removeAttribute(attr.name);
      }
    }
  }

  // Kiểm tra cả thuộc tính nguy hiểm trên thẻ <svg> gốc.
  for (const attr of [...root.attributes]) {
    if (attr.name.toLowerCase().startsWith("on")) {
      root.removeAttribute(attr.name);
    }
  }

  if (!root.getAttribute("xmlns")) {
    root.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  }

  return root as unknown as SVGSVGElement;
}

function buildStandaloneSvgString(svgString: string, bgHex?: string): string {
  const el = parseSanitizedSvgElement(svgString);
  if (!el) return svgString;
  if (bgHex) {
    const rect = document.createElementNS("http://www.w3.org/2000/svg", "rect");
    rect.setAttribute("width", "100%");
    rect.setAttribute("height", "100%");
    rect.setAttribute("fill", bgHex);
    el.insertBefore(rect, el.firstChild);
  }
  return new XMLSerializer().serializeToString(el);
}

function triggerBlobDownload(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  // Trì hoãn thu hồi URL để WKWebView / WebView2 kịp tải xong tệp.
  window.setTimeout(() => URL.revokeObjectURL(url), 1500);
}

export function downloadMermaidSvg(svgString: string, filename: string, bgHex?: string): void {
  const standalone = buildStandaloneSvgString(svgString, bgHex);
  const blob = new Blob([standalone], { type: "image/svg+xml;charset=utf-8" });
  triggerBlobDownload(blob, filename.endsWith(".svg") ? filename : `${filename}.svg`);
}

function extractSvgDimensions(svgString: string): { width: number; height: number } {
  const el = parseSanitizedSvgElement(svgString);
  if (!el) return { width: 800, height: 480 };
  const vb = el.getAttribute("viewBox");
  if (vb) {
    const parts = vb.trim().split(/[\s,]+/).map(Number);
    if (parts.length === 4 && parts[2] > 0 && parts[3] > 0) {
      return { width: Math.ceil(parts[2]), height: Math.ceil(parts[3]) };
    }
  }
  const w = parseFloat(el.getAttribute("width") || "");
  const h = parseFloat(el.getAttribute("height") || "");
  if (Number.isFinite(w) && w > 0 && Number.isFinite(h) && h > 0) {
    return { width: Math.ceil(w), height: Math.ceil(h) };
  }
  return { width: 800, height: 480 };
}

export function downloadMermaidPng(svgString: string, bgHex: string, filename: string): void {
  const outName = filename.endsWith(".png") ? filename : `${filename}.png`;
  const svgName = outName.replace(/\.png$/i, ".svg");
  const standalone = buildStandaloneSvgString(svgString, bgHex);
  const { width, height } = extractSvgDimensions(svgString);
  const scale = 2;

  const blob = new Blob([standalone], { type: "image/svg+xml;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const img = new Image();

  img.onload = () => {
    try {
      const canvas = document.createElement("canvas");
      canvas.width = Math.min(4096, Math.max(1, width * scale));
      canvas.height = Math.min(4096, Math.max(1, height * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) {
        URL.revokeObjectURL(url);
        downloadMermaidSvg(svgString, svgName, bgHex);
        return;
      }
      ctx.fillStyle = bgHex;
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      const drawScale = Math.min(canvas.width / width, canvas.height / height);
      ctx.drawImage(img, 0, 0, width * drawScale, height * drawScale);
      URL.revokeObjectURL(url);
      canvas.toBlob(
        (pngBlob) => {
          if (!pngBlob) {
            downloadMermaidSvg(svgString, svgName, bgHex);
            return;
          }
          triggerBlobDownload(pngBlob, outName);
        },
        "image/png",
      );
    } catch {
      URL.revokeObjectURL(url);
      downloadMermaidSvg(svgString, svgName, bgHex);
    }
  };

  img.onerror = () => {
    URL.revokeObjectURL(url);
    downloadMermaidSvg(svgString, svgName, bgHex);
  };

  img.src = url;
}
