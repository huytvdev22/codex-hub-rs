#!/usr/bin/env node
/**
 * Tra cứu Turn Trace JSON trong `<hub_home>/logs/turn-traces/` của `codex-hub-rs` (không dùng Python).
 */
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function printHelp() {
  console.log(`Usage: node inspect-turn-trace.mjs [path/to/turn.json] [options]

Options:
  --dir <path>            Root config dir (default: $CODEX_HUB_HOME or ~/.codex-hub)
  --trace <traceId>       Find turn trace JSON matching traceId (exact or prefix)
  --conversation <id>     Inspect all turn traces matching conversationId (alias: --conv)
  --latest                Inspect the most recent turn trace file
  --provider <id>         Filter by provider (gemini, chatgpt, claude, ai-studio, duck-ai, m365-copilot)
  --profile <id>          Filter by profileId
  --show-prompt           Print promptPreview stored in the trace
  --json                  Output JSON summary
  -h, --help              Show this help message
`);
}

function defaultHubHome() {
  return process.env.CODEX_HUB_HOME?.trim() || path.join(os.homedir(), ".codex-hub");
}

function normalizeProvider(raw) {
  const s = String(raw || "").trim().toLowerCase();
  return s === "m365" ? "m365-copilot" : s;
}

function parseArgs(argv) {
  const opts = {
    dir: defaultHubHome(),
    filePath: undefined,
    trace: undefined,
    conversation: undefined,
    latest: false,
    provider: undefined,
    profile: undefined,
    showPrompt: false,
    json: false,
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "-h" || arg === "--help") {
      opts.help = true;
    } else if (arg === "--dir" && argv[i + 1]) {
      opts.dir = argv[++i];
    } else if (arg === "--trace" && argv[i + 1]) {
      opts.trace = argv[++i].trim();
    } else if ((arg === "--conversation" || arg === "--conv") && argv[i + 1]) {
      opts.conversation = argv[++i].trim();
    } else if (arg === "--latest") {
      opts.latest = true;
    } else if (arg === "--provider" && argv[i + 1]) {
      opts.provider = normalizeProvider(argv[++i]);
    } else if (arg === "--profile" && argv[i + 1]) {
      opts.profile = argv[++i].trim().toLowerCase();
    } else if (arg === "--show-prompt") {
      opts.showPrompt = true;
    } else if (arg === "--json") {
      opts.json = true;
    } else if (!arg.startsWith("-") && !opts.filePath) {
      opts.filePath = arg;
    }
  }

  if (!opts.filePath && !opts.trace && !opts.conversation) {
    opts.latest = true;
  }
  return opts;
}

function fmtIso(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "-";
  try {
    return new Date(ms).toISOString();
  } catch {
    return String(ms);
  }
}

function listTraceFiles(tracesRoot) {
  if (!fs.existsSync(tracesRoot)) return [];
  const files = [];
  for (const entry of fs.readdirSync(tracesRoot, { withFileTypes: true })) {
    const full = path.join(tracesRoot, entry.name);
    if (entry.isFile() && entry.name.endsWith(".json")) {
      files.push({ filePath: full, mtimeMs: fs.statSync(full).mtimeMs });
    } else if (entry.isDirectory()) {
      for (const child of fs.readdirSync(full, { withFileTypes: true })) {
        if (child.isFile() && child.name.endsWith(".json")) {
          const childPath = path.join(full, child.name);
          files.push({ filePath: childPath, mtimeMs: fs.statSync(childPath).mtimeMs });
        }
      }
    }
  }
  return files.sort((a, b) => b.mtimeMs - a.mtimeMs);
}

function matchesFilters(data, opts) {
  if (opts.provider && normalizeProvider(data?.provider) !== opts.provider) return false;
  if (opts.profile && String(data?.profileId || "").toLowerCase() !== opts.profile) return false;
  return true;
}

