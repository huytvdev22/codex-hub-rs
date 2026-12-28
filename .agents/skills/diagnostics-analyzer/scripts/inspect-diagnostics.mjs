#!/usr/bin/env node
/**
 * Tra cứu và phân tích nhanh bản ghi Diagnostics của `codex-hub-rs` (không dùng Python).
 * Đọc từ `$CODEX_HUB_HOME` hoặc mặc định `~/.codex-hub`.
 */
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function printHelp() {
  console.log(`Usage: node inspect-diagnostics.mjs [options]

Options:
  --dir <path>          Root config dir (default: $CODEX_HUB_HOME or ~/.codex-hub)
  --limits, --quotas    Inspect limits-state.json, failover-settings.json, quota-cycles.json & profiles
  --id <id1,id2>        Lookup record(s) by exact ID or prefix (repeatable, e.g. rp_956976ee)
  --trace <traceId>     Show all records sharing a traceId (chronological order)
  --thread <threadId>   Filter by threadId (exact or prefix)
  --conversation <id>   Show all records sharing a conversationId (alias: --conv)
  --ephemeral           Analyze Temporary/Ephemeral sessions (new/reused/reset) from performance.jsonl (alias: --sessions)
  --recent [N]          Show latest N records (default: 15)
  --provider <id>       Filter by provider (gemini, chatgpt, claude, ai-studio, duck-ai, m365-copilot)
  --profile <id>        Filter by profileId (e.g. main, default, huytvdev26)
  --category <cat>      Filter by category (response, protocol, browser, quota, auth, blocked, canned_refusal)
  --errors-only         Only include error records (status !== "ok" or errorCode != null)
  --summary             Print aggregated counts by provider, category, status, and errorCode
  --full                Include full rawResponse / extractedResponse
  --json                Output machine-readable JSON
  -h, --help            Show this help message
`);
}

function defaultHubHome() {
  return process.env.CODEX_HUB_HOME?.trim() || path.join(os.homedir(), ".codex-hub");
}

function parseArgs(argv) {
  const opts = {
    dir: defaultHubHome(),
    limits: false,
    ephemeral: false,
    ids: [],
    trace: undefined,
    thread: undefined,
    conversation: undefined,
    recent: undefined,
    provider: undefined,
    profile: undefined,
    category: undefined,
    errorsOnly: false,
    summary: false,
    full: false,
    json: false,
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "-h" || arg === "--help") {
      opts.help = true;
    } else if (arg === "--limits" || arg === "--quotas") {
      opts.limits = true;
    } else if (arg === "--ephemeral" || arg === "--sessions") {
      opts.ephemeral = true;
    } else if (arg === "--dir" && argv[i + 1]) {
      opts.dir = argv[++i];
    } else if (arg === "--id" && argv[i + 1]) {
      for (const part of argv[++i].split(",")) {
        const clean = part.trim();
        if (clean) opts.ids.push(clean);
      }
    } else if (arg === "--trace" && argv[i + 1]) {
      opts.trace = argv[++i].trim();
    } else if (arg === "--thread" && argv[i + 1]) {
      opts.thread = argv[++i].trim();
    } else if ((arg === "--conversation" || arg === "--conv") && argv[i + 1]) {
      opts.conversation = argv[++i].trim();
    } else if (arg === "--recent") {
      const next = argv[i + 1];
      if (next && /^\d+$/.test(next)) {
        opts.recent = Number.parseInt(next, 10);
        i += 1;
      } else {
        opts.recent = 15;
      }
    } else if (arg === "--limit" && argv[i + 1]) {
      opts.recent = Math.max(1, Number.parseInt(argv[++i], 10) || 15);
    } else if (arg === "--provider" && argv[i + 1]) {
      opts.provider = argv[++i].trim().toLowerCase();
    } else if (arg === "--profile" && argv[i + 1]) {
      opts.profile = argv[++i].trim().toLowerCase();
    } else if (arg === "--category" && argv[i + 1]) {
      opts.category = argv[++i].trim().toLowerCase();
    } else if (arg === "--errors-only") {
      opts.errorsOnly = true;
    } else if (arg === "--summary") {
      opts.summary = true;
    } else if (arg === "--full") {
      opts.full = true;
    } else if (arg === "--json") {
      opts.json = true;
    } else if (!arg.startsWith("-") && opts.ids.length === 0 && arg.startsWith("rp_")) {
      opts.ids.push(arg);
    }
  }

  if (
    !opts.limits &&
    !opts.ephemeral &&
    opts.ids.length === 0 &&
    !opts.trace &&
    !opts.thread &&
    !opts.conversation &&
    !opts.summary &&
    opts.recent === undefined
  ) {
    opts.recent = 15;
  }
  return opts;
}

