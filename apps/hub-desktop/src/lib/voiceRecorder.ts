import { buildSttStreamWsUrl } from "./api";

export type VoiceDictationState = "idle" | "connecting" | "listening" | "finishing" | "error";

export interface LiveVoiceCallbacks {
  onStateChange?: (state: VoiceDictationState) => void;
  onReady?: (language: string) => void;
  onPartial?: (open: string, tail: string) => void;
  onCommit?: (text: string) => void;
  onLevel?: (level: number) => void;
  onError?: (message: string) => void;
}

const TARGET_SAMPLE_RATE = 16000;

function resampleToInt16Pcm(input: Float32Array, srcRate: number): Int16Array {
  if (srcRate === TARGET_SAMPLE_RATE || srcRate <= 0) {
    const out = new Int16Array(input.length);
    for (let i = 0; i < input.length; i++) {
      const s = Math.max(-1, Math.min(1, input[i] ?? 0));
      out[i] = s < 0 ? Math.round(s * 0x8000) : Math.round(s * 0x7fff);
    }
    return out;
  }
  const ratio = srcRate / TARGET_SAMPLE_RATE;
  const outLen = Math.max(1, Math.round(input.length / ratio));
  const out = new Int16Array(outLen);
  for (let i = 0; i < outLen; i++) {
    const pos = i * ratio;
    const idx = Math.floor(pos);
    const frac = pos - idx;
    const a = input[idx] ?? 0;
    const b = idx + 1 < input.length ? (input[idx + 1] ?? a) : a;
    const s = Math.max(-1, Math.min(1, a * (1 - frac) + b * frac));
    out[i] = s < 0 ? Math.round(s * 0x8000) : Math.round(s * 0x7fff);
  }
  return out;
}

function computeRms(input: Float32Array): number {
  if (input.length === 0) return 0;
  let sum = 0;
  for (let i = 0; i < input.length; i++) {
    const v = input[i] ?? 0;
    sum += v * v;
  }
  return Math.min(1, Math.sqrt(sum / input.length) * 4.5);
}

const WORKLET_CODE = `
class PcmCaptureProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this._buf = [];
    this._len = 0;
  }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (!ch || ch.length === 0) return true;
    const copy = new Float32Array(ch.length);
    copy.set(ch);
    this._buf.push(copy);
    this._len += copy.length;
    if (this._len >= Math.floor(sampleRate * 0.1)) {
      const merged = new Float32Array(this._len);
      let off = 0;
      for (const b of this._buf) {
        merged.set(b, off);
        off += b.length;
      }
      this._buf = [];
      this._len = 0;
      this.port.postMessage(merged, [merged.buffer]);
    }
    return true;
  }
}
registerProcessor("codex-pcm-capture", PcmCaptureProcessor);
`;

/**
 * Phiên thu âm & stream PCM 16 kHz mono qua WebSocket `/admin/stt/stream`.
 * Ưu tiên AudioWorkletNode và fallback mượt sang ScriptProcessorNode nếu WebView không hỗ trợ Blob Worklet.
 */
export class LiveVoiceDictation {
  private ws: WebSocket | null = null;
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private scriptNode: ScriptProcessorNode | null = null;
  private workletUrl: string | null = null;
  private doneResolver: (() => void) | null = null;
  private closed = false;
  private readonly callbacks: LiveVoiceCallbacks;

  constructor(callbacks: LiveVoiceCallbacks) {
    this.callbacks = callbacks;
  }

