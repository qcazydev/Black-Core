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

// Signed --ctx-size with room for llama.cpp's alignment.
const maxContext = 2147483392;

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
    canOverride?: boolean;
    alternative?: Recommendation;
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
  requested?: number;
  modelLimit?: number;
  ramShortfall?: number;
};

function Advice({
  advice,
  dismiss,
  current,
  apply,
  disabled,
}: {
  advice: Recommendation;
  dismiss: () => void;
  current: number;
  apply: (next: Tuning) => void;
  disabled: boolean;
}) {
  const { hardware: h, profile: cfg } = advice;
  return (
    <section className="advice" aria-live="polite">
      <strong>
        {cfg ? "Рекомендовано для вашего ПК" : "Проверка настроек"}
      </strong>
      <small>
        {h.cpu || "CPU"} · Ядер {h.cores ?? "—"} · Потоков {h.logical}
        <br />
        {h.gpu || "Нет данных о видеокарте"} ·{" "}
        {h.cuda ? "CUDA доступна" : "CUDA недоступна"}
      </small>
      {!!advice.ramShortfall && !!advice.requested && (
        <small>
          Для окна в{" "}
          {num(
            Math.min(advice.requested, advice.modelLimit ?? advice.requested),
            0,
          )}{" "}
          токенов при доступной видеопамяти не хватает примерно{" "}
          {gib(advice.ramShortfall)} оперативной памяти с учётом системного
          запаса.
        </small>
      )}
      {advice.reduced && cfg && advice.requested && (
        <div className="warnbox" role="status">
          Запрошено {num(advice.requested, 0)} токенов.{" "}
          {advice.modelLimit && advice.modelLimit < advice.requested
            ? "Окно больше заявленного в GGUF. "
            : ""}
          С учётом доступной памяти предложено {num(cfg.context, 0)}. Чтобы
          изменить сохранённые настройки, нажмите «Применить рекомендацию».
        </div>
      )}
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
                ? "Предлагаем уменьшить окно до этого размера."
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
          <small>
            Оценка RAM ≈ {gib(advice.ram)} · VRAM ≈ {gib(advice.vram)}
          </small>
        </>
      ) : (
        <div className="warnbox">{advice.warning}</div>
      )}
      <div className="row">
        {cfg && (
          <button
            className="primary"
            disabled={disabled}
            onClick={() => apply(cfg)}
          >
            {advice.reduced ? "Применить рекомендацию" : "Применить"}
          </button>
        )}
        <button onClick={dismiss}>
          {advice.requested === current
            ? "Оставить мой размер"
            : "Оставить текущие настройки"}
        </button>
      </div>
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
  const [dismissed, setDismissed] = useState(false);
  const [invalidContext, setInvalidContext] = useState<string>();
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
  const pending = evaluated !== opt || invalidContext != null;
  const suggestion =
    !pending && !dismissed && !checking
      ? (advice ?? estimate?.alternative)
      : undefined;
  const update = (patch: Partial<Tuning>) => {
    setAdvice(undefined);
    setDismissed(false);
    if (patch.context !== undefined) setInvalidContext(undefined);
    p.onProfile(model.path, { ...opt, backend: mode, ...patch });
  };
  useEffect(() => {
    let valid = true;
    const calc = () =>
      rpc<Estimate>("engine.estimate", {
        path: model.path,
        ...opt,
        suggestAlternative: true,
      })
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
  async function recommend(context: number) {
    setChecking(true);
    setDismissed(false);
    setAdvice(undefined);
    try {
      setAdvice(
        await rpc<Recommendation>("engine.recommend", {
          path: model.path,
          context,
        }),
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
        disabled={checking}
        value={
          prop === "context"
            ? (invalidContext ?? opt.context)
            : (opt[prop] ?? "")
        }
        onChange={(ev) => {
          const raw = ev.target.value;
          const value = Number(raw);
          if (
            prop === "context" &&
            (!Number.isInteger(value) || value < min || value > max)
          ) {
            setInvalidContext(raw);
            return;
          }
          update({ [prop]: raw ? value : undefined });
        }}
        onBlur={() => {
          if (prop === "context") return;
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
        <button
          disabled={
            checking ||
            loading ||
            invalidContext != null ||
            !Number.isInteger(opt.context) ||
            opt.context < 1 ||
            opt.context > maxContext
          }
          onClick={() => recommend(opt.context)}
        >
          <SlidersHorizontal />
          {checking ? "Проверка…" : "Автоподбор настроек"}
        </button>
      </div>
      <div className="windowSetting">
        {field(
          "Контекст, токенов",
          "context",
          1,
          maxContext,
          "4096",
          "Общее окно для переписки, файлов, рассуждений и ответа. Можно ввести свой размер и отклонить рекомендацию.",
        )}
        <div className="windowStatus">
          {ready && (
            <span>
              Сейчас загружено <b>{num(e.context, 0)}</b>
            </span>
          )}
          {!!model.contextMax && (
            <small>Заявлено в GGUF · {num(model.contextMax, 0)}</small>
          )}
          {invalidContext != null && (
            <small role="alert">
              Введите целое число от 1 до {num(maxContext, 0)}. Сохранено{" "}
              {num(opt.context, 0)}.
            </small>
          )}
          {(model.contextMax || 0) >= 100000 && (
            <button
              disabled={checking || loading || invalidContext != null}
              onClick={() => recommend(100000)}
              title="Рассчитать настройки для 100 000 токенов без перезагрузки модели"
            >
              Проверить 100 000
            </button>
          )}
        </div>
      </div>
      {suggestion && (
        <Advice
          advice={suggestion}
          current={opt.context}
          dismiss={() => {
            setDismissed(true);
            setAdvice(undefined);
          }}
          disabled={busy || checking}
          apply={update}
        />
      )}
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
          <button className={changed ? "" : "primary"} onClick={p.chat}>
            В чат
            <ArrowUpRight />
          </button>
        )}
        <button
          disabled={
            busy ||
            checking ||
            pending ||
            !estimate ||
            (estimate.blocked && !estimate.canOverride) ||
            !!error
          }
          className={ready && !changed ? "" : "primary"}
          onClick={() => {
            if (estimate?.canOverride) {
              const question = [
                estimate.warning,
                "Запуск может замедлить компьютер, ухудшить ответы или завершиться ошибкой.",
                e.state === "ready"
                  ? "Работающая модель будет выгружена. Чат сохранится."
                  : "",
                "Попробовать загрузить модель с вашим размером " +
                  num(opt.context, 0) +
                  " токенов?",
              ]
                .filter(Boolean)
                .join("\n\n");
              if (confirm(question)) p.load(model, opt.context);
              return;
            }
            if (
              e.state === "ready" &&
              !confirm(
                ready
                  ? `Перезагрузить модель с контекстом ${num(opt.context, 0)} токенов? Чат сохранится.`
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
            : estimate?.canOverride
              ? ready
                ? "Перезагрузить с моим размером"
                : "Загрузить с моим размером"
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