function normalizeProvider(raw) {
  const s = String(raw || "").trim().toLowerCase();
  return s === "m365" ? "m365-copilot" : s;
}

function inferCategory(rec) {
  if (rec.category && String(rec.category).trim()) {
    const c = String(rec.category).trim().toLowerCase();
    if (c === "ok") return "response";
    if (c === "protocol_error") return "protocol";
    return c;
  }
  if (rec.errorCode === "canned_refusal") return "canned_refusal";
  if (String(rec.status || "").toLowerCase() === "protocol_error" || rec.errorCode) {
    return "protocol";
  }
  return "response";
}

function isErrorRecord(rec) {
  const status = String(rec.status || "").toLowerCase();
  return (status !== "" && status !== "ok") || Boolean(rec.errorCode);
}

function fmtIso(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "-";
  try {
    return new Date(ms).toISOString();
  } catch {
    return String(ms);
  }
}

function readRecords(configDir) {
  const logsDir = path.join(configDir, "logs");
  const files = [
    path.join(logsDir, "response-parse.jsonl.1"),
    path.join(logsDir, "response-parse.jsonl"),
  ];
  const records = [];
  const loadedFiles = [];

  for (const file of files) {
    if (!fs.existsSync(file)) continue;
    loadedFiles.push(file);
    const content = fs.readFileSync(file, "utf8");
    for (const line of content.split(/\r?\n/)) {
      if (!line.trim()) continue;
      try {
        const parsed = JSON.parse(line);
        if (parsed && typeof parsed === "object" && typeof parsed.id === "string") {
          records.push(parsed);
        }
      } catch {
        // Bỏ qua dòng hỏng
      }
    }
  }

  return { records, loadedFiles, logsDir };
}

function filterRecords(records, opts) {
  const targetProvider = opts.provider ? normalizeProvider(opts.provider) : null;
  return records.filter((rec) => {
    const prov = normalizeProvider(rec.provider);
    if (targetProvider && prov !== targetProvider) return false;
    if (opts.profile && String(rec.profileId || "").toLowerCase() !== opts.profile) return false;
    if (opts.category && inferCategory(rec) !== opts.category) return false;
    if (opts.errorsOnly && !isErrorRecord(rec)) return false;
    return true;
  });
}

function shortConvTag(conversationId) {
  if (!conversationId) return "";
  const cid = String(conversationId);
  if (cid.startsWith("ephemeral:")) {
    const parts = cid.split(":");
    const nonce = parts[parts.length - 1] || "";
    return `eph:${nonce.slice(0, 8)}`;
  }
  return `conv:${cid.slice(0, 8)}`;
}

function sessionActionTag(action) {
  if (!action) return "";
  if (action === "reused") return "[REUSED]";
  if (action === "reset_recovered") return "[RESET]";
  if (action === "new") return "[NEW]";
  return `[${String(action).toUpperCase()}]`;
}

