import { invoke } from "@tauri-apps/api/core";
export const rpc = <T = any>(op: string, data: unknown = {}): Promise<T> =>
  invoke<T>("rpc", { op, data });
export const uid = () => crypto.randomUUID();
export const providers = {
  builtin: "Black Core",
  lmstudio: "LM Studio",
  ollama: "Ollama",
  compatible: "OpenAI-совместимый",
  opencode: "OpenCode Go",
  nvidia: "NVIDIA API",
  openrouter: "OpenRouter",
  groq: "Groq",
  openai: "OpenAI",
  anthropic: "Anthropic",
  gemini: "Google Gemini",
};
export type Provider = keyof typeof providers;
export const freeProviders = ["openrouter", "groq"] as const;
export type FreeProvider = (typeof freeProviders)[number];
export const isFreeProvider = (p: Provider): p is FreeProvider =>
  p === "openrouter" || p === "groq";
export type Model = {
  id: string;
  name: string;
  context?: number | null;
  tools?: boolean | null;
  vision?: boolean | null;
  training?: boolean | null;
  reasoning?: string[];
  inputPrice?: number | null;
  outputPrice?: number | null;
};
export type Config = {
  provider: Provider;
  baseUrl: string;
  model: string;
  temperature?: number;
  topP?: number;
  context: number;
  maxTokens: number;
  reasoning?: string;
  limitReasoning?: boolean;
  inputPrice?: number;
  outputPrice?: number;
  supportsTools?: boolean;
};
export type Configs = Record<Provider, Config>;
export const cloud = (cfg: Config) => {
  if (cfg.provider === "builtin") return false;
  if (!["ollama", "lmstudio", "compatible"].includes(cfg.provider)) return true;
  try {
    return !["localhost", "127.0.0.1", "[::1]"].includes(
      new URL(cfg.baseUrl).hostname,
    );
  } catch {
    return true;
  }
};
export const unencryptedRemote = (cfg: Config) => {
  if (
    !cloud(cfg) ||
    !["lmstudio", "ollama", "compatible"].includes(cfg.provider)
  )
    return false;
  try {
    return new URL(cfg.baseUrl).protocol === "http:";
  } catch {
    // The Rust adapter will reject the invalid URL before making any request.
    return false;
  }
};
export const goTrainingNotice = (model?: Model) =>
  model?.training === true
    ? "Провайдер может использовать содержимое запросов для обучения модели. Не отправляйте конфиденциальные данные."
    : model?.training === false
      ? ""
      : "Данные об использовании запросов для обучения недоступны. Проверьте условия модели перед отправкой.";
export const initialConfigs = Object.fromEntries(
  (Object.keys(providers) as Provider[]).map((provider) => [
    provider,
    {
      provider,
      baseUrl:
        provider === "ollama"
          ? "http://127.0.0.1:11434"
          : provider === "lmstudio"
            ? "http://127.0.0.1:1234/v1"
            : provider === "compatible"
              ? "http://127.0.0.1:8080/v1"
              : "",
      model: "",
      maxTokens: 2048,
      context: 4096,
    },
  ]),
) as Configs;
export type Hardware = {
  at: number;
  cpu?: number;
  cpuName?: string;
  cpuMHz?: number;
  cpuTemp?: number;
  gpu?: number;
  gpuName?: string;
  gpuTemp?: number;
  gpuMHz?: number;
  ram?: number;
  ramTotal?: number;
  ramFree?: number;
  vram?: number;
  vramTotal?: number;
  vramFree?: number;
  disk?: number;
  processes?: { pid: number; name: string; ram: number | null }[];
};
export type RouterQuota = { limit: number | null; remaining: number | null };
export type RateLimit = {
  requestsLimit: number | null;
  requestsRemaining: number | null;
  tokensLimit: number | null;
  tokensRemaining: number | null;
};
export type Stats = {
  rateLimit?: RateLimit;
  inputTokens?: number;
  outputTokens?: number;
  ttftMs?: number;
  durationMs?: number;
  tps?: number;
  tpsEstimated?: boolean;
  promptTps?: number;
  cost?: number;
  costEstimated?: boolean;
  context?: number;
  allowance?: number;
  billingSource?: string;
  listCost?: number;
  reasoningTokens?: number;
};
export type Run = {
  id: string;
  at: number;
  model: string;
  provider: Provider;
  stats: Stats;
  bench?: string;
  cancelled: boolean;
};
export const num = (n: number | null | undefined, d = 1, unit = "") =>
  n == null || !Number.isFinite(n)
    ? "Недоступно"
    : n.toLocaleString("ru-RU", { maximumFractionDigits: d }) + unit;
export const gib = (v?: number | null) =>
  num(v == null ? null : v / 1073741824, 2, " ГиБ");
export const when = (at: number) =>
  new Date(at).toLocaleString("ru-RU", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
export type EngineStatus = {
  state: "idle" | "loading" | "ready" | "error";
  model: string | null;
  path: string | null;
  backend: string | null;
  pid: number | null;
  error: string | null;
  log: string[];
  context: number | null;
  loadMs: number | null;
  layers: number | null;
  profile?: Tuning;
  gpuBuffers?: number;
  released?: {
    pid: number;
    resident?: number;
    ramBefore?: number;
    ramAfter?: number;
    vramBefore?: number;
    vramAfter?: number;
  };
  progress: number | null;
};
export type LocalModel = {
  path: string;
  name: string;
  size: number;
  parts?: number;
  sourceDir?: string;
  estimate: number;
  contextMax?: number | null;
  totalLayers?: number | null;
};
export type Tuning = {
  backend: "cpu" | "mixed" | "gpu";
  threads?: number;
  layers?: number;
  context: number;
};
