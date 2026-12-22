import Prism from "./prismCore";
import "prismjs/components/prism-markup";
import "prismjs/components/prism-css";
import "prismjs/components/prism-scss";
import "prismjs/components/prism-clike";
import "prismjs/components/prism-javascript";
import "prismjs/components/prism-jsx";
import "prismjs/components/prism-typescript";
import "prismjs/components/prism-tsx";
import "prismjs/components/prism-c";
import "prismjs/components/prism-cpp";
import "prismjs/components/prism-rust";
import "prismjs/components/prism-java";
import "prismjs/components/prism-kotlin";
import "prismjs/components/prism-go";
import "prismjs/components/prism-python";
import "prismjs/components/prism-swift";
import "prismjs/components/prism-json";
import "prismjs/components/prism-toml";
import "prismjs/components/prism-yaml";
import "prismjs/components/prism-sql";
import "prismjs/components/prism-bash";
import "prismjs/components/prism-markdown";
import "prismjs/components/prism-diff";

import { Fragment, ReactNode, useMemo } from "react";

const MAX_HIGHLIGHT_CHARS = 120_000;
const MAX_HIGHLIGHT_LINES = 2_500;

export interface HighlightSpan {
  text: string;
  className?: string;
}

const LANG_ALIASES: Record<string, string> = {
  html: "markup",
  htm: "markup",
  xml: "markup",
  svg: "markup",
  vue: "markup",
  svelte: "markup",
  markup: "markup",
  css: "css",
  scss: "scss",
  sass: "scss",
  less: "css",
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  javascript: "javascript",
  jsx: "jsx",
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  typescript: "typescript",
  tsx: "tsx",
  rs: "rust",
  rust: "rust",
  java: "java",
  kt: "kotlin",
  kts: "kotlin",
  kotlin: "kotlin",
  go: "go",
  golang: "go",
  py: "python",
  python: "python",
  c: "c",
  h: "c",
  cpp: "cpp",
  cc: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  hh: "cpp",
  "c++": "cpp",
  swift: "swift",
  objc: "c",
  json: "json",
  jsonc: "json",
  toml: "toml",
  yml: "yaml",
  yaml: "yaml",
  sql: "sql",
  sh: "bash",
  zsh: "bash",
  bash: "bash",
  shell: "bash",
  console: "bash",
  env: "bash",
  dockerfile: "bash",
  makefile: "bash",
  md: "markdown",
  mdx: "markdown",
  markdown: "markdown",
  diff: "diff",
  patch: "diff",
};

const SAMPLE_FILE_BY_LANG: Record<string, string> = {
  markup: "index.html",
  html: "index.html",
  htm: "index.html",
  xml: "data.xml",
  svg: "icon.svg",
  css: "styles.css",
  scss: "styles.scss",
  sass: "styles.scss",
  javascript: "app.js",
  js: "app.js",
  mjs: "app.mjs",
  cjs: "app.cjs",
  jsx: "App.jsx",
  typescript: "app.ts",
  ts: "app.ts",
  tsx: "App.tsx",
  rust: "main.rs",
  rs: "main.rs",
  java: "Main.java",
  kotlin: "Main.kt",
  kt: "Main.kt",
  go: "main.go",
  golang: "main.go",
  python: "main.py",
  py: "main.py",
  c: "main.c",
  cpp: "main.cpp",
  "c++": "main.cpp",
  swift: "App.swift",
  json: "data.json",
  jsonc: "tsconfig.json",
  toml: "Cargo.toml",
  yaml: "config.yml",
  yml: "config.yml",
  sql: "query.sql",
  bash: "script.sh",
  sh: "script.sh",
  shell: "script.sh",
  zsh: "script.zsh",
  markdown: "README.md",
  md: "README.md",
  mdx: "doc.mdx",
  diff: "changes.diff",
  patch: "changes.diff",
  txt: "note.txt",
  text: "note.txt",
};

export function langToSampleFilename(lang?: string | null): string {
  const key = (lang ?? "").trim().toLowerCase();
  if (!key) return "file.txt";
  return SAMPLE_FILE_BY_LANG[key] ?? (key.includes(".") ? key : `file.${key}`);
}

