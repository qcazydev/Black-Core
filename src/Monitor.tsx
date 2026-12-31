import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  ArrowDownToLine,
  ChartNoAxesColumn,
  ChevronDown,
  ChevronRight,
  CircleStop,
  Cloud,
  Cpu,
  HardDrive,
  MemoryStick,
  MonitorCog,
  Play,
  Search,
} from "lucide-react";
import {
  cloud,
  gib,
  num,
  providers,
  rpc,
  when,
  type Config,
  type Configs,
  type Hardware,
  type LocalModel,
  type Model,
  type Provider,
  type Run,
  type Stats,
} from "./api";
import "./monitor.css";

type Props = {
  samples: Hardware[];
  runs: Run[];
  configs: Configs;
  models: Partial<Record<Provider, Model[]>>;
  local: LocalModel[];
  onBenchmark: (prompt: string, items: Config[]) => Promise<void>;
  busy: boolean;
  onStop: () => void;
  onError: (s: string) => void;
  offline: boolean;
};
type Kind = "cpu" | "gpu" | "ram" | "vram" | "disk";
type Possibly = number | undefined | null;
const available = (v: Possibly): v is number => v != null && Number.isFinite(v);
const percent = (used: Possibly, total: Possibly) =>
  available(used) && available(total) && total > 0
    ? (used / total) * 100
    : undefined;
const nicePercent = (n: Possibly) => num(n, 1, " %");
const time = (n: Possibly) => num(available(n) ? n / 1000 : undefined, 3, " с");
const rate = (n: Possibly, estimate?: boolean) =>
  (available(n) && estimate ? "≈ " : "") + num(n, 2, " ток/с");
const price = (n: Possibly, estimate?: boolean) =>
  (available(n) && estimate ? "≈ " : "") + num(n, 8, " $");
const short = (model: string) =>
  model
    .split(/[/\\]/)
    .at(-1)
    ?.replace(/\.gguf$/i, "") || model;
const machine = {
  cpu: { name: "Процессор", color: "#81b8fb", Icon: Cpu },
  gpu: { name: "Видеокарта", color: "#9aceaa", Icon: MonitorCog },
  ram: { name: "Оперативная память", color: "#bca7e9", Icon: MemoryStick },
  vram: { name: "Видеопамять", color: "#e4b481", Icon: MemoryStick },
  disk: { name: "Диск", color: "#95cbd2", Icon: HardDrive },
};
const periods = [
  [60, "1 мин"],
  [300, "5 мин"],
  [3600, "1 ч"],
  [86400, "24 ч"],
] as const;
const clock = new Intl.DateTimeFormat("ru-RU", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});
const value = (sample: Hardware, kind: Kind) =>
  kind === "ram" || kind === "vram"
    ? percent(sample[kind], sample[kind === "ram" ? "ramTotal" : "vramTotal"])
    : sample[kind];

// Keep actual minima and maxima in each screen column. Never join samples
// across a pause (for example after sleep or a restart).
function chart(samples: Hardware[], kind: Kind, start: number, span: number) {
  let path = "",
    last = 0,
    bin = -1,
    count = 0;
  let min = Infinity,
    max = -Infinity;
  let low = Infinity,
    high = -Infinity,
    lowTime = 0,
    highTime = 0;
  let end: { x: number; y: number } | undefined;
  function add(at: number, n: number) {
    const x = ((at - start) / span) * 500;
    const y = 100 - Math.min(100, Math.max(0, n));
    path += (last ? "L" : "M") + x.toFixed(2) + " " + y.toFixed(2);
    last = at;
    end = { x, y };
  }
  function flush() {
    if (!available(low)) return;
    if (lowTime <= highTime) {
      add(lowTime, low);
      if (lowTime !== highTime) add(highTime, high);
    } else {
      add(highTime, high);
      add(lowTime, low);
    }
    low = Infinity;
    high = -Infinity;
  }
  let previous = 0;
  for (const sample of samples) {
    const n = value(sample, kind);
    if (!available(n) || sample.at - previous > 8500) {
      flush();
      last = 0;
    }
    previous = sample.at;
    if (!available(n)) continue;
    min = Math.min(min, n);
    max = Math.max(max, n);
    count++;
    const column = Math.floor(((sample.at - start) * 500) / span);
    if (bin !== column) {
      flush();
      bin = column;
    }
    if (n < low) {
      low = n;
      lowTime = sample.at;
    }
    if (n >= high) {
      high = n;
      highTime = sample.at;
    }
  }
  flush();
  return { path, min, max, end, count };
}