function formatRecordFull(rec, logsDir) {
  const tracePath = rec.traceId
    ? path.join(logsDir, "turn-traces", `${rec.traceId}.json`)
    : null;
  const lines = [
    "================================================================",
    `ID:               ${rec.id}`,
    `Timestamp:        ${fmtIso(rec.timestampMs)} (${rec.timestampMs ?? "-"})`,
    `Provider/Profile: ${rec.provider || "-"} / ${rec.profileId || "-"} (${rec.modelSlug || "-"})`,
    `Status/Category:  ${rec.status || "-"} / ${inferCategory(rec)}${rec.errorCode ? ` | errorCode=${rec.errorCode}` : ""}`,
    `Duration/Source:  totalMs=${rec.totalMs ?? "-"} | extractionSource=${rec.extractionSource ?? "-"} | hasEnvelope=${rec.hasEnvelope ?? "-"}`,
    `RawChars:         ${rec.rawResponseChars ?? "-"}`,
    `ConversationId:   ${rec.conversationId || "-"}`,
    `ThreadId:         ${rec.threadId || "-"}`,
    `SessionAction:    ${rec.sessionAction || "-"}${rec.sessionResetReason ? ` (reason=${rec.sessionResetReason})` : ""}`,
    `TraceId:          ${rec.traceId || "-"}`,
    `TraceFile:        ${tracePath && fs.existsSync(tracePath) ? tracePath : "-"}`,
  ];

  const rawText = rec.rawResponse ?? rec.rawResponsePreview;
  if (rawText !== undefined && rawText !== null) {
    lines.push(`--- rawResponse (${String(rawText).length} chars) ---\n${rawText}`);
  }
  const extText = rec.extractedResponse ?? rec.extractedPreview;
  if (extText !== undefined && extText !== null && extText !== rawText) {
    lines.push(`--- extractedResponse (${String(extText).length} chars) ---\n${extText}`);
  }
  return lines.join("\n");
}

function formatRecordCompact(rec) {
  const preview = String(rec.rawResponsePreview || rec.rawResponse || "")
    .replace(/\s+/g, " ")
    .slice(0, 110);
  const convTag = shortConvTag(rec.conversationId);
  const actTag = sessionActionTag(rec.sessionAction);
  return [
    fmtIso(rec.timestampMs),
    rec.id,
    `[${rec.provider || "-"}/${rec.profileId || "-"}:${rec.modelSlug || "-"}]`,
    actTag,
    convTag,
    `${rec.status || "-"}/${inferCategory(rec)}${rec.errorCode ? `:${rec.errorCode}` : ""}`,
    `ms=${rec.totalMs ?? "-"}`,
    `env=${rec.hasEnvelope ?? "-"}`,
    rec.traceId ? `trace=${rec.traceId}` : "",
    preview ? `| ${preview}` : "",
  ]
    .filter(Boolean)
    .join(" ");
}

function buildSummary(records) {
  const byProvider = {};
  const byCategory = {};
  const byStatus = {};
  const byErrorCode = {};
  let totalErrors = 0;

  for (const rec of records) {
    const prov = normalizeProvider(rec.provider) || "unknown";
    const cat = inferCategory(rec);
    const st = String(rec.status || "unknown");
    const err = isErrorRecord(rec);
    if (err) totalErrors += 1;

    byProvider[prov] ??= { total: 0, errors: 0 };
    byProvider[prov].total += 1;
    if (err) byProvider[prov].errors += 1;

    byCategory[cat] ??= { total: 0, errors: 0 };
    byCategory[cat].total += 1;
    if (err) byCategory[cat].errors += 1;

    byStatus[st] = (byStatus[st] || 0) + 1;
    if (rec.errorCode) {
      byErrorCode[rec.errorCode] = (byErrorCode[rec.errorCode] || 0) + 1;
    }
  }

  return {
    totalRecords: records.length,
    totalErrors,
    byProvider,
    byCategory,
    byStatus,
    byErrorCode,
  };
}

function readJsonSafe(filePath) {
  if (!fs.existsSync(filePath)) return null;
  try {
    return JSON.parse(fs.readFileSync(filePath, "utf8"));
  } catch {
    return null;
  }
}

