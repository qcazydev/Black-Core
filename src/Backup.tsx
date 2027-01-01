import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Archive,
  ArchiveRestore,
  Check,
  ChevronRight,
  FolderOpen,
  HardDrive,
  ShieldCheck,
} from "lucide-react";
import { num, rpc, when } from "./api";
import "./backup.css";

const categories = [
  ["chats", "История чатов", "Сообщения, черновики и вложения"],
  [
    "projects",
    "Настройки и память проектов",
    "Инструкции, исключения и привязки навыков",
  ],
  [
    "profiles",
    "Профили моделей",
    "Контекст, размещение, пресеты и параметры генерации",
  ],
  ["skills", "Навыки", "Описание и текст инструкций"],
  [
    "settings",
    "Настройки приложения",
    "Интерфейс и конфигурации подключений без ключей",
  ],
] as const;
type Asset = {
  id: string;
  name: string;
  model: boolean;
  bytes: number;
  count: number;
  reason?: string;
};
type Inventory = { groups: Asset[]; omitted: number };
type Preview = Inventory & {
  token: string;
  file: string;
  created: number;
  sections: Record<string, { count: number; conflicts: number }>;
  projects: { id: string; name: string }[];
};
type Props = { flush: () => Promise<void>; onError: (s: string) => void };
type Progress = { done: number; total: number };
const size = (n: number) =>
  n >= 2 ** 30
    ? num(n / 2 ** 30, 2, " ГиБ")
    : n >= 2 ** 20
      ? num(n / 2 ** 20, 1, " МиБ")
      : n >= 1024
        ? num(n / 1024, 1, " КиБ")
        : num(n, 0, " Б");
const toggle = (keys: string[], id: string) =>
  keys.includes(id) ? keys.filter((key) => key !== id) : [...keys, id];

