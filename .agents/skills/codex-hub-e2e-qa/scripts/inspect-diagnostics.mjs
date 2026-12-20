#!/usr/bin/env node
/**
 * Tra cứu nhanh log chẩn đoán ~/.codex-hub/logs/ (không dùng Python).
 * Cách dùng:
 *   node inspect-diagnostics.mjs [--limit 15] [--status ok|protocol_error|error|blocked] [--category ...] [--json]
 *   node inspect-diagnostics.mjs --id rp_26529da7
 *   node inspect-diagnostics.mjs --trace turn_37850d58
 */

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function parseArgs(argv) {
  const opts = { limit: 15, json: false };
  for (let i = 2; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--json") opts.json = true;
    else if (a === "--limit" && argv[i + 1]) opts.limit = Math.max(1, Number(argv[++i]) || 15);
    else if (a === "--id" && argv[i + 1]) opts.id = argv[++i];
    else if (a === "--trace" && argv[i + 1]) opts.trace = argv[++i];
    else if (a === "--status" && argv[i + 1]) opts.status = argv[++i].toLowerCase();
    else if (a === "--category" && argv[i + 1]) opts.category = argv[++i].toLowerCase();
  }
  return opts;
}

function hubLogsDir() {
  const home = process.env.CODEX_HUB_HOME?.trim() || path.join(os.homedir(), ".codex-hub");
  return path.join(home, "logs");
}

function readJsonl(filePath) {
  if (!fs.existsSync(filePath)) return [];
  return fs
    .readFileSync(filePath, "utf8")
    .split(/\r?\n/)
    .filter((l) => l.trim().length > 0)
    .map((l) => {
      try {
        return JSON.parse(l);
      } catch {
        return null;
      }
    })
    .filter(Boolean);
}

function loadTraceByPrefix(tracesDir, prefix) {
  if (!fs.existsSync(tracesDir)) return null;
  const match = fs.readdirSync(tracesDir).find((f) => f.includes(prefix) && f.endsWith(".json"));
  if (!match) return null;
  try {
    return {
      file: path.join(tracesDir, match),
      data: JSON.parse(fs.readFileSync(path.join(tracesDir, match), "utf8")),
    };
  } catch {
    return null;
  }
}

function fmtTime(ms) {
  if (!ms) return "—";
  try {
    return new Date(ms).toISOString();
  } catch {
    return String(ms);
  }
}

function main() {
  const opts = parseArgs(process.argv);
  const logsDir = hubLogsDir();
  const rpPath = path.join(logsDir, "response-parse.jsonl");
  const tracesDir = path.join(logsDir, "turn-traces");
  const entries = readJsonl(rpPath).reverse();

  if (opts.trace && !opts.id) {
    const found = loadTraceByPrefix(tracesDir, opts.trace);
    if (!found) {
      console.error(`Không tìm thấy trace khớp '${opts.trace}' trong ${tracesDir}`);
      process.exit(1);
    }
    if (opts.json) console.log(JSON.stringify(found, null, 2));
    else {
      console.log(`=== TRACE: ${found.file} ===`);
      console.log(JSON.stringify(found.data, null, 2));
    }
    return;
  }

  if (opts.id) {
    const entry = entries.find((e) => String(e.id || "").includes(opts.id));
    if (!entry) {
      console.error(`Không tìm thấy bản ghi khớp '${opts.id}' trong ${rpPath}`);
      process.exit(1);
    }
    const trace = entry.traceId ? loadTraceByPrefix(tracesDir, entry.traceId) : null;
    if (opts.json) {
      console.log(JSON.stringify({ entry, trace }, null, 2));
      return;
    }
    console.log(`=== DIAGNOSTIC: ${entry.id} ===`);
    console.log(`time             : ${fmtTime(entry.timestampMs)}`);
    console.log(`provider/profile : ${entry.provider}/${entry.profileId} (${entry.modelSlug})`);
    console.log(`status/category  : ${entry.status} / ${entry.category ?? "—"}`);
    console.log(`errorCode        : ${entry.errorCode ?? "—"}`);
    console.log(`traceId          : ${entry.traceId ?? "—"}`);
    console.log(`conversationId   : ${entry.conversationId ?? "—"}`);
    console.log(`totalMs          : ${entry.totalMs ?? "—"}`);
    console.log(`extractionSource : ${entry.extractionSource ?? "—"}`);
    console.log(`hasEnvelope      : ${entry.hasEnvelope ?? "—"}`);
    console.log("\n--- rawResponse (preview 1200 chars) ---");
    console.log((entry.rawResponse ?? entry.rawResponsePreview ?? "").slice(0, 1200));
    console.log("\n--- extractedResponse (preview 800 chars) ---");
    console.log((entry.extractedResponse ?? entry.extractedPreview ?? "").slice(0, 800));
    if (trace) {
      console.log(`\n=== LINKED TRACE: ${trace.file} ===`);
      console.log(JSON.stringify(trace.data, null, 2));
    }
    return;
  }

  const filtered = entries
    .filter((e) => !opts.status || String(e.status || "").toLowerCase() === opts.status)
    .filter((e) => !opts.category || String(e.category || "").toLowerCase() === opts.category)
    .slice(0, opts.limit);

  if (opts.json) {
    console.log(JSON.stringify(filtered, null, 2));
    return;
  }

  if (filtered.length === 0) {
    console.log(`Không có bản ghi phù hợp trong ${rpPath}`);
    return;
  }

  console.log(`Hiển thị ${filtered.length} bản ghi gần nhất từ ${rpPath}:\n`);
  for (const e of filtered) {
    const line = [
      String(e.id || "").slice(0, 11),
      fmtTime(e.timestampMs),
      `${e.status ?? "?"}/${e.category ?? "?"}`,
      `${e.provider}/${e.profileId}:${e.modelSlug}`,
      `ms=${e.totalMs ?? "-"}`,
      `src=${e.extractionSource ?? "-"}`,
      `env=${e.hasEnvelope ?? "-"}`,
      e.errorCode ? `err=${e.errorCode}` : "",
    ]
      .filter(Boolean)
      .join(" | ");
    console.log(line);
  }
}

main();
