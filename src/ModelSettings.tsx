import { useState, useEffect } from "react";
import {
  ArrowUpRight,
  Cpu,
  Play,
  SlidersHorizontal,
  Square,
  TriangleAlert,
} from "lucide-react";
import { gib, num, rpc, type LocalModel, type Tuning } from "./api";
import type { LibraryProps } from "./Library";

const modes = {
  cpu: "Только оперативная память (CPU)",
  gpu: "Только видеопамять (GPU)",
  mixed: "Смешанный режим (RAM + VRAM)",
};
const help = {
  cpu: "Все слои обрабатывает процессор. Видеопамять для модели не используется.",
  gpu: "Все доступные слои передаются на GPU. Системе, движку и части данных по-прежнему нужна RAM.",
  mixed:
    "Последние слои обрабатывает GPU, остальные остаются в RAM. Слои могут отличаться по размеру.",
};

type Resources = {
  cpu?: string;
  cores?: number;
  logical: number;
  gpu?: string;
  cuda: boolean;
  totalRam: number;
  freeRam: number;
  totalVram?: number;
  freeVram?: number;
  heldRam: number;
  heldVram: number;
};
type Memory = {
  ram: number;
  fullRam?: number;
  vram: number;
  kv: number;
  warning?: string;
};
type Estimate = Resources &
  Memory & {
    backend: Tuning["backend"];
    totalLayers?: number;
    layers: number;
    mixedLayers: number;
    maxGpu: number;
    blocked: boolean;
    ramReserve: number;
    vramReserve: number;
    quant: string;
    arch: string;
    detailed: boolean;
  };
type Recommendation = Memory & {
  hardware: Resources;
  profile?: Tuning;
  reduced?: boolean;
};

function Advice({
  advice,
  apply,
  disabled,
}: {
  advice: Recommendation;
  apply: (next: Tuning) => void;
  disabled: boolean;
}) {
  const { hardware: h, profile: cfg } = advice;
  return (
    <section className="advice" aria-live="polite">
      <strong>Рекомендовано для вашего ПК</strong>
      <small>
        {h.cpu || "CPU"} · Ядер {h.cores ?? "—"} · Потоков {h.logical}
        <br />
        {h.gpu || "Нет данных о видеокарте"} ·{" "}
        {h.cuda ? "CUDA доступна" : "CUDA недоступна"}
      </small>
      {cfg ? (
        <>
          <dl>
            <dt>
              {cfg.backend === "mixed"
                ? "RAM + VRAM"
                : cfg.backend.toUpperCase()}
            </dt>
            <dd>
              {cfg.backend === "gpu"
                ? "Все слои помещаются в доступную VRAM."
                : cfg.backend === "mixed"
                  ? "Для всех слоёв видеопамяти недостаточно. Часть весов останется в RAM."
                  : h.cuda
                    ? "Для выгрузки слоёв нет достаточного запаса VRAM."
                    : "Доступен процессор."}
            </dd>
            <dt>Слоёв GPU · {cfg.layers}</dt>
            <dd>
              {cfg.layers
                ? "Максимум с учётом кэша, буферов и запаса VRAM."
                : "Видеопамять не требуется."}
            </dd>
            <dt>Потоков · {cfg.threads}</dt>
            <dd>
              {h.cores
                ? cfg.threads === h.cores
                  ? "По потоку на физическое ядро."
                  : "Часть потоков оставлена системе."
                : "По числу доступных потоков CPU."}
            </dd>
            <dt>Контекст · {num(cfg.context, 0)}</dt>
            <dd>
              {advice.reduced
                ? "Уменьшен, чтобы освободить память."
                : "В пределах модели и доступной памяти."}{" "}
              Кэш ≈ {gib(advice.kv)}.
            </dd>
          </dl>
          {advice.fullRam && advice.fullRam > advice.ram && (
            <small>
              При полном чтении таблицы токенов расход RAM может вырасти до{" "}
              {gib(advice.fullRam)}. Чтение с диска может замедлить ответ.
            </small>
          )}
          <div className="row spread">
            <small>
              Оценка RAM ≈ {gib(advice.ram)} · VRAM ≈ {gib(advice.vram)}
            </small>
            <button
              className="primary"
              disabled={disabled}
              onClick={() => apply(cfg)}
            >
              Применить
            </button>
          </div>
        </>
      ) : (
        <div className="warnbox">{advice.warning}</div>
      )}
    </section>
  );
}

