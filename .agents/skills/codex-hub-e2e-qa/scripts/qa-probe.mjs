#!/usr/bin/env node
/**
 * Bộ công cụ đo kiểm chỉ-đọc & benchmark cho `codex-hub-rs`.
 * Không sử dụng Python, không phụ thuộc npm ngoài, không in control-token ra stdout.
 *
 * Cách dùng:
 *   node qa-probe.mjs api
 *   node qa-probe.mjs ram
 *   node qa-probe.mjs sample [count=10] [intervalMs=2000]
 *   node qa-probe.mjs bench-parallel [--tabs 2] [--model gemini/auto] [--timeout-ms 90000]
 *   node qa-probe.mjs skills-e2e [--project <dir>] [--model gemini/auto] [--timeout-ms 120000] [--skip-live]
 */

import { execSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const HUB_HOME = process.env.CODEX_HUB_HOME?.trim() || path.join(os.homedir(), ".codex-hub");
const DEFAULT_PORT = readConfiguredPort();
const BASE_URL = `http://127.0.0.1:${DEFAULT_PORT}`;

function readConfiguredPort() {
  try {
    const cfg = JSON.parse(fs.readFileSync(path.join(HUB_HOME, "config.json"), "utf8"));
    return Number(cfg.port) || 17841;
  } catch {
    return 17841;
  }
}

function readControlToken() {
  const p = path.join(HUB_HOME, "control-token");
  return fs.existsSync(p) ? fs.readFileSync(p, "utf8").trim() : "";
}

function parseElapsedMinutes(etime) {
  if (!etime || etime.includes("-")) return null;
  const parts = etime.split(":").map(Number);
  if (parts.some(Number.isNaN)) return null;
  if (parts.length === 2) return parts[0] + parts[1] / 60;
  if (parts.length === 3) return parts[0] * 60 + parts[1] + parts[2] / 60;
  return null;
}

function snapshotProcesses() {
  const raw = execSync("ps -axo pid,ppid,%cpu,rss,etime,command", {
    encoding: "utf8",
    maxBuffer: 20 * 1024 * 1024,
  });
  const procs = raw
    .trim()
    .split("\n")
    .slice(1)
    .map((line) => {
      const m = line.trim().match(/^(\d+)\s+(\d+)\s+([\d.]+)\s+(\d+)\s+(\S+)\s+([\s\S]+)$/);
      return m ? { pid: +m[1], ppid: +m[2], cpu: +m[3], rssKB: +m[4], etime: m[5], cmd: m[6] } : null;
    })
    .filter(Boolean);

  const byPid = new Map(procs.map((p) => [p.pid, p]));
  const isDescendant = (pid, rootSet) => {
    let cur = pid;
    const seen = new Set();
    while (cur && !seen.has(cur)) {
      if (rootSet.has(cur)) return true;
      seen.add(cur);
      cur = byPid.get(cur)?.ppid;
    }
    return false;
  };

  // Chỉ nhận đúng binary `hub-desktop` / `codex-hub`, loại bỏ cargo/rustc/grep/node
  const hubRoots = new Set(
    procs
      .filter((p) => /(?:^|\/)(?:hub-desktop|codex-hub)(?:\s|$)/.test(p.cmd) && !/cargo|rustc|grep|node|qa-probe/.test(p.cmd))
      .map((p) => p.pid),
  );
  const rustOnly = procs.filter((p) => hubRoots.has(p.pid));
  const chromeOnly = procs.filter(
    (p) =>
      (isDescendant(p.pid, hubRoots) && !hubRoots.has(p.pid)) ||
      (/Google Chrome.*\.codex-hub/.test(p.cmd) && !/cargo|rustc|grep|node|qa-probe/.test(p.cmd)),
  );

  // Ghép WebKit XPC helper thuộc cùng lần mở hub-desktop (etime sát nhau <= 2 phút)
  const hubMin = parseElapsedMinutes(rustOnly[0]?.etime);
  const webkits =
    hubMin === null
      ? []
      : procs.filter((p) => {
          if (!/com\.apple\.WebKit\./.test(p.cmd)) return false;
          const wm = parseElapsedMinutes(p.etime);
          return wm !== null && Math.abs(wm - hubMin) <= 2;
        });

  const sumMB = (list) => +(list.reduce((s, x) => s + x.rssKB, 0) / 1024).toFixed(1);
  const sumCPU = (list) => +list.reduce((s, x) => s + x.cpu, 0).toFixed(1);

  return {
    rustMB: sumMB(rustOnly),
    rustCPU: sumCPU(rustOnly),
    rustProcs: rustOnly.length,
    chromeMB: sumMB(chromeOnly),
    chromeCPU: sumCPU(chromeOnly),
    chromeProcs: chromeOnly.length,
    renderers: chromeOnly.filter((p) => /--type=renderer/.test(p.cmd)).length,
    heavyRenderers: chromeOnly.filter((p) => /--type=renderer/.test(p.cmd) && p.rssKB > 150 * 1024).length,
    extensionProcs: chromeOnly.filter((p) => p.cmd.includes("--extension-process")).length,
    defunct: chromeOnly.filter((p) => p.cmd.includes("defunct")).length,
    webkitMB: sumMB(webkits),
    webkitProcs: webkits.length,
    bgTotalMB: +(sumMB(rustOnly) + sumMB(chromeOnly)).toFixed(1),
    uiTotalMB: +(sumMB(rustOnly) + sumMB(chromeOnly) + sumMB(webkits)).toFixed(1),
    totalCPU: +(sumCPU(rustOnly) + sumCPU(chromeOnly) + sumCPU(webkits)).toFixed(1),
  };
}

async function runApiSmoke() {
  const token = readControlToken();
  const auth = token ? { headers: { Authorization: `Bearer ${token}` } } : {};
  const checks = [
    ["GET /healthz", "/healthz", {}],
    ["GET /openapi.json", "/openapi.json", {}],
    ["GET /v1/models", "/v1/models", {}],
    ["GET /v1/limits", "/v1/limits", {}],
    ["GET /clients/assistant/v1/responses (expect 426)", "/clients/assistant/v1/responses", {}],
    ["GET /admin/storage (no auth -> expect 401)", "/admin/storage", {}],
    ["GET /admin/storage (auth)", "/admin/storage", auth],
    ["GET /admin/updater/settings (auth)", "/admin/updater/settings", auth],
    ["GET /admin/diagnostics (auth)", "/admin/diagnostics", auth],
    ["GET /admin/skills (auth)", "/admin/skills", auth],
    ["GET /admin/codex/status (auth)", "/admin/codex/status", auth],
  ];

  console.log(`=== API SMOKE (${BASE_URL}) ===`);
  let failed = 0;
  for (const [label, url, opts] of checks) {
    try {
      const r = await fetch(BASE_URL + url, { ...opts, signal: AbortSignal.timeout(5000) });
      const text = await r.text();
      let detail = text.slice(0, 120).replace(/\s+/g, " ");
      if (url === "/openapi.json" && r.ok) {
        const j = JSON.parse(text);
        detail = `openapi=${j.openapi} paths=${Object.keys(j.paths || {}).length}`;
      } else if (url === "/v1/models" && r.ok) {
        const j = JSON.parse(text);
        detail = `models=${(j.data || []).length} first=${j.data?.[0]?.id}`;
      } else if (url === "/v1/limits" && r.ok) {
        const j = JSON.parse(text);
        detail = (j.data || []).map((x) => `${x.provider}/${x.profileId}:${x.status}`).join(", ");
      } else if (url === "/admin/diagnostics" && r.ok) {
        const j = JSON.parse(text);
        const first = (j.data || [])[0];
        detail = `count=${(j.data || []).length} latestCategory=${first?.category ?? "null"}`;
      } else if (url === "/admin/skills" && r.ok) {
        const j = JSON.parse(text);
        const list = Array.isArray(j.skills) ? j.skills : [];
        const enabled = list.filter((s) => s.enabled).length;
        const sysCount = list.filter((s) => /\/\.system\//i.test(String(s.path || "").replace(/\\/g, "/"))).length;
        detail = `enabled=${enabled}/${list.length} system=${sysCount}`;
      }
      const okStatus =
        (label.includes("426") && r.status === 426) ||
        (label.includes("401") && r.status === 401) ||
        (!label.includes("426") && !label.includes("401") && r.ok);
      if (!okStatus) failed++;
      console.log(`${okStatus ? "PASS" : "FAIL"} | ${r.status} | ${label} | ${detail}`);
    } catch (e) {
      failed++;
      console.log(`FAIL | ERR | ${label} | ${e.message}`);
    }
  }
  if (failed > 0) process.exitCode = 1;
}

async function runSample(count = 10, intervalMs = 2000) {
  for (let i = 0; i < count; i++) {
    const snap = snapshotProcesses();
    try {
      const h = await fetch(`${BASE_URL}/healthz`, { signal: AbortSignal.timeout(2000) }).then((r) => r.json());
      snap.activeTurns = h.activeTurns;
      snap.httpActiveTurns = h.httpActiveTurns;
    } catch {
      snap.activeTurns = null;
    }
    console.log(JSON.stringify(snap));
    if (i < count - 1) await new Promise((r) => setTimeout(r, intervalMs));
  }
}

async function runBenchParallel(args) {
  const tabsIdx = args.indexOf("--tabs");
  const modelIdx = args.indexOf("--model");
  const timeoutIdx = args.indexOf("--timeout-ms");
  const tabs = tabsIdx >= 0 ? Math.max(1, Number(args[tabsIdx + 1]) || 2) : 2;
  const model = modelIdx >= 0 ? args[modelIdx + 1] : "gemini/auto";
  const timeoutMs = timeoutIdx >= 0 ? Number(args[timeoutIdx + 1]) || 90000 : 90000;

  const workRoot = fs.mkdtempSync(path.join(os.tmpdir(), "codex-hub-bench-"));
  const prompts = [
    "Trả lời ngắn gọn 2 gạch đầu dòng về ưu điểm của Rust.",
    "Trả lời ngắn gọn 2 gạch đầu dòng về ưu điểm của Tauri v2.",
    "Trả lời ngắn gọn 2 gạch đầu dòng về ưu điểm của CDP.",
    "Trả lời ngắn gọn 2 gạch đầu dòng về ưu điểm của Tokio.",
  ];

  const samples = [snapshotProcesses()];
  const timer = setInterval(async () => {
    const s = snapshotProcesses();
    try {
      const h = await fetch(`${BASE_URL}/healthz`, { signal: AbortSignal.timeout(1500) }).then((r) => r.json());
      s.activeTurns = h.activeTurns;
    } catch {}
    samples.push(s);
    console.log("SAMPLE:", JSON.stringify(s));
  }, 2000);

  const startedAt = Date.now();
  const results = await Promise.all(
    Array.from({ length: tabs }, (_, idx) => {
      const dir = path.join(workRoot, `tab${idx + 1}`);
      fs.mkdirSync(dir, { recursive: true });
      const prompt = prompts[idx % prompts.length];
      return new Promise((resolve) => {
        const t0 = Date.now();
        const chunks = [];
        const child = spawn(
          "codex",
          ["exec", "-m", model, "--skip-git-repo-check", "--sandbox", "read-only", prompt],
          { cwd: dir, stdio: ["ignore", "pipe", "pipe"] },
        );
        child.stdout.on("data", (d) => chunks.push(d.toString()));
        child.stderr.on("data", (d) => chunks.push(d.toString()));
        const killer = setTimeout(() => child.kill("SIGTERM"), timeoutMs);
        child.on("close", (code) => {
          clearTimeout(killer);
          const text = chunks.join("");
          const sorry = /google\.com\/sorry|unusual traffic|CAPTCHA/i.test(text);
          resolve({
            tab: idx + 1,
            code,
            elapsedMs: Date.now() - t0,
            blockedByGoogle: sorry,
            tail: text.trim().split("\n").slice(-2).join(" | ").slice(0, 140),
          });
        });
      });
    }),
  );

  clearInterval(timer);
  samples.push(snapshotProcesses());
  fs.rmSync(workRoot, { recursive: true, force: true });

  const peakBgMB = Math.max(...samples.map((s) => s.bgTotalMB));
  const peakCpu = Math.max(...samples.map((s) => s.totalCPU));
  const peakHeavy = Math.max(...samples.map((s) => s.heavyRenderers));
  console.log("SUMMARY:", JSON.stringify({ model, tabs, wallMs: Date.now() - startedAt, peakBgMB, peakCpu, peakHeavy, results }, null, 2));
}

const SYSTEM_SKILL_NAMES = ["openai-docs", "imagegen", "skill-creator", "skill-installer"];
const ANTIBOT_RE = /google\.com\/sorry|unusual traffic|CAPTCHA/i;

function readFrontmatterName(skillMdPath, fallback) {
  try {
    const raw = fs.readFileSync(skillMdPath, "utf8").trimStart();
    if (raw.startsWith("---")) {
      const end = raw.indexOf("\n---", 3);
      if (end > 0) {
        const front = raw.slice(3, end);
        for (const line of front.split(/\r?\n/)) {
          const m = line.trim().match(/^name:\s*["']?([^"'\n]+?)["']?\s*$/);
          if (m && m[1].trim()) return m[1].trim();
        }
      }
    }
  } catch {}
  return fallback;
}

function scanProjectAgentSkills(projectDir) {
  const root = path.join(projectDir, ".agents", "skills");
  if (!fs.existsSync(root) || !fs.statSync(root).isDirectory()) return [];
  const names = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory() || entry.name.startsWith(".")) continue;
    const skillMd = path.join(root, entry.name, "SKILL.md");
    if (fs.existsSync(skillMd)) {
      names.push(readFrontmatterName(skillMd, entry.name));
    }
  }
  return names.sort();
}

