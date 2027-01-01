import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity,
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronRight,
  Cloud,
  Download,
  Ellipsis,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  Gift,
  HardDrive,
  MessageSquare,
  Minus,
  PanelLeft,
  PanelRight,
  Pencil,
  Plug,
  Plus,
  Search,
  Settings2,
  Square,
  Trash2,
  WifiOff,
  X,
  ArrowRight,
  MonitorCog,
  SlidersHorizontal,
  Bot,
  ArrowUpRight,
  AlertCircle,
} from "lucide-react";
import {
  cloud,
  gib,
  num,
  providers,
  rpc,
  when,
  type Hardware,
  type Provider,
  type Stats,
} from "./api";
import { useStudio, type Page } from "./useStudio";
import Chat, { type Conversation, type Project } from "./Chat";
import Library from "./Library";
import Monitor from "./Monitor";
import Connections from "./Connections";
import FreeModels from "./FreeModels";
import Workspace from "./Workspace";
type Studio = ReturnType<typeof useStudio>;
const appWindow = getCurrentWindow();
function Spark({ values }: { values: (number | undefined)[] }) {
  const pts = values.slice(-55);
  return (
    <svg viewBox="0 0 100 19" preserveAspectRatio="none" aria-hidden="true">
      <path
        fill="none"
        stroke="currentColor"
        strokeWidth="1.25"
        d={pts
          .map((v, i) =>
            v == null
              ? ""
              : (i === 0 || pts[i - 1] == null ? "M" : "L") +
                (100 - (pts.length - 1 - i) * 1.84) +
                " " +
                (18 - Math.max(0, Math.min(100, v)) * 0.17),
          )
          .join(" ")}
      />
    </svg>
  );
}
function Mini({ samples, open }: { samples: Hardware[]; open: () => void }) {
  const last = samples.at(-1);
  return (
    <button className="mini" onClick={open} title="Расширенный мониторинг">
      <div className="row spread">
        <b>Система</b>
        <ArrowUpRight />
      </div>
      {(["cpu", "gpu", "ram", "vram"] as const).map((k) => {
        const v = last?.[k];
        const percent = k === "cpu" || k === "gpu";
        return (
          <span className="sensor" key={k}>
            <span>{k.toUpperCase()}</span>
            {v != null && (
              <Spark
                values={samples.map((m) =>
                  percent
                    ? m[k]
                    : m[k] != null && m[k === "ram" ? "ramTotal" : "vramTotal"]
                      ? (m[k]! * 100) /
                        m[k === "ram" ? "ramTotal" : "vramTotal"]!
                      : undefined,
                )}
              />
            )}
            <span
              className={
                "mono ell" + (percent && v != null && v >= 95 ? " hot" : "")
              }
            >
              {percent ? num(v, 0, " %") : gib(v)}
            </span>
          </span>
        );
      })}
    </button>
  );
}
function Sidebar({
  a,
  edit,
  projectEdit,
  filter,
  setFilter,
  q,
  setQ,
  pickProject,
  newChat,
  search,
}: {
  a: Studio;
  edit: (c: Conversation) => void;
  projectEdit: (p: Project) => void;
  filter?: string;
  setFilter: (id?: string) => void;
  q: string;
  setQ: (query: string) => void;
  pickProject: () => void;
  newChat: () => void;
  search: React.RefObject<HTMLInputElement | null>;
}) {
  const [menu, setMenu] = useState("");
  const query = q.trim().toLowerCase();
  const items = Object.values(a.chats)
    .filter(
      (c) =>
        (!filter || c.project === filter) &&
        (!query ||
          c.title.toLowerCase().includes(query) ||
          c.messages.some((m) => m.content.toLowerCase().includes(query))),
    )
    .sort((x, y) => y.at - x.at);
  const go = (page: Page) => {
    a.setPage(page);
    setMenu("");
  };
  const exportMd = (c: Conversation) =>
    rpc("export", {
      format: "md",
      content:
        "# " +
        c.title +
        "\n\n" +
        c.messages
          .map(
            (m) =>
              "## " +
              (m.role === "user" ? "Вы" : m.model) +
              " · " +
              when(m.at) +
              "\n\n" +
              m.content +
              (m.files?.length
                ? "\n\nВложения: " + m.files.map((f) => f.name).join(", ")
                : ""),
          )
          .join("\n\n"),
    }).catch(a.warn);
  return (
    <aside className="sidebar">
      <button className="primary create" disabled={a.busy} onClick={newChat}>
        <Plus />
        Новый чат<kbd>Ctrl N</kbd>
      </button>
      <label className="search">
        <Search size={16} />
        <input
          ref={search}
          value={q}
          placeholder="Поиск по чатам"
          onChange={(ev) => setQ(ev.target.value)}
        />
        {q ? (
          <button className="icon" onClick={() => setQ("")}>
            <X />
          </button>
        ) : (
          <kbd>Ctrl K</kbd>
        )}
      </label>
      <div className="nav">
        {(
          [
            ["library", "Локальные модели", HardDrive],
            ["connections", "Подключения", Plug],
            ["monitor", "Мониторинг", Activity],
            ["free", "Бесплатные модели", Gift],
          ] as const
        ).map(([id, label, Icon]) => (
          <button
            key={id}
            onClick={() => go(id)}
            className={a.page === id ? "chosen" : ""}
          >
            <Icon />
            {label}
            {id === "library" && a.download && <Download />}
          </button>
        ))}
      </div>
      <div className="sectionTitle">
        <span>Проекты</span>
        <button
          className="icon"
          title="Открыть папку проекта"
          onClick={pickProject}
        >
          <FolderPlus />
        </button>
      </div>
      <div className="projectList">
        {Object.values(a.projects).map((p) => (
          <div
            key={p.id}
            onKeyDown={(event) => {
              if (event.key === "Escape" && menu === p.id) {
                setMenu("");
                event.stopPropagation();
              }
            }}
            onBlur={(event) => {
              if (
                menu === p.id &&
                !event.currentTarget.contains(event.relatedTarget)
              )
                setMenu("");
            }}
          >
            <div className={"navline" + (filter === p.id ? " chosen" : "")}>
              <button
                className="ell"
                onClick={() => {
                  const on = filter !== p.id;
                  setQ("");
                  setFilter(on ? p.id : undefined);
                  if (on) {
                    const c = Object.values(a.chats)
                      .filter((c) => c.project === p.id)
                      .sort((x, y) => y.at - x.at)[0];
                    if (c) a.focusChat(c.id);
                    else a.newChat(p.id);
                    a.patch({ panel: true });
                  }
                }}
                title={p.root}
              >
                <Folder />
                <span className="ell">{p.name}</span>
              </button>
              <button
                className="icon"
                title="Действия с проектом"
                aria-label={`Действия с проектом ${p.name}`}
                aria-expanded={menu === p.id}
                onClick={() => setMenu(menu === p.id ? "" : p.id)}
              >
                <Ellipsis />
              </button>
            </div>
            {menu === p.id && (
              <div className="menu projectMenu">
                <button
                  onClick={() => {
                    setMenu("");
                    projectEdit(p);
                  }}
                >
                  <SlidersHorizontal />
                  Инструкции проекта
                </button>
                <button
                  disabled={a.busy}
                  onClick={() => {
                    setMenu("");
                    void a.removeProject(p);
                  }}
                >
                  <Trash2 />
                  Удалить из Black Core
                </button>
              </div>
            )}
          </div>
        ))}
        {!Object.keys(a.projects).length && (
          <button className="quiet" onClick={pickProject}>
            <FolderOpen />
            Открыть папку
          </button>
        )}
      </div>
      <div className="sectionTitle">
        <span>История</span>
        {filter ? (
          <button className="small" onClick={() => setFilter(undefined)}>
            Все чаты
          </button>
        ) : (
          <span className="mono">{items.length}</span>
        )}
      </div>
      <div className="history">
        {items.map((c) => (
          <div key={c.id}>
            <div
              className={
                "navline" +
                (a.current?.id === c.id && a.page === "chat" ? " chosen" : "")
              }
            >
              <button
                className="ell"
                onClick={() => {
                  a.focusChat(c.id);
                  setMenu("");
                }}
                title={c.title}
              >
                {c.project ? <Folder /> : <MessageSquare />}
                <span className="ell">{c.title}</span>
              </button>
              <button
                className="icon"
                title="Действия с чатом"
                onClick={() => setMenu(menu === c.id ? "" : c.id)}
              >
                <Ellipsis />
              </button>
            </div>
            {menu === c.id && (
              <div className="menu row">
                <button
                  title="Переименовать"
                  onClick={() => {
                    edit(c);
                    setMenu("");
                  }}
                >
                  <Pencil />
                </button>
                <button title="Экспорт Markdown" onClick={() => exportMd(c)}>
                  <Download />
                </button>
                <button
                  disabled={a.busy}
                  title="Удалить чат"
                  onClick={() => {
                    a.removeChat(c.id);
                    setMenu("");
                  }}
                >
                  <Trash2 />
                </button>
              </div>
            )}
          </div>
        ))}
        {!items.length && <small>Нет совпадений</small>}
      </div>
      <Mini samples={a.samples} open={() => go("monitor")} />
      <button
        className={"prefsLink " + (a.page === "settings" ? "chosen" : "")}
        onClick={() => go("settings")}
      >
        <Settings2 />
        Настройки
        <span className="fill" />
        <span className="mono">1.0.7</span>
      </button>
    </aside>
  );
}
function Facts({ a, stats: t }: { a: Studio; stats?: Stats }) {
  const latest = a.samples.at(-1);
  const last = a.current?.messages.findLast((m) => m.role === "assistant");
  const run = a.runs.find((r) => r.id === last?.id);
  const rows = [
    ["Модель", last?.model || "Недоступно"],
    ["Провайдер", run ? providers[run.provider] : "Недоступно"],
    ["Токенов на входе", num(t?.inputTokens, 0)],
    ["На выходе", num(t?.outputTokens, 0)],
    ["Контекст", num(t?.context, 0)],
    ["До первого токена", num(t?.ttftMs, 0, " мс")],
    [
      "Генерация",
      num(t?.durationMs == null ? null : t.durationMs / 1000, 2, " с"),
    ],
    ["Скорость", (t?.tpsEstimated ? "≈ " : "") + num(t?.tps, 1, " ток/с")],
    ["Обработка", num(t?.promptTps, 1, " ток/с")],
    ["Стоимость", (t?.costEstimated ? "≈ " : "") + num(t?.cost, 6, " $")],
    ["ОЗУ системы", gib(latest?.ram)],
    ["Видеопамять", gib(latest?.vram)],
  ];
  return (
    <div className="facts">
      {rows.map(([k, v]) => (
        <div key={k} className="row spread">
          <span>{k}</span>
          <span className="mono ell" title={v}>
            {v}
          </span>
        </div>
      ))}
      <p>Знак ≈ обозначает расчётную оценку.</p>
      <button onClick={() => a.setPage("monitor")}>
        <Activity />
        Все измерения
      </button>
    </div>
  );
}
function Preferences({ a }: { a: Studio }) {
  return (
    <div className="page prefs">
      <h1>Настройки</h1>
      <h3>Сеть и данные</h3>
      <label>
        <span>
          Автономный режим
          <small>
            Только встроенная модель и локальные адреса. Скачивания, удалённые
            API и терминальные команды с доступом к сети блокируются.
          </small>
        </span>
        <input
          type="checkbox"
          checked={a.offline}
          onChange={() => a.network(!a.offline)}
        />
      </label>
      <label>
        <span>
          Восстанавливать модель
          <small>
            Загружать последнюю выбранную модель GGUF при открытии Black Core.
          </small>
        </span>
        <input
          type="checkbox"
          checked={a.s.autoLoad}
          onChange={() => a.patch({ autoLoad: !a.s.autoLoad })}
        />
      </label>
      <h3>Интерфейс</h3>
      <label>
        <span>Размер текста диалога</span>
        <select
          value={a.s.size}
          onChange={(e) => a.patch({ size: Number(e.target.value) })}
        >
          {[13, 14, 15, 16, 17, 18, 20].map((v) => (
            <option key={v} value={v}>
              {v} пикс.
            </option>
          ))}
        </select>
      </label>
      <label>
        <span>Компактный диалог</span>
        <input
          type="checkbox"
          checked={a.s.themeCompact}
          onChange={() => a.patch({ themeCompact: !a.s.themeCompact })}
        />
      </label>
      <h3>Модели и генерация</h3>
      <button onClick={() => a.setPage("connections")}>
        <Plug />
        Провайдеры, ключи и параметры
        <ChevronRight />
      </button>
      <button onClick={() => a.setPage("library")}>
        <HardDrive />
        Память, контекст и ускорение
        <ChevronRight />
      </button>
      <h3>О приложении</h3>
      <p>Black Core 1.0.7 · Windows x64 · llama.cpp</p>
      <p>
        История, вложения и настройки хранятся на компьютере в SQLite. Ключи API
        сохраняются отдельно в диспетчере учётных данных Windows. Измерения
        хранятся сутки.
      </p>
      <p className="mono">%LOCALAPPDATA%\dev.qcazy.blackcore</p>
      <p>
        WebView2 включает Microsoft Defender SmartScreen. Эта служба собирает и
        отправляет сведения в Microsoft в соответствии с политикой
        конфиденциальности Microsoft. Параметры диагностики задаются в Windows.
      </p>
    </div>
  );
}
function App() {
  const a = useStudio();
  const [filter, setFilter] = useState<string>();
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const [narrow, setNarrow] = useState(
    () => window.matchMedia("(max-width: 1170px)").matches,
  );
  useEffect(() => {
    const media = window.matchMedia("(max-width: 1170px)");
    const resize = () => setNarrow(media.matches);
    media.addEventListener("change", resize);
    return () => media.removeEventListener("change", resize);
  }, []);
  const [left, setLeft] = useState(true),
    [modelsOpen, showModels] = useState(false),
    [tab, setTab] = useState<"project" | "stats">("project");
  const [snippet, setSnippet] = useState<{
    chat: string;
    project: string;
    text: string;
  }>();
  const [review, setReview] = useState(0);
  const [rename, setRename] = useState<Conversation>(),
    [project, setProject] = useState<Project>();
  const { s, cfg, engine, current: c } = a;
  const singlePanel = narrow && a.page === "chat" && s.panel;
  const leftVisible = left && !singlePanel;
  function showSidebar() {
    if (singlePanel) a.patch({ panel: false });
    setLeft(true);
  }
  function toggleSidebar() {
    if (leftVisible) setLeft(false);
    else showSidebar();
  }
  async function pickProject(attach = false) {
    const id = await a.pickProject(attach);
    if (!id) return;
    setFilter(id);
    setQuery("");
    setTab("project");
  }
  function newChat() {
    a.newChat(filter);
    setQuery("");
  }
  useEffect(() => {
    if (filter && c && c.project !== filter) setFilter(c.project);
  }, [filter, c?.project]);
  const latest = c?.messages.findLast((m) => m.role === "assistant");
  const edits = c?.messages.flatMap((m) => m.edits || []) || [];
  const stats =
    latest?.model === cfg.model &&
    (!latest?.stats ||
      latest.pending ||
      a.runs.find((r) => r.id === (latest.runId ?? latest.id))?.provider ===
        cfg.provider)
      ? latest?.stats
      : undefined;
  const state =
    cfg.provider === "builtin"
      ? {
          idle: "Не загружена",
          loading: "Загрузка…",
          ready: "Подключено",
          error: "Ошибка",
        }[engine.state]
      : cloud(cfg) && a.offline
        ? "Автономно"
        : a.cloudKey === false
          ? "Нужен ключ API"
          : a.connections[cfg.provider] || "Не проверено";
  const online = state === "Подключено";
  const codeToFile = useCallback(
    (text: string) => {
      if (!c?.project) return;
      setSnippet({ chat: c.id, project: c.project, text });
      setTab("project");
      a.patch({ panel: true });
    },
    [c?.id, c?.project],
  );
  const modal = !!rename || !!project || modelsOpen;
  const dismiss = () => {
    showModels(false);
    setRename(undefined);
    setProject(undefined);
  };
  const open = (
    dest:
      "library" | "connections" | "workspace" | "project" | "models" | "review",
  ) => {
    if (dest === "project") void pickProject(true);
    else if (dest === "workspace" || dest === "review") {
      if (dest === "review") setReview((v) => v + 1);
      a.patch({ panel: true });
      setTab("project");
      a.setPage("chat");
    } else if (dest === "models") showModels(true);
    else a.setPage(dest);
  };
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (e.defaultPrevented || document.querySelector("dialog[open]")) return;
      if (modal) {
        if (e.key === "Escape") dismiss();
        return;
      }
      if (!a.loaded) return;
      if (e.key === "Escape") {
        if (a.notice) a.setNotice("");
        else if (a.page !== "chat") a.setPage("chat");
        else if (a.busy) a.stop();
      }
      if (e.ctrlKey && e.code === "KeyN" && !a.busy) {
        e.preventDefault();
        newChat();
      }
      if (e.ctrlKey && e.code === "KeyB") {
        e.preventDefault();
        toggleSidebar();
      }
      if (e.ctrlKey && e.code === "KeyK") {
        e.preventDefault();
        showSidebar();
        requestAnimationFrame(() => search.current?.focus());
      }
    }
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  });
  useEffect(() => {
    if (edits.length) setTab("project");
  }, [edits.length]);
  const choose = (provider: Provider, model: string) => {
    const from = s.configs[provider];
    a.change(
      from.model === model
        ? from
        : {
            ...from,
            model,
            reasoning: undefined,
            supportsTools: undefined,
            inputPrice: undefined,
            outputPrice: undefined,
          },
    );
    a.select(provider);
    dismiss();
    a.setPage("chat");
  };
  const goChat = () => {
    a.select("builtin");
    a.setPage("chat");
  };
  const ctx =
    stats?.context ??
    (cfg.provider === "builtin"
      ? engine.context
      : a.models[cfg.provider]?.find((m) => m.id === cfg.model)?.context);
  const used =
    stats?.inputTokens != null && stats.outputTokens != null
      ? stats.inputTokens + stats.outputTokens
      : undefined;
  const ctxPct =
    ctx && used != null ? Math.min(100, Math.round((used * 100) / ctx)) : null;
  return (
    <div
      className={
        "shell" +
        (leftVisible ? "" : " noleft") +
        (s.themeCompact ? " compact" : "")
      }
      style={{ "--reading": s.size + "px" } as React.CSSProperties}
    >
      <header className="titlebar" data-tauri-drag-region>
        <div className="brand row" data-tauri-drag-region>
          <img alt="" draggable={false} src="/mark.svg" />
          <b>Black Core</b>
          <button
            title="Боковая панель · Ctrl B"
            onClick={toggleSidebar}
            className="icon"
          >
            <PanelLeft />
          </button>
        </div>
        {a.page !== "chat" ? (
          <button className="back" onClick={() => a.setPage("chat")}>
            <ArrowLeft />К диалогу
          </button>
        ) : (
          <>
            <button
              className="topmodel"
              disabled={a.busy}
              onClick={() => showModels(true)}
            >
              <span className="ell">
                {a.ready ? cfg.model : "Выбрать модель"}
              </span>
              <ChevronDown />
            </button>
            <span className="provider ell">{providers[cfg.provider]}</span>
            <span
              title={state}
              className={"connection ell" + (online ? " on" : "")}
            >
              <i />
              {state.length > 24 ? "Ошибка" : state}
            </span>
          </>
        )}
        <div className="drag" data-tauri-drag-region />
        {a.page === "chat" && (
          <button
            className="topinfo mono"
            title="Показатели последнего ответа"
            onClick={() => {
              setTab("stats");
              a.patch({ panel: true });
            }}
          >
            <span>
              {ctxPct != null
                ? "Контекст " + ctxPct + " %"
                : ctx
                  ? num(ctx, 0, " ток.")
                  : "Контекст —"}
            </span>
            <span>
              {stats?.tps != null
                ? (stats.tpsEstimated ? "≈ " : "") + num(stats.tps, 1, " ток/с")
                : "— ток/с"}
            </span>
          </button>
        )}
        <button
          className={"net icon" + (a.offline ? "" : " connected")}
          title={a.offline ? "Автономный режим" : "Сеть разрешена"}
          onClick={() => a.network(!a.offline)}
        >
          {a.offline ? <WifiOff /> : <Cloud />}
        </button>
        {a.page === "chat" && (
          <button
            className={"icon" + (s.panel ? " lit" : "")}
            onClick={() => a.patch({ panel: !s.panel })}
            title="Панель проекта"
          >
            <PanelRight />
          </button>
        )}
        <div className="windowBtns">
          <button title="Свернуть" onClick={() => appWindow.minimize()}>
            <Minus />
          </button>
          <button
            title="Развернуть или восстановить"
            onClick={() => appWindow.toggleMaximize()}
          >
            <Square />
          </button>
          <button title="Закрыть" onClick={() => appWindow.close()}>
            <X />
          </button>
        </div>
      </header>
      {a.loaded && c ? (
        <div className="body">
          {leftVisible && (
            <Sidebar
              a={a}
              edit={setRename}
              projectEdit={setProject}
              filter={filter}
              setFilter={setFilter}
              q={query}
              setQ={setQuery}
              search={search}
              newChat={newChat}
              pickProject={() => void pickProject()}
            />
          )}
          <main className={a.page === "chat" ? "mainchat" : "pages"}>
            {a.page === "chat" && (
              <Chat
                key={c.id}
                chat={c}
                config={cfg}
                project={a.project}
                onProjectChange={a.projectChange}
                onFile={codeToFile}
                offline={a.offline}
                enableNetwork={() => a.network(false)}
                available={a.ready}
                busy={a.busy}
                mode={a.mode}
                canEdit={a.canEdit}
                setMode={a.setMode}
                send={a.send}
                update={(fields) => a.draft(c.id, fields)}
                stop={a.stop}
                open={open}
                onError={a.warn}
              />
            )}
            {a.page === "library" && (
              <Library
                models={s.local}
                hardware={a.samples.at(-1)}
                folders={a.folders}
                unlinkFolder={a.unlinkFolder}
                active={s.active}
                profiles={s.profiles}
                engine={engine}
                offline={a.offline}
                busy={a.busy}
                download={a.download}
                onProfile={(path, d) =>
                  a.patch({ profiles: { ...s.profiles, [path]: d } })
                }
                select={(path) => a.patch({ active: path })}
                load={(m) => a.loadEngine(m).catch(a.warn)}
                unload={a.unload}
                add={a.importModels}
                remove={(m) => {
                  if (
                    confirm("Убрать модель из списка? Файл останется на диске.")
                  )
                    a.patch({
                      local: s.local.filter((i) => i.path !== m.path),
                      hidden: [...s.hidden, m.path],
                      active: "",
                    });
                }}
                startDownload={a.startDownload}
                onNetwork={() => a.network(false)}
                onError={a.warn}
                chat={goChat}
              />
            )}
            {a.page === "free" && (
              <FreeModels
                configs={s.configs}
                selected={s.provider}
                models={a.models}
                discover={a.discover}
                offline={a.offline}
                busy={a.busy}
                groqLimits={a.groqLimits}
                routerQuota={a.routerQuota}
                refreshRouterQuota={a.refreshRouterQuota}
                enableNetwork={() => a.network(false)}
                configure={(provider) => {
                  a.select(provider);
                  a.setPage("connections");
                }}
                choose={choose}
              />
            )}
            {a.page === "connections" && (
              <Connections
                configs={s.configs}
                selected={s.provider}
                onSelect={a.select}
                onChange={a.change}
                onKeyChanged={a.keyChanged}
                onFree={() => a.setPage("free")}
                generating={a.busy}
                models={a.models}
                discover={a.discover}
                offline={a.offline}
                onNetwork={a.network}
                onLibrary={() => a.setPage("library")}
                onChat={() => a.setPage("chat")}
                onError={a.warn}
              />
            )}
            {a.page === "monitor" && (
              <Monitor
                configs={s.configs}
                samples={a.samples}
                runs={a.runs}
                models={a.models}
                local={s.local}
                busy={a.busy}
                offline={a.offline}
                onBenchmark={a.benchmark}
                onStop={a.stop}
                onError={a.warn}
              />
            )}
            {a.page === "settings" && <Preferences a={a} />}
          </main>
          {s.panel && a.page === "chat" && (
            <aside className="right">
              <div className="row tabs">
                <button
                  className={tab === "project" ? "chosen" : ""}
                  onClick={() => setTab("project")}
                >
                  Проект{edits.length > 0 && " · " + edits.length}
                </button>
                <button
                  className={tab === "stats" ? "chosen" : ""}
                  onClick={() => setTab("stats")}
                >
                  Статистика
                </button>
                <span className="fill" />
                <button
                  className="icon"
                  title="Скрыть панель"
                  onClick={() => a.patch({ panel: false })}
                >
                  <X />
                </button>
              </div>
              {tab === "project" ? (
                <Workspace
                  key={c.id}
                  root={a.project?.root || ""}
                  offline={a.offline}
                  proposals={edits}
                  review={review}
                  snippet={
                    snippet?.chat === c.id && snippet?.project === c.project
                      ? snippet?.text
                      : undefined
                  }
                  onConsume={() => setSnippet(undefined)}
                  onReviewed={(edit) => a.reviewed(c.id, edit)}
                  onPick={() => void pickProject(true)}
                  onAttach={(name, content) =>
                    a.draft(c.id, {
                      files: [...(c.files || []), { name, content }],
                    })
                  }
                  onError={a.warn}
                />
              ) : (
                <Facts a={a} stats={latest?.stats} />
              )}
            </aside>
          )}
        </div>
      ) : (
        <div className="boot">
          <img src="/mark.svg" width={52} />
          Открытие хранилища…
        </div>
      )}
      {modal && (
        <div
          className="veil"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) dismiss();
          }}
        >
          <section role="dialog" aria-modal="true" className="pop">
            <header className="row spread">
              <h2>
                {rename
                  ? "Переименовать чат"
                  : project
                    ? "Настройки проекта"
                    : "Выбрать модель"}
              </h2>
              <button className="icon" title="Закрыть" onClick={dismiss}>
                <X />
              </button>
            </header>
            {modelsOpen && (
              <div className="switcher">
                <h3>На этом компьютере</h3>
                {s.local.map((m) => (
                  <button
                    key={m.path}
                    disabled={a.busy || engine.state === "loading"}
                    onClick={() => {
                      if (m.path === engine.path && engine.state === "ready")
                        goChat();
                      else a.loadEngine(m).then(goChat).catch(a.warn);
                      dismiss();
                    }}
                  >
                    <HardDrive />
                    <span className="ell">{m.name}</span>
                    <small>
                      {m.path === engine.path ? "В памяти" : gib(m.size)}
                    </small>
                  </button>
                ))}
                <button
                  onClick={() => {
                    dismiss();
                    open("library");
                  }}
                >
                  <Plus />
                  Добавить или настроить GGUF
                  <ArrowRight />
                </button>
                <h3>Другие провайдеры</h3>
                {(Object.keys(s.configs) as Provider[])
                  .filter((p) => p !== "builtin")
                  .map((p) => {
                    const cfg = s.configs[p];
                    const list = a.models[p] || [];
                    const items =
                      cfg.model && !list.some((m) => m.id === cfg.model)
                        ? [{ id: cfg.model, name: cfg.model }, ...list]
                        : list;
                    return items.length ? (
                      <div key={p}>
                        <small>{providers[p]}</small>
                        {items.map((m) => (
                          <button
                            key={m.id}
                            disabled={a.busy || (cloud(cfg) && a.offline)}
                            onClick={() => choose(p, m.id)}
                          >
                            {cloud(cfg) ? <Cloud /> : <Bot />}
                            <span className="ell">{m.name || m.id}</span>
                            {p === s.provider && cfg.model === m.id && (
                              <Check />
                            )}
                          </button>
                        ))}
                      </div>
                    ) : null;
                  })}
                <button
                  onClick={() => {
                    dismiss();
                    open("connections");
                  }}
                >
                  <Plug />
                  Настроить подключение
                  <ArrowRight />
                </button>
              </div>
            )}
            {(rename || project) && (
              <form
                onSubmit={(ev) => {
                  ev.preventDefault();
                  if (rename?.title.trim())
                    a.update({
                      ...a.chats[rename.id],
                      title: rename.title.trim(),
                    });
                  if (project?.name.trim()) a.projectChange(project);
                  dismiss();
                }}
              >
                <label>
                  Название
                  <input
                    autoFocus
                    required
                    maxLength={110}
                    value={rename?.title ?? project?.name}
                    onChange={(e) =>
                      rename
                        ? setRename({ ...rename, title: e.target.value })
                        : project &&
                          setProject({ ...project, name: e.target.value })
                    }
                  />
                </label>
                {project && (
                  <>
                    <small className="path">{project.root}</small>
                    <label>
                      Инструкции для модели
                      <textarea
                        rows={7}
                        value={project.instructions}
                        onChange={(e) =>
                          setProject({
                            ...project,
                            instructions: e.target.value,
                          })
                        }
                      />
                    </label>
                  </>
                )}
                <button type="submit" className="primary">
                  Сохранить
                </button>
              </form>
            )}
          </section>
        </div>
      )}
      {a.notice && (
        <div role="alert" className="toast row">
          <AlertCircle />
          <span>{a.notice}</span>
          <button
            className="icon"
            title="Закрыть"
            onClick={() => a.setNotice("")}
          >
            <X />
          </button>
        </div>
      )}
    </div>
  );
}
export default App;
