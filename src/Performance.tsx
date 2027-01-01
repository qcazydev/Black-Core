import { useEffect, useRef, useState } from "react";
import { Gauge, Play, Square } from "lucide-react";
import {
  gib,
  num,
  rpc,
  uid,
  type EngineStatus,
  type Hardware,
  type LocalModel,
  type Stats,
  type Tuning,
} from "./api";
import type { useStudio } from "./useStudio";
import "./performance.css";

type Studio = ReturnType<typeof useStudio>;
type Props = { model: LocalModel; studio: Studio };
type Estimate = {
  cpu?: string;
  gpu?: string;
  cores?: number;
  logical: number;
  cuda: boolean;
  freeRam: number;
  totalRam: number;
  freeVram?: number;
  totalVram?: number;
  totalLayers?: number;
  contextMax?: number;
  maxGpu: number;
  arch: string;
  quant: string;
  blocked: boolean;
  warning?: string;
  ramReserve: number;
  vramReserve: number;
};
type Reading = {
  stats: Stats;
  loadMs: number | null;
  context: number;
  ram?: number;
  vram?: number;
  gpuBuffers?: number;
};
type Result = { profile: Tuning; readings: Reading[]; message?: string };
type Advice = { profile?: Tuning; warning?: string };
const names = { cpu: "CPU", mixed: "RAM + VRAM", gpu: "GPU" };
const describe = (p: Tuning) =>
  names[p.backend] +
  " · потоков " +
  p.threads +
  " · слоёв GPU " +
  p.layers +
  " · окно " +
  num(p.context, 0);
const assess = (path: string, profile: Tuning) =>
  rpc<Estimate>("engine.estimate", { path, ...profile });
const prompt =
  "List all integers from one to two hundred in order using digits, separated by a single space. No other text.";
const stopped = "Тест остановлен.";
const repeats = 2;

function variants(p: Tuning, hw: Estimate): Tuning[] {
  const options = [p, { ...p, backend: "cpu" as const, layers: 0 }];
  if (hw.cuda && hw.totalLayers && hw.totalLayers > 1) {
    const limit = Math.min(hw.maxGpu, hw.totalLayers - 1);
    if (limit)
      options.push({
        ...p,
        backend: "mixed",
        layers: Math.max(
          1,
          Math.floor(limit * (p.backend === "mixed" ? 0.75 : 0.5)),
        ),
      });
    options.push({ ...p, backend: "gpu", layers: hw.totalLayers });
  }
  const threads = p.threads ?? 1;
  if (threads > 1)
    options.push({ ...p, threads: Math.max(1, Math.floor(threads * 0.75)) });
  if (p.context > 512)
    options.push({
      ...p,
      context: Math.max(512, Math.floor(p.context / 512) * 256),
    });
  return [...new Map(options.map((opt) => [describe(opt), opt])).values()];
}

// Prefer a repeatable lower bound over a single fast sample. Never rank partial,
// estimated or extremely short responses, or runs with missing timing data.
function score(r: Result) {
  if (
    r.message ||
    r.readings.length !== repeats ||
    r.readings.some(
      ({ stats: s }) =>
        s.tpsEstimated ||
        !s.tps ||
        !s.promptTps ||
        s.ttftMs == null ||
        (s.outputTokens ?? 0) < 16,
    )
  )
    return 0;
  const speeds = r.readings.map((v) => v.stats.tps!);
  const low = Math.min(...speeds);
  return low >= Math.max(...speeds) * 0.8 ? low : 0;
}

type Controls = { interrupted: Studio["interrupted"]; cancel?: () => void };
const guard = ({ interrupted }: Controls) => {
  if (interrupted.current) throw Error(stopped);
};

