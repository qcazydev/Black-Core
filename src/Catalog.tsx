import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  ArrowUpRight,
  Check,
  ChevronDown,
  Download,
  HardDrive,
  Pause,
  Play,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import { gib, num, rpc } from "./api";
import "./catalog.css";

type Props = {
  offline: boolean;
  onImported: (path: string) => void;
  onError: (s: string) => void;
};
type Variant = {
  file: string;
  quant: string;
  size: number;
  files: { file: string; size: number }[];
};
type Model = {
  repo: string;
  revision: string;
  architecture: string;
  task: string;
  license: string;
  parameters: number | null;
  context: number | null;
  tags: string[];
  downloads: number | null;
  variants: Variant[];
  error?: string;
};
type Hardware = {
  freeRam: number;
  heldRam: number;
  totalRam: number;
  freeVram?: number;
  heldVram: number;
  totalVram?: number;
  ramReserve: number;
  vramReserve: number;
  cuda: boolean;
  gpu?: string;
};
type Query = { query: string; author: string };
const phases = {
  queued: "В очереди",
  downloading: "Скачивание",
  verifying: "Проверка",
  pausing: "Приостановка",
  paused: "На паузе",
  cancelling: "Отмена",
  failed: "Ошибка",
  done: "В библиотеке",
};
type Task = {
  id: string;
  repo: string;
  file: string;
  state: keyof typeof phases;
  path?: string;
  error?: string;
  bytes: number;
  total: number;
  speed: number;
  part: number;
  parts: number;
};
type Queue = { tasks: Task[]; active: boolean };
const GiB = 1024 ** 3;
const MiB = 1024 ** 2;
function size(bytes: number) {
  return bytes >= GiB
    ? gib(bytes)
    : bytes >= MiB
      ? num(bytes / MiB, 1, " МиБ")
      : num(bytes / 1024, 1, " КиБ");
}
function params(m: Model) {
  if (!m.parameters) return "Параметры неизвестны";
  return m.parameters >= 1e9
    ? num(m.parameters / 1e9, 2, " млрд")
    : num(m.parameters / 1e6, 1, " млн");
}

const tasks = [
  ["", "Все назначения", ""],
  [
    "coder",
    "Программирование",
    "code|coding|programming|codex|developer|devstral",
  ],
  ["instruct", "Диалоги и инструкции", "chat|instruct|conversation|assistant"],
  ["reasoning", "Рассуждения", "reason|think|math|deepseek-r1"],
  ["vision", "Изображения", "vision|image-text|multimodal|llava|[-_]vl[-_]"],
  ["embedding", "Эмбеддинги", "embed|feature-extraction|sentence-similarity"],
  ["translation", "Перевод", "translat|translate"],
] as const;
function searchTerm(input: string) {
  const term = input.trim().toLowerCase();
  const alias = tasks.find((t) => t[1].toLowerCase() === term);
  if (alias) return alias[0];
  if (/^(код|кодинг|для кода|написание кода|программирование)$/.test(term))
    return "coder";
  if (/^(чат|диалог|общение|инструкции|ассистент)$/.test(term))
    return "instruct";
  if (/^(логика|рассуждение|мышление|математика)$/.test(term))
    return "reasoning";
  if (/^(зрение|картинки|фото)$/.test(term)) return "vision";
  if (/^(векторы|эмбеддинг)$/.test(term)) return "embedding";
  if (/^(переводчик|переводы)$/.test(term)) return "translation";
  return input.trim();
}
function purpose(m: Model) {
  const hints = [m.repo, m.task, ...m.tags].join(" ");
  return tasks.slice(1).filter((t) => new RegExp(t[2], "i").test(hints));
}
function summary(m: Model) {
  return (
    [
      m.architecture,
      purpose(m)
        .map((t) => t[1])
        .join(", ") ||
        (m.task === "text-generation" ? "Генерация текста" : m.task),
    ]
      .filter(Boolean)
      .join(" · ") || "Модель GGUF"
  );
}