function formatDurationShort(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "0m";
  const totalMinutes = Math.ceil(ms / 60000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours > 0 && minutes > 0) return `${hours}h ${minutes}m`;
  if (hours > 0) return `${hours}h`;
  return `${minutes}m`;
}

function buildLimitsReport(opts) {
  const nowMs = Date.now();
  const filterProvider = opts.provider ? normalizeProvider(opts.provider) : null;
  const filterProfile = opts.profile ? opts.profile.toLowerCase() : null;

  const limitsData = readJsonSafe(path.join(opts.dir, "limits-state.json")) || {};
  const failoverSettings = readJsonSafe(path.join(opts.dir, "failover-settings.json")) || {};
  const cyclesData = readJsonSafe(path.join(opts.dir, "quota-cycles.json")) || {};
  const profilesRoot = path.join(opts.dir, "profiles");

  const byProvider = new Map();
  const ensureProvider = (rawProvider) => {
    const provider = normalizeProvider(rawProvider);
    if (!provider) return null;
    if (filterProvider && provider !== filterProvider) return null;
    if (!byProvider.has(provider)) {
      byProvider.set(provider, { provider, profiles: new Map() });
    }
    return byProvider.get(provider);
  };
  const ensureProfile = (bucket, rawProfileId, meta = {}) => {
    const profileId = String(rawProfileId || "main").trim().toLowerCase() || "main";
    if (filterProfile && profileId !== filterProfile) return null;
    if (!bucket.profiles.has(profileId)) {
      bucket.profiles.set(profileId, {
        profileId,
        displayName: meta.displayName || profileId,
        disabled: meta.disabled ?? null,
        authStatus: meta.authStatus || null,
        lastUsedAtMs: meta.lastUsedAtMs ?? null,
        limitStatus: "unchecked",
        planName: null,
        resetAtMs: null,
        summary: null,
        checkedAtMs: null,
        activeCooldowns: [],
        quotaCycles: [],
      });
    }
    const target = bucket.profiles.get(profileId);
    if (meta.displayName) target.displayName = meta.displayName;
    if (typeof meta.disabled === "boolean") target.disabled = meta.disabled;
    if (meta.authStatus) target.authStatus = meta.authStatus;
    if (Number.isFinite(meta.lastUsedAtMs)) target.lastUsedAtMs = meta.lastUsedAtMs;
    return target;
  };

  // 1. Quét thư mục profiles/<provider>/<profile_id>/meta.json
  if (fs.existsSync(profilesRoot)) {
    for (const provEntry of fs.readdirSync(profilesRoot, { withFileTypes: true })) {
      if (!provEntry.isDirectory()) continue;
      const provBucket = ensureProvider(provEntry.name);
      if (!provBucket) continue;
      const provPath = path.join(profilesRoot, provEntry.name);
      for (const profEntry of fs.readdirSync(provPath, { withFileTypes: true })) {
        if (!profEntry.isDirectory()) continue;
        const meta = readJsonSafe(path.join(provPath, profEntry.name, "meta.json")) || {};
        ensureProfile(provBucket, meta.id || profEntry.name, {
          displayName: meta.displayName || meta.name || profEntry.name,
          disabled: typeof meta.disabled === "boolean" ? meta.disabled : null,
          authStatus: meta.authStatus || null,
          lastUsedAtMs: meta.lastUsedAtMs ?? null,
        });
      }
    }
  }

  // 2. Nạp limits-state.json
  const limitEntries =
    limitsData.entries && typeof limitsData.entries === "object" ? limitsData.entries : {};
  for (const entry of Object.values(limitEntries)) {
    if (!entry || typeof entry !== "object") continue;
    const provBucket = ensureProvider(entry.provider);
    if (!provBucket) continue;
    const prof = ensureProfile(provBucket, entry.profileId);
    if (!prof) continue;
    prof.limitStatus = entry.status || prof.limitStatus;
    prof.planName = entry.planName ?? prof.planName;
    prof.resetAtMs = entry.resetAtMs ?? prof.resetAtMs;
    prof.summary = entry.summary ?? prof.summary;
    prof.checkedAtMs = entry.checkedAtMs ?? prof.checkedAtMs;
    if (entry.modelCooldowns && typeof entry.modelCooldowns === "object") {
      for (const [modelSlug, untilMs] of Object.entries(entry.modelCooldowns)) {
        if (Number.isFinite(untilMs) && untilMs > nowMs) {
          prof.activeCooldowns.push({
            modelSlug,
            untilMs,
            resetAt: new Date(untilMs).toISOString(),
            remainingText: formatDurationShort(untilMs - nowMs),
          });
        }
      }
    }
  }

  // 3. Nạp quota-cycles.json
  if (cyclesData && typeof cyclesData === "object") {
    for (const entry of Object.values(cyclesData)) {
      if (!entry || typeof entry !== "object" || !entry.provider) continue;
      const provBucket = ensureProvider(entry.provider);
      if (!provBucket) continue;
      const prof = ensureProfile(provBucket, entry.profileId);
      if (!prof) continue;
      prof.quotaCycles.push({
        modelSlug: entry.modelSlug || "default",
        hitCount: entry.hitCount || 0,
        lastHitAtMs: entry.lastHitAtMs || null,
        lastResetAtMs: entry.lastResetAtMs || null,
        lastSummary: entry.lastSummary || "",
      });
    }
  }

  const providers = [];
  for (const bucket of byProvider.values()) {
    providers.push({
      provider: bucket.provider,
      profiles: [...bucket.profiles.values()],
    });
  }

  return {
    checkedAt: new Date(nowMs).toISOString(),
    configDir: opts.dir,
    failoverSettings,
    providers,
  };
}