function printTrace(filePath, data, showPrompt) {
  const b = data?.breakdown || {};
  console.log(`TraceFile:        ${filePath}`);
  console.log(`CapturedAt:       ${fmtIso(data?.timestampMs)} | Status: ${data?.status || "-"} | HasEnvelope: ${data?.hasEnvelope ?? "-"}`);
  console.log(`Provider/Profile: ${data?.provider || "-"} / ${data?.profileId || "-"} (${data?.modelSlug || "-"})`);
  console.log(`TraceId:          ${data?.traceId || "-"} | ConversationId: ${data?.conversationId || "-"}`);
  console.log(`ThreadId:         ${data?.threadId || "-"}`);
  console.log(
    `SessionAction:    ${data?.sessionAction || "-"}${data?.sessionResetReason ? ` (reason=${data.sessionResetReason})` : ""}`,
  );
  console.log(`ExtractionSource: ${data?.extractionSource || "-"}`);
  console.log(
    `Breakdown (ms):   acquire=${b.acquireMs ?? 0} | cdpConnect=${b.cdpConnectMs ?? 0} | modelSelect=${b.modelSelectMs ?? 0} | timeToSubmit=${b.timeToSubmitMs ?? 0} | generation=${b.generationMs ?? 0} | total=${b.totalTurnMs ?? 0}`,
  );

  if (showPrompt && data?.promptPreview) {
    console.log(`\n--- promptPreview (${data.promptPreview.length} chars) ---\n${data.promptPreview}`);
  }
  if (data?.rawWebResponse !== undefined) {
    console.log(`\n--- rawWebResponse (${String(data.rawWebResponse).length} chars) ---\n${data.rawWebResponse}`);
  }
  if (
    data?.extractedResponse !== undefined &&
    data.extractedResponse !== data.rawWebResponse
  ) {
    console.log(`\n--- extractedResponse (${String(data.extractedResponse).length} chars) ---\n${data.extractedResponse}`);
  }

  const steps = Array.isArray(data?.steps) ? data.steps : [];
  if (steps.length > 0) {
    console.log(`\nSteps (${steps.length}):`);
    for (const st of steps) {
      const sb = st.breakdown || {};
      const reason = st.sessionResetReason ? ` reason=${st.sessionResetReason}` : "";
      console.log(
        `  [Step ${st.stepIndex}] ${fmtIso(st.timestampMs)} action=${st.sessionAction || "-"}${reason} conv=${st.conversationId || "-"} sub=${sb.timeToSubmitMs ?? 0}ms gen=${sb.generationMs ?? 0}ms tot=${sb.totalTurnMs ?? 0}ms inTok=${st.inputTokens ?? "-"} outTok=${st.outputTokens ?? "-"}`,
      );
      const stAttempts = Array.isArray(st.attempts) ? st.attempts : [];
      for (const att of stAttempts) {
        const code = att.errorCode ? ` errorCode=${att.errorCode}` : "";
        console.log(
          `    - Attempt ${att.attempt}: outcome=${att.outcome || "-"} elapsedMs=${att.elapsedMs ?? "-"}${code}${att.message ? ` | ${att.message}` : ""}`,
        );
      }
    }
  }

  const attempts = Array.isArray(data?.attempts) ? data.attempts : [];
  console.log(`\nAttempts (latest step: ${attempts.length}):`);
  for (const att of attempts) {
    const code = att.errorCode ? ` errorCode=${att.errorCode}` : "";
    const src = att.extractionSource ? ` src=${att.extractionSource}` : "";
    console.log(
      `  [Attempt ${att.attempt}] profile=${att.profileId || "-"} outcome=${att.outcome || "-"} elapsedMs=${att.elapsedMs ?? "-"}${code}${src}`,
    );
    if (att.message) {
      console.log(`    message: ${att.message}`);
    }
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    process.exit(0);
  }

  if (opts.filePath) {
    if (!fs.existsSync(opts.filePath)) {
      console.error(`Không tìm thấy file trace: ${opts.filePath}`);
      process.exit(1);
    }
    const data = JSON.parse(fs.readFileSync(opts.filePath, "utf8"));
    if (opts.json) console.log(JSON.stringify({ filePath: opts.filePath, data }, null, 2));
    else printTrace(opts.filePath, data, opts.showPrompt);
    return;
  }

  const tracesRoot = path.join(opts.dir, "logs", "turn-traces");
  const candidates = listTraceFiles(tracesRoot);
  if (candidates.length === 0) {
    console.error(`Không tìm thấy file turn trace nào trong: ${tracesRoot}`);
    process.exit(1);
  }

  if (opts.conversation) {
    const matched = [];
    for (const c of candidates) {
      try {
        const data = JSON.parse(fs.readFileSync(c.filePath, "utf8"));
        if (!matchesFilters(data, opts)) continue;
        const convId = String(data?.conversationId || "");
        if (convId === opts.conversation || convId.startsWith(opts.conversation)) {
          matched.push({ filePath: c.filePath, data, sortMs: data?.timestampMs || c.mtimeMs });
        }
      } catch {
        // Bỏ qua file hỏng
      }
    }
    matched.sort((a, b) => a.sortMs - b.sortMs);
    if (matched.length === 0) {
      console.error(`Không tìm thấy trace khớp conversationId=${opts.conversation}`);
      process.exit(1);
    }
    if (opts.json) {
      console.log(JSON.stringify(matched, null, 2));
      return;
    }
    matched.forEach((m, idx) => {
      console.log(`\n================ Turn ${idx + 1}/${matched.length} ================`);
      printTrace(m.filePath, m.data, opts.showPrompt);
    });
    return;
  }

  for (const c of candidates) {
    try {
      const data = JSON.parse(fs.readFileSync(c.filePath, "utf8"));
      if (!matchesFilters(data, opts)) continue;
      if (opts.trace) {
        const tid = String(data?.traceId || "");
        if (tid !== opts.trace && !tid.startsWith(opts.trace)) continue;
      }
      if (opts.json) console.log(JSON.stringify({ filePath: c.filePath, data }, null, 2));
      else printTrace(c.filePath, data, opts.showPrompt);
      return;
    } catch {
      // Bỏ qua file hỏng
    }
  }

  console.error(
    opts.trace
      ? `Không tìm thấy trace khớp traceId=${opts.trace}`
      : "Không tìm thấy turn trace phù hợp bộ lọc.",
  );
  process.exit(1);
}

main();