// This function owns only the process it starts. In particular a late stop
// from a previous test must never terminate another profile or chat.
async function measure(
  path: string,
  profile: Tuning,
  controls: Controls,
  onChat?: () => void,
): Promise<Reading | undefined> {
  const hw = await assess(path, profile);
  guard(controls);
  if (hw.blocked)
    throw Error(
      hw.warning || "Недостаточно памяти с учётом запаса для Windows.",
    );
  if ((await rpc<EngineStatus>("engine.status")).pid)
    throw Error("Движок уже занят. Проверьте загруженную модель.");
  guard(controls);
  let phase: "load" | "chat" | "idle" = "load";
  let reason = "";
  let pid: number | null = null;
  let ram: number | undefined, vram: number | undefined;
  let pending: Promise<void> | undefined;
  let stopping: Promise<unknown> | undefined;
  const stop = () => {
    if (stopping || phase === "idle") return;
    // Loading starts with a GGUF check, before there is a PID to cancel.
    // Retry from the watchdog until the operation actually completes.
    stopping = (
      phase === "chat"
        ? rpc("ai.cancel")
        : rpc<EngineStatus>("engine.status").then((s) => {
            if (
              phase === "load" &&
              s.pid &&
              s.state === "loading" &&
              s.path === path
            )
              return rpc("engine.unload", { pid: s.pid });
          })
    )
      .catch(() => undefined)
      .finally(() => {
        stopping = undefined;
      });
  };
  const sample = async () => {
    const h = await rpc<Hardware>("monitor");
    if (pid) {
      const rss = h.processes?.find((p) => p.pid === pid)?.ram;
      if (rss != null) ram = Math.max(ram ?? 0, rss);
    }
    if (h.vram != null) vram = Math.max(vram ?? 0, h.vram);
    if (h.ramFree == null || (profile.backend !== "cpu" && h.vramFree == null))
      throw Error("Нет показаний доступной памяти. Тест остановлен.");
    if (
      h.ramFree < hw.ramReserve ||
      (profile.backend !== "cpu" && h.vramFree! < hw.vramReserve)
    )
      throw Error(
        "Свободной памяти осталось меньше запаса для Windows. Тест остановлен.",
      );
  };
  const check = () => {
    if (reason) throw Error(reason);
    guard(controls);
  };
  const timer = window.setInterval(() => {
    if (controls.interrupted.current || reason) {
      stop();
      return;
    }
    if (!pending)
      pending = sample()
        .catch((e) => {
          reason = String(e);
          stop();
        })
        .finally(() => {
          pending = undefined;
        });
  }, 750);
  controls.cancel = stop;
  let restored = false;
  try {
    const engine = await rpc<EngineStatus>("engine.load", { path, ...profile });
    phase = "idle";
    pid = engine.pid;
    check();
    if (
      engine.state !== "ready" ||
      !pid ||
      !engine.context ||
      engine.layers !== profile.layers
    )
      throw Error(
        engine.error || "Движок не подтвердил загрузку выбранного профиля.",
      );
    await pending;
    await sample();
    check();
    if (!onChat) {
      restored = true;
      return;
    }
    onChat();
    const id = uid();
    phase = "chat";
    const response = await rpc<{ stats: Stats; cancelled: boolean }>(
      "ai.chat",
      {
        provider: "builtin",
        model: engine.model,
        context: engine.context,
        id,
        session: id,
        messages: [{ role: "user", content: prompt }],
        tools: false,
        temperature: 0,
        topP: 1,
        maxTokens: 64,
        reasoning: "off",
      },
    );
    phase = "idle";
    await pending;
    await sample();
    check();
    if (response.cancelled) throw Error(stopped);
    return {
      stats: response.stats,
      ram,
      vram,
      gpuBuffers: engine.gpuBuffers,
      loadMs: engine.loadMs,
      context: engine.context,
    };
  } catch (e) {
    check();
    throw e;
  } finally {
    phase = "idle";
    controls.cancel = undefined;
    clearInterval(timer);
    await stopping;
    if (pid && !restored) await rpc("engine.unload", { pid });
  }
}

