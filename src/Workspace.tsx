import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  applyGroup,
  originals,
  type Review,
  type Change as GroupChange,
} from "./agent";
import type { Project } from "./Chat";
import { createPortal } from "react-dom";
import { listen } from "@tauri-apps/api/event";
import { diffLines } from "diff";
import hljs from "highlight.js/lib/common";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  ArrowLeft,
  ArrowUpRight,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  FileCode2,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  GitCompare,
  History,
  Paperclip,
  Play,
  RefreshCw,
  Search,
  Square,
  SquareTerminal,
  Trash2,
  Undo2,
  X,
} from "lucide-react";
import { rpc } from "./api";
import "./workspace.css";

type Proposal = { path: string; content: string; delete?: boolean };
type Props = {
  root: string;
  onPick: () => void;
  onAttach: (name: string, content: string) => void;
  onReviewed: (edit: Proposal) => void;
  proposals: Proposal[];
  project?: Project;
  busyAgent?: boolean;
  review: number;
  snippet?: string;
  onConsume: () => void;
  offline: boolean;
  onError: (s: string) => void;
};
type Entry = {
  path: string;
  dir: boolean;
  size: number;
  line?: number;
  snippet?: string;
};
type Entries = { items: Entry[]; truncated: boolean };
type Change = {
  path: string;
  original: string | null;
  updated: string | null;
  undo?: number;
  source?: Proposal;
};
type Action = {
  id: number;
  kind: string;
  at: number;
  path: string;
  status: string;
};
type Mode =
  "source" | "preview" | "edit" | "diff" | "confirmDelete" | "new" | "terminal";
const base = (path: string) => path.split(/[/\\]/).at(-1) || path;
const actionNames: Record<string, string> = {
  create: "Создание",
  delete: "Удаление",
  undo: "Отмена",
  edit: "Правка",
  run: "Команда",
};
const statusNames: Record<string, string> = {
  ok: "Выполнено",
  undone: "Отменено",
  running: "Запущено",
  failed: "Ошибка",
  pending: "В процессе",
  conflict: "Конфликт",
};
const commands = [
  "check-json",
  "node --test",
  "npm test",
  "npm run build",
  "npm run lint",
  "cargo clippy --offline",
  "cargo test --offline",
  "cargo build --offline",
  "python -I -m unittest discover",
];
const date = new Intl.DateTimeFormat("ru-RU", {
  day: "2-digit",
  month: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
});

function Modal({
  title,
  children,
  onClose,
}: {
  title: string;
  children: ReactNode;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const node = ref.current!;
    node.showModal();
    return () => node.close();
  }, []);
  return createPortal(
    <dialog
      className="ws-modal"
      ref={ref}
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <header className="ws-bar">
        <strong dir="ltr" title={title}>
          {title}
        </strong>
        <button title="Закрыть" aria-label="Закрыть" onClick={onClose}>
          <X />
        </button>
      </header>
      {children}
    </dialog>,
    document.body,
  );
}

// Keep source markup in an inert template. Copy only plain, non-interactive
// elements to the sandbox. Never give the project access to the parent IPC.
function staticHtml(text: string) {
  const allowed = new Set(
    "html body main section header footer article aside nav h1 h2 h3 h4 h5 h6 div span p b strong em i u sub sup s small pre code br hr blockquote ul ol li dl dt dd table thead tbody tfoot tr td th figure figcaption style button details summary".split(
      " ",
    ),
  );
  const template = document.createElement("template");
  template.innerHTML = text;
  for (const node of Array.from(template.content.querySelectorAll("*"))) {
    if (
      !allowed.has(node.localName) ||
      node.namespaceURI !== "http://www.w3.org/1999/xhtml"
    ) {
      node.remove();
      continue;
    }
    for (const attr of Array.from(node.attributes)) {
      if (
        !["class", "id", "style", "colspan", "rowspan", "open"].includes(
          attr.name,
        )
      )
        node.removeAttributeNode(attr);
    }
  }
  return (
    "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">" +
    template.innerHTML
  );
}