function printLimitsReport(report) {
  console.log(`ConfigDir: ${report.configDir}`);
  const fsCfg = report.failoverSettings || {};
  console.log(
    `Failover:  enabled=${fsCfg.enabled ?? "-"} | autoSwitchOnQuota=${fsCfg.autoSwitchOnQuota ?? "-"} | autoSwitchOnAuth=${fsCfg.autoSwitchOnAuth ?? "-"} | loadBalance=${fsCfg.loadBalance ?? "-"}`,
  );
  if (report.providers.length === 0) {
    console.log("Không tìm thấy profile hoặc dữ liệu limits nào.");
    return;
  }
  for (const prov of report.providers) {
    console.log(`\n[${prov.provider}] (${prov.profiles.length} profile)`);
    for (const p of prov.profiles) {
      const tags = [
        p.disabled === true ? "DISABLED" : null,
        p.authStatus ? `auth=${p.authStatus}` : null,
        p.planName || null,
      ].filter(Boolean);
      console.log(
        `  - ${p.profileId} (${p.displayName}) | limit=${p.limitStatus}${tags.length ? ` | ${tags.join(", ")}` : ""}`,
      );
      if (p.summary) console.log(`      [summary] ${p.summary}`);
      if (p.checkedAtMs) console.log(`      [checked] ${fmtIso(p.checkedAtMs)}`);
      for (const cd of p.activeCooldowns) {
        console.log(
          `      [cooldown] ${cd.modelSlug}: còn ${cd.remainingText} (reset ${cd.resetAt})`,
        );
      }
      for (const cy of p.quotaCycles) {
        console.log(
          `      [cycle] ${cy.modelSlug}: hits=${cy.hitCount} | lastHit=${fmtIso(cy.lastHitAtMs)}`,
        );
      }
    }
  }
}

function readPerformanceRecords(configDir) {
  const logsDir = path.join(configDir, "logs");
  const perfPath = path.join(logsDir, "performance.jsonl");
  if (!fs.existsSync(perfPath)) return { records: [], perfPath };
  const records = [];
  const raw = fs.readFileSync(perfPath, "utf8");
  for (const line of raw.split(/\r?\n/)) {
    if (!line.trim()) continue;
    try {
      const parsed = JSON.parse(line);
      if (parsed && typeof parsed === "object") records.push(parsed);
    } catch {
      // Bỏ qua dòng hỏng
    }
  }
  return { records, perfPath };
}