export default function ModelSettings({
  p,
  model,
  opt,
  ready,
}: {
  p: LibraryProps;
  model: LocalModel;
  opt: Tuning;
  ready: boolean;
}) {
  const e = p.engine;
  const [estimate, setEstimate] = useState<Estimate>();
  const [evaluated, setEvaluated] = useState<Tuning>();
  const [error, setError] = useState("");
  const [advice, setAdvice] = useState<Recommendation>();
  const [checking, setChecking] = useState(false);
  const loading = e.state === "loading";
  const busy = p.busy || loading;
  const mode = Object.hasOwn(modes, opt.backend)
    ? opt.backend
    : estimate?.backend || "cpu";
  const total = estimate?.totalLayers ?? model.totalLayers;
  const layers =
    mode === "mixed"
      ? (opt.layers ?? estimate?.mixedLayers ?? 1)
      : mode === "gpu"
        ? total
        : 0;
  const changed =
    ready &&
    e.profile &&
    (mode !== e.profile.backend ||
      opt.context !== e.profile.context ||
      layers !== e.layers ||
      (opt.threads ?? null) !== (e.profile.threads ?? null));
  const pending = evaluated !== opt;
  const update = (patch: Partial<Tuning>) => {
    setAdvice(undefined);
    p.onProfile(model.path, { ...opt, backend: mode, ...patch });
  };
  useEffect(() => {
    let valid = true;
    const calc = () =>
      rpc<Estimate>("engine.estimate", { path: model.path, ...opt })
        .then((v) => {
          if (valid) {
            setEstimate(v);
            setEvaluated(opt);
            setError("");
          }
        })
        .catch((reason) => {
          if (valid) setError(String(reason));
        });
    const first = setTimeout(calc, 120);
    const poll = setInterval(calc, 6000);
    return () => {
      valid = false;
      clearTimeout(first);
      clearInterval(poll);
    };
  }, [model.path, opt, e.state, e.pid]);
  async function recommend() {
    setChecking(true);
    try {
      setAdvice(
        await rpc<Recommendation>("engine.recommend", { path: model.path }),
      );
    } catch (reason) {
      p.onError(String(reason));
    } finally {
      setChecking(false);
    }
  }
  const field = (
    label: string,
    prop: "context" | "threads",
    min: number,
    max: number,
    placeholder: string,
    tip: string,
  ) => (
    <label>
      {label}
      <input
        type="number"
        aria-label={label}
        min={min}
        max={max}
        placeholder={placeholder}
        value={opt[prop] ?? ""}
        onChange={(ev) =>
          update({
            [prop]: ev.target.value
              ? Number(ev.target.value)
              : prop === "context"
                ? 0
                : undefined,
          })
        }
        onBlur={() => {
          const val = opt[prop];
          if (val != null)
            update({ [prop]: Math.min(max, Math.max(min, Math.round(val))) });
        }}
      />
      <small>{tip}</small>
    </label>
  );
  return (
    <>
      <div className="row spread tuneHead">
        <small>
          {[
            estimate?.arch,
            estimate?.quant,
            total && "Слоёв с выходным · " + total,
          ]
            .filter(Boolean)
            .join(" · ")}
        </small>
        <button disabled={checking || loading} onClick={recommend}>
          <SlidersHorizontal />
          {checking ? "Проверка…" : "Автоподбор настроек"}
        </button>
      </div>
      {advice && <Advice advice={advice} disabled={busy} apply={update} />}
      <div className="placement" role="group" aria-label="Режим запуска">
        {(Object.keys(modes) as Tuning["backend"][]).map((b) => (
          <button
            key={b}
            disabled={b === "mixed" && (!total || total <= 1 || !estimate)}
            aria-pressed={mode === b}
            onClick={() =>
              update({
                backend: b,
                layers: b === "mixed" ? estimate?.mixedLayers : undefined,
              })
            }
          >
            <span />
            {modes[b]}
          </button>
        ))}
      </div>
      <small>{help[mode]}</small>
      {mode === "mixed" && total && total > 1 && (
        <label className="layerSlider">
          <span className="row spread">
            <span>Слоёв на GPU</span>
            <strong className="mono">
              {layers} из {total}
            </strong>
          </span>
          <input
            type="range"
            min={1}
            max={total - 1}
            aria-label="Слоёв на GPU"
            value={layers ?? 1}
            onChange={(ev) => update({ layers: Number(ev.target.value) })}
          />
          <span className="row spread">
            <small>Больше в RAM</small>
            <small>Больше в VRAM</small>
          </span>
        </label>
      )}
      <details className="advanced">
        <summary>Расширенные настройки</summary>
        <div className="fields">
          {field(
            "Контекст, токенов",
            "context",
            256,
            model.contextMax || 1048576,
            "4096",
            "Длина истории и ответа. Больший контекст требует больше памяти.",
          )}
          {field(
            "Потоки CPU",
            "threads",
            1,
            Math.min(256, estimate?.logical || 256),
            "Выбирает движок",
            "Сколько потоков процессора может использовать модель.",
          )}
        </div>
      </details>
      {estimate && (
        <div className="estimate">
          <div className="memoryGrid" aria-busy={pending}>
            <strong>Память</strong>
            <small>Оценка</small>
            <small>Свободно</small>
            <small>Всего</small>
            <span>RAM</span>
            <span>{pending ? "…" : gib(estimate.ram)}</span>
            <span>{gib(estimate.freeRam)}</span>
            <span>{gib(estimate.totalRam)}</span>
            <span>VRAM</span>
            <span>{pending ? "…" : gib(estimate.vram)}</span>
            <span>{gib(estimate.freeVram)}</span>
            <span>{gib(estimate.totalVram)}</span>
          </div>
          <small>
            Кэш KV ≈ {pending ? "…" : gib(estimate.kv)}. Запас RAM{" "}
            {gib(estimate.ramReserve)}
            {estimate.cuda && " и VRAM " + gib(estimate.vramReserve)}.{" "}
            {estimate.detailed
              ? "Оценка по размерам тензоров GGUF."
              : "Оценка по среднему размеру слоя."}
          </small>
          {!pending && estimate.fullRam && estimate.fullRam > estimate.ram && (
            <small>
              Таблица токенов читается с диска по мере обращения. Если она
              целиком окажется в памяти, потребуется до {gib(estimate.fullRam)}{" "}
              RAM.
            </small>
          )}
          {(estimate.heldRam > 0 || estimate.heldVram > 0) && (
            <small>
              При расчёте учтено освобождение до {gib(estimate.heldRam)} RAM и{" "}
              {gib(estimate.heldVram)} VRAM при выгрузке текущей модели.
            </small>
          )}
          {!pending && estimate.warning && (
            <div className="warnbox row" role="status">
              <TriangleAlert size={16} />
              <div>
                {estimate.warning}
                {mode === "gpu" && estimate.blocked && estimate.maxGpu > 0 && (
                  <div>
                    <button
                      onClick={() =>
                        update({
                          backend: "mixed",
                          layers: estimate.mixedLayers,
                        })
                      }
                    >
                      Выбрать смешанный режим
                    </button>
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}
      {error && <div className="err">{error}</div>}
      {loading && <progress value={e.progress ?? undefined} max={100} />}
      {e.error && <div className="err">{e.error}</div>}
      {ready && (
        <div className="runtimeInfo">
          <strong>Фактическая загрузка системы</strong>
          <span className="mono">
            RAM {gib(p.hardware?.ram)} · VRAM {gib(p.hardware?.vram)}
          </span>
          <div className="row bank">
            <Cpu />
            {e.backend?.toUpperCase()} · {num(e.context, 0, " ток.")} · Загрузка{" "}
            {num(e.loadMs == null ? null : e.loadMs / 1000, 2, " с")}
            {e.layers != null && " · Слоёв GPU " + e.layers}
          </div>
        </div>
      )}
      {p.busy ? (
        <small>
          До окончания генерации загрузка и выгрузка недоступны. Новые настройки
          сохранятся для следующего запуска.
        </small>
      ) : (
        changed && (
          <small role="status">
            Настройки сохранены. Чтобы применить их к работающей модели,
            перезагрузите её.
          </small>
        )
      )}
      <div className="row actions">
        {ready && (
          <button className="primary" onClick={p.chat}>
            В чат
            <ArrowUpRight />
          </button>
        )}
        <button
          disabled={busy || pending || !estimate || estimate.blocked || !!error}
          className={ready ? "" : "primary"}
          onClick={() => {
            if (
              e.state === "ready" &&
              !confirm(
                ready
                  ? "Перезагрузить модель с сохранёнными настройками? Чат сохранится."
                  : "Выгрузить текущую модель и загрузить выбранную? Чат сохранится.",
              )
            )
              return;
            p.load(model);
          }}
        >
          <Play />
          {loading
            ? "Загрузка…"
            : ready
              ? "Перезагрузить"
              : e.state === "ready"
                ? "Переключить"
                : "Загрузить"}
        </button>
        {(e.state === "ready" || loading) && (
          <button disabled={p.busy} onClick={p.unload}>
            <Square />
            Выгрузить
          </button>
        )}
      </div>
    </>
  );
}