function Fit({
  hw,
  model,
  variant,
}: {
  hw?: Hardware;
  model: Model;
  variant: Variant;
}) {
  if (!hw) return <p>Оценка памяти недоступна.</p>;
  const context = Math.min(4096, model.context || 4096);
  // Until a complete GGUF is present these are byte estimates only. Do not invent layers.
  const kv = context * 256 * 1024;
  const work = (384 + Math.floor(context / 1024) * 4) * MiB;
  const available = Math.max(
    0,
    Math.min(hw.totalRam, hw.freeRam + hw.heldRam) - hw.ramReserve,
  );
  const gpu = hw.cuda
    ? Math.max(
        0,
        Math.min(hw.totalVram || 0, (hw.freeVram || 0) + hw.heldVram) -
          hw.vramReserve,
      )
    : 0;
  const weights = variant.size + kv;
  const offload = Math.min(weights, Math.max(0, gpu - work - 128 * MiB));
  const ram = weights - offload + work;
  const vram = offload > 0 ? offload + work + 128 * MiB : 0;
  const fits = ram <= available;
  return (
    <section className="cat-fit">
      <strong className={fits ? "" : "cat-warn"}>
        {fits
          ? offload === weights
            ? "Вероятно, поместится на GPU"
            : offload > 0
              ? "Возможен смешанный режим"
              : "Возможен запуск на CPU"
          : "Вероятно, не хватит памяти"}
      </strong>
      <div>
        RAM ≈ {gib(ram)} <span>из {gib(available)}</span> · VRAM ≈ {gib(vram)}{" "}
        <span>из {gib(gpu)}</span>
      </div>
      <small>
        При окне {num(context, 0)}, после выгрузки текущей модели и с запасом
        для Windows. Оценка по размеру файлов и примерному кэшу. Реальные слои и
        совместимость проверяются после скачивания.
      </small>
    </section>
  );
}
function Details({
  model,
  variants,
  hw,
  offline,
  onAdd,
  pending,
}: {
  model: Model;
  variants: Variant[];
  hw?: Hardware;
  offline: boolean;
  onAdd: (v: Variant) => void;
  pending: boolean;
}) {
  const [file, setFile] = useState("");
  const [description, setDescription] = useState("");
  const [reading, setReading] = useState(false);
  const [hint, setHint] = useState("");
  const current =
    variants.find((v) => v.file === file) ??
    variants.find((v) => v.quant === "Q4_K_M") ??
    variants[0];
  const url = "https://huggingface.co/" + model.repo;
  async function fetchDescription() {
    setReading(true);
    setHint("");
    try {
      const data = await rpc<string>("engine.catalog.description", {
        repo: model.repo,
        revision: model.revision,
      });
      setDescription(data || "В карточке нет краткого текстового описания.");
    } catch (error) {
      setHint(String(error));
    } finally {
      setReading(false);
    }
  }
  return (
    <article className="cat-detail">
      <h2>{model.repo}</h2>
      <p>{summary(model)}</p>
      <div className="cat-facts">
        <span>{params(model)}</span>
        <span>
          Контекст {model.context ? num(model.context, 0) : "неизвестен"}
        </span>
        <span>Лицензия {model.license || "не указана"}</span>
      </div>
      {description ? (
        <p className="cat-excerpt">{description}</p>
      ) : (
        !model.error && (
          <button
            className="small"
            disabled={reading || offline}
            onClick={fetchDescription}
          >
            {reading ? "Читаем…" : "Описание автора"}
            <ChevronDown />
          </button>
        )
      )}
      {hint && <p role="status">{hint}</p>}
      <div className="cat-source">
        <span title={model.revision}>
          Ревизия {model.revision.slice(0, 10)}
        </span>
        <button
          className="small"
          onClick={() =>
            navigator.clipboard.writeText(url).then(
              () => setHint("Ссылка скопирована."),
              () => setHint(url),
            )
          }
        >
          Копировать ссылку
          <ArrowUpRight />
        </button>
      </div>
      {model.error ? (
        <p className="cat-warn">{model.error}</p>
      ) : current ? (
        <>
          <label>
            Вариант GGUF
            <select
              value={current.file}
              onChange={(e) => setFile(e.currentTarget.value)}
            >
              {variants.map((v) => (
                <option value={v.file} key={v.file}>
                  {v.quant} · {size(v.size)} · {v.file}
                </option>
              ))}
            </select>
          </label>
          <details className="cat-files" key={current.file}>
            <summary>
              Файлы ({current.files.length}) · {size(current.size)}
            </summary>
            {current.files.map((item) => (
              <div key={item.file}>
                <span>{item.file}</span>
                <span>{size(item.size)}</span>
              </div>
            ))}
          </details>
          <Fit hw={hw} model={model} variant={current} />
          <p>
            Проверьте лицензию и условия автора перед скачиванием. Загружаются
            только файлы GGUF с SHA-256. Модель не запустится автоматически.
          </p>
          <button
            className="primary"
            disabled={offline || pending}
            onClick={() => onAdd(current)}
          >
            <Download />
            {pending ? "Проверяем файлы…" : "Скачать " + size(current.size)}
          </button>
        </>
      ) : (
        <p className="cat-warn">
          Нет полного комплекта GGUF с размерами и контрольными суммами.
        </p>
      )}
    </article>
  );
}

