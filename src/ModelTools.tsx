import { useState } from "react";
import { Cpu, RotateCw, SlidersHorizontal } from "lucide-react";
import { gib, num, rpc, type Tuning } from "./api";
import { profileKey, type useStudio, type Values } from "./useStudio";

type Studio = ReturnType<typeof useStudio>;
export function StudioSettings({ a }: { a: Studio }) {
  const limits = a.s.agentLimits;
  return (
    <>
      <label>
        <span>
          Автовыгрузка из памяти
          <small>
            После простоя без генерации. Чат и параметры останутся в библиотеке.
          </small>
        </span>
        <select
          value={a.s.idleMinutes}
          onChange={(e) => a.patch({ idleMinutes: Number(e.target.value) })}
        >
          {[0, 1, 5, 10, 15, 30, 60].map((n) => (
            <option key={n} value={n}>
              {n ? n + " мин" : "Выключена"}
            </option>
          ))}
        </select>
      </label>
      <h3>Задачи агента</h3>
      <label>
        <span>
          Уведомления
          <small>
            Завершение задачи, запрос проверки правок и автовыгрузка.
            Подтверждения действий обязательны.
          </small>
        </span>
        <input
          type="checkbox"
          checked={a.s.notifications}
          onChange={(e) => a.patch({ notifications: e.target.checked })}
        />
      </label>
      <details>
        <summary>Ограничения одной задачи</summary>
        {(
          [
            ["steps", "Шаги модели", 2, 60],
            ["minutes", "Время, мин", 1, 120],
            ["tokens", "Токены ответов", 256, 262144],
          ] as const
        ).map(([field, label, min, max]) => (
          <label key={field}>
            <span>{label}</span>
            <input
              type="number"
              min={min}
              max={max}
              defaultValue={limits[field]}
              onBlur={(e) => {
                const n = Math.min(
                  max,
                  Math.max(min, Math.floor(+e.target.value || limits[field])),
                );
                e.target.value = String(n);
                a.patch({ agentLimits: { ...limits, [field]: n } });
              }}
            />
          </label>
        ))}
      </details>
    </>
  );
}
export function Reload({ a, close }: { a: Studio; close?: () => void }) {
  const m = a.s.local.find((m) => m.path === a.releasedPath);
  return (
    <div className="assistLine row spread">
      <span>Модель выгружена</span>
      <button
        disabled={a.busy || a.unloading || a.engine.state === "loading"}
        onClick={() => {
          close?.();
          if (m) void a.loadEngine(m).catch(a.warn);
          else a.setPage("library");
        }}
      >
        <RotateCw />
        {m ? "Загрузить снова" : "Открыть библиотеку"}
      </button>
    </div>
  );
}
const effortName = (level: string) =>
  (
    ({
      off: "Без рассуждений",
      none: "Без рассуждений",
      on: "Рассуждения включены",
      minimal: "Минимальные",
      low: "Низкие",
      medium: "Средние",
      high: "Высокие",
      xhigh: "Очень высокие",
      max: "Максимальные",
    }) as Record<string, string>
  )[level] || level;