export default function Backup({ flush, onError }: Props) {
  const [inventory, setInventory] = useState<Inventory>();
  const [preview, setPreview] = useState<Preview>();
  const [selected, setSelected] = useState<string[]>(
    categories.map(([id]) => id),
  );
  const [groups, setGroups] = useState<string[]>([]);
  const [bindings, setBindings] = useState<Record<string, string>>({});
  const [replace, setReplace] = useState(false);
  const [busy, setBusy] = useState("");
  const [progress, setProgress] = useState<Progress>();
  const [message, setMessage] = useState("");
  const [cancelling, setCancelling] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const running = useRef(false);
  const assets = preview ?? inventory;
  const bytes =
    assets?.groups.reduce(
      (total, row) => total + (groups.includes(row.id) ? row.bytes : 0),
      0,
    ) ?? 0;
  const conflicts = selected.reduce(
    (sum, key) => sum + (preview?.sections[key]?.conflicts ?? 0),
    0,
  );
  const missing =
    preview?.projects.filter(
      (p) => !bindings[p.id] && !groups.includes("p-" + p.id),
    ) ?? [];

  useEffect(() => {
    const off = listen<Progress>("backup-progress", (e) =>
      setProgress(e.payload),
    );
    return () => {
      void off.then((f) => f());
    };
  }, []);
  useEffect(() => {
    const d = dialog.current;
    if (busy && !d?.open) d?.showModal();
    if (!busy && d?.open) d?.close();
  }, [busy]);

  async function run(label: string, action: () => Promise<void>) {
    if (running.current) return;
    running.current = true;
    setMessage("");
    setProgress(undefined);
    setCancelling(false);
    setBusy(label);
    try {
      await flush();
      await action();
    } catch (e) {
      onError(String(e));
    } finally {
      running.current = false;
      setBusy("");
    }
  }
  function changeView(next?: Preview) {
    setSelected(
      next ? Object.keys(next.sections) : categories.map(([id]) => id),
    );
    setGroups([]);
    setBindings({});
    setReplace(false);
    setMessage("");
    setPreview(next);
  }
  const scan = () =>
    run("Проверяем папки и размеры файлов", async () => {
      const result = await rpc<Inventory>("backup.inventory");
      setInventory(result);
      setGroups([]);
    });
  const create = () =>
    run("Создаём резервную копию", async () => {
      const result = await rpc<{
        path: string;
        bytes: number;
        omitted: number;
      } | null>("backup.create", { sections: selected, groups });
      if (result)
        setMessage(
          "Копия сохранена · " +
            size(result.bytes) +
            "\n" +
            result.path +
            (result.omitted
              ? "\nПропущено файлов и каталогов с ограничениями — " +
                num(result.omitted, 0)
              : ""),
        );
    });
  const open = () =>
    run("Проверяем архив и контрольные суммы", async () => {
      const result = await rpc<Preview | null>("backup.preview");
      if (result) changeView(result);
    });
  const bind = (project: string) =>
    run("Выберите папку проекта", async () => {
      const path = await rpc<string | null>("backup.bind", {
        project,
        token: preview?.token,
      });
      if (path) setBindings((prev) => ({ ...prev, [project]: path }));
    });
  const restore = () => {
    if (!preview) return;
    const overwrite = replace && conflicts > 0;
    const notice = [
      "Восстановить выбранные данные и перезагрузить интерфейс?",
      conflicts
        ? (overwrite
            ? "Будут заменены совпадающие записи и настройки. Совпадений — "
            : "Совпадающие записи останутся без изменений. Совпадений — ") +
          num(conflicts, 0)
        : "",
      groups.length
        ? "Далее выберите диск или папку. Все файлы попадут в новый каталог."
        : "",
      selected.includes("projects") && missing.length
        ? "Без привязки пропускаются проекты — " +
          missing.length +
          ". Чаты сохранятся отдельно."
        : "",
      "Ключи API не переносятся. После восстановления проверьте подключения.",
    ]
      .filter(Boolean)
      .join("\n\n");
    if (!confirm(notice)) return;
    run("Восстанавливаем выбранные данные", async () => {
      const result = await rpc<{
        imported: number;
        skipped: number;
        folder?: string;
      } | null>("backup.restore", {
        token: preview.token,
        sections: selected,
        groups,
        replace: overwrite,
        confirmed: true,
      });
      if (!result) return;
      dialog.current?.close();
      alert(
        [
          "Готово. Перенесено записей — " +
            num(result.imported, 0) +
            ". Пропущено — " +
            num(result.skipped, 0) +
            ".",
          result.folder
            ? "Файлы сохранены в новой папке\n" + result.folder
            : "",
          "После перезагрузки откройте «Подключения» и заново введите отсутствующие API-ключи.",
        ]
          .filter(Boolean)
          .join("\n\n"),
      );
      window.location.reload();
    });
  };
  const cancel = () => {
    setCancelling(true);
    rpc("backup.cancel").catch((e) => {
      setCancelling(false);
      onError(String(e));
    });
  };
  const pct = progress?.total
    ? Math.min(100, (100 * progress.done) / progress.total)
    : undefined;
  return (
    <div className="page backup-page">
      <header className="pagehead">
        <div>
          <h1>Резервные копии</h1>
          <p>
            {preview
              ? "Проверьте состав архива перед восстановлением."
              : "Сохраните данные Black Core в файл на этом или другом диске."}
          </p>
        </div>
        {preview ? (
          <button onClick={() => changeView()}>
            <Archive />К созданию копии
          </button>
        ) : (
          <button onClick={open} disabled={!!busy}>
            <ArchiveRestore />
            Восстановить
          </button>
        )}
      </header>
      {preview && (
        <div className="bk-file">
          <ShieldCheck />
          <div>
            <strong>Контрольные суммы совпали</strong>
            <small>
              {when(preview.created)} · {preview.file}
            </small>
          </div>
          <button onClick={open} disabled={!!busy}>
            Другой архив
          </button>
        </div>
      )}
      <div className="bk-columns">
        <div>
          <h2>{preview ? "Что восстановить" : "Что сохранить"}</h2>
          <div className="bk-list">
            {categories.map(([id, label, description]) => {
              const info = preview?.sections[id];
              if (preview && !info) return null;
              return (
                <label key={id}>
                  <input
                    type="checkbox"
                    checked={selected.includes(id)}
                    onChange={() => setSelected(toggle(selected, id))}
                  />
                  <span>
                    {label}
                    <small>{description}</small>
                  </span>
                  {info && (
                    <span className="bk-tail">
                      {num(info.count, 0)}
                      {info.conflicts > 0 && (
                        <small>Совпадений — {num(info.conflicts, 0)}</small>
                      )}
                    </span>
                  )}
                </label>
              );
            })}
            {preview && !Object.keys(preview.sections).length && (
              <p>В этом архиве есть только файлы.</p>
            )}
          </div>
          {preview && conflicts > 0 && (
            <label className="bk-warning">
              <input
                type="checkbox"
                checked={replace}
                onChange={(e) => setReplace(e.target.checked)}
              />
              <span>
                Заменить совпадающие записи и настройки ({conflicts})
                <small>
                  По умолчанию сохраняется текущая версия каждой записи. Файлы
                  на диске не заменяются.
                </small>
              </span>
            </label>
          )}
          {preview &&
            selected.includes("projects") &&
            preview.projects.length > 0 && (
              <section>
                <h2>Привязка проектов</h2>
                <p>
                  Подтвердите доступ к папке или выберите её файлы ниже.
                  Непривязанные проекты будут пропущены, их чаты останутся
                  отдельно.
                </p>
                <div className="bk-list">
                  {preview.projects.map((p) => {
                    const copied = groups.includes("p-" + p.id);
                    return (
                      <div key={p.id} className="bk-binding">
                        <span>
                          {p.name}
                          <small>
                            {copied
                              ? "Новая папка с файлами из архива"
                              : bindings[p.id] || "Пропустить проект"}
                          </small>
                        </span>
                        {!copied && (
                          <button onClick={() => bind(p.id)}>
                            <FolderOpen />
                            Указать папку
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              </section>
            )}
          <div className="bk-subhead">
            <h2>Модели и папки проектов</h2>
            {!preview && (
              <button onClick={scan} className="quiet">
                <HardDrive />
                {inventory ? "Пересчитать" : "Посчитать размеры"}
                <ChevronRight />
              </button>
            )}
          </div>
          <p>
            {preview
              ? "Файлы распакуются в новый каталог. Папки существующих проектов останутся на месте."
              : "Эти файлы отключены по умолчанию. В копию папок не войдут GGUF, служебные каталоги, ссылки и файлы с признаками секретов."}
          </p>
          {assets && !assets.groups.length && <p>Нет доступных файлов.</p>}
          {assets &&
            [true, false].map((model) => {
              const rows = assets.groups.filter((g) => g.model === model);
              return (
                rows.length > 0 && (
                  <div key={String(model)} className="bk-list">
                    <h3>
                      {model ? "Локальные модели GGUF" : "Папки проектов"}
                    </h3>
                    {rows.map((g) => (
                      <label key={g.id}>
                        <input
                          type="checkbox"
                          disabled={!!g.reason}
                          checked={groups.includes(g.id)}
                          onChange={() => setGroups(toggle(groups, g.id))}
                        />
                        <span>
                          {g.name}
                          <small>
                            {g.reason ?? "Файлов — " + num(g.count, 0)}
                          </small>
                        </span>
                        {!g.reason && (
                          <span className="bk-tail">≈ {size(g.bytes)}</span>
                        )}
                      </label>
                    ))}
                  </div>
                )
              );
            })}
        </div>
        <aside className="bk-summary">
          <h2>{preview ? "Восстановление" : "Новая копия"}</h2>
          <div>
            <span>Разделов</span>
            <strong>{selected.length}</strong>
          </div>
          <div>
            <span>Папок и моделей</span>
            <strong>{groups.length}</strong>
          </div>
          {!!groups.length && (
            <div>
              <span>Файлы</span>
              <strong>≈ {size(bytes)}</strong>
            </div>
          )}
          <p>
            {preview
              ? "Открывайте только свои архивы. Исходники и инструкции навыков могут содержать недоверенные данные."
              : "Файл .bcbackup не зашифрован. Храните его в безопасном месте. Чаты и вложения могут содержать личные данные."}
          </p>
          <p>Ключи из диспетчера учётных данных Windows не переносятся.</p>
          <button
            className="primary"
            onClick={preview ? restore : create}
            disabled={!!busy || (!groups.length && !selected.length)}
          >
            {preview ? (
              <>
                <ArchiveRestore />
                Восстановить выбранное
              </>
            ) : (
              <>
                <Archive />
                Создать резервную копию
              </>
            )}
          </button>
          {message && (
            <div role="status" className="bk-saved">
              <Check />
              <span>{message}</span>
            </div>
          )}
        </aside>
      </div>
      <dialog
        ref={dialog}
        className="bk-progress"
        onCancel={(e) => {
          e.preventDefault();
          cancel();
        }}
      >
        <strong>{busy}</strong>
        <progress max={100} value={pct} />
        <div className="row spread">
          <small>
            {progress?.total
              ? size(progress.done) + " из " + size(progress.total)
              : "Подготовка…"}
          </small>
          <button onClick={cancel} disabled={cancelling}>
            {cancelling ? "Отменяем…" : "Отменить"}
          </button>
        </div>
      </dialog>
    </div>
  );
}