function Preview({ path, text }: { path: string; text: string }) {
  const html = useMemo(
    () => (/\.html?$/i.test(path) ? staticHtml(text) : null),
    [path, text],
  );
  if (html !== null)
    return (
      <iframe
        className="ws-html"
        title="Статический просмотр"
        sandbox=""
        referrerPolicy="no-referrer"
        srcDoc={html}
      />
    );
  return (
    <article className="ws-preview">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        skipHtml
        components={{
          a: ({ children }) => <span>{children}</span>,
          img: ({ alt }) => <span>{alt}</span>,
        }}
      >
        {text}
      </ReactMarkdown>
    </article>
  );
}

function Source({ path, text }: { path: string; text: string }) {
  const html = useMemo(() => {
    const lang = path.split(".").at(-1)?.toLowerCase() || "";
    const language =
      (
        {
          tsx: "typescript",
          jsx: "javascript",
          html: "xml",
          vue: "xml",
          rs: "rust",
        } as Record<string, string>
      )[lang] || lang;
    if (text.length > 100_000 || !hljs.getLanguage(language)) return;
    return hljs.highlight(text, { language, ignoreIllegals: true }).value;
  }, [path, text]);
  return (
    <pre className="ws-code">
      {html ? (
        <code className="hljs" dangerouslySetInnerHTML={{ __html: html }} />
      ) : (
        <code>{text}</code>
      )}
    </pre>
  );
}

function Comparison({ change }: { change: Change }) {
  const { original, updated } = change;
  const pieces = useMemo(() => {
    const a = original ?? "",
      b = updated ?? "";
    const parts = diffLines(a, b, { timeout: 160, maxEditLength: 3000 });
    if (parts && parts.length < 4000) return parts;
    return [
      { removed: true, added: false, value: a },
      { removed: false, added: true, value: b },
    ];
  }, [original, updated]);
  let plus = 0,
    minus = 0;
  for (const p of pieces) {
    if (!p.removed && !p.added) continue;
    const count = p.value.split("\n").length - Number(p.value.endsWith("\n"));
    if (p.removed) minus += count;
    if (p.added) plus += count;
  }
  return (
    <>
      <div className="ws-delta">
        {change.undo
          ? "Отмена операции"
          : original === null
            ? "Создание файла"
            : updated === null
              ? "Удаление файла"
              : "Сравнение версий"}
        <span className="ws-added">+{plus}</span>
        <span className="ws-removed">−{minus}</span>
        {original === null && updated === "" && <span>Пустой файл</span>}
      </div>
      <pre className="ws-code ws-diff">
        {pieces.map((p, i) => {
          const sign = p.added ? "+ " : p.removed ? "− " : "  ";
          return (
            <code
              key={i}
              className={p.added ? "ws-added" : p.removed ? "ws-removed" : ""}
            >
              {sign + p.value.replace(/\n(?=.)/g, "\n" + sign)}
              {!p.value.endsWith("\n") &&
                p.value.length > 0 &&
                "  ⏎ Нет переноса в конце файла\n"}
            </code>
          );
        })}
      </pre>
    </>
  );
}