function readAssistantSkillsEnabled() {
  try {
    const cfg = JSON.parse(fs.readFileSync(path.join(HUB_HOME, "assistant.json"), "utf8"));
    return cfg.skillsEnabled !== false;
  } catch {
    return true;
  }
}

function extractCodexFinalText(raw) {
  const lines = raw.split(/\r?\n/);
  let startIdx = -1;
  for (let i = lines.length - 1; i >= 0; i--) {
    if (lines[i].trim() === "codex") {
      startIdx = i + 1;
      break;
    }
  }
  if (startIdx < 0) return raw.trim();
  const tail = [];
  for (let i = startIdx; i < lines.length; i++) {
    if (lines[i].trim() === "tokens used") break;
    tail.push(lines[i]);
  }
  return tail.join("\n").trim();
}

function extractListedSkillNames(text) {
  const seen = [];
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    const bulletBacktick = trimmed.match(/^[-*•]\s*(?:\*\*)?`([a-zA-Z0-9][a-zA-Z0-9._-]*)`(?:\*\*)?/);
    if (bulletBacktick) {
      seen.push(bulletBacktick[1].toLowerCase());
      continue;
    }
    const colonInline = trimmed.match(/:\s*(`[^`]+`(?:\s*,\s*`[^`]+`)*)/);
    if (colonInline) {
      for (const m of colonInline[1].matchAll(/`([a-zA-Z0-9][a-zA-Z0-9._-]*)`/g)) {
        seen.push(m[1].toLowerCase());
      }
    }
  }
  return seen;
}

