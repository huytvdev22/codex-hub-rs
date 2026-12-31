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

/** Trình phát audio streaming PCM 48 kHz Int16 LE từ `POST /v1/audio/speech` (có OS fallback). */
export class StreamingTtsPlayer {
  private abortController: AbortController | null = null;
  private audioCtx: AudioContext | null = null;
  private activeNodes: AudioBufferSourceNode[] = [];
  private runId = 0;
  private mode: "none" | "vieneu" | "os" = "none";
  private paused = false;
  private stateCb: ((state: TtsPlaybackState) => void) | null = null;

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
    const myRunId = this.runId;
    const controller = new AbortController();
    this.abortController = controller;
    this.mode = "vieneu";
    this.paused = false;
    this.stateCb = opts.onStateChange ?? null;
    opts.onStateChange?.("loading");

    try {
      const resp = await fetchTtsSpeechStream(
        {
          input: opts.text,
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
        opts.onError?.(msg);
        opts.onStateChange?.("idle");
        return;
      }

      const rawSr = Number(resp.headers.get("x-codex-hub-tts-sample-rate") || "48000");
      const sampleRate = Number.isFinite(rawSr) && rawSr >= 8000 ? rawSr : 48000;

      const reader = resp.body?.getReader();
      if (!reader) {
        opts.onError?.("Trình duyệt không hỗ trợ đọc luồng audio.");
        opts.onStateChange?.("idle");
        return;
      }

      const AudioCtx =
        window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
      const ctx = new AudioCtx({ sampleRate });
      this.audioCtx = ctx;
      if (ctx.state === "suspended") {
        await ctx.resume().catch(() => {});
      }

      let nextTime = ctx.currentTime + 0.04;
      let startedPlaying = false;
      let carryByte: number | null = null;
      let streamDone = false;
      let lastNode: AudioBufferSourceNode | null = null;

      const scheduleSamples = (pcmBytes: Uint8Array) => {
        if (pcmBytes.length < 2) return;
        const evenLen = pcmBytes.length - (pcmBytes.length % 2);
        const sampleCount = evenLen / 2;
        const floats = new Float32Array(sampleCount);
        const view = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, evenLen);
        for (let i = 0; i < sampleCount; i++) {
          floats[i] = view.getInt16(i * 2, true) / 32768;
        }

        const buffer = ctx.createBuffer(1, sampleCount, sampleRate);
        buffer.copyToChannel(floats, 0);
        const node = ctx.createBufferSource();
        node.buffer = buffer;
        node.connect(ctx.destination);

        const startAt = Math.max(ctx.currentTime + 0.02, nextTime);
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
        scheduleSamples(combined);
      }

      if (this.runId !== myRunId) return;
      streamDone = true;
      if (!lastNode || this.activeNodes.length === 0) {
        this.stop();
        opts.onStateChange?.("idle");
      }
    } catch (err) {
      if (this.runId !== myRunId || controller.signal.aborted) {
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