function Results({ rows }: { rows: Result[] }) {
  return (
    <div className="perf-results">
      {rows.map((r) => (
        <div key={describe(r.profile)} className="perf-row">
          <strong>{describe(r.profile)}</strong>
          {r.readings.map((item, i) => (
            <div className="perf-data" key={i}>
              <span>
                Запрос <b>{num(item.stats.promptTps, 1, " ток/с")}</b>
              </span>
              <span>
                Генерация{" "}
                <b>
                  {item.stats.tpsEstimated ? "≈ " : ""}
                  {num(item.stats.tps, 1, " ток/с")}
                </b>
              </span>
              <span>
                Первый токен <b>{num(item.stats.ttftMs, 0, " мс")}</b>
              </span>
              <span>
                Загрузка <b>{num(item.loadMs, 0, " мс")}</b>
              </span>
              <span>
                RAM процесса <b>{gib(item.ram)}</b>
              </span>
              <span>
                VRAM системы <b>{gib(item.vram)}</b>
              </span>
              {r.profile.backend !== "cpu" && (
                <span>
                  Буферы GPU <b>{gib(item.gpuBuffers)}</b>
                </span>
              )}
              <span>
                Окно движка <b>{num(item.context, 0)}</b>
              </span>
            </div>
          ))}
          {r.message && <small className="perf-note">{r.message}</small>}
          {!r.message && r.readings.length === repeats && !score(r) && (
            <small>
              Скорость нестабильна или данных недостаточно для рекомендации.
            </small>
          )}
        </div>
      ))}
    </div>
  );
}

export default function Performance(props: Props) {
  return <Test key={props.model.path} {...props} />;
}