function hasTextToken(textLower, name) {
  const target = name.toLowerCase();
  const escaped = target.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?<![a-z0-9_-])${escaped}(?![a-z0-9_-])`, "i").test(textLower);
}

function findDuplicates(list) {
  const counts = new Map();
  for (const item of list) counts.set(item, (counts.get(item) || 0) + 1);
  return [...counts.entries()].filter(([, c]) => c > 1).map(([k]) => k);
}

async function runSkillsE2e(args) {
  const projIdx = args.indexOf("--project");
  const modelIdx = args.indexOf("--model");
  const timeoutIdx = args.indexOf("--timeout-ms");
  const skipLive = args.includes("--skip-live");
  const model = modelIdx >= 0 && args[modelIdx + 1] ? args[modelIdx + 1] : "gemini/auto";
  const timeoutMs = timeoutIdx >= 0 ? Number(args[timeoutIdx + 1]) || 120000 : 120000;
  const userProject = projIdx >= 0 && args[projIdx + 1] ? path.resolve(args[projIdx + 1]) : null;

  const token = readControlToken();
  const auth = token ? { headers: { Authorization: `Bearer ${token}` } } : {};
  let failed = 0;
  const report = { mode: skipLive ? "skip-live" : "live", model, checks: {} };

  // Check 1: GET /admin/skills
  let uiEnabledNames = [];
  try {
    const r = await fetch(`${BASE_URL}/admin/skills`, { ...auth, signal: AbortSignal.timeout(5000) });
    if (!r.ok) {
      failed++;
      console.log(`FAIL | Check 1 GET /admin/skills | HTTP ${r.status}`);
      report.checks.adminSkills = { pass: false, status: r.status };
    } else {
      const data = await r.json();
      const allSkills = Array.isArray(data.skills) ? data.skills : [];
      uiEnabledNames = allSkills.filter((s) => s.enabled && s.name).map((s) => String(s.name));
      const leakedSystem = allSkills
        .map((s) => String(s.name || ""))
        .filter((n) => SYSTEM_SKILL_NAMES.includes(n.toLowerCase()));
      const pass = leakedSystem.length === 0;
      if (!pass) failed++;
      console.log(
        `${pass ? "PASS" : "FAIL"} | Check 1 GET /admin/skills | enabled=${uiEnabledNames.length}/${allSkills.length} systemLeaked=${JSON.stringify(leakedSystem)}`,
      );
      report.checks.adminSkills = { pass, uiEnabledNames, total: allSkills.length, leakedSystem };
    }
  } catch (e) {
    failed++;
    console.log(`FAIL | Check 1 GET /admin/skills | ${e.message}`);
    report.checks.adminSkills = { pass: false, error: e.message };
  }

  // Chuẩn bị dự án test (thật hoặc sentinel tạm)
  let tempProjectDir = null;
  const projectDir =
    userProject ||
    (() => {
      tempProjectDir = fs.mkdtempSync(path.join(os.tmpdir(), "codex-hub-skills-qa-"));
      const skillDir = path.join(tempProjectDir, ".agents", "skills", "qa-local-sentinel");
      fs.mkdirSync(skillDir, { recursive: true });
      fs.writeFileSync(
        path.join(skillDir, "SKILL.md"),
        "---\nname: qa-local-sentinel\ndescription: Skill kiểm thử E2E tạm thời để xác minh Codex gửi skill cục bộ của dự án.\n---\n# QA Local Sentinel\nChỉ dùng để xác nhận khả năng phát hiện skill cục bộ.\n",
        "utf8",
      );
      return tempProjectDir;
    })();

  try {
    const expectedProjectSkills = scanProjectAgentSkills(projectDir);
    console.log(`INFO | Project dir: ${projectDir} | .agents/skills: ${JSON.stringify(expectedProjectSkills)}`);
    report.projectDir = projectDir;
    report.expectedProjectSkills = expectedProjectSkills;

    if (skipLive) {
      console.log("SKIP | Check 2 (Codex CLI) & Check 3 (Assistant API) do --skip-live");
      console.log("SUMMARY:", JSON.stringify(report, null, 2));
      if (failed > 0) process.exitCode = 1;
      return;
    }

    // Check 2: Codex CLI thật (2 nguồn hợp nhất: Codex Host + Ecosystem -> Skills)
    const codexPrompt =
      "Chỉ dựa vào prompt hiện tại (KHÔNG chạy bất kỳ lệnh/tool nào), liệt kê CHÍNH XÁC từng tên skill bạn thấy trong mục [KỸ NĂNG KHẢ DỤNG]. Mỗi skill một dòng gạch đầu dòng dạng `- `tên-skill``.";
    const codexRes = await new Promise((resolve) => {
      const t0 = Date.now();
      const chunks = [];
      const child = spawn(
        "codex",
        ["exec", "-C", projectDir, "-m", model, "--skip-git-repo-check", "--sandbox", "read-only", codexPrompt],
        { stdio: ["ignore", "pipe", "pipe"] },
      );
      child.stdout.on("data", (d) => chunks.push(d.toString()));
      child.stderr.on("data", (d) => chunks.push(d.toString()));
      const killer = setTimeout(() => child.kill("SIGTERM"), timeoutMs);
      child.on("close", (code) => {
        clearTimeout(killer);
        resolve({ code, elapsedMs: Date.now() - t0, raw: chunks.join("") });
      });
    });

    if (ANTIBOT_RE.test(codexRes.raw)) {
      console.log("BLOCKED_ANTIBOT | Check 2 Codex CLI gặp google.com/sorry hoặc CAPTCHA — dừng ngay, không retry.");
      process.exitCode = 2;
      return;
    }

    const codexReply = extractCodexFinalText(codexRes.raw);
    const codexReplyLower = codexReply.toLowerCase();
    const codexListed = extractListedSkillNames(codexReply);
    const codexDuplicates = findDuplicates(codexListed);
    const codexMissingProject = expectedProjectSkills.filter((n) => !hasTextToken(codexReplyLower, n));
    const codexMissingUi =
      expectedProjectSkills.length + uiEnabledNames.length <= 25
        ? uiEnabledNames.filter((n) => !hasTextToken(codexReplyLower, n))
        : [];
    const codexLeakedSystem = SYSTEM_SKILL_NAMES.filter((n) => hasTextToken(codexReplyLower, n));
    const codexPass =
      codexRes.code === 0 &&
      codexMissingProject.length === 0 &&
      codexMissingUi.length === 0 &&
      codexLeakedSystem.length === 0 &&
      codexDuplicates.length === 0;
    if (!codexPass) failed++;
    console.log(
      `${codexPass ? "PASS" : "FAIL"} | Check 2 Codex CLI (${codexRes.elapsedMs}ms, code=${codexRes.code}) | missingProject=${JSON.stringify(codexMissingProject)} missingUi=${JSON.stringify(codexMissingUi)} leakedSystem=${JSON.stringify(codexLeakedSystem)} duplicates=${JSON.stringify(codexDuplicates)}`,
    );
    report.checks.codexCli = {
      pass: codexPass,
      code: codexRes.code,
      elapsedMs: codexRes.elapsedMs,
      listedCount: codexListed.length,
      missingProject: codexMissingProject,
      missingUi: codexMissingUi,
      leakedSystem: codexLeakedSystem,
      duplicates: codexDuplicates,
      replyPreview: codexReply.slice(0, 600),
    };

    // Check 3: Assistant API (chỉ 1 nguồn UI Ecosystem -> Skills)
    const assistantSkillsEnabled = readAssistantSkillsEnabled();
    const uiLowerSet = new Set(uiEnabledNames.map((n) => n.toLowerCase()));
    const projectOnlySkills = expectedProjectSkills.filter((n) => !uiLowerSet.has(n.toLowerCase()));
    const tid = `qa-skills-e2e-${Date.now()}`;
    const tAsst0 = Date.now();
    const asstRes = await fetch(`${BASE_URL}/clients/assistant/v1/responses`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      signal: AbortSignal.timeout(timeoutMs),
      body: JSON.stringify({
        model,
        stream: false,
        metadata: { thread_id: tid },
        input:
          "Chỉ dựa vào prompt hiện tại (KHÔNG gọi tool nào), liệt kê CHÍNH XÁC từng tên skill bạn thấy trong mục kỹ năng sẵn có của prompt. Mỗi skill một dòng gạch đầu dòng dạng `- `tên-skill`` (nếu không có skill nào hãy trả lời đúng: KHONG_CO_SKILL).",
      }),
    });
    const asstElapsedMs = Date.now() - tAsst0;
    const asstBody = await asstRes.json().catch(() => ({}));
    const asstText =
      (asstBody.output || [])
        .flatMap((o) => o.content || [])
        .map((c) => c.text || "")
        .join("\n") ||
      asstBody.output_text ||
      JSON.stringify(asstBody);

    if (ANTIBOT_RE.test(asstText)) {
      console.log("BLOCKED_ANTIBOT | Check 3 Assistant API gặp google.com/sorry hoặc CAPTCHA — dừng ngay, không retry.");
      process.exitCode = 2;
      return;
    }

    const asstLower = asstText.toLowerCase();
    const asstMissingUi = assistantSkillsEnabled
      ? uiEnabledNames.filter((n) => !hasTextToken(asstLower, n))
      : [];
    const asstLeakedProject = projectOnlySkills.filter((n) => hasTextToken(asstLower, n));
    const asstLeakedSystem = SYSTEM_SKILL_NAMES.filter((n) => hasTextToken(asstLower, n));
    const asstPass =
      asstRes.ok &&
      asstMissingUi.length === 0 &&
      asstLeakedProject.length === 0 &&
      asstLeakedSystem.length === 0 &&
      (assistantSkillsEnabled || /KHONG_CO_SKILL/i.test(asstText));
    if (!asstPass) failed++;
    console.log(
      `${asstPass ? "PASS" : "FAIL"} | Check 3 Assistant API (${asstElapsedMs}ms, status=${asstRes.status}, skillsEnabled=${assistantSkillsEnabled}) | missingUi=${JSON.stringify(asstMissingUi)} leakedProject=${JSON.stringify(asstLeakedProject)} leakedSystem=${JSON.stringify(asstLeakedSystem)}`,
    );
    report.checks.assistantApi = {
      pass: asstPass,
      status: asstRes.status,
      elapsedMs: asstElapsedMs,
      threadId: tid,
      skillsEnabled: assistantSkillsEnabled,
      missingUi: asstMissingUi,
      leakedProject: asstLeakedProject,
      leakedSystem: asstLeakedSystem,
      replyPreview: asstText.slice(0, 600),
    };
  } finally {
    if (tempProjectDir) {
      fs.rmSync(tempProjectDir, { recursive: true, force: true });
    }
  }

  console.log("SUMMARY:", JSON.stringify(report, null, 2));
  if (failed > 0) process.exitCode = 1;
}

const [, , cmd = "ram", ...rest] = process.argv;
if (cmd === "api") {
  await runApiSmoke();
} else if (cmd === "ram") {
  console.log(JSON.stringify(snapshotProcesses(), null, 2));
} else if (cmd === "sample") {
  await runSample(Number(rest[0]) || 10, Number(rest[1]) || 2000);
} else if (cmd === "bench-parallel") {
  await runBenchParallel(rest);
} else if (cmd === "skills-e2e") {
  await runSkillsE2e(rest);
} else {
  console.error("Usage: node qa-probe.mjs [api|ram|sample [count] [intervalMs]|bench-parallel [--tabs N] [--model M] [--timeout-ms MS]|skills-e2e [--project DIR] [--model M] [--timeout-ms MS] [--skip-live]]");
  process.exit(1);
}