const choices = [
  ["fast", "Быстро", 4096, 512],
  ["code", "Вайбкодинг", 32768, 4096],
  ["deep", "Глубокий анализ", 65536, 8192],
  ["balanced", "Сбалансированный", 16384, 2048],
  ["custom", "Пользовательский", 0, 0],
] as const;
function Presets({ a, close }: { a: Studio; close: () => void }) {
  const { cfg, engine, s } = a;
  const model = a.models[cfg.provider]?.find((m) => m.id === cfg.model);
  const levels = model?.reasoning || [];
  const local = cfg.provider === "builtin";
  const target = local
    ? s.local.find((m) => m.path === engine.path)
    : undefined;
  const adjustable = !!target || cfg.provider === "ollama";
  const key = profileKey(cfg, target?.path);
  const preset = s.presets[key];
  function read(name: string): Values {
    const saved = preset?.values?.[name];
    if (saved) return saved;
    const [, , size, max] = choices.find((x) => x[0] === name) || choices[4];
    const level =
      name === "fast"
        ? ["off", "none", "minimal", "low"]
        : name === "deep"
          ? ["high", "on", "medium"]
          : name === "custom"
            ? [cfg.reasoning || ""]
            : [];
    return {
      maxTokens: max || cfg.maxTokens,
      context: adjustable
        ? size
          ? Math.min(size, target?.contextMax || model?.context || size)
          : cfg.context
        : undefined,
      reasoning: level.find((v) => levels.includes(v)),
    };
  }
  const [name, select] = useState(preset?.active || "custom");
  const [data, set] = useState(() => read(name));
  const [busy, wait] = useState(false);
  const apply = async () => {
    wait(true);
    try {
      let tuning: Tuning | undefined;
      if (target && data.context !== engine.context) {
        const result = await rpc<{ profile?: Tuning }>("engine.recommend", {
          path: target.path,
          context: data.context,
        });
        tuning = result.profile;
        if (!tuning)
          throw Error(
            "Недостаточно памяти. Уменьшите окно или выберите более лёгкую модель.",
          );
        if (
          !confirm(
            "Запрошено " +
              num(data.context, 0) +
              " ток. С учётом свободной памяти предлагается " +
              num(tuning.context, 0) +
              " ток., " +
              { cpu: "CPU", mixed: "RAM + VRAM", gpu: "GPU" }[tuning.backend] +
              ", слоёв на GPU — " +
              (tuning.layers ?? (tuning.backend === "gpu" ? "все" : "0")) +
              ". Перезагрузить модель и применить настройки? Отмена сохранит текущие значения.",
          )
        )
          return;
      }
      if (a.working.current) throw Error("Дождитесь завершения задачи.");
      const values = {
        ...data,
        context: tuning?.context ?? data.context,
        reasoning: levels.includes(data.reasoning || "")
          ? data.reasoning
          : undefined,
      };
      const applied =
        tuning && target ? await a.loadEngine(target, undefined, tuning) : cfg;
      a.patch({
        presets: {
          ...s.presets,
          [key]: {
            active: name,
            values: { ...preset?.values, [name]: values },
          },
        },
        ...(tuning && target
          ? { profiles: { ...s.profiles, [target.path]: tuning } }
          : {}),
      });
      a.change(
        {
          ...applied,
          maxTokens: data.maxTokens,
          reasoning: values.reasoning,
          ...(cfg.provider === "ollama" && values.context
            ? { context: values.context }
            : {}),
        },
        target?.path,
      );
      close();
    } catch (e) {
      a.warn(e);
    } finally {
      wait(false);
    }
  };
  return (
    <form
      className="quickProfile"
      onSubmit={(e) => {
        e.preventDefault();
        void apply();
      }}
    >
      <div className="row spread">
        <label>
          <span>
            <SlidersHorizontal /> Профиль модели
          </span>
          <select
            value={name}
            onChange={(e) => {
              const v = e.target.value;
              select(v);
              set(read(v));
            }}
          >
            {choices.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <button disabled={busy || a.busy || a.unloading} className="primary">
          {busy ? "Проверка…" : "Применить"}
        </button>
      </div>
      <small>
        {num(data.maxTokens, 0)} ток. на ответ
        {data.context
          ? " · окно " + num(data.context, 0)
          : " · окно задаёт провайдер"}
        {data.reasoning ? " · " + effortName(data.reasoning) : ""}
      </small>
      <details>
        <summary>Настроить профиль</summary>
        <div className="profileFields">
          {adjustable && (
            <label>
              Окно контекста
              <input
                type="number"
                required
                min={512}
                max={2147483647}
                value={data.context || ""}
                onChange={(e) => set({ ...data, context: +e.target.value })}
              />
            </label>
          )}
          <label>
            Лимит ответа
            <input
              type="number"
              required
              min={1}
              max={2147483647}
              value={data.maxTokens || ""}
              onChange={(e) => set({ ...data, maxTokens: +e.target.value })}
            />
          </label>
          {!!levels.length && (
            <label>
              Рассуждения
              <select
                value={data.reasoning || ""}
                onChange={(e) =>
                  set({ ...data, reasoning: e.target.value || undefined })
                }
              >
                <option value="">По умолчанию</option>
                {levels.map((l) => (
                  <option key={l} value={l}>
                    {effortName(l)}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        <small>
          Профили сохраняются для выбранной модели. Ответ помещается в остаток
          окна после истории и файлов.
        </small>
      </details>
    </form>
  );
}
export function ModelTools({ a, close }: { a: Studio; close: () => void }) {
  const r = a.release;
  return (
    <>
      {a.engine.state === "ready" && (
        <button
          className="releaseBtn row spread"
          disabled={a.unloading}
          onClick={() => void a.releaseNow()}
        >
          <Cpu />
          <span className="ell">{a.engine.model}</span>
          <b>{a.unloading ? "Выгрузка…" : "Освободить память"}</b>
        </button>
      )}
      {a.engine.state === "idle" && a.releasedPath && (
        <>
          <Reload a={a} close={close} />
          {r && (
            <small className="memoryRead">
              Процесс {r.pid} завершён · в RAM до выгрузки {gib(r.resident)}
              <br />
              Система до и после · RAM {gib(r.ramBefore)} → {gib(r.ramAfter)}
              {r.vramBefore != null && (
                <>
                  {" "}
                  · VRAM {gib(r.vramBefore)} → {gib(r.vramAfter)}
                </>
              )}
            </small>
          )}
        </>
      )}
      {a.ready && (
        <Presets
          a={a}
          close={close}
          key={profileKey(a.cfg, a.engine.path || "")}
        />
      )}
    </>
  );
}
