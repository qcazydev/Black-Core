import { useEffect, useRef, useState } from "react";
import { FolderOpen, Link2, Files, X } from "lucide-react";
import { rpc, type Config } from "./api";
import type { Attachment, Conversation, Project } from "./Chat";
import type { Snapshot } from "./projectContext";

type Props = {
  chat: Conversation;
  config: Config;
  project?: Project;
  busy: boolean;
  offline: boolean;
  enableNetwork: () => void;
  onProjectChange: (project: Project) => void;
  chooseFolder: () => void;
  add: (files: Attachment[]) => void;
};
type Item = {
  name: string;
  content: string;
  partial?: boolean;
  origin: "project" | "web";
};

export default function FileAccess(p: Props) {
  const { chat, project, busy, config } = p;
  const [panel, setPanel] = useState<"project" | "link">();
  const automatic =
    config.provider === "builtin" && project?.autoContext !== false;
  const link = chat.draft
    ?.match(/https:\/\/[^\s<>"\x60]+/i)?.[0]
    .replace(/[.,;!)\]}]+$/, "");
  return (
    <>
      <div className="project-context row">
        {!project ? (
          <button
            disabled={busy}
            onClick={p.chooseFolder}
            title="Дать моделям доступ к файлам выбранного проекта в этом чате"
          >
            <FolderOpen />
            Выбрать папку
          </button>
        ) : (
          <>
            {config.provider === "builtin" && (
              <button
                type="button"
                role="switch"
                aria-label="Автоподбор файлов проекта"
                aria-checked={automatic}
                disabled={busy}
                title="Перед каждым запросом Black Core подбирает файлы этого проекта для встроенной модели. В облако подборка автоматически не отправляется."
                onClick={() =>
                  p.onProjectChange({ ...project, autoContext: !automatic })
                }
              >
                <i aria-hidden="true" />
                Автоподбор файлов
              </button>
            )}
            {automatic ? (
              <span className="ell">Структура и код по вопросу</span>
            ) : (
              <button
                disabled={busy}
                onClick={() => setPanel("project")}
                title="Подобрать по черновику и выбрать файлы для отправки"
              >
                <Files />
                Подобрать файлы
              </button>
            )}
          </>
        )}
        <button
          className="link-file"
          disabled={busy}
          onClick={() => setPanel("link")}
          title="Прочитать текстовый файл по публичной HTTPS-ссылке"
        >
          <Link2 />
          {link ? "Прочитать ссылку" : "Файл по ссылке"}
        </button>
      </div>
      {panel && (
        <AccessDialog
          {...p}
          kind={panel}
          link={link || ""}
          close={() => setPanel(undefined)}
        />
      )}
    </>
  );
}