export function ReviewDialog({
  review,
  undo = false,
}: {
  review: Review;
  undo?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [selected, setSelected] = useState(review.changes);
  useEffect(() => {
    const d = ref.current!;
    d.showModal();
    return () => d.close();
  }, []);
  return createPortal(
    <dialog
      className="groupReview"
      ref={ref}
      onCancel={(e) => {
        e.preventDefault();
        review.resolve(null);
      }}
    >
      <header className="row spread">
        <h2>{review.title}</h2>
        <button
          className="icon"
          title="Закрыть сравнение"
          onClick={() => review.resolve(null)}
        >
          <X />
        </button>
      </header>
      <section>
        {review.changes.map((c, index) => (
          <details key={c.path} open={index === 0}>
            <summary>
              <label onClick={(e) => e.stopPropagation()}>
                {!undo && (
                  <input
                    type="checkbox"
                    checked={selected.includes(c)}
                    onChange={(e) =>
                      setSelected(
                        e.target.checked
                          ? [...selected, c]
                          : selected.filter((s) => s !== c),
                      )
                    }
                  />
                )}{" "}
                {c.path}
              </label>
            </summary>
            <Comparison change={c} />
          </details>
        ))}
      </section>
      <footer className="row spread">
        <button onClick={() => review.resolve(null)}>
          {undo ? "Отмена" : "Отклонить все"}
        </button>
        <small>
          {undo
            ? "Будут проверены внешние изменения"
            : "Невыбранные правки будут отклонены"}
        </small>
        <button
          className="primary"
          disabled={!selected.length}
          onClick={() => review.resolve(selected)}
        >
          {undo
            ? "Подтвердить откат"
            : "Применить выбранные · " + selected.length}
        </button>
      </footer>
    </dialog>,
    document.body,
  );
}

type Point = {
  id: number;
  at: number;
  status: string;
  paths: string[];
  canUndo: boolean;
};
function PointList({
  root,
  refresh,
  onError,
  busy,
}: {
  root: string;
  refresh: () => void;
  onError: (s: string) => void;
  busy?: boolean;
}) {
  const [points, setPoints] = useState<Point[]>([]);
  const [git, setGit] = useState<{
    repository: boolean;
    status: string;
    diff: string;
    truncated: boolean;
  }>();
  const [review, setReview] = useState<Review>();
  useEffect(() => {
    rpc<Point[]>("ws.checkpoints", { root })
      .then((v) => setPoints(v || []))
      .catch((e) => onError(String(e)));
  }, [root]);
  async function undo(point: Point) {
    try {
      const { changes } = await rpc<{ changes: GroupChange[] }>(
        "ws.inspectGroup",
        { root, id: point.id },
      );
      const chosen = await new Promise<GroupChange[] | null>((resolve) =>
        setReview({ title: "Откат точки №" + point.id, changes, resolve }),
      );
      setReview(undefined);
      if (!chosen) return;
      const removing = changes.filter((c) => c.updated === null);
      if (
        removing.length &&
        !confirm(
          "При откате будут удалены созданные файлы\n" +
            removing.map((c) => c.path).join("\n"),
        )
      )
        return;
      await rpc("ws.undoGroup", {
        root,
        id: point.id,
        confirmed: true,
        deleteConfirmed: !!removing.length,
      });
      refresh();
    } catch (e) {
      onError(String(e));
    }
  }
  return (
    <div className="pointList">
      <button
        onClick={() =>
          rpc<any>("ws.git", { root })
            .then(setGit)
            .catch((e) => onError(String(e)))
        }
      >
        Git · состояние и diff
      </button>
      {git && (
        <details open>
          <summary>
            {git.repository ? "Рабочая копия" : "В этой папке нет репозитория"}
          </summary>
          {git.repository && (
            <pre>
              {git.status || "Нет изменений"}
              {"\n"}
              {git.diff}
              {git.truncated && "\nПоказана часть изменений"}
            </pre>
          )}
        </details>
      )}
      {points.map((p) => (
        <article key={p.id}>
          <div className="row spread">
            <b>Точка №{p.id}</b>
            <small>{date.format(p.at * 1000)}</small>
          </div>
          <p>{p.paths.join(", ")}</p>
          {p.canUndo ? (
            <button disabled={busy} onClick={() => undo(p)}>
              Сравнить и откатить
            </button>
          ) : (
            <small>
              {p.status === "undone" ? "Отменена" : "Откат недоступен"}
            </small>
          )}
        </article>
      ))}
      {review && <ReviewDialog review={review} undo />}
    </div>
  );
}
function Tree({
  root,
  path,
  query,
  level,
  onOpen,
}: {
  root: string;
  path: string;
  query: string;
  level: number;
  onOpen: (item: Entry) => void;
}) {
  const [rows, setRows] = useState<Entries>();
  const [error, setError] = useState("");
  const [expanded, setExpanded] = useState<string[]>([]);
  useEffect(() => {
    let active = true;
    setError("");
    setRows(undefined);
    const timer = setTimeout(
      () => {
        rpc<Entries>(query ? "ws.search" : "ws.tree", { root, path, query })
          .then((value) => {
            if (active) setRows(value);
          })
          .catch((e) => {
            if (active) setError(String(e));
          });
      },
      query ? 320 : 0,
    );
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [root, path, query]);
  if (error) return <p className="ws-note ws-error">{error}</p>;
  if (!rows) return <p className="ws-note">Чтение…</p>;
  if (!rows.items.length)
    return (
      <p className="ws-note">
        {query ? "Совпадений нет" : "Нет доступных файлов"}
      </p>
    );
  return (
    <div className="ws-tree">
      {rows.items.map((item) => {
        const open = expanded.includes(item.path);
        const Icon = item.dir
          ? open
            ? FolderOpen
            : Folder
          : /\.(?:md|txt)$/i.test(item.path)
            ? FileText
            : FileCode2;
        return (
          <div key={item.path}>
            <button
              className="ws-entry"
              title={item.path}
              style={{ paddingLeft: 12 + Math.min(level, 10) * 13 }}
              aria-expanded={item.dir ? open : undefined}
              onClick={() =>
                item.dir
                  ? setExpanded((prev) =>
                      open
                        ? prev.filter((p) => p !== item.path)
                        : [...prev, item.path],
                    )
                  : onOpen(item)
              }
            >
              {item.dir ? open ? <ChevronDown /> : <ChevronRight /> : <i />}
              <Icon />
              <span dir="ltr">
                {query ? item.path : base(item.path)}
                {item.snippet && (
                  <small>
                    {item.line} · {item.snippet}
                  </small>
                )}
              </span>
            </button>
            {open && !query && (
              <Tree
                root={root}
                path={item.path}
                query=""
                level={level + 1}
                onOpen={onOpen}
              />
            )}
          </div>
        );
      })}
      {rows.truncated && (
        <p className="ws-note">Показана часть результатов. Уточните запрос.</p>
      )}
    </div>
  );
}

function Panel({
  root,
  onPick,
  onAttach,
  onReviewed,
  proposals: pending,
  project,
  busyAgent,
  review,
  snippet,
  onConsume,
  offline,
  onError,
}: Props) {
  const [tab, setTab] = useState<"files" | "changes" | "actions">("files");
  useEffect(() => {
    if (pending.length) setTab("changes");
  }, [review, pending.length]);
  const [version, setVersion] = useState(0);
  const previouslyBusy = useRef(false);
  useEffect(() => {
    if (previouslyBusy.current && !busyAgent) setVersion((n) => n + 1);
    previouslyBusy.current = !!busyAgent;
  }, [busyAgent]);
  const [group, setGroup] = useState<Review>();
  async function reviewAll() {
    if (!project || !pending.length || busy) return;
    setBusy(true);
    try {
      const changes = await originals(project, pending);
      if (!changes.length)
        throw Error("Все файлы уже совпадают с предложениями.");
      const accepted = await new Promise<GroupChange[] | null>((resolve) =>
        setGroup({ changes, title: "Изменения проекта", resolve }),
      );
      setGroup(undefined);
      if (accepted) {
        await applyGroup(project, accepted);
        refresh();
        setTab("actions");
      }
      for (const proposal of pending) onReviewed(proposal);
    } catch (e) {
      showError(e);
    } finally {
      setBusy(false);
    }
  }
  const [query, setQuery] = useState("");
  const [actions, setActions] = useState<Action[]>([]);
  const [mode, setMode] = useState<Mode>();
  const [change, setChange] = useState<Change>();
  const [path, setPath] = useState("");
  const [code, setCode] = useState<string>();
  useEffect(() => {
    if (snippet === undefined) return;
    setCode(snippet);
    setPath("");
    setError("");
    setMode("new");
    onConsume();
  }, [snippet]);
  const [command, setCommand] = useState(commands[0]);
  const [logs, setLogs] = useState("");
  const [running, setRunning] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const logRef = useRef<HTMLPreElement>(null);
  const task = useRef("");
  const active = useRef(true);
  const request = useRef(0);

  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
      if (task.current)
        void rpc("ws.stop", { root, id: task.current }).catch(() => {});
    };
  }, [root]);
  useEffect(() => {
    if (!root || tab !== "actions") return;
    let valid = true;
    rpc<Action[]>("ws.history", { root })
      .then((r) => {
        if (valid) setActions(r);
      })
      .catch((e) => {
        if (valid) setError(String(e));
      });
    return () => {
      valid = false;
    };
  }, [root, tab, version]);
  useEffect(() => {
    const el = logRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [logs, mode]);
  useEffect(() => {
    if (offline) setCommand(commands[0]);
  }, [offline]);
  const close = () => {
    if (!busy) {
      setMode(undefined);
      setError("");
      setChange(undefined);
    }
  };
  const refresh = () => {
    setVersion((n) => n + 1);
    setMessage("");
    setError("");
  };
  const showError = (e: unknown) => {
    if (active.current) setError(String(e));
  };
  async function open(
    path: string,
    proposal?: Proposal,
    newFile = false,
    pickedCode?: string,
  ) {
    const id = ++request.current;
    setError("");
    setMessage("");
    try {
      const info = await rpc<{ path: string; original: string | null }>(
        "ws.read",
        { root, path },
      );
      if (id !== request.current || !active.current) return;
      if (
        info.original === null &&
        !proposal &&
        !newFile &&
        pickedCode === undefined
      )
        throw Error("Файл больше не существует.");
      if (newFile && info.original !== null)
        throw Error("Такой файл уже существует.");
      if (proposal?.delete && info.original === null)
        throw Error("Этот файл уже удалён.");
      const updated = proposal?.delete
        ? null
        : (pickedCode ?? proposal?.content ?? info.original ?? "");
      setChange({ ...info, updated, source: proposal });
      setMode(
        proposal || pickedCode !== undefined
          ? "diff"
          : newFile
            ? "edit"
            : "source",
      );
    } catch (e) {
      showError(e);
    }
  }
  async function inspect(id: number) {
    setError("");
    setMessage("");
    try {
      const summary = await rpc<Change>("ws.inspect", { root, id });
      setChange(summary);
      setMode("diff");
    } catch (e) {
      showError(e);
    }
  }
  async function apply() {
    if (!change || busy) return;
    if (change.updated === null && mode !== "confirmDelete") {
      setMode("confirmDelete");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const { path, original, updated, undo, source } = change;
      const data = undo ? { id: undo } : { path, original, updated };
      if (source && project)
        await rpc("ws.applyGroup", {
          root,
          changes: [{ path, original, updated }],
          ignore: project.excludes,
          confirmed: true,
          deleteConfirmed: mode === "confirmDelete",
        });
      else
        await rpc(undo ? "ws.undo" : "ws.apply", {
          ...data,
          root,
          confirmed: true,
          deleteConfirmed: mode === "confirmDelete",
        });
      if (source) onReviewed(source);
      setMode(undefined);
      setChange(undefined);
      refresh();
      setMessage(undo ? "Операция отменена" : "Изменения применены");
      setTab("actions");
    } catch (e) {
      showError(e);
    } finally {
      setBusy(false);
    }
  }
  async function run() {
    const id = crypto.randomUUID();
    if (task.current) return;
    task.current = id;
    setRunning(true);
    setError("");
    setLogs("> " + command + "\n\n");
    let off: (() => void) | undefined;
    try {
      off = await listen<{ id: string; text: string }>(
        "ws-log",
        ({ payload }) => {
          if (payload.id === id) setLogs((prev) => prev + payload.text);
        },
      );
      if (!active.current) return;
      const result = await rpc<{ ok: boolean; code: number | null }>("ws.run", {
        root,
        id,
        command,
        confirmed: true,
      });
      setLogs(
        (prev) =>
          prev +
          "\n" +
          (result.ok ? "Выполнено" : "Ошибка") +
          " · Код завершения " +
          (result.code ?? "недоступен"),
      );
    } catch (e) {
      setLogs((prev) => prev + "\n" + String(e));
    } finally {
      off?.();
      task.current = "";
      setRunning(false);
      setVersion((n) => n + 1);
    }
  }
  function attach() {
    if (change?.original == null) return;
    onAttach(change.path, change.original);
    close();
  }
  const title =
    mode === "terminal"
      ? "Терминал проекта"
      : mode === "new"
        ? code !== undefined
          ? "Код из ответа"
          : "Новый файл"
        : (change?.path ?? "Файл");
  return (
    <section className="ws-panel">
      {!root ? (
        <div className="ws-empty">
          <FolderPlus strokeWidth={1.4} />
          <strong>Проект не выбран</strong>
          <p>
            Откройте папку, чтобы добавить исходники в чат и проверить правки.
          </p>
          <button className="ws-primary" onClick={onPick}>
            Выбрать папку
          </button>
        </div>
      ) : (
        <>
          <header className="ws-bar">
            <button
              className="ws-folder"
              onClick={onPick}
              title={"Выбрать папку · " + root}
            >
              <FolderOpen />
              <span>{base(root)}</span>
            </button>
            <button title="Обновить" aria-label="Обновить" onClick={refresh}>
              <RefreshCw />
            </button>
            <button
              title="Новый файл"
              aria-label="Новый файл"
              onClick={() => {
                setCode(undefined);
                setPath("");
                setError("");
                setMode("new");
              }}
            >
              <FilePlus2 />
            </button>
          </header>
          <nav className="ws-tabs">
            <button
              aria-pressed={tab === "files"}
              onClick={() => setTab("files")}
            >
              Файлы
            </button>
            <button
              aria-pressed={tab === "changes"}
              onClick={() => setTab("changes")}
            >
              Правки {!!pending.length && <b>{pending.length}</b>}
            </button>
            <button
              aria-pressed={tab === "actions"}
              onClick={() => setTab("actions")}
            >
              Журнал
            </button>
          </nav>
          {message && (
            <p className="ws-note ws-success">
              <Check />
              {message}
            </p>
          )}
          {error && !mode && <p className="ws-note ws-error">{error}</p>}
          {tab === "files" && (
            <label className="ws-search">
              <Search />
              <input
                placeholder="Поиск по файлам и коду"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
              {query && (
                <button aria-label="Очистить" onClick={() => setQuery("")}>
                  <X />
                </button>
              )}
            </label>
          )}
          {group && <ReviewDialog review={group} />}
          <div className="ws-scroll">
            {tab === "actions" && (
              <PointList
                key={version}
                root={root}
                refresh={refresh}
                busy={busyAgent}
                onError={onError}
              />
            )}
            {tab === "changes" && pending.length > 1 && (
              <button disabled={busy || busyAgent} onClick={reviewAll}>
                Сравнить все · {pending.length}
              </button>
            )}
            {tab === "files" && (
              <Tree
                key={version}
                root={root}
                path=""
                query={query.trim()}
                level={0}
                onOpen={(item) => void open(item.path)}
              />
            )}
            {tab === "changes" &&
              (!pending.length ? (
                <div className="ws-empty">
                  <GitCompare />
                  <strong>Нет предложенных правок</strong>
                  <p>
                    Здесь появятся предложения модели из чата или режима
                    «Агент». Вы решаете, что применить.
                  </p>
                </div>
              ) : (
                pending.map((p, i) => (
                  <div className="ws-proposal-row" key={i}>
                    <button
                      className="ws-proposal"
                      onClick={() => void open(p.path, p)}
                    >
                      {p.delete ? <Trash2 /> : <GitCompare />}
                      <span>
                        {p.path}
                        <small>
                          {p.delete ? "Предложено удаление" : "Сравнить версии"}
                        </small>
                      </span>
                      <ChevronRight />
                    </button>
                    <button
                      title="Отклонить предложение"
                      aria-label={"Отклонить предложение " + p.path}
                      onClick={() => {
                        request.current++;
                        setError("");
                        onReviewed(p);
                      }}
                    >
                      <X />
                    </button>
                  </div>
                ))
              ))}
            {tab === "actions" &&
              (!actions.length ? (
                <div className="ws-empty">
                  <History />
                  <strong>Журнал пуст</strong>
                  <p>Здесь сохраняются изменения файлов и запуски команд.</p>
                </div>
              ) : (
                actions.map((a) => (
                  <div className="ws-record" key={a.id}>
                    <span>
                      <small>
                        {date.format(a.at * 1000)} · {actionNames[a.kind]} ·{" "}
                        {statusNames[a.status]}
                      </small>
                      {a.path}
                    </span>
                    {a.status === "ok" &&
                      ["create", "delete", "edit"].includes(a.kind) && (
                        <button
                          title="Сравнить и отменить"
                          aria-label="Сравнить и отменить"
                          onClick={() => void inspect(a.id)}
                        >
                          <Undo2 />
                        </button>
                      )}
                  </div>
                ))
              ))}
          </div>
          <button
            className="ws-terminal"
            onClick={() => {
              setMode("terminal");
              setError("");
            }}
          >
            <SquareTerminal />
            {running ? "Команда выполняется" : "Терминал проекта"}
            <ArrowUpRight />
          </button>
        </>
      )}
      {mode && (
        <Modal title={title} onClose={close}>
          {error && <p className="ws-note ws-error">{error}</p>}
          {mode === "new" && (
            <form
              className="ws-form"
              onSubmit={(e) => {
                e.preventDefault();
                void open(path, undefined, code === undefined, code);
              }}
            >
              <label>
                Путь от корня проекта
                <input
                  autoFocus
                  value={path}
                  placeholder="src/index.ts"
                  onChange={(e) => setPath(e.target.value)}
                />
              </label>
              {code !== undefined && (
                <p className="ws-note">
                  Блок кода заменит весь текст выбранного файла. Перед
                  сохранением сравните версии.
                </p>
              )}
              <button className="ws-primary" disabled={!path.trim()}>
                {code !== undefined ? "Сравнить" : "Продолжить"}
              </button>
            </form>
          )}
          {mode === "terminal" && (
            <>
              <div className="ws-terminal-controls">
                <span>{root}</span>
                <select
                  aria-label="Разрешённая команда"
                  disabled={running}
                  value={command}
                  onChange={(e) => setCommand(e.target.value)}
                >
                  {commands.map((c) => (
                    <option
                      key={c}
                      value={c}
                      disabled={offline && c !== commands[0]}
                    >
                      {c === commands[0] ? "Проверить JSON в корне" : c}
                    </option>
                  ))}
                </select>
                <p>
                  {command === commands[0]
                    ? offline
                      ? "Команды проекта отключены в автономном режиме. Встроенная проверка работает локально."
                      : "Встроенная проверка синтаксиса без запуска кода проекта."
                    : "Запускайте только доверенный проект. Его скрипты работают с вашими правами, могут менять файлы вне папки и использовать сеть. Их действия не отменяются через журнал."}
                </p>
                {running ? (
                  <button
                    onClick={() =>
                      rpc("ws.stop", { root, id: task.current }).catch((e) =>
                        onError(String(e)),
                      )
                    }
                  >
                    <Square />
                    Остановить
                  </button>
                ) : (
                  <button className="ws-primary" onClick={run}>
                    <Play />
                    {command === commands[0] ? "Проверить" : "Разрешить запуск"}
                  </button>
                )}
              </div>
              <pre className="ws-code" ref={logRef}>
                {logs || "Здесь появится вывод команды."}
              </pre>
            </>
          )}
          {change && (mode === "source" || mode === "preview") && (
            <>
              <div className="ws-controls">
                {/\.(html?|md|markdown)$/i.test(change.path) && (
                  <button
                    onClick={() =>
                      setMode(mode === "source" ? "preview" : "source")
                    }
                  >
                    {mode === "source"
                      ? "Статический просмотр"
                      : "Исходный код"}
                  </button>
                )}
                <button onClick={() => setMode("edit")}>Изменить</button>
                <button
                  title="Удалить файл"
                  aria-label="Удалить файл"
                  onClick={() => {
                    setChange({ ...change, updated: null });
                    setMode("diff");
                  }}
                >
                  <Trash2 />
                </button>
                <button className="ws-primary" onClick={attach}>
                  <Paperclip />
                  Добавить в чат
                </button>
              </div>
              {mode === "source" ? (
                <Source path={change.path} text={change.original ?? ""} />
              ) : (
                <Preview path={change.path} text={change.original ?? ""} />
              )}
            </>
          )}
          {change && mode === "edit" && (
            <>
              <textarea
                className="ws-code"
                spellCheck={false}
                aria-label="Содержимое файла"
                value={change.updated ?? ""}
                onChange={(e) =>
                  setChange({
                    ...change,
                    updated: change.original?.includes("\r\n")
                      ? e.target.value.replace(/\r?\n/g, "\r\n")
                      : e.target.value,
                  })
                }
              />
              <div className="ws-controls">
                <button onClick={close}>Отмена</button>
                <button
                  className="ws-primary"
                  disabled={change.original === change.updated}
                  onClick={() => setMode("diff")}
                >
                  <GitCompare />
                  Сравнить
                </button>
              </div>
            </>
          )}
          {change && mode === "diff" && (
            <>
              {change.original === null && change.path.includes("/") && (
                <p className="ws-note">
                  Недостающие папки будут созданы после подтверждения. При
                  отмене файла они останутся на диске.
                </p>
              )}
              <Comparison change={change} />
              <div className="ws-controls">
                {change.updated !== null && !change.undo && (
                  <button
                    onClick={() => {
                      setMode("edit");
                      setError("");
                    }}
                  >
                    Изменить
                  </button>
                )}
                <button
                  disabled={busy}
                  onClick={() => {
                    if (change.source) onReviewed(change.source);
                    close();
                  }}
                >
                  {change.source ? "Отклонить" : "Закрыть"}
                </button>
                <button
                  className="ws-primary"
                  disabled={busy || change.original === change.updated}
                  onClick={apply}
                >
                  {change.original === change.updated
                    ? "Версии совпадают"
                    : change.updated === null
                      ? "Удалить…"
                      : change.undo
                        ? "Подтвердить отмену"
                        : "Применить"}
                </button>
              </div>
            </>
          )}
          {change && mode === "confirmDelete" && (
            <div className="ws-form">
              <CircleAlert />
              <strong>Удалить файл «{change.path}» с диска?</strong>
              <div className="ws-controls">
                <button disabled={busy} onClick={() => setMode("diff")}>
                  <ArrowLeft />К сравнению
                </button>
                <button className="ws-danger" disabled={busy} onClick={apply}>
                  <Trash2 />
                  Подтвердить удаление
                </button>
              </div>
            </div>
          )}
        </Modal>
      )}
    </section>
  );
}

export default function Workspace(props: Props) {
  return <Panel {...props} key={props.root} />;
}