function buildEphemeralReport(opts) {
  const { records: rawPerf, perfPath } = readPerformanceRecords(opts.dir);
  const { records: rpRecords } = readRecords(opts.dir);
  const targetProvider = opts.provider ? normalizeProvider(opts.provider) : null;

  // Ưu tiên performance.jsonl; nếu thiếu conversationId ephemeral thì bổ sung từ response-parse.jsonl.
  const baseRows = rawPerf.length > 0 ? rawPerf : rpRecords;
  const ephRows = baseRows
    .filter((r) => String(r.conversationId || "").startsWith("ephemeral:"))
    .filter((r) => {
      const prov = normalizeProvider(r.provider);
      if (targetProvider && prov !== targetProvider) return false;
      if (opts.profile && String(r.profileId || "").toLowerCase() !== opts.profile) return false;
      if (
        opts.thread &&
        !(r.threadId && (r.threadId === opts.thread || r.threadId.startsWith(opts.thread)))
      ) {
        return false;
      }
      if (
        opts.trace &&
        !(r.traceId && (r.traceId === opts.trace || r.traceId.startsWith(opts.trace)))
      ) {
        return false;
      }
      return true;
    })
    .sort((a, b) => (a.timestampMs || 0) - (b.timestampMs || 0));

  const seenCids = new Set();
  const lastByTrace = new Map();
  const lastByThreadProv = new Map();
  const byProvider = {};
  const anomalies = [];
  const timeline = [];

  for (const rec of ephRows) {
    const prov = normalizeProvider(rec.provider) || "unknown";
    const cid = String(rec.conversationId || "");
    const b = rec.breakdown || {};
    const subMs = b.timeToSubmitMs ?? null;
    const genMs = b.generationMs ?? null;
    const totMs = b.totalTurnMs ?? rec.totalMs ?? null;
    const gapMs =
      totMs !== null && subMs !== null && genMs !== null && genMs > 0
        ? Math.max(0, totMs - (subMs + genMs))
        : null;

    let action = rec.sessionAction || null;
    let inferred = false;
    if (!action) {
      inferred = true;
      action = seenCids.has(cid) ? "reused" : "new";
    }
    let reason = rec.sessionResetReason || null;

    const prevTrace = rec.traceId ? lastByTrace.get(rec.traceId) : null;
    const tpKey = rec.threadId ? `${rec.threadId}|${prov}` : null;
    const prevThreadProv = tpKey ? lastByThreadProv.get(tpKey) : null;

    const midTraceReset = prevTrace && prevTrace.conversationId !== cid;
    const crossTurnReset =
      !midTraceReset && prevThreadProv && prevThreadProv.conversationId !== cid;

    if (action === "reset_recovered" || midTraceReset || crossTurnReset) {
      if (inferred && (midTraceReset || crossTurnReset)) {
        action = "reset_recovered";
      }
      anomalies.push({
        kind: midTraceReset ? "mid_trace_reset" : crossTurnReset ? "cross_turn_reset" : "reset_recovered",
        timestamp: fmtIso(rec.timestampMs),
        provider: prov,
        profileId: rec.profileId || "-",
        modelSlug: rec.modelSlug || "-",
        threadId: rec.threadId || null,
        traceId: rec.traceId || null,
        fromCid: (midTraceReset ? prevTrace : prevThreadProv)?.conversationId || null,
        toCid: cid,
        reason: reason || (inferred ? "inferred_nonce_changed" : "unknown"),
        inferred,
        subMs,
        genMs,
        totMs,
        gapMs,
        inputTokens: rec.inputTokens ?? null,
      });
    }

    byProvider[prov] ??= {
      totalSteps: 0,
      distinctSessions: new Set(),
      newCount: 0,
      reusedCount: 0,
      resetCount: 0,
      inferredCount: 0,
    };
    const bucket = byProvider[prov];
    bucket.totalSteps += 1;
    bucket.distinctSessions.add(cid);
    if (inferred) bucket.inferredCount += 1;
    if (action === "reused") bucket.reusedCount += 1;
    else if (action === "reset_recovered") bucket.resetCount += 1;
    else bucket.newCount += 1;

    timeline.push({
      timestamp: fmtIso(rec.timestampMs),
      provider: prov,
      profileId: rec.profileId || "-",
      modelSlug: rec.modelSlug || "-",
      threadId: rec.threadId || null,
      traceId: rec.traceId || null,
      conversationId: cid,
      shortCid: shortConvTag(cid),
      action,
      inferred,
      reason,
      subMs,
      genMs,
      totMs,
      gapMs,
      inputTokens: rec.inputTokens ?? null,
    });

    seenCids.add(cid);
    if (rec.traceId) lastByTrace.set(rec.traceId, rec);
    if (tpKey) lastByThreadProv.set(tpKey, rec);
  }

  const summaryByProvider = {};
  for (const [prov, s] of Object.entries(byProvider)) {
    const reusePct =
      s.totalSteps > 0 ? Math.round((s.reusedCount / s.totalSteps) * 1000) / 10 : 0;
    summaryByProvider[prov] = {
      totalSteps: s.totalSteps,
      distinctSessions: s.distinctSessions.size,
      newCount: s.newCount,
      reusedCount: s.reusedCount,
      resetCount: s.resetCount,
      reuseRatePct: reusePct,
      inferredCount: s.inferredCount,
    };
  }

  const limit = opts.recent ?? (opts.thread || opts.trace ? 100 : 15);
  return {
    sourceFile: perfPath,
    totalEphemeralSteps: ephRows.length,
    byProvider: summaryByProvider,
    anomalies,
    recentTimeline: timeline.slice(-Math.max(1, limit)),
  };
}