function Plot({
  samples,
  kind,
  start,
  span,
}: {
  samples: Hardware[];
  kind: Kind;
  start: number;
  span: number;
}) {
  const [cursor, setCursor] = useState<number>();
  const graph = useMemo(
    () => chart(samples, kind, start, span),
    [samples, kind, start, span],
  );
  let near: Hardware | undefined;
  if (cursor != null) {
    const at = start + cursor * span;
    let left = 0,
      right = samples.length;
    while (left < right) {
      const mid = (left + right) >> 1;
      if (samples[mid].at < at) left = mid + 1;
      else right = mid;
    }
    const a = samples[left - 1],
      b = samples[left];
    near = !a ? b : !b ? a : at - a.at < b.at - at ? a : b;
    if (near && Math.abs(near.at - at) > Math.max(5_000, span / 75))
      near = undefined;
  }
  const x = near ? ((near.at - start) * 100) / span : 0;
  return (
    <div className="mon-plot-wrap">
      <div
        className="mon-plot"
        onPointerLeave={() => setCursor(undefined)}
        onPointerMove={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          setCursor((e.clientX - rect.x) / rect.width);
        }}
      >
        <svg
          viewBox="0 0 500 100"
          preserveAspectRatio="none"
          role="img"
          aria-label={
            machine[kind].name +
            (graph.count
              ? ", минимум " +
                nicePercent(graph.min) +
                ", максимум " +
                nicePercent(graph.max)
              : ", нет измерений")
          }
        >
          <path
            className="mon-gridlines"
            vectorEffect="non-scaling-stroke"
            d="M0 25H500M0 50H500M0 75H500M100 0V100M200 0V100M300 0V100M400 0V100"
          />
          <path
            className="mon-line"
            vectorEffect="non-scaling-stroke"
            d={graph.path}
          />
        </svg>
        {graph.end && (
          <i
            className="mon-last"
            style={{ left: graph.end.x / 5 + "%", top: graph.end.y + "%" }}
          />
        )}
        {!graph.count && <span className="mon-missing">Недоступно</span>}
        {near && (
          <aside style={{ left: x + "%" }}>
            <span
              style={{ transform: x > 52 ? "translateX(-104%)" : undefined }}
            >
              {clock.format(near.at)} · {nicePercent(value(near, kind))}
            </span>
          </aside>
        )}
      </div>
      <div className="mon-axis">
        <span>{clock.format(start)}</span>
        <span>{clock.format(start + span)}</span>
      </div>
    </div>
  );
}

function Metric({ name, children }: { name: string; children: ReactNode }) {
  return (
    <div className="mon-value">
      <dt>{name}</dt>
      <dd className={children === "Недоступно" ? "mon-unavailable" : undefined}>
        {children}
      </dd>
    </div>
  );
}