  async start(opts?: {
    lang?: string;
    projectId?: string | null;
    agentId?: string | null;
  }): Promise<void> {
    this.callbacks.onStateChange?.("connecting");
    if (!navigator.mediaDevices?.getUserMedia) {
      this.fail("Trình duyệt / WebView hiện tại không hỗ trợ truy cập micro.");
      return;
    }

    let wsUrl: string;
    try {
      wsUrl = await buildSttStreamWsUrl(opts);
    } catch (e) {
      this.fail(String(e));
      return;
    }

    try {
      this.stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          channelCount: 1,
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      this.fail(
        msg.toLowerCase().includes("denied") || msg.toLowerCase().includes("permission")
          ? "Chưa được cấp quyền micro. Hãy kiểm tra cài đặt quyền riêng tư của hệ điều hành."
          : `Không mở được micro: ${msg}`,
      );
      return;
    }

    if (this.closed) {
      this.cleanupMedia();
      return;
    }

    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    this.ws = ws;

    ws.onmessage = (ev) => {
      if (typeof ev.data !== "string") return;
      try {
        const msg = JSON.parse(ev.data) as {
          type?: string;
          language?: string;
          open?: string;
          tail?: string;
          text?: string;
          message?: string;
        };
        switch (msg.type) {
          case "ready":
            this.callbacks.onReady?.(msg.language ?? "");
            this.callbacks.onStateChange?.("listening");
            break;
          case "partial":
            this.callbacks.onPartial?.(msg.open ?? "", msg.tail ?? "");
            break;
          case "commit":
            if (msg.text) this.callbacks.onCommit?.(msg.text);
            break;
          case "error":
            this.callbacks.onError?.(msg.message ?? "Lỗi nhận dạng giọng nói.");
            this.callbacks.onStateChange?.("error");
            break;
          case "done":
            this.doneResolver?.();
            this.doneResolver = null;
            break;
          default:
            break;
        }
      } catch {
        // Bỏ qua frame không hợp lệ.
      }
    };

    ws.onerror = () => {
      if (!this.closed) {
        this.fail("Mất kết nối WebSocket STT.");
      }
    };

    ws.onclose = () => {
      this.doneResolver?.();
      this.doneResolver = null;
      if (!this.closed) {
        this.cleanupMedia();
        this.callbacks.onStateChange?.("idle");
      }
    };

    await new Promise<void>((resolve, reject) => {
      const onOpen = () => {
        ws.removeEventListener("error", onErr);
        resolve();
      };
      const onErr = () => {
        ws.removeEventListener("open", onOpen);
        reject(new Error("Không kết nối được WebSocket STT."));
      };
      ws.addEventListener("open", onOpen, { once: true });
      ws.addEventListener("error", onErr, { once: true });
    }).catch((e) => {
      this.fail(e instanceof Error ? e.message : String(e));
    });

    if (this.closed || ws.readyState !== WebSocket.OPEN || !this.stream) {
      return;
    }

    const AudioCtx =
      window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
    const ctx = new AudioCtx();
    this.audioCtx = ctx;
    if (ctx.state === "suspended") {
      await ctx.resume().catch(() => {});
    }
    const source = ctx.createMediaStreamSource(this.stream);
    this.sourceNode = source;

    const sendFloatChunk = (chunk: Float32Array) => {
      if (this.closed || !this.ws || this.ws.readyState !== WebSocket.OPEN) return;
      this.callbacks.onLevel?.(computeRms(chunk));
      const pcm16 = resampleToInt16Pcm(chunk, ctx.sampleRate);
      this.ws.send(pcm16.buffer);
    };

    let attachedWorklet = false;
    if (typeof ctx.audioWorklet?.addModule === "function") {
      try {
        const blob = new Blob([WORKLET_CODE], { type: "application/javascript" });
        this.workletUrl = URL.createObjectURL(blob);
        await ctx.audioWorklet.addModule(this.workletUrl);
        const node = new AudioWorkletNode(ctx, "codex-pcm-capture");
        node.port.onmessage = (e) => {
          if (e.data instanceof Float32Array) sendFloatChunk(e.data);
          else if (e.data instanceof ArrayBuffer) sendFloatChunk(new Float32Array(e.data));
        };
        source.connect(node);
        node.connect(ctx.destination);
        this.workletNode = node;
        attachedWorklet = true;
      } catch {
        attachedWorklet = false;
      }
    }

    if (!attachedWorklet) {
      const processor = ctx.createScriptProcessor(4096, 1, 1);
      processor.onaudioprocess = (event) => {
        const data = event.inputBuffer.getChannelData(0);
        sendFloatChunk(new Float32Array(data));
      };
      source.connect(processor);
      processor.connect(ctx.destination);
      this.scriptNode = processor;
    }
  }

  async finish(): Promise<void> {
    if (this.closed) return;
    this.callbacks.onStateChange?.("finishing");
    this.cleanupMedia();
    const ws = this.ws;
    if (ws && ws.readyState === WebSocket.OPEN) {
      await new Promise<void>((resolve) => {
        const timer = window.setTimeout(resolve, 1500);
        this.doneResolver = () => {
          window.clearTimeout(timer);
          resolve();
        };
        try {
          ws.send(JSON.stringify({ type: "finish" }));
        } catch {
          window.clearTimeout(timer);
          resolve();
        }
      });
    }
    this.closed = true;
    try {
      this.ws?.close();
    } catch {
      // ignore
    }
    this.ws = null;
    this.callbacks.onLevel?.(0);
    this.callbacks.onStateChange?.("idle");
  }

  cancel(): void {
    this.closed = true;
    this.doneResolver?.();
    this.doneResolver = null;
    this.cleanupMedia();
    try {
      this.ws?.close();
    } catch {
      // ignore
    }
    this.ws = null;
    this.callbacks.onLevel?.(0);
    this.callbacks.onStateChange?.("idle");
  }

  private fail(message: string): void {
    this.closed = true;
    this.cleanupMedia();
    try {
      this.ws?.close();
    } catch {
      // ignore
    }
    this.ws = null;
    this.callbacks.onLevel?.(0);
    this.callbacks.onError?.(message);
    this.callbacks.onStateChange?.("error");
  }

  private cleanupMedia(): void {
    try {
      this.workletNode?.disconnect();
    } catch {
      // ignore
    }
    this.workletNode = null;
    try {
      this.scriptNode?.disconnect();
    } catch {
      // ignore
    }
    this.scriptNode = null;
    try {
      this.sourceNode?.disconnect();
    } catch {
      // ignore
    }
    this.sourceNode = null;
    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        try {
          track.stop();
        } catch {
          // ignore
        }
      }
      this.stream = null;
    }
    if (this.audioCtx) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    if (this.workletUrl) {
      URL.revokeObjectURL(this.workletUrl);
      this.workletUrl = null;
    }
  }
}