function AccessDialog({
  kind,
  link,
  close,
  offline,
  enableNetwork,
  config,
  chat,
  project,
  add,
  busy,
}: Props & { kind: "link" | "project"; link: string; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [url, setUrl] = useState(link);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [items, setItems] = useState<Item[]>([]);
  const [selected, setSelected] = useState<number[]>([]);
  const [range, setRange] = useState<[number, number]>();
  const [limited, setLimited] = useState(false);
  const web = kind === "link";
  const request = useRef(0);
  const fetching = useRef(false);
  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => {
      request.current++;
      if (fetching.current) void rpc("engine.cancelWeb").catch(() => {});
      el.close();
    };
  }, []);
  useEffect(() => {
    if (web || !project) return;
    const id = ++request.current;
    setLoading(true);
    rpc<Snapshot>("ws.context", {
      root: project.root,
      query: chat.draft || "",
      exclude: (chat.files || []).map((f) => f.name),
      budget: Math.min(48000, Math.max(1024, config.context)),
    })
      .then(({ paths, files, truncated }) => {
        if (id !== request.current) return;
        const candidates: Item[] = files.map((f) => ({
          name: f.path,
          content: f.text,
          partial: f.partial,
          origin: "project",
        }));
        if (paths.length)
          candidates.push({
            name: "Структура проекта",
            content: paths.join("\n"),
            origin: "project",
            partial: truncated,
          });
        setItems(candidates);
        setLimited(truncated);
        if (!candidates.length)
          setError("Подходящих файлов нет. Прикрепите файл вручную.");
      })
      .catch((e) => {
        if (id === request.current) setError(String(e));
      })
      .finally(() => {
        if (id === request.current) setLoading(false);
      });
  }, [web, project?.root]);
  async function load() {
    if (offline || loading || fetching.current || !url.trim()) return;
    const id = ++request.current;
    fetching.current = true;
    setLoading(true);
    setError("");
    setRange(undefined);
    setItems([]);
    try {
      const file = await rpc<{ name: string; content: string }>(
        "engine.webFile",
        { url: url.trim() },
      );
      if (id === request.current) {
        setItems([{ ...file, origin: "web" }]);
        setSelected([0]);
      }
    } catch (e) {
      if (id === request.current) setError(String(e));
    } finally {
      fetching.current = false;
      if (id === request.current) setLoading(false);
    }
  }
  const include = () => {
    const chosen = selected.map((i) => items[i]);
    if (web && range)
      chosen[0] = {
        ...chosen[0],
        content: chosen[0].content.slice(...range),
        partial: true,
      };
    add(chosen);
    close();
  };
  return (
    <dialog
      ref={dialog}
      className="access-dialog"
      aria-label={web ? "Файл по ссылке" : "Файлы проекта"}
      onCancel={close}
    >
      <div className="row spread">
        <strong>{web ? "Файл по ссылке" : "Файлы проекта"}</strong>
        <button className="icon" title="Закрыть" onClick={close}>
          <X />
        </button>
      </div>
      {web ? (
        <>
          <p>
            Откройте публичный текст UTF-8 до 256 КиБ. Подходят прямые
            HTTPS-ссылки и файлы GitHub. Не вставляйте секреты или ключи
            доступа.
          </p>
          <form
            className="row"
            onSubmit={(e) => {
              e.preventDefault();
              void load();
            }}
          >
            <input
              autoFocus
              aria-label="Ссылка HTTPS"
              type="url"
              required
              placeholder="https://…"
              value={url}
              disabled={loading}
              onChange={(e) => {
                setUrl(e.target.value);
                setItems([]);
                setError("");
                setSelected([]);
              }}
            />
            {offline ? (
              <button
                type="button"
                key="offline"
                onClick={(event) => {
                  event.preventDefault();
                  enableNetwork();
                }}
              >
                Разрешить сеть
              </button>
            ) : (
              <button type="submit" disabled={loading || !url.trim()}>
                Загрузить
              </button>
            )}
          </form>
          {items.length > 0 && (
            <>
              <p className="ell" title={items[0].name}>
                {items[0].name}
              </p>
              <textarea
                readOnly
                aria-label="Текст по ссылке"
                value={items[0].content}
                onSelect={(e) => {
                  const { selectionStart: a, selectionEnd: b } =
                    e.currentTarget;
                  setRange(
                    b > a && b - a < items[0].content.length
                      ? [a, b]
                      : undefined,
                  );
                }}
              />
              <p>
                {range
                  ? "Выделено символов — " + (range[1] - range[0])
                  : "Весь файл · " +
                    items[0].content.length +
                    " симв. Выделите текст, чтобы добавить только фрагмент."}
              </p>
              {!range && items[0].content.length > config.context && (
                <p className="source-warning">
                  Файл может не поместиться в контекст модели. Выделите нужную
                  часть.
                </p>
              )}
            </>
          )}
        </>
      ) : (
        <>
          <p>
            Выберите, что приложить к этому сообщению. Подбор учитывает текст
            черновика. Для просмотра раскройте имя файла.
          </p>
          <div className="access-list">
            {items.map((f, i) => (
              <div key={i}>
                <input
                  type="checkbox"
                  aria-label={f.name}
                  checked={selected.includes(i)}
                  onChange={(e) =>
                    setSelected(
                      e.target.checked
                        ? [...selected, i]
                        : selected.filter((n) => n !== i),
                    )
                  }
                />
                <details>
                  <summary>
                    {f.name}
                    {f.partial && " · фрагмент"}
                  </summary>
                  <pre>{f.content}</pre>
                </details>
              </div>
            ))}
          </div>
          {limited && (
            <p>
              Показана часть проекта. Остальные файлы можно прикрепить вручную.
            </p>
          )}
        </>
      )}
      {loading && <p role="status">Чтение файла…</p>}
      {error && (
        <p role="alert" className="source-warning">
          {error}
        </p>
      )}
      <div className="row spread access-footer">
        <small>
          Вложения сохраняются в чате. Проверьте текст перед отправкой.
        </small>
        <button
          className="primary"
          disabled={!items.length || !selected.length || loading || busy}
          onClick={include}
        >
          {web && range ? "Добавить фрагмент" : "Добавить в чат"}
        </button>
      </div>
    </dialog>
  );
}