function Test({ model, studio }: Props) {
  const [hardware, setHardware] = useState<Estimate>();
  const [rows, setRows] = useState<Result[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [running, setRunning] = useState(false);
  const [applied, setApplied] = useState(false);
  const task = useRef<Controls | null>(null);
  const stop = () => {
    const current = task.current;
    if (!current) return;
    current.interrupted.current = true;
    current.cancel?.();
  };
  useEffect(() => stop, []);
  const blocked =
    studio.busy || studio.unloading || studio.engine.state === "loading";
  const best =
    !running && !error
      ? rows.filter((r) => score(r) > 0).sort((a, b) => score(b) - score(a))[0]
      : undefined;

  const start = async () => {
    if (task.current || studio.working.current || blocked) return;
    const runId = uid();
    const controls: Controls = { interrupted: studio.interrupted };
    task.current = controls;
    studio.setWorking(true);
    setRunning(true);
    setError("");
    setApplied(false);
    setRows([]);
    setHardware(undefined);
    setStatus("Проверяю память и параметры GGUF…");
    const results: Result[] = [];
    const publish = () =>
      setRows(results.map((r) => ({ ...r, readings: [...r.readings] })));
    let current: Result | undefined;
    let previousUnloaded = false;
    try {
      const before = await rpc<EngineStatus>("engine.status");
      if (
        before.state === "loading" ||
        (before.pid && (!before.profile || !before.path))
      )
        throw Error("Дождитесь загрузки модели или выгрузите её перед тестом.");
      const path = model.path;
      const recommended = await rpc<Advice>("engine.recommend", {
        path,
        context: studio.s.profiles[path]?.context,
      });
      guard(controls);
      const profile = recommended.profile;
      if (!profile || profile.context < 512)
        throw Error(
          recommended.warning ||
            "Для теста нужно не меньше 512 токенов контекста и свободная память для Windows.",
        );
      const hw = await assess(path, profile);
      setHardware(hw);
      for (const proposal of variants(profile, hw)) {
        guard(controls);
        const estimate = await assess(path, proposal);
        results.push({
          profile: proposal,
          readings: [],
          message: estimate.blocked
            ? "Пропущено. " + (estimate.warning || "Недостаточно памяти.")
            : undefined,
        });
      }
      publish();
      guard(controls);
      const accepted = results.filter((r) => !r.message);
      if (!accepted.length)
        throw Error(
          "Нет допустимых настроек с запасом памяти. Закройте лишние приложения.",
        );
      if (before.pid) {
        await rpc("engine.unload", { pid: before.pid });
        previousUnloaded = true;
      }
      for (let i = 0; i < repeats; i++) {
        for (const row of accepted) {
          guard(controls);
          current = row;
          const n = i * accepted.length + accepted.indexOf(row) + 1;
          const label =
            "Прогон " +
            n +
            " из " +
            accepted.length * repeats +
            " · " +
            describe(row.profile);
          setStatus(label + " · загрузка…");
          const at = Date.now();
          const item = await measure(path, row.profile, controls, () =>
            setStatus(label + " · генерация…"),
          );
          guard(controls);
          if (!item) throw Error("Нет результата генерации.");
          row.readings.push(item);
          studio.record({
            id: uid(),
            at,
            provider: "builtin",
            model: model.name + " · " + describe(row.profile),
            stats: item.stats,
            cancelled: false,
            bench: runId,
          });
          publish();
          current = undefined;
        }
      }
      if (previousUnloaded && before.path && before.profile) {
        setStatus("Возвращаю прежнюю модель…");
        await measure(before.path, before.profile, controls);
        previousUnloaded = false;
      }
      setStatus("Тест завершён. Прогоны сохранены в «Мониторинге».");
    } catch (e) {
      const message = controls.interrupted.current
        ? stopped
        : String(e).replace(/^Error: /, "");
      if (current) {
        current.message = message;
        publish();
      }
      setStatus("");
      setError(
        message +
          (previousUnloaded
            ? " Прежняя модель выгружена. Её настройки сохранены."
            : ""),
      );
    } finally {
      task.current = null;
      studio.setWorking(false);
      setRunning(false);
    }
  };

  return (
    <details className="perf">
      <summary>
        <Gauge size={16} />
        Тест производительности
      </summary>
      <div className="perf-body">
        <small>
          Два прогона на профиль с повторной загрузкой GGUF. Один запрос,
          температура 0, до 64 токенов, рассуждения выключены. При нехватке
          памяти или ошибке тест остановится.
        </small>
        <small>
          После успешного теста Black Core попробует вернуть прежнюю модель. При
          отмене или уходе со страницы тестовая модель выгрузится.
        </small>
        <div className="row">
          {running ? (
            <button onClick={stop}>
              <Square size={13} />
              Остановить тест
            </button>
          ) : (
            <button disabled={blocked} onClick={start}>
              <Play size={14} />
              Запустить тест
            </button>
          )}
        </div>
        {status && <span role="status">{status}</span>}
        {error && (
          <span className="perf-note" role="alert">
            {error}
          </span>
        )}
        {hardware && (
          <small>
            {hardware.cpu || "CPU"} · ядер {hardware.cores ?? "—"} · потоков{" "}
            {hardware.logical}
            <br />
            {hardware.gpu || "Нет данных о GPU"} ·{" "}
            {hardware.cuda
              ? "CUDA доступна"
              : "CUDA недоступна, проверяется только CPU"}
            <br />
            Перед тестом свободно RAM {gib(hardware.freeRam)} из{" "}
            {gib(hardware.totalRam)} · VRAM {gib(hardware.freeVram)} из{" "}
            {gib(hardware.totalVram)}
            <br />
            Запас RAM {gib(hardware.ramReserve)}
            {hardware.cuda && " · VRAM " + gib(hardware.vramReserve)}
            <br />
            {hardware.arch} · {hardware.quant} · {gib(model.size)} · слоёв{" "}
            {hardware.totalLayers ?? "—"} · окно GGUF{" "}
            {num(hardware.contextMax, 0)}
          </small>
        )}
        {best && (
          <div className="perf-best">
            <strong>Лучший устойчивый профиль</strong>
            <span>{describe(best.profile)}</span>
            <small>
              В обоих прогонах не ниже {num(score(best), 1, " ток/с")}. Выбран
              лучший из минимальных результатов с разбросом до 20%. Настройки
              вступят в силу при следующей загрузке.
            </small>
            <button
              disabled={blocked || applied}
              onClick={() => {
                if (studio.working.current) return;
                studio.patch({
                  profiles: {
                    ...studio.s.profiles,
                    [model.path]: { ...best.profile },
                  },
                });
                setApplied(true);
              }}
            >
              {applied ? "Профиль сохранён" : "Применить профиль"}
            </button>
          </div>
        )}
        {!running && !error && !best && rows.length > 0 && (
          <small>
            Устойчивого результата нет. Повторите тест, когда нагрузка на ПК
            снизится.
          </small>
        )}
        {rows.length > 0 && (
          <small>
            Для каждого прогона показаны максимальные показания за время
            замеров. На общую VRAM влияют и другие приложения. Знак ≈ означает
            расчётную скорость.
          </small>
        )}
        <Results rows={rows} />
      </div>
    </details>
  );
}