export function resolveHighlightLanguage(langOrPath?: string | null): string | null {
  if (!langOrPath) return null;
  const raw = langOrPath.trim().toLowerCase();
  if (!raw) return null;

  // Khớp trực tiếp alias ngôn ngữ fence (ví dụ "ts", "rust", "html")
  if (LANG_ALIASES[raw] && Prism.languages[LANG_ALIASES[raw]]) {
    return LANG_ALIASES[raw];
  }

  // Tách basename khi đầu vào là đường dẫn tệp
  const base = raw.split(/[\\/]/).pop() ?? raw;
  if (base === "dockerfile" || base === "makefile" || base === ".gitignore" || base === ".env") {
    return Prism.languages.bash ? "bash" : null;
  }
  if (base.startsWith(".env.")) {
    return Prism.languages.bash ? "bash" : null;
  }

  const dotIdx = base.lastIndexOf(".");
  if (dotIdx !== -1 && dotIdx < base.length - 1) {
    const ext = base.slice(dotIdx + 1);
    const mapped = LANG_ALIASES[ext];
    if (mapped && Prism.languages[mapped]) return mapped;
  }

  return null;
}

function tokenTypeToClass(tokenType: string, alias?: string | string[]): string {
  const classes = [`tok-${tokenType}`];
  if (typeof alias === "string" && alias) {
    classes.push(`tok-${alias}`);
  } else if (Array.isArray(alias)) {
    for (const a of alias) {
      if (a) classes.push(`tok-${a}`);
    }
  }
  return classes.join(" ");
}

function appendTextByLines(lines: HighlightSpan[][], text: string, className?: string): void {
  if (!text) return;
  const normalized = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const parts = normalized.split("\n");
  for (let i = 0; i < parts.length; i += 1) {
    if (i > 0) {
      lines.push([]);
    }
    const chunk = parts[i];
    if (chunk) {
      lines[lines.length - 1].push(className ? { text: chunk, className } : { text: chunk });
    }
  }
}

function walkTokens(
  tokens: Array<string | Prism.Token>,
  lines: HighlightSpan[][],
  inheritedClass?: string,
): void {
  for (const tok of tokens) {
    if (typeof tok === "string") {
      appendTextByLines(lines, tok, inheritedClass);
      continue;
    }
    const ownClass = tokenTypeToClass(tok.type, tok.alias);
    const nextClass = inheritedClass ? `${inheritedClass} ${ownClass}` : ownClass;
    if (typeof tok.content === "string") {
      appendTextByLines(lines, tok.content, nextClass);
    } else if (Array.isArray(tok.content)) {
      walkTokens(tok.content as Array<string | Prism.Token>, lines, nextClass);
    } else {
      walkTokens([tok.content as Prism.Token], lines, nextClass);
    }
  }
}

/**
 * Tokenize toàn bộ đoạn mã thành mảng từng dòng `HighlightSpan[]`.
 * Trả `null` khi không có grammar phù hợp hoặc tệp quá lớn (>120 KB / >2500 dòng) để giữ mượt M1 16GB.
 */
export function tokenizeCodeLines(
  code: string,
  langOrPath?: string | null,
): HighlightSpan[][] | null {
  if (!code || code.length > MAX_HIGHLIGHT_CHARS) return null;
  const lang = resolveHighlightLanguage(langOrPath);
  if (!lang) return null;
  const grammar = Prism.languages[lang];
  if (!grammar) return null;

  // Đếm nhanh số dòng tránh phân bổ mảng thừa trên tệp cực dài.
  let lineCount = 1;
  for (let i = 0; i < code.length; i += 1) {
    if (code.charCodeAt(i) === 10) {
      lineCount += 1;
      if (lineCount > MAX_HIGHLIGHT_LINES) return null;
    }
  }

  const tokens = Prism.tokenize(code, grammar);
  const lines: HighlightSpan[][] = [[]];
  walkTokens(tokens, lines);
  return lines;
}

export function renderHighlightedLine(spans: HighlightSpan[], lineKey: number): ReactNode {
  if (spans.length === 0) return " ";
  return spans.map((sp, idx) =>
    sp.className ? (
      <span key={`${lineKey}-${idx}`} className={sp.className}>
        {sp.text}
      </span>
    ) : (
      <Fragment key={`${lineKey}-${idx}`}>{sp.text}</Fragment>
    ),
  );
}

export function HighlightedCodeBlock({
  code,
  langOrPath,
}: {
  code: string;
  langOrPath?: string | null;
}) {
  const lines = useMemo(() => tokenizeCodeLines(code, langOrPath), [code, langOrPath]);
  if (!lines) {
    return <code>{code}</code>;
  }
  return (
    <code className="syn-code">
      {lines.map((spans, idx) => (
        <Fragment key={idx}>
          {renderHighlightedLine(spans, idx)}
          {idx < lines.length - 1 ? "\n" : null}
        </Fragment>
      ))}
    </code>
  );
}