function printEphemeralReport(report) {
  console.log(`Source: ${report.sourceFile}`);
  console.log(`Total Ephemeral Steps: ${report.totalEphemeralSteps}`);
  if (report.totalEphemeralSteps === 0) {
    console.log("Chưa có bản ghi ephemeral nào khớp bộ lọc.");
    return;
  }
  console.log("\n=== Tổng hợp theo Provider ===");
  for (const [prov, s] of Object.entries(report.byProvider)) {
    console.log(
      `  - ${prov}: steps=${s.totalSteps} | sessions=${s.distinctSessions} | NEW=${s.newCount} | REUSED=${s.reusedCount} (${s.reuseRatePct}%) | RESET=${s.resetCount}${s.inferredCount > 0 ? ` | inferred=${s.inferredCount}` : ""}`,
    );
  }
  if (report.anomalies.length > 0) {
    console.log(`\n=== Sự kiện Reset / Đứt mạch (${report.anomalies.length}) ===`);
    for (const a of report.anomalies.slice(-20)) {
      const gapText = a.gapMs !== null ? ` gap=${a.gapMs}ms` : "";
      const tokText = a.inputTokens !== null ? ` inTok=${a.inputTokens}` : "";
      console.log(
        `  - ${a.timestamp} [${a.provider}/${a.profileId}:${a.modelSlug}] ${a.kind} reason=${a.reason} trace=${a.traceId || "-"} ${shortConvTag(a.fromCid)} -> ${shortConvTag(a.toCid)} (sub=${a.subMs ?? "-"}ms tot=${a.totMs ?? "-"}ms${gapText}${tokText})`,
      );
    }
  }
  console.log(`\n=== Timeline gần nhất (${report.recentTimeline.length}) ===`);
  for (const t of report.recentTimeline) {
    const inf = t.inferred ? "~" : "";
    const reason = t.reason ? ` reason=${t.reason}` : "";
    const gap = t.gapMs !== null && t.gapMs > 1000 ? ` gap=${t.gapMs}ms` : "";
    console.log(
      `  ${t.timestamp} ${sessionActionTag(t.action)}${inf} [${t.provider}/${t.profileId}:${t.modelSlug}] ${t.shortCid} sub=${t.subMs ?? "-"}ms tot=${t.totMs ?? "-"}ms${gap} trace=${t.traceId || "-"}${t.threadId ? ` thread=${t.threadId}` : ""}${reason}`,
    );
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    process.exit(0);
  }

  if (opts.limits) {
    const report = buildLimitsReport(opts);
    if (opts.json) console.log(JSON.stringify(report, null, 2));
    else printLimitsReport(report);
    return;
  }

  if (opts.ephemeral) {
    const report = buildEphemeralReport(opts);
    if (opts.json) console.log(JSON.stringify(report, null, 2));
    else printEphemeralReport(report);
    return;
  }

  const { records: allRecords, loadedFiles, logsDir } = readRecords(opts.dir);
  if (loadedFiles.length === 0) {
    console.error(`Không tìm thấy response-parse.jsonl trong: ${logsDir}`);
    process.exit(1);
  }

  if (opts.summary) {
    const filtered = filterRecords(allRecords, opts);
    const summary = { loadedFiles, ...buildSummary(filtered) };
    if (opts.json) {
      console.log(JSON.stringify(summary, null, 2));
    } else {
      console.log(`Files: ${loadedFiles.join(", ")}`);
      console.log(`Total: ${summary.totalRecords} | Errors: ${summary.totalErrors}`);
      console.log("\nBy Provider:");
      for (const [k, v] of Object.entries(summary.byProvider)) {
        console.log(`  - ${k}: ${v.total} total, ${v.errors} errors`);
      }
      console.log("\nBy Category:");
      for (const [k, v] of Object.entries(summary.byCategory)) {
        console.log(`  - ${k}: ${v.total} total, ${v.errors} errors`);
      }
      console.log("\nBy Status:");
      for (const [k, v] of Object.entries(summary.byStatus)) {
        console.log(`  - ${k}: ${v}`);
      }
      if (Object.keys(summary.byErrorCode).length > 0) {
        console.log("\nBy ErrorCode:");
        for (const [k, v] of Object.entries(summary.byErrorCode).sort((a, b) => b[1] - a[1])) {
          console.log(`  - ${k}: ${v}`);
        }
      }
    }
    return;
  }

  let matched = [];
  let detailed = opts.full;

  if (opts.ids.length > 0) {
    detailed = true;
    matched = allRecords.filter((rec) =>
      opts.ids.some((needle) => rec.id === needle || rec.id.startsWith(needle)),
    );
  } else if (opts.trace) {
    matched = filterRecords(allRecords, opts).filter(
      (rec) => rec.traceId === opts.trace || (rec.traceId && rec.traceId.startsWith(opts.trace)),
    );
  } else if (opts.thread) {
    matched = filterRecords(allRecords, opts).filter(
      (rec) =>
        rec.threadId === opts.thread || (rec.threadId && rec.threadId.startsWith(opts.thread)),
    );
  } else if (opts.conversation) {
    matched = filterRecords(allRecords, opts).filter(
      (rec) =>
        rec.conversationId === opts.conversation ||
        (rec.conversationId && rec.conversationId.startsWith(opts.conversation)),
    );
  } else {
    const filtered = filterRecords(allRecords, opts);
    const limit = Math.max(1, opts.recent ?? 15);
    matched = filtered.slice(-limit).reverse();
  }

  if (opts.json) {
    console.log(JSON.stringify(matched, null, 2));
    return;
  }

  if (matched.length === 0) {
    console.log("Không có bản ghi chẩn đoán phù hợp.");
    return;
  }

  for (const rec of matched) {
    console.log(detailed ? formatRecordFull(rec, logsDir) : formatRecordCompact(rec));
  }
}

main();
