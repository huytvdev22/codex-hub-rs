import { fetchTtsSpeechStream } from "./api";

export type TtsPlaybackState = "idle" | "loading" | "playing" | "paused";

export interface PlayVieNeuOptions {
  text: string;
  voice?: string;
  speed?: number;
  onStateChange?: (state: TtsPlaybackState) => void;
  onError?: (message: string) => void;
}

export interface PlayOsFallbackOptions {
  text: string;
  speed?: number;
  onStateChange?: (state: TtsPlaybackState) => void;
  onError?: (message: string) => void;
}

/** Lọc nhanh Markdown phía client khi dùng giọng đọc dự phòng OS (`speechSynthesis`). */
function stripMarkdownLight(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, " Đoạn mã nguồn. ")
    .replace(/\[\[STEP\]\][\s\S]*?\[\[\/STEP\]\]/g, "")
    .replace(/\[\[CALL\]\][\s\S]*?\[\[\/CALL\]\]/g, "")
    .replace(/\[\[\/?RESP\]\]/g, "")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/https?:\/\/\S+/g, "")
    .replace(/[`*_~#>]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/** Bóc thẻ giao thức nội bộ (`[[STEP]]`, `[[CALL]]`, `[[RESP]]`) trước khi chia đoạn TTS. */
function stripInternalProtocolTagsForSplit(raw: string): string {
  const removePaired = (input: string, open: string, close: string): string => {
    let out = "";
    let rest = input;
    while (true) {
      const start = rest.indexOf(open);
      if (start === -1) break;
      out += rest.slice(0, start);
      const after = rest.slice(start + open.length);
      const end = after.indexOf(close);
      if (end !== -1) {
        rest = after.slice(end + close.length);
      } else {
        return out;
      }
    }
    return out + rest;
  };
  let s = removePaired(raw, "[[STEP]]", "[[/STEP]]");
  s = removePaired(s, "[[CALL]]", "[[/CALL]]");
  return s.replace(/\[\[\/?RESP\]\]/g, "");
}

function hasSpokenContent(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed) return false;
  if (/^[-*_=\s]+$/.test(trimmed)) return false;
  return /[\p{L}\p{N}]/u.test(trimmed);
}

/** Tách 1 block văn bản thường quá dài theo ranh giới câu hoặc khoảng trắng. */
function splitOversizedTextBlock(block: string, maxChars: number): string[] {
  const clean = block.trim();
  if (clean.length <= maxChars) return clean ? [clean] : [];

  const result: string[] = [];
  let rest = clean;
  while (rest.length > maxChars) {
    const window = rest.slice(0, maxChars);
    let cut = -1;

    // Ưu tiên ranh giới dòng, rồi cuối câu, rồi dấu chấm phẩy, rồi khoảng trắng.
    const lastNl = window.lastIndexOf("\n");
    if (lastNl >= Math.floor(maxChars * 0.45)) {
      cut = lastNl + 1;
    }

    if (cut === -1) {
      const sentenceRe = /[.!?…;]+(?=\s|$)/g;
      let match: RegExpExecArray | null;
      while ((match = sentenceRe.exec(window)) !== null) {
        const endPos = match.index + match[0].length;
        if (endPos >= Math.floor(maxChars * 0.35)) {
          cut = endPos;
        }
      }
    }

    if (cut === -1) {
      const lastSpace = window.lastIndexOf(" ");
      if (lastSpace >= Math.floor(maxChars * 0.3)) {
        cut = lastSpace + 1;
      } else {
        cut = maxChars;
      }
    }

    const head = rest.slice(0, cut).trim();
    if (head) result.push(head);
    rest = rest.slice(cut).trim();
  }
  if (rest) result.push(rest);
  return result;
}

/**
 * Chia văn bản Markdown dài thành các đoạn TTS hợp lý (~1.200 ký tự) theo ranh giới đoạn/câu.
 * Giữ nguyên vẹn code fence (```` ``` ```` / `~~~`) và bảng Markdown khi tách.
 */
export function splitTextForTtsSegments(raw: string, maxChars = 1200): string[] {
  const cleaned = stripInternalProtocolTagsForSplit(raw).trim();
  if (!cleaned) return [];
  if (!hasSpokenContent(cleaned)) return [];
  if (cleaned.length <= maxChars) return [cleaned];

  const lines = cleaned.split(/\r?\n/);
  const blocks: Array<{ text: string; isFence: boolean }> = [];
  let buf: string[] = [];
  let inFence = false;
  let fenceChar = "`";
  let fenceLen = 0;

  const flushBuf = (isFence: boolean) => {
    const joined = buf.join("\n").trim();
    buf = [];
    if (joined) {
      blocks.push({ text: joined, isFence });
    }
  };

  for (const line of lines) {
    const trimmed = line.trim();
    if (inFence) {
      buf.push(line);
      let count = 0;
      while (count < trimmed.length && trimmed[count] === fenceChar) count++;
      if (count >= fenceLen && trimmed.slice(count).trim().length === 0) {
        flushBuf(true);
        inFence = false;
      }
      continue;
    }

    const first = trimmed[0];
    if (first === "`" || first === "~") {
      let count = 0;
      while (count < trimmed.length && trimmed[count] === first) count++;
      if (count >= 3) {
        flushBuf(false);
        inFence = true;
        fenceChar = first;
        fenceLen = count;
        buf.push(line);
        continue;
      }
    }

    if (trimmed.length === 0) {
      flushBuf(false);
      continue;
    }

    buf.push(line);
  }
  flushBuf(inFence);

  const pieces: Array<{ text: string; isFence: boolean }> = [];
  for (const b of blocks) {
    if (b.isFence || b.text.length <= maxChars) {
      pieces.push(b);
    } else {
      for (const sub of splitOversizedTextBlock(b.text, maxChars)) {
        pieces.push({ text: sub, isFence: false });
      }
    }
  }

  const segments: string[] = [];
  let current = "";
  for (const p of pieces) {
    if (!current) {
      current = p.text;
      continue;
    }
    const candidate = `${current}\n\n${p.text}`;
    if (candidate.length <= maxChars) {
      current = candidate;
    } else {
      if (hasSpokenContent(current)) {
        segments.push(current);
      }
      current = p.text;
    }
  }
  if (current && hasSpokenContent(current)) {
    segments.push(current);
  }

  // Gộp đuôi quá ngắn vào segment trước để tránh phát 1 request vụn không cần thiết.
  if (segments.length >= 2) {
    const last = segments[segments.length - 1];
    const prev = segments[segments.length - 2];
    if (last.length < 160 && prev.length + 2 + last.length <= maxChars + 260) {
      segments[segments.length - 2] = `${prev}\n\n${last}`;
      segments.pop();
    }
  }

  return segments;
}

/** Trình phát audio streaming PCM 48 kHz Int16 LE từ `POST /v1/audio/speech` (có OS fallback). */
export class StreamingTtsPlayer {
  private abortController: AbortController | null = null;
  private audioCtx: AudioContext | null = null;
  private activeNodes: AudioBufferSourceNode[] = [];
  private wakeResolvers: Array<() => void> = [];
  private runId = 0;
  private mode: "none" | "vieneu" | "os" = "none";
  private paused = false;
  private stateCb: ((state: TtsPlaybackState) => void) | null = null;

  private wakeWaiters(): void {
    const waiters = this.wakeResolvers;
    this.wakeResolvers = [];
    for (const resolve of waiters) {
      resolve();
    }
  }

  private waitForWake(timeoutMs?: number): Promise<void> {
    return new Promise((resolve) => {
      let settled = false;
      let timer: number | null = null;
      const done = () => {
        if (settled) return;
        settled = true;
        if (timer !== null) window.clearTimeout(timer);
        this.wakeResolvers = this.wakeResolvers.filter((fn) => fn !== done);
        resolve();
      };
      this.wakeResolvers.push(done);
      if (timeoutMs !== undefined) {
        timer = window.setTimeout(done, timeoutMs);
      }
    });
  }

  private async waitBeforeNextSegment(
    myRunId: number,
    getCtx: () => AudioContext | null,
    getNextTime: () => number,
  ): Promise<boolean> {
    while (this.runId === myRunId) {
      if (this.paused) {
        await this.waitForWake();
        continue;
      }
      const ctx = getCtx();
      if (ctx && getNextTime() - ctx.currentTime > 25) {
        await this.waitForWake(400);
        continue;
      }
      return true;
    }
    return false;
  }

  async pause(): Promise<void> {
    if (this.paused || this.mode === "none") return;
    if (this.mode === "vieneu" && this.audioCtx) {
      try {
        await this.audioCtx.suspend();
        this.paused = true;
        this.stateCb?.("paused");
      } catch {
        // Bỏ qua nếu context đã đóng.
      }
      return;
    }
    if (this.mode === "os" && typeof window !== "undefined" && "speechSynthesis" in window) {
      try {
        window.speechSynthesis.pause();
        this.paused = true;
        this.stateCb?.("paused");
      } catch {
        // Bỏ qua nếu không hỗ trợ pause.
      }
    }
  }

  async resume(): Promise<void> {
    if (!this.paused || this.mode === "none") return;
    if (this.mode === "vieneu" && this.audioCtx) {
      try {
        await this.audioCtx.resume();
        this.paused = false;
        this.stateCb?.("playing");
        this.wakeWaiters();
      } catch {
        // Bỏ qua nếu context đã đóng.
      }
      return;
    }
    if (this.mode === "os" && typeof window !== "undefined" && "speechSynthesis" in window) {
      try {
        window.speechSynthesis.resume();
        this.paused = false;
        this.stateCb?.("playing");
      } catch {
        // Bỏ qua nếu không hỗ trợ resume.
      }
    }
  }

  stop(): void {
    this.runId += 1;
    this.mode = "none";
    this.paused = false;
    this.stateCb = null;
    this.wakeWaiters();
    if (this.abortController) {
      this.abortController.abort();
      this.abortController = null;
    }
    for (const node of this.activeNodes) {
      try {
        node.onended = null;
        node.stop();
        node.disconnect();
      } catch {
        // Node có thể đã kết thúc sẵn.
      }
    }
    this.activeNodes = [];
    if (this.audioCtx) {
      const ctx = this.audioCtx;
      this.audioCtx = null;
      void ctx.close().catch(() => {});
    }
    if (typeof window !== "undefined" && "speechSynthesis" in window) {
      try {
        window.speechSynthesis.cancel();
      } catch {
        // Bỏ qua nếu nền tảng chưa hỗ trợ.
      }
    }
  }

  async playVieNeu(opts: PlayVieNeuOptions): Promise<void> {
    this.stop();
    const segments = splitTextForTtsSegments(opts.text);
    if (segments.length === 0) {
      opts.onStateChange?.("idle");
      return;
    }

    const myRunId = this.runId;
    this.mode = "vieneu";
    this.paused = false;
    this.stateCb = opts.onStateChange ?? null;
    opts.onStateChange?.("loading");

    let ctx: AudioContext | null = null;
    let sampleRate = 48000;
    let nextTime = 0;
    let startedPlaying = false;
    let streamDone = false;
    let lastNode: AudioBufferSourceNode | null = null;
    let currentController: AbortController | null = null;

    const ensureAudioCtx = async (sr: number): Promise<AudioContext> => {
      if (!ctx) {
        const AudioCtx =
          window.AudioContext ||
          (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
        ctx = new AudioCtx({ sampleRate: sr });
        sampleRate = sr;
        this.audioCtx = ctx;
        if (ctx.state === "suspended" && !this.paused) {
          await ctx.resume().catch(() => {});
        }
        nextTime = ctx.currentTime + 0.04;
      }
      return ctx;
    };

    const scheduleSamples = (activeCtx: AudioContext, pcmBytes: Uint8Array) => {
      if (pcmBytes.length < 2) return;
      const evenLen = pcmBytes.length - (pcmBytes.length % 2);
      const sampleCount = evenLen / 2;
      const floats = new Float32Array(sampleCount);
      const view = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, evenLen);
      for (let i = 0; i < sampleCount; i++) {
        floats[i] = view.getInt16(i * 2, true) / 32768;
      }

      const buffer = activeCtx.createBuffer(1, sampleCount, sampleRate);
      buffer.copyToChannel(floats, 0);
      const node = activeCtx.createBufferSource();
      node.buffer = buffer;
      node.connect(activeCtx.destination);

      const startAt = Math.max(activeCtx.currentTime + 0.02, nextTime);
      node.start(startAt);
      nextTime = startAt + buffer.duration;
      this.activeNodes.push(node);
      lastNode = node;

      node.onended = () => {
        this.activeNodes = this.activeNodes.filter((n) => n !== node);
        if (this.runId === myRunId && streamDone && this.activeNodes.length === 0) {
          this.stop();
          opts.onStateChange?.("idle");
        }
      };

      if (!startedPlaying) {
        startedPlaying = true;
        opts.onStateChange?.(this.paused ? "paused" : "playing");
      }
    };

    try {
      for (let segIdx = 0; segIdx < segments.length; segIdx++) {
        if (this.runId !== myRunId) return;
        if (segIdx > 0) {
          const keepGoing = await this.waitBeforeNextSegment(
            myRunId,
            () => ctx,
            () => nextTime,
          );
          if (!keepGoing) return;
        }

        const controller = new AbortController();
        currentController = controller;
        this.abortController = controller;

        const resp = await fetchTtsSpeechStream(
          {
            input: segments[segIdx],
            voice: opts.voice,
            speed: opts.speed ?? 1.0,
            response_format: "pcm",
            stream: true,
            preprocess_markdown: true,
          },
          controller.signal,
        );
        if (this.runId !== myRunId) return;

        if (!resp.ok) {
          let msg = `TTS lỗi (${resp.status})`;
          try {
            const data = (await resp.json()) as { error?: { message?: string } };
            if (data?.error?.message) msg = data.error.message;
          } catch {
            // Giữ message mặc định.
          }
          if (
            resp.status === 400 &&
            segments.length > 1 &&
            msg.includes("rỗng sau khi lọc Markdown")
          ) {
            continue;
          }
          opts.onError?.(msg);
          this.stop();
          opts.onStateChange?.("idle");
          return;
        }

        const rawSr = Number(resp.headers.get("x-codex-hub-tts-sample-rate") || "48000");
        const segSr = Number.isFinite(rawSr) && rawSr >= 8000 ? rawSr : 48000;

        const reader = resp.body?.getReader();
        if (!reader) {
          opts.onError?.("Trình duyệt không hỗ trợ đọc luồng audio.");
          this.stop();
          opts.onStateChange?.("idle");
          return;
        }

        const activeCtx = await ensureAudioCtx(segSr);
        if (this.runId !== myRunId) return;
        if (segIdx > 0 && nextTime > activeCtx.currentTime) {
          nextTime += 0.15;
        }

        let carryByte: number | null = null;
        while (this.runId === myRunId) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value || value.length === 0) continue;

          let combined: Uint8Array;
          if (carryByte !== null) {
            combined = new Uint8Array(value.length + 1);
            combined[0] = carryByte;
            combined.set(value, 1);
            carryByte = null;
          } else {
            combined = value;
          }

          if (combined.length % 2 === 1) {
            carryByte = combined[combined.length - 1];
            combined = combined.subarray(0, combined.length - 1);
          }
          scheduleSamples(activeCtx, combined);
        }
      }

      if (this.runId !== myRunId) return;
      streamDone = true;
      if (!lastNode || this.activeNodes.length === 0) {
        this.stop();
        opts.onStateChange?.("idle");
      }
    } catch (err) {
      if (this.runId !== myRunId || currentController?.signal.aborted) {
        return;
      }
      opts.onError?.((err as Error).message || "Không thể phát giọng đọc VieNeu.");
      this.stop();
      opts.onStateChange?.("idle");
    }
  }

  playOsFallback(opts: PlayOsFallbackOptions): void {
    this.stop();
    if (typeof window === "undefined" || !("speechSynthesis" in window)) {
      opts.onError?.("Thiết bị không hỗ trợ giọng đọc hệ thống.");
      opts.onStateChange?.("idle");
      return;
    }
    const cleaned = stripMarkdownLight(opts.text);
    if (!cleaned) {
      opts.onStateChange?.("idle");
      return;
    }
    const myRunId = this.runId;
    this.mode = "os";
    this.paused = false;
    this.stateCb = opts.onStateChange ?? null;
    const utter = new SpeechSynthesisUtterance(cleaned);
    utter.lang = "vi-VN";
    utter.rate = Math.min(2, Math.max(0.5, opts.speed ?? 1.0));
    try {
      const voices = window.speechSynthesis.getVoices();
      const viVoice = voices.find((v) => v.lang.toLowerCase().startsWith("vi"));
      if (viVoice) utter.voice = viVoice;
    } catch {
      // Dùng giọng mặc định hệ điều hành.
    }
    utter.onstart = () => {
      if (this.runId === myRunId) opts.onStateChange?.(this.paused ? "paused" : "playing");
    };
    utter.onend = () => {
      if (this.runId === myRunId) {
        this.mode = "none";
        this.paused = false;
        this.stateCb = null;
        opts.onStateChange?.("idle");
      }
    };
    utter.onerror = () => {
      if (this.runId === myRunId) {
        this.mode = "none";
        this.paused = false;
        this.stateCb = null;
        opts.onStateChange?.("idle");
      }
    };
    opts.onStateChange?.("loading");
    window.speechSynthesis.speak(utter);
  }
}