function HardwarePanel({
  samples,
  seconds,
}: {
  samples: Hardware[];
  seconds: number;
}) {
  const latest = samples.at(-1);
  if (!latest) return <Empty>Ожидание показаний системы…</Empty>;
  const start = latest.at - seconds * 1000;
  return (
    <>
      <div className="mon-graphs">
        {(["cpu", "gpu", "ram", "vram", "disk"] as Kind[]).map((kind) => {
          const { name, color, Icon } = machine[kind];
          const level = value(latest, kind);
          const device =
            kind === "cpu"
              ? latest.cpuName
              : kind === "gpu"
                ? latest.gpuName
                : undefined;
          const memory = kind === "ram" || kind === "vram";
          return (
            <section
              className="mon-graph"
              key={kind}
              style={{ "--mon-accent": color } as CSSProperties}
            >
              <div className="mon-title">
                <Icon />
                <h2>{name}</h2>
                <strong
                  className={
                    level == null
                      ? "mon-unavailable"
                      : level >= 95
                        ? "mon-hot"
                        : undefined
                  }
                >
                  {nicePercent(level)}
                </strong>
              </div>
              {(kind === "cpu" || kind === "gpu") && (
                <div className="mon-device" title={device}>
                  {device || "Недоступно"}
                </div>
              )}
              <Plot
                samples={samples}
                kind={kind}
                start={start}
                span={seconds * 1000}
              />
              {!memory && kind !== "disk" && (
                <dl className="mon-inline">
                  <Metric name="Частота">
                    {num(
                      latest[kind === "cpu" ? "cpuMHz" : "gpuMHz"],
                      0,
                      " МГц",
                    )}
                  </Metric>
                  <Metric name="Температура">
                    {num(
                      latest[kind === "cpu" ? "cpuTemp" : "gpuTemp"],
                      1,
                      " °C",
                    )}
                  </Metric>
                </dl>
              )}
              {memory && (
                <dl className="mon-inline">
                  <Metric name="Занято">{gib(latest[kind])}</Metric>
                  <Metric name="Свободно">
                    {gib(latest[kind === "ram" ? "ramFree" : "vramFree"])}
                  </Metric>
                  <Metric name="Всего">
                    {gib(latest[kind === "ram" ? "ramTotal" : "vramTotal"])}
                  </Metric>
                </dl>
              )}
            </section>
          );
        })}
        <section className="mon-graph">
          <div className="mon-title">
            <Activity />
            <h2>Процессы моделей</h2>
          </div>
          {latest.processes?.length ? (
            <div className="mon-process">
              <table>
                <thead>
                  <tr>
                    <th>Процесс</th>
                    <th>PID</th>
                    <th>Память</th>
                  </tr>
                </thead>
                <tbody>
                  {latest.processes.map((p) => (
                    <tr key={p.pid}>
                      <td>{p.name}</td>
                      <td>{p.pid}</td>
                      <td>{gib(p.ram)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <p className="mon-hint">
              {Array.isArray(latest.processes)
                ? "Активных процессов моделей не обнаружено."
                : "Недоступно"}
            </p>
          )}
        </section>
      </div>
      <p className="mon-hint">
        Время на графиках локальное. Наведите курсор на линию, чтобы посмотреть
        измерение. Пропуски означают, что данных нет.
      </p>
    </>
  );
}

function Empty({ children }: { children: ReactNode }) {
  return (
    <div className="mon-empty">
      <ChartNoAxesColumn />
      <p>{children}</p>
    </div>
  );
}

function Summary({ run }: { run: Run }) {
  const s = run.stats;
  const used =
    available(s.inputTokens) && available(s.outputTokens)
      ? s.inputTokens + s.outputTokens
      : undefined;
  const fraction = percent(used, s.context);
  return (
    <div className="mon-detail">
      <dl className="mon-measures">
        <Metric name="Генерация">{rate(s.tps, s.tpsEstimated)}</Metric>
        <Metric name="Обработка запроса">{rate(s.promptTps)}</Metric>
        <Metric name="До первого токена">{time(s.ttftMs)}</Metric>
        <Metric name="Длительность">{time(s.durationMs)}</Metric>
        <Metric name="Входные токены">{num(s.inputTokens, 0)}</Metric>
        <Metric name="Выходные токены">{num(s.outputTokens, 0)}</Metric>
        <Metric name="Токены рассуждения">{num(s.reasoningTokens, 0)}</Metric>
        <Metric name="Стоимость">{price(s.cost, s.costEstimated)}</Metric>
        <Metric name="Окно контекста">{num(s.context, 0, " ток.")}</Metric>
        <Metric name="Заполнение окна">
          {available(fraction) ? "≈ " + nicePercent(fraction) : "Недоступно"}
        </Metric>
        {run.provider === "opencode" && (
          <>
            <Metric name="Цена без подписки">{price(s.listCost)}</Metric>
            <Metric name="Источник оплаты">
              {s.billingSource === "balance"
                ? "Баланс"
                : s.billingSource === "go"
                  ? "Подписка"
                  : s.billingSource || "Недоступно"}
            </Metric>
          </>
        )}
      </dl>
      {available(fraction) && (
        <div className="mon-meter" aria-label="Заполнение контекста">
          <div
            style={{ width: Math.min(fraction, 100) + "%" }}
            className={fraction > 90 ? "mon-hot" : undefined}
          />
        </div>
      )}
    </div>
  );
}

function RunList({
  runs,
  comparison = false,
}: {
  runs: Run[];
  comparison?: boolean;
}) {
  const [expanded, setExpanded] = useState("");
  const [limit, setLimit] = useState(40);
  const top = comparison
    ? runs.reduce((m, r) => Math.max(m, r.stats.tps ?? 0), 0)
    : 0;
  return (
    <>
      <div className="mon-runs" role="list">
        <div className="mon-columns" aria-hidden="true">
          <span>Модель</span>
          <span>Ток/с</span>
          <span>Первый токен</span>
          <span>Токены выхода</span>
          <span>Стоимость</span>
        </div>
        {runs.slice(0, limit).map((run) => {
          const { stats: s, id } = run;
          const open = expanded === id;
          return (
            <div className="mon-row" role="listitem" key={id}>
              <button
                type="button"
                className="mon-columns"
                aria-expanded={open}
                onClick={() => setExpanded(open ? "" : id)}
              >
                <span className="mon-id">
                  {open ? <ChevronDown /> : <ChevronRight />}
                  <span>
                    <b title={run.model}>{short(run.model)}</b>
                    <small>
                      {providers[run.provider]} · {when(run.at)}
                      {run.cancelled ? " · Остановлено" : ""}
                    </small>
                  </span>
                </span>
                <span>
                  {s.tpsEstimated ? "≈ " : ""}
                  {num(s.tps, 2)}
                </span>
                <span>{time(s.ttftMs)}</span>
                <span>{num(s.outputTokens, 0)}</span>
                <span>{price(s.cost, s.costEstimated)}</span>
              </button>
              {comparison && available(s.tps) && top > 0 && (
                <div className="mon-meter">
                  <div style={{ width: (s.tps / top) * 100 + "%" }} />
                </div>
              )}
              {open && <Summary run={run} />}
            </div>
          );
        })}
      </div>
      {limit < runs.length && (
        <button type="button" onClick={() => setLimit((n) => n + 40)}>
          Показать ещё
        </button>
      )}
    </>
  );
}

function SessionLog({ runs, busy }: { runs: Run[]; busy: boolean }) {
  const [filter, setFilter] = useState("");
  const [live, setLive] = useState<Stats>();
  useEffect(() => {
    setLive(undefined);
    if (!busy) return;
    const subscription = listen<Stats>("delta", (event) =>
      setLive(event.payload),
    ).catch(() => undefined);
    return () => {
      void subscription.then((stop) => stop?.());
    };
  }, [busy]);
  const filtered = runs.filter((r) =>
    (r.model + " " + providers[r.provider])
      .toLowerCase()
      .includes(filter.toLowerCase().trim()),
  );
  const finished = filtered.filter(
    (r) => !r.cancelled && available(r.stats.tps),
  );
  const mean = finished.length
    ? finished.reduce((sum, r) => sum + r.stats.tps!, 0) / finished.length
    : undefined;
  const last = filtered[0]?.stats;
  const current = busy ? live : last;
  return (
    <>
      <dl className="mon-stats">
        <Metric name={busy ? "Текущая скорость" : "Последняя генерация"}>
          {rate(current?.tps, current?.tpsEstimated)}
        </Metric>
        <Metric name="Средняя скорость">
          {rate(
            mean,
            finished.some((r) => r.stats.tpsEstimated),
          )}
        </Metric>
        <Metric name="Первый токен">{time(current?.ttftMs)}</Metric>
        <Metric name="Обработка запроса">{rate(current?.promptTps)}</Metric>
      </dl>
      <div className="mon-toolbar">
        <h2>История сеансов</h2>
        <label className="mon-search">
          <Search />
          <input
            placeholder="Модель или провайдер"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </label>
      </div>
      {filtered.length ? (
        <RunList runs={filtered} />
      ) : (
        <Empty>
          {filter
            ? "Совпадений нет."
            : "После первого ответа здесь появятся показатели модели."}
        </Empty>
      )}
      <p className="mon-hint">
        Средняя скорость рассчитана по завершённым сеансам с известной
        скоростью. Нажмите на строку для подробностей.
      </p>
    </>
  );
}

function Bench({
  models,
  configs,
  local,
  offline,
  runs,
  busy,
  onBenchmark,
  onStop,
  onError,
}: Props) {
  const [prompt, setPrompt] = useState("");
  const [checked, setChecked] = useState<string[]>([]);
  const [allow, setAllow] = useState(false);
  const [starting, setStarting] = useState(false);
  const sent = useRef(false);
  const [group, setGroup] = useState("");
  const choices = useMemo(() => {
    const result = new Map<string, Config>();
    for (const [provider, cfg] of Object.entries(configs) as [
      Provider,
      Config,
    ][]) {
      if (provider === "opencode") continue;
      if (provider === "builtin") {
        for (const row of local)
          result.set(provider + ":" + row.path, { ...cfg, model: row.path });
      } else {
        if (cfg.model.trim()) result.set(provider + ":" + cfg.model, cfg);
        for (const m of models[provider] || []) {
          const current = m.id === cfg.model;
          result.set(provider + ":" + m.id, {
            ...cfg,
            model: m.id,
            inputPrice: m.inputPrice ?? (current ? cfg.inputPrice : undefined),
            outputPrice:
              m.outputPrice ?? (current ? cfg.outputPrice : undefined),
            reasoning: current ? cfg.reasoning : undefined,
            context: m.context ? Math.min(m.context, cfg.context) : cfg.context,
          });
        }
      }
    }
    return result;
  }, [models, configs, local]);
  const picks = checked.flatMap((k) => {
    const cfg = choices.get(k);
    return cfg && !(offline && cloud(cfg)) ? [cfg] : [];
  });
  const remote = picks.filter(cloud);
  const running = busy || starting;
  const groups = [...new Set(runs.flatMap((r) => (r.bench ? [r.bench] : [])))];
  const selected = groups.includes(group) ? group : groups[0];
  const rows = selected
    ? runs.filter((r) => r.bench === selected).sort((a, b) => a.at - b.at)
    : [];
  const canSend =
    picks.length >= 2 && prompt.trim() && (!remote.length || allow);
  async function run() {
    if (!canSend || running || sent.current) return;
    sent.current = true;
    setStarting(true);
    setAllow(false);
    setGroup("");
    try {
      await onBenchmark(prompt.trim(), picks);
    } catch (e) {
      onError(String(e));
    } finally {
      sent.current = false;
      setStarting(false);
    }
  }
  return (
    <>
      <section className="mon-bench">
        <div>
          <h2>Выберите модели</h2>
          <div className="mon-choices">
            {Array.from(choices).map(([key, cfg]) => {
              const external = cloud(cfg);
              const disabled = offline && external;
              return (
                <label
                  key={key}
                  title={disabled ? "Включите доступ к сети" : cfg.model}
                >
                  <input
                    type="checkbox"
                    checked={!disabled && checked.includes(key)}
                    disabled={disabled || running}
                    onChange={() => {
                      setAllow(false);
                      setChecked((prev) =>
                        prev.includes(key)
                          ? prev.filter((k) => k !== key)
                          : [...prev, key],
                      );
                    }}
                  />
                  <span>
                    <b>{short(cfg.model)}</b>
                    <small>
                      {providers[cfg.provider]}
                      {disabled ? " · без доступа к сети" : ""}
                    </small>
                  </span>
                  {external && <Cloud />}
                </label>
              );
            })}
            {choices.size < 2 && (
              <p className="mon-hint">
                Добавьте как минимум две модели в библиотеку или подключите
                провайдера.
              </p>
            )}
          </div>
        </div>
        <div className="mon-task">
          <h2>Одинаковый запрос</h2>
          <textarea
            value={prompt}
            disabled={running}
            placeholder="Введите задание для сравнения"
            onChange={(e) => {
              setPrompt(e.target.value);
              setAllow(false);
            }}
          />
          {!!remote.length && (
            <label className="mon-consent">
              <input
                type="checkbox"
                checked={allow}
                disabled={running}
                onChange={(e) => setAllow(e.target.checked)}
              />
              <span>
                Разрешаю отправить запрос внешним моделям ({remote.length}).
                Возможны списания и расход квоты.
              </span>
            </label>
          )}
          <div className="mon-submit">
            <span>Выбрано моделей · {picks.length}</span>
            {running ? (
              <button type="button" onClick={onStop}>
                <CircleStop />
                Остановить
              </button>
            ) : (
              <button
                type="button"
                className="primary"
                onClick={run}
                disabled={!canSend}
              >
                <Play />
                Сравнить
              </button>
            )}
          </div>
        </div>
      </section>
      <p className="mon-hint">
        OpenCode Go доступен для задач программирования. Black Core исключает
        его из сравнительных тестов.
      </p>
      <div className="mon-toolbar">
        <h2>Результаты</h2>
        {groups.length > 0 && (
          <select
            aria-label="Выбрать сравнение"
            value={selected}
            onChange={(e) => setGroup(e.target.value)}
          >
            {groups.map((id, i) => (
              <option key={id} value={id}>
                Тест {groups.length - i} ·{" "}
                {when(runs.find((r) => r.bench === id)!.at)}
              </option>
            ))}
          </select>
        )}
      </div>
      {rows.length ? (
        <>
          <RunList key={selected} runs={rows} comparison />
          <p className="mon-hint">
            Длина полосы показывает скорость генерации относительно самой
            быстрой модели в тесте. Для параметров нажмите на строку.
          </p>
        </>
      ) : (
        <Empty>
          После запуска здесь появятся результаты для каждой модели.
        </Empty>
      )}
    </>
  );
}

function csvCell(value: unknown) {
  if (value == null) return "";
  if (typeof value === "number") return String(value).replace(".", ",");
  const raw = typeof value === "string" ? value : JSON.stringify(value);
  return (
    '"' +
    (/^[\s]*[=+@-]/.test(raw) ? "'" : "") +
    raw.replaceAll('"', '""') +
    '"'
  );
}

function exportCsv(samples: Hardware[], runs: Run[]) {
  const rows = samples.length
    ? [
        [
          "Время UTC",
          "CPU %",
          "CPU МГц",
          "CPU °C",
          "GPU %",
          "GPU МГц",
          "GPU °C",
          "RAM занято (байт)",
          "RAM свободно (байт)",
          "RAM всего (байт)",
          "VRAM занято (байт)",
          "VRAM свободно (байт)",
          "VRAM всего (байт)",
          "Диск %",
          "Процессы",
        ],
        ...samples.map((x) => [
          new Date(x.at).toISOString(),
          x.cpu,
          x.cpuMHz,
          x.cpuTemp,
          x.gpu,
          x.gpuMHz,
          x.gpuTemp,
          x.ram,
          x.ramFree,
          x.ramTotal,
          x.vram,
          x.vramFree,
          x.vramTotal,
          x.disk,
          x.processes,
        ]),
      ]
    : [
        [
          "Время UTC",
          "Провайдер",
          "Модель",
          "Сравнение",
          "Остановлено",
          "Ток/с",
          "Скорость оценочная",
          "Первый токен (мс)",
          "Длительность (мс)",
          "Запрос (ток/с)",
          "Вход",
          "Выход",
          "Рассуждения",
          "Контекст",
          "Цена USD",
          "Цена оценочная",
          "Источник оплаты",
        ],
        ...runs.map((r) => {
          const s = r.stats;
          return [
            new Date(r.at).toISOString(),
            providers[r.provider],
            r.model,
            r.bench,
            r.cancelled,
            s.tps,
            s.tpsEstimated,
            s.ttftMs,
            s.durationMs,
            s.promptTps,
            s.inputTokens,
            s.outputTokens,
            s.reasoningTokens,
            s.context,
            s.cost,
            s.costEstimated,
            s.billingSource,
          ];
        }),
      ];
  return "\ufeff" + rows.map((row) => row.map(csvCell).join(";")).join("\r\n");
}

export default function Monitor(props: Props) {
  const { samples, runs, onError } = props;
  const [tab, setTab] = useState<"system" | "sessions" | "bench">("system");
  const [seconds, setSeconds] = useState<number>(60);
  const [stored, setStored] = useState<Hardware[]>([]);
  const [fetching, setFetching] = useState(true);
  const [saved, setSaved] = useState("");
  useEffect(() => {
    let active = true;
    rpc<Hardware[]>("db.samples", { limit: 43200 })
      .then((rows) => {
        if (active) setStored(rows);
      })
      .catch((e) => {
        if (active) onError(String(e));
      })
      .finally(() => {
        if (active) setFetching(false);
      });
    return () => {
      active = false;
    };
  }, []);
  const newest = samples.at(-1);
  useEffect(() => {
    // The compact sidebar keeps only a short rolling window. Keep extending
    // the local history while a long-running benchmark is in view.
    if (!newest || fetching) return;
    setStored((prev) => {
      if ((prev.at(-1)?.at ?? 0) >= newest.at) return prev;
      return [...prev.slice(-43199), newest];
    });
  }, [newest, fetching]);
  const history = useMemo(() => {
    const latest = Math.max(samples.at(-1)?.at ?? 0, stored.at(-1)?.at ?? 0);
    const after = latest - seconds * 1000;
    const merged = new Map<number, Hardware>();
    for (const source of [stored, samples])
      for (let n = source.length - 1; n >= 0 && source[n].at >= after; n--)
        merged.set(source[n].at, source[n]);
    return [...merged.values()].sort((a, b) => a.at - b.at);
  }, [stored, samples, seconds]);
  const sorted = useMemo(
    () => runs.slice().sort((a, b) => b.at - a.at),
    [runs],
  );
  const records = tab === "bench" ? sorted.filter((r) => !!r.bench) : sorted;
  const rows = tab === "system" ? history : records;
  async function save(format: "csv" | "json") {
    try {
      const content =
        format === "json"
          ? JSON.stringify(rows, null, 2)
          : exportCsv(tab === "system" ? history : [], records);
      const path = await rpc<string | null>("export", { format, content });
      if (path) setSaved(path);
    } catch (e) {
      onError(String(e));
    }
  }
  return (
    <div className="mon-page">
      <div className="mon-toolbar mon-head">
        <h1>Мониторинг</h1>
        <div className="mon-actions">
          <button
            title="Экспортировать CSV"
            disabled={!rows.length}
            onClick={() => save("csv")}
          >
            <ArrowDownToLine />
            CSV
          </button>
          <button
            title="Экспортировать JSON"
            disabled={!rows.length}
            onClick={() => save("json")}
          >
            JSON
          </button>
        </div>
      </div>
      <div className="mon-nav">
        {(
          [
            ["system", "Система"],
            ["sessions", "Нейросети"],
            ["bench", "Сравнение"],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            aria-pressed={tab === id}
            onClick={() => {
              setTab(id);
              setSaved("");
            }}
          >
            {label}
          </button>
        ))}
      </div>
      {saved && (
        <p className="mon-hint" role="status">
          Экспорт сохранён в {saved}
        </p>
      )}
      {tab === "system" && (
        <>
          <div className="mon-toolbar">
            <div className="mon-live">
              {fetching ? (
                "Чтение измерений…"
              ) : history.length ? (
                <>
                  Обновлено в <span>{clock.format(history.at(-1)!.at)}</span>
                </>
              ) : (
                "Нет данных"
              )}
            </div>
            <div className="mon-period">
              {periods.map(([s, label]) => (
                <button
                  type="button"
                  key={s}
                  onClick={() => setSeconds(s)}
                  aria-pressed={s === seconds}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>
          <HardwarePanel samples={history} seconds={seconds} />
        </>
      )}
      {tab === "sessions" && <SessionLog runs={sorted} busy={props.busy} />}
      {tab === "bench" && <Bench {...props} runs={sorted} />}
      {tab !== "system" && (
        <p className="mon-hint">
          Знак ≈ отмечает оценки. Остальные значения получены от провайдера или
          измерены клиентом. В экспорт попадут все записи раздела.
        </p>
      )}
    </div>
  );
}