export default function Catalog({ offline, onImported, onError }: Props) {
  const [input, setInput] = useState("");
  const [author, setAuthor] = useState("");
  const [speciality, setSpeciality] = useState("");
  const [quant, setQuant] = useState("");
  const [maxSize, setMaxSize] = useState("");
  const [maxParams, setMaxParams] = useState("");
  const [minContext, setMinContext] = useState("");
  const [hw, setHw] = useState<Hardware>();
  const [queue, setQueue] = useState<Queue>({ tasks: [], active: false });
  const [adding, setAdding] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [query, setQuery] = useState<Query>();
  const [models, setModels] = useState<Model[]>([]);
  const [next, setNext] = useState<string>();
  const [active, setActive] = useState("");
  const seq = useRef(0);
  const queueRequest = useRef(0);
  async function refresh() {
    const id = ++queueRequest.current;
    try {
      const data = await rpc<Queue>("engine.catalog.queue");
      if (queueRequest.current === id) setQueue(data);
    } catch (e) {
      if (queueRequest.current === id) setError(String(e));
    }
  }
  useEffect(() => {
    let valid = true;
    const detect = () =>
      rpc<Hardware>("engine.catalog.hardware")
        .then((h) => {
          if (valid) setHw(h);
        })
        .catch(() => {
          if (valid) setHw(undefined);
        });
    void detect();
    const id = setInterval(detect, 8000);
    return () => {
      valid = false;
      clearInterval(id);
    };
  }, []);
  useEffect(() => {
    void refresh();
    const timer = setInterval(refresh, queue.active ? 500 : 3000);
    return () => {
      clearInterval(timer);
      queueRequest.current++;
    };
  }, [queue.active]);
  useEffect(() => {
    if (offline) {
      seq.current++;
      setLoading(false);
    }
  }, [offline]);

  async function search(criteria: Query, cursor?: string) {
    const id = ++seq.current;
    setLoading(true);
    setError("");
    setQuery(criteria);
    if (!cursor) {
      setModels([]);
      setNext(undefined);
      setActive("");
    }
    try {
      const result = await rpc<{ models: Model[]; next?: string }>(
        "engine.catalog.search",
        { ...criteria, cursor },
      );
      if (id === seq.current) {
        setModels((prev) => [
          ...new Map(
            [...prev, ...result.models].map((m) => [m.repo, m]),
          ).values(),
        ]);
        setNext(result.next);
      }
    } catch (e) {
      if (id === seq.current) setError(String(e));
    } finally {
      if (id === seq.current) setLoading(false);
    }
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    if (offline || loading) return;
    void search({
      query: searchTerm(input) || speciality,
      author: author.trim(),
    });
  }
  async function add(model: Model, v: Variant) {
    if (adding || offline) return;
    if (
      !confirm(
        [
          "Скачать " +
            model.repo +
            " · " +
            v.quant +
            " (" +
            size(v.size) +
            ")?",
          "Лицензия " +
            (model.license || "не указана. Уточните условия у автора") +
            "\nhttps://huggingface.co/" +
            model.repo,
          "Продолжая, вы подтверждаете, что ознакомились с условиями использования модели.",
        ].join("\n\n"),
      )
    )
      return;
    setAdding(true);
    try {
      await rpc("engine.catalog.download", {
        repo: model.repo,
        revision: model.revision,
        file: v.file,
      });
      await refresh();
    } catch (e) {
      onError(String(e));
    } finally {
      setAdding(false);
    }
  }
  async function control(t: Task, action: string) {
    if (
      action === "cancel" &&
      t.state !== "done" &&
      !confirm("Отменить скачивание и удалить временные данные " + t.file + "?")
    )
      return;
    try {
      queueRequest.current++;
      await rpc("engine.catalog.control", { id: t.id, action });
      await refresh();
    } catch (e) {
      onError(String(e));
    }
  }
  const filters = Boolean(maxSize || minContext || maxParams || quant);
  const variants = (model: Model) =>
    model.variants.filter(
      (v) =>
        (!quant || v.quant === quant) &&
        (!maxSize || v.size <= Number(maxSize) * GiB),
    );
  const shown = models.filter(
    (m) =>
      (!speciality || purpose(m).some((t) => t[0] === speciality)) &&
      (!minContext || (m.context != null && m.context >= Number(minContext))) &&
      (!maxParams ||
        (m.parameters != null && m.parameters <= Number(maxParams) * 1e9)) &&
      (!filters || variants(m).length),
  );
  const current = shown.find((m) => m.repo === active) ?? shown[0];
  return (
    <div className="page catalog">
      <header className="pagehead">
        <div>
          <h1>Каталог моделей</h1>
          <p>Hugging Face · локальные модели GGUF</p>
        </div>
        {hw && (
          <div className="cat-hw">
            <HardDrive />
            Свободно {gib(hw.freeRam)} RAM
            {hw.cuda ? " · " + gib(hw.freeVram) + " VRAM" : ""}
          </div>
        )}
      </header>
      {offline && (
        <p role="status" className="cat-warn">
          Офлайн-режим. Для поиска и скачивания разрешите доступ к сети в
          «Подключениях».
        </p>
      )}
      <form onSubmit={submit}>
        <div className="cat-search">
          <input
            aria-label="Поиск GGUF"
            maxLength={150}
            value={input}
            placeholder="Модель или задача, например Qwen или код"
            onChange={(e) => setInput(e.target.value)}
          />
          <input
            aria-label="Автор Hugging Face"
            maxLength={96}
            value={author}
            placeholder="Автор, например Qwen"
            onChange={(e) => setAuthor(e.target.value)}
          />
          <button className="primary" disabled={offline || loading}>
            <Search />
            {loading ? "Поиск…" : "Найти"}
          </button>
        </div>
        <div className="cat-filters">
          <label>
            Назначение
            <select
              value={speciality}
              onChange={(e) => setSpeciality(e.target.value)}
            >
              {tasks.map(([value, title]) => (
                <option key={value} value={value}>
                  {title}
                </option>
              ))}
            </select>
          </label>
          <label>
            Квантование
            <select value={quant} onChange={(e) => setQuant(e.target.value)}>
              <option value="">Любое</option>
              {[
                ...new Set([
                  "Q4_K_M",
                  "Q5_K_M",
                  "Q8_0",
                  "BF16",
                  ...(quant ? [quant] : []),
                  ...models.flatMap((m) => m.variants.map((v) => v.quant)),
                ]),
              ]
                .sort()
                .map((v) => (
                  <option key={v}>{v}</option>
                ))}
            </select>
          </label>
          <label>
            До, ГиБ
            <input
              type="number"
              min={0.001}
              step="any"
              placeholder="Без лимита"
              value={maxSize}
              onChange={(e) => setMaxSize(e.target.value)}
            />
          </label>
          <label>
            До, млрд параметров
            <input
              type="number"
              min={0.001}
              step="any"
              placeholder="Без лимита"
              value={maxParams}
              onChange={(e) => setMaxParams(e.target.value)}
            />
          </label>
          <label>
            Контекст от
            <input
              type="number"
              min={1}
              placeholder="Любой"
              value={minContext}
              onChange={(e) => setMinContext(e.target.value)}
            />
          </label>
        </div>
        {(filters || speciality) && (
          <button
            type="button"
            className="small"
            onClick={() => {
              setQuant("");
              setMaxSize("");
              setMaxParams("");
              setMinContext("");
              setSpeciality("");
            }}
          >
            Сбросить фильтры
          </button>
        )}
      </form>
      {error && (
        <p className="cat-warn" role="alert">
          {error}
        </p>
      )}
      {queue.tasks.length > 0 && (
        <section className="cat-downloads">
          <h2>Загрузки</h2>
          {queue.tasks.map((t) => (
            <div key={t.id} className="cat-transfer">
              <div>
                <strong>{t.file}</strong> · {phases[t.state]}
                {t.parts > 1 && t.part > 0
                  ? " · часть " + t.part + " из " + t.parts
                  : ""}
                <p>
                  {size(t.bytes)} / {size(t.total)}{" "}
                  {t.speed > 0 ? " · " + size(t.speed) + "/с" : ""}
                </p>
                {t.state !== "done" && (
                  <progress value={t.bytes} max={t.total} />
                )}
                {t.error && <p className="cat-warn">{t.error}</p>}
              </div>
              <div className="cat-controls">
                {t.state === "done" && t.path && (
                  <button onClick={() => onImported(t.path!)}>
                    <Check />В библиотеку
                  </button>
                )}
                {["queued", "downloading", "verifying"].includes(t.state) && (
                  <button
                    title="Приостановить"
                    onClick={() => control(t, "pause")}
                  >
                    <Pause />
                    Пауза
                  </button>
                )}
                {["paused", "failed"].includes(t.state) && (
                  <button
                    disabled={offline}
                    onClick={() => control(t, "resume")}
                  >
                    <Play />
                    Продолжить
                  </button>
                )}
                <button
                  className="icon"
                  title={
                    t.state === "done"
                      ? "Убрать из списка"
                      : "Отменить скачивание"
                  }
                  disabled={t.state === "cancelling"}
                  onClick={() => control(t, "cancel")}
                >
                  <X />
                </button>
              </div>
            </div>
          ))}
        </section>
      )}
      {!query ? (
        <div className="cat-intro">
          <h2>Найти модель для вашего ПК</h2>
          <p>
            Оставьте запрос пустым для популярных моделей или выберите
            направление. Фильтры применяются к загруженным страницам. Оценки
            памяти рассчитываются на этом компьютере.
          </p>
          <div>
            {["Qwen3", "Llama", "Gemma", "SmolLM2"].map((name) => (
              <button
                key={name}
                disabled={offline}
                onClick={() => {
                  setInput(name);
                  void search({ query: name, author: author.trim() });
                }}
              >
                {name}
              </button>
            ))}
          </div>
        </div>
      ) : (
        <>
          <div className="cat-count" role="status">
            {loading
              ? "Запрашиваем карточки Hugging Face…"
              : shown.length
                ? "Показано " + shown.length + " из " + models.length
                : "Моделей по этим условиям не найдено."}
            {!loading &&
              next &&
              (filters || speciality) &&
              " Фильтры действуют на загруженных страницах."}
          </div>
          {!!current && (
            <div className="cat-browser">
              <div className="cat-list">
                {shown.map((m) => (
                  <button
                    key={m.repo}
                    aria-pressed={current.repo === m.repo}
                    onClick={() => setActive(m.repo)}
                  >
                    <strong>{m.repo}</strong>
                    <small>
                      {params(m)}{" "}
                      {variants(m).length
                        ? " · от " + size(variants(m)[0].size)
                        : " · нет файлов"}
                    </small>
                    <small>
                      {m.downloads != null
                        ? num(m.downloads, 0) + " загрузок"
                        : "Hugging Face"}
                    </small>
                  </button>
                ))}
              </div>
              <Details
                key={current.repo + "@" + current.revision}
                model={current}
                variants={variants(current)}
                hw={hw}
                offline={offline}
                pending={adding}
                onAdd={(v) => add(current, v)}
              />
            </div>
          )}
          {next && (
            <button
              className="cat-more"
              disabled={loading || offline}
              onClick={() => search(query, next)}
            >
              <RefreshCw />
              Ещё модели
            </button>
          )}
        </>
      )}
    </div>
  );
}
