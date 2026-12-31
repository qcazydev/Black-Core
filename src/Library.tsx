import { useEffect, useState } from "react";
import type { LibraryFolders } from "./modelLibrary";
import {
  FolderOpen,
  HardDrive,
  Download,
  FilePlus2,
  Play,
  Square,
  X,
  Check,
  TriangleAlert,
  Cpu,
  ArrowUpRight,
  FolderPlus,
} from "lucide-react";
import {
  type EngineStatus,
  type Hardware,
  type Tuning,
  type LocalModel,
  num,
  gib,
  rpc,
} from "./api";
export const defaults: Tuning = { backend: "auto", context: 4096 };
export type DownloadState = {
  name: string;
  bytes: number;
  total: number | null;
};
type Estimate = {
  ram: number;
  vram: number;
  freeRam?: number;
  freeVram?: number;
  contextMax: number;
  totalLayers: number;
  layers: number;
  kv: number;
  warning?: string;
};
type Props = {
  models: LocalModel[];
  hardware?: Hardware;
  folders: LibraryFolders;
  unlinkFolder: (dir: string) => void;
  engine: EngineStatus;
  active: string;
  profiles: Record<string, Tuning>;
  offline: boolean;
  busy: boolean;
  download?: DownloadState;
  onProfile: (path: string, d: Tuning) => void;
  select: (path: string) => void;
  load: (model: LocalModel) => void;
  unload: () => void;
  add: (kind: "model" | "models") => void;
  remove: (m: LocalModel) => void;
  startDownload: (url: string, sha: string) => void;
  onNetwork: () => void;
  onError: (s: string) => void;
  chat: () => void;
};
const popular = [
  [
    "Qwen3 0.6B",
    "639 МБ",
    "https://huggingface.co/Qwen/Qwen3-0.6B-GGUF/resolve/23749fefcc72300e3a2ad315e1317431b06b590a/Qwen3-0.6B-Q8_0.gguf",
    "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031",
  ],
  [
    "Qwen3 1.7B",
    "1,83 ГБ",
    "https://huggingface.co/Qwen/Qwen3-1.7B-GGUF/resolve/90862c4b9d2787eaed51d12237eafdfe7c5f6077/Qwen3-1.7B-Q8_0.gguf",
    "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a",
  ],
];
export default function Library(p: Props) {
  const { models, engine: e, active, profiles } = p;
  const model =
    models.find((i) => i.path === active) ||
    models.find((i) => i.path === e.path) ||
    models[0];
  const opt = profiles[model?.path] || defaults;
  const [estimate, setEstimate] = useState<Estimate>();
  const [error, setError] = useState("");
  const [url, setUrl] = useState(""),
    [hash, setHash] = useState("");
  const [adding, setAdding] = useState(false);
  const ready = e.state === "ready" && e.path === model?.path;
  const update = (patch: Partial<Tuning>) =>
    p.onProfile(model.path, { ...opt, ...patch });
  useEffect(() => {
    setEstimate(undefined);
    setError("");
    if (!model || ready) return;
    let valid = true;
    const calc = () =>
      rpc<Estimate>("engine.estimate", { path: model.path, ...opt })
        .then((res) => {
          if (valid) {
            setEstimate(res);
            setError("");
          }
        })
        .catch((s) => valid && setError(String(s)));
    const job = setTimeout(calc, 220),
      timer = setInterval(calc, 6000);
    return () => {
      valid = false;
      clearInterval(timer);
      clearTimeout(job);
    };
  }, [model?.path, opt, e.state, ready]);
  const dl = p.download;
  const config = (
    label: string,
    prop: "context" | "layers" | "threads",
    min: number,
    max: number,
    placeholder: string,
  ) => (
    <label>
      {label}
      <input
        type="number"
        key={model.path + prop}
        min={min}
        max={max}
        placeholder={placeholder}
        value={opt[prop] ?? ""}
        onChange={(ev) => {
          const s = ev.target.value;
          update({
            [prop]: s ? Number(s) : prop === "context" ? 0 : undefined,
          });
        }}
        onBlur={() => {
          const val = opt[prop];
          if (val != null)
            update({ [prop]: Math.min(max, Math.max(min, Math.round(val))) });
        }}
      />
    </label>
  );
  return (
    <div className="page library">
      <header className="pagehead">
        <div>
          <h1>Локальные модели</h1>
          <p>Встроенный движок llama.cpp · Файлы GGUF</p>
        </div>
        <div className="row">
          <button
            onClick={() => p.add("models")}
            title="Подключить папку для автопоиска моделей"
          >
            <FolderPlus />
            Папка
          </button>
          <button onClick={() => p.add("model")}>
            <FilePlus2 />
            Файл
          </button>
          <button className="primary" onClick={() => setAdding(!adding)}>
            <Download />
            Скачать
          </button>
        </div>
      </header>
      <section className="folder-watch">
        <div className="row spread">
          <div>
            <strong>Автопоиск моделей</strong>
            <p>Положите GGUF в папку моделей или перетащите файлы сюда.</p>
          </div>
          <button
            onClick={() => rpc("engine.openFolder").catch(p.onError)}
            title={p.folders.standard}
          >
            <FolderOpen />
            Открыть папку моделей
          </button>
        </div>
        <details>
          <summary>Подключённые папки · {p.folders.dirs.length + 1}</summary>
          <div className="path">{p.folders.standard}</div>
          {p.folders.dirs.map((dir) => (
            <div className="row spread" key={dir}>
              <span className="path">{dir}</span>
              <button className="small" onClick={() => p.unlinkFolder(dir)}>
                Отключить
              </button>
            </div>
          ))}
        </details>
        {p.folders.problems.length > 0 && (
          <details className="scan-errors">
            <summary>Не удалось добавить · {p.folders.problems.length}</summary>
            {p.folders.problems.map((issue, i) => (
              <p key={i}>{issue}</p>
            ))}
          </details>
        )}
      </section>
      {dl && (
        <div className="progressline">
          <div className="row spread">
            <strong>{dl.name}</strong>
            <span>
              {gib(dl.bytes)} {dl.total ? " из " + gib(dl.total) : ""}
            </span>
            <button onClick={() => rpc("engine.cancel").catch(p.onError)}>
              <Square />
              Отменить
            </button>
          </div>
          <progress
            value={dl.total ? dl.bytes : undefined}
            max={dl.total ?? undefined}
          />
        </div>
      )}
      {(adding || !model) && !dl && (
        <section className="download">
          <h2>{model ? "Скачать модель" : "Добавьте первую модель"}</h2>
          <p>
            Нажмите «Файл», чтобы открыть GGUF с диска. Если модель разделена на
            части, оставьте их в одной папке и выберите первую часть.
          </p>
          {p.offline && (
            <div className="row spread warnbox">
              <span>
                Автономный режим включён. Можно импортировать файл с диска.
              </span>
              <button onClick={p.onNetwork}>Разрешить сеть</button>
            </div>
          )}
          <div className="popular">
            {popular.map(([name, size, link, sha]) => (
              <button
                disabled={p.offline}
                key={link}
                onClick={() => {
                  p.startDownload(link, sha);
                  setAdding(false);
                }}
              >
                <HardDrive size={19} />
                <span>
                  <b>{name}</b>
                  <small>Q8_0 · {size} · Apache 2.0</small>
                </span>
                <Download />
              </button>
            ))}
          </div>
          <label>
            Прямая ссылка на GGUF
            <div className="row">
              <input
                type="url"
                value={url}
                placeholder="https://…"
                onChange={(ev) => setUrl(ev.target.value)}
              />
              <button
                className="primary"
                disabled={p.offline || !url.trim()}
                onClick={() => {
                  p.startDownload(url.trim(), hash.trim());
                  setAdding(false);
                }}
              >
                Скачать
              </button>
            </div>
          </label>
          <input
            value={hash}
            placeholder="SHA-256 для проверки, если известен"
            onChange={(ev) => setHash(ev.target.value)}
          />
          <small>
            Загружайте файлы только из доверенных источников. Готовые варианты
            выше скачиваются с Hugging Face и проверяются по SHA-256.
          </small>
        </section>
      )}
      {model && (
        <div className="libbody">
          <div className="liblist">
            <h3>
              Библиотека <span className="mono">{models.length}</span>
            </h3>
            {models.map((m) => (
              <div
                key={m.path}
                className={"item" + (m === model ? " selected" : "")}
              >
                <button onClick={() => p.select(m.path)} title={m.path}>
                  <span className="ell">{m.name}</span>
                  <small>
                    {gib(m.size)}{" "}
                    {(m.parts ?? 1) > 1 && `· Файлов: ${m.parts} `}
                    {e.path === m.path && e.state === "ready" && "· В памяти"}
                  </small>
                </button>
                <button
                  className="icon"
                  title="Убрать из списка"
                  disabled={e.path === m.path}
                  onClick={() => p.remove(m)}
                >
                  <X />
                </button>
              </div>
            ))}
          </div>
          <div className="libopts">
            <div className="row spread">
              <h2 className="ell">{model.name}</h2>
              {ready && (
                <span className="state">
                  <Check size={14} />
                  Загружена
                </span>
              )}
            </div>
            <small className="path">{model.path}</small>
            {(model.parts ?? 1) > 1 && (
              <small>
                Файлов GGUF в наборе — {model.parts}. Все части загрузятся
                вместе.
              </small>
            )}
            <h3>Вычисления</h3>
            <div className="segment">
              {(["auto", "cuda", "cpu"] as const).map((b, i) => (
                <button
                  key={b}
                  className={opt.backend === b ? "chosen" : ""}
                  onClick={() => update({ backend: b, layers: undefined })}
                >
                  {["Авто", "NVIDIA CUDA", "Только CPU"][i]}
                </button>
              ))}
            </div>
            <div className="fields">
              {config(
                "Контекст, токенов",
                "context",
                256,
                model.contextMax || 1048576,
                "4096",
              )}
              {config("Потоки CPU", "threads", 1, 256, "Авто")}
              {opt.backend !== "cpu" &&
                config(
                  "Слоёв в VRAM",
                  "layers",
                  0,
                  estimate?.totalLayers || model.totalLayers || 999,
                  "Авто",
                )}
            </div>
            {ready ? (
              <>
                <h3>Сейчас занято в системе</h3>
                <div className="row spread">
                  <span>Оперативная память</span>
                  <span className="mono">
                    {gib(p.hardware?.ram)}{" "}
                    <em>/ {gib(p.hardware?.ramTotal)}</em>
                  </span>
                </div>
                <div className="row spread">
                  <span>Видеопамять</span>
                  <span className="mono">
                    {gib(p.hardware?.vram)}{" "}
                    <em>/ {gib(p.hardware?.vramTotal)}</em>
                  </span>
                </div>
              </>
            ) : (
              <h3>Оценка памяти</h3>
            )}
            {!ready && estimate && (
              <>
                <div className="row spread">
                  <span>Оперативная память</span>
                  <span className="mono">
                    {gib(estimate.ram)}{" "}
                    <em>/ {gib(estimate.freeRam)} свободно</em>
                  </span>
                </div>
                <div className="row spread">
                  <span>Видеопамять</span>
                  <span className="mono">
                    {gib(estimate.vram)}{" "}
                    <em>/ {gib(estimate.freeVram)} свободно</em>
                  </span>
                </div>
                <small>
                  Кэш контекста ≈ {gib(estimate.kv)}. Всего слоёв{" "}
                  {num(estimate.totalLayers, 0)}. Итоговый расход зависит от
                  движка.
                </small>
                {estimate.warning && (
                  <div className="warnbox row">
                    <TriangleAlert />
                    {estimate.warning}
                  </div>
                )}
              </>
            )}
            {error && <div className="err">{error}</div>}
            {e.state === "loading" && (
              <progress value={e.progress ?? undefined} max={100} />
            )}
            {e.error && <div className="err">{e.error}</div>}
            {ready && (
              <div className="row bank">
                <Cpu />
                {e.backend?.toUpperCase()} · {num(e.context, 0, " ток.")} ·
                Загрузка{" "}
                {num(e.loadMs == null ? null : e.loadMs / 1000, 2, " с")}
                {e.layers != null && " · Слоёв GPU " + e.layers}
              </div>
            )}
            <div className="row actions">
              {ready && (
                <button className="primary" onClick={p.chat}>
                  В чат
                  <ArrowUpRight />
                </button>
              )}
              <button
                disabled={
                  p.busy ||
                  (!ready && (!estimate || !!error)) ||
                  e.state === "loading"
                }
                className={ready ? "" : "primary"}
                onClick={() => p.load(model)}
              >
                <Play />
                {e.state === "loading"
                  ? "Загрузка…"
                  : ready
                    ? "Перезагрузить"
                    : e.state === "ready"
                      ? "Переключить"
                      : "Загрузить"}
              </button>
              {(e.state === "ready" || e.state === "loading") && (
                <button disabled={p.busy} onClick={p.unload}>
                  <Square />
                  Выгрузить
                </button>
              )}
            </div>
            {!!e.log?.length && (
              <details>
                <summary>Журнал движка</summary>
                <pre>{e.log.join("\n")}</pre>
              </details>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
