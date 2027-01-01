import { useEffect, useRef, useState } from "react";
import { BookOpen, FolderOpen, Plus, Trash2 } from "lucide-react";
import { rpc, uid, type Config } from "./api";
import type { Project, Conversation } from "./Chat";
export type Skill = {
  id: string;
  name: string;
  description: string;
  instructions: string;
  requiresTools: boolean;
};
const empty = (): Skill => ({
  id: uid(),
  name: "",
  description: "",
  instructions: "",
  requiresTools: false,
});
function parse(text: string, name: string) {
  const src = text.replace(/^\uFEFF/, "").replace(/\r\n/g, "\n");
  const match = src.match(/^---\n([\s\S]*?)\n---\s*(?:\n|$)/);
  const value = (key: string) =>
    match?.[1]
      .split("\n")
      .find((l) => l.startsWith(key + ":"))
      ?.slice(key.length + 1)
      .trim()
      .replace(/^["']|["']$/g, "");
  return {
    ...empty(),
    name: (value("name") || name)
      .toLowerCase()
      .replace(/[^\p{L}\d_-]+/gu, "-")
      .slice(0, 55),
    description: (value("description") || "").slice(0, 400),
    instructions: src.slice(match?.[0].length || 0).trim(),
    requiresTools:
      !!value("allowed-tools") || value("requires-tools") === "true",
  };
}
export function skillIssue(s: Skill, cfg: Config, tools: boolean) {
  if (!cfg.model) return "Сначала выберите модель.";
  if (s.requiresTools && !tools) return "Навык требует поддержки инструментов.";
  if (
    cfg.context &&
    Math.ceil(new TextEncoder().encode(s.instructions).length / 2) >
      cfg.context * 0.8
  )
    return "Инструкции могут занять почти всё окно. Сократите навык или увеличьте контекст.";
  return "";
}
export function selectedSkills(
  request: string,
  project: Project | undefined,
  skills: Skill[],
  cfg: Config,
  tools: boolean,
) {
  const names = Array.from(
    request.matchAll(/(?:^|\s)\/skill\s+([\p{L}\d_-]+)/gu),
    (m) => m[1].toLowerCase(),
  );
  const result: Skill[] = [];
  for (const name of new Set(names)) {
    const skill = skills.find(
      (s) => s.name.toLowerCase() === name && project?.skills?.includes(s.id),
    );
    if (!skill)
      throw Error(
        "Навык " + name + " не включён в этом проекте. Откройте «Навыки».",
      );
    const issue = skillIssue(skill, cfg, tools);
    if (issue) throw Error(issue);
    result.push(skill);
  }
  return result;
}
export function Skills({
  skills,
  save,
  projects,
  project,
  change,
  cfg,
  tools,
  warn,
}: {
  skills: Skill[];
  save: (skills: Skill[]) => void;
  projects: Project[];
  project?: Project;
  change: (p: Project) => void;
  cfg: Config;
  tools: boolean;
  warn: (s: string) => void;
}) {
  const [pid, setPid] = useState(project?.id || projects[0]?.id || "");
  const [item, setItem] = useState<Skill>();
  const p = projects.find((pr) => pr.id === pid);
  const toggle = (s: Skill, on: boolean) =>
    p &&
    change({
      ...p,
      skills: on
        ? [...(p.skills || []), s.id]
        : (p.skills || []).filter((id) => id !== s.id),
    });
  return (
    <div className="knowledge">
      <header className="row spread">
        <h1>Навыки</h1>
        <div className="row">
          <button
            onClick={async () => {
              try {
                const v = await rpc("pick", { kind: "skill" });
                if (v) setItem(parse(v.text, v.name));
              } catch (e) {
                warn(String(e));
              }
            }}
          >
            <FolderOpen />
            Импорт папки
          </button>
          <button className="primary" onClick={() => setItem(empty())}>
            <Plus />
            Создать
          </button>
        </div>
      </header>
      <p>
        Включите навык для проекта и вызовите его в чате командой{" "}
        <code>/skill имя</code>. Black Core использует только текст SKILL.md.
        Скрипты и разрешения не импортируются.
      </p>
      <label>
        Проект
        <select value={pid} onChange={(e) => setPid(e.target.value)}>
          {!projects.length && <option>Сначала откройте папку</option>}
          {projects.map((pr) => (
            <option key={pr.id} value={pr.id}>
              {pr.name}
            </option>
          ))}
        </select>
      </label>
      {item && (
        <form
          className="knowledgeForm"
          onSubmit={(e) => {
            e.preventDefault();
            if (!item.instructions.trim()) return warn("Добавьте инструкции.");
            if (
              skills.some(
                (s) =>
                  s.id !== item.id &&
                  s.name.toLowerCase() === item.name.toLowerCase(),
              )
            )
              return warn("Имя уже используется.");
            save([
              ...skills.filter((s) => s.id !== item.id),
              { ...item, name: item.name.toLowerCase() },
            ]);
            setItem(undefined);
          }}
        >
          <label>
            Имя команды
            <input
              required
              value={item.name}
              maxLength={55}
              onChange={(e) =>
                setItem({
                  ...item,
                  name: e.target.value.replace(/[^\p{L}\d_-]/gu, ""),
                })
              }
            />
          </label>
          <label>
            Описание
            <input
              maxLength={400}
              value={item.description}
              onChange={(e) =>
                setItem({ ...item, description: e.target.value })
              }
            />
          </label>
          <label>
            Инструкции
            <textarea
              required
              rows={10}
              value={item.instructions}
              maxLength={65536}
              onChange={(e) =>
                setItem({ ...item, instructions: e.target.value })
              }
            />
          </label>
          <label className="row">
            <input
              type="checkbox"
              checked={item.requiresTools}
              onChange={(e) =>
                setItem({ ...item, requiresTools: e.target.checked })
              }
            />
            Требуется модель с инструментами
          </label>
          <small>
            Перед сохранением проверьте содержание. Не включайте пароли и ключи.
          </small>
          <div className="row">
            <button type="submit" className="primary">
              Сохранить навык
            </button>
            <button type="button" onClick={() => setItem(undefined)}>
              Отмена
            </button>
          </div>
        </form>
      )}
      {!skills.length && !item && (
        <div className="knowledgeEmpty">
          <BookOpen />
          <h2>Подготовьте инструкции для повторяющихся задач</h2>
          <p>
            Например, опишите порядок проверки кода или требования к стилю
            проекта.
          </p>
        </div>
      )}
      {skills.map((s) => (
        <article key={s.id}>
          <div className="row spread">
            <label className="row">
              <input
                type="checkbox"
                disabled={!p}
                checked={!!p?.skills?.includes(s.id)}
                onChange={(e) => toggle(s, e.target.checked)}
              />
              <code>/skill {s.name}</code>
            </label>
            <div className="row">
              <button onClick={() => setItem(s)}>Просмотреть</button>
              <button
                className="icon"
                title="Удалить навык"
                onClick={() => {
                  if (confirm("Удалить навык " + s.name + " из приложения?")) {
                    for (const pr of projects)
                      if (pr.skills?.includes(s.id))
                        change({
                          ...pr,
                          skills: pr.skills.filter((x) => x !== s.id),
                        });
                    save(skills.filter((x) => x.id !== s.id));
                    if (item?.id === s.id) setItem(undefined);
                  }
                }}
              >
                <Trash2 />
              </button>
            </div>
          </div>
          <p>{s.description}</p>
          <small>
            {skillIssue(s, cfg, tools) || "Совместим с выбранной моделью"}
          </small>
        </article>
      ))}
    </div>
  );
}
export function MemoryEditor({
  value: p,
  set,
}: {
  value: Project;
  set: (p: Project) => void;
}) {
  return (
    <details className="memoryEditor">
      <summary>Память проекта и исключения</summary>
      {(
        [
          ["preferences", "Предпочтения"],
          ["architecture", "Архитектура"],
          ["constraints", "Ограничения"],
          ["tasks", "Актуальные задачи"],
        ] as const
      ).map(([field, label]) => (
        <label key={field}>
          {label}
          <textarea
            rows={2}
            maxLength={5000}
            value={p.memory?.[field] || ""}
            onChange={(e) =>
              set({ ...p, memory: { ...p.memory, [field]: e.target.value } })
            }
          />
        </label>
      ))}
      <button
        type="button"
        onClick={() => {
          if (confirm("Очистить память проекта после сохранения?"))
            set({ ...p, memory: {} });
        }}
      >
        Очистить память
      </button>
      <label>
        Исключить из индекса и доступа агента
        <textarea
          rows={3}
          value={(p.excludes || []).join("\n")}
          placeholder="По одному правилу .gitignore в строке"
          onChange={(e) => set({ ...p, excludes: e.target.value.split("\n") })}
        />
      </label>
    </details>
  );
}
export function Compression({
  chat,
  save,
  close,
}: {
  chat: Conversation;
  save: (c: Conversation) => void;
  close: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current!;
    d.showModal();
    return () => d.close();
  }, []);
  const end =
    chat.messages.length > 2 ? chat.messages.length - 2 : chat.messages.length;
  const slice = chat.messages.slice(0, end);
  const excerpts = slice
    .filter((m) => !m.error && !m.pending)
    .map((m) => {
      const lines = m.content
        .split("\n")
        .map((v) => v.trim())
        .filter(Boolean);
      const decisions = lines.filter((l) =>
        /требован|важно|обязател|решен|решён|выбра|договор|готово|огранич|нужно|задач|не удал|долж|проверк/i.test(
          l,
        ),
      );
      return (
        (m.role === "user" ? "Запрос" : "Ответ") +
        " — " +
        [...new Set([lines[0], ...decisions, lines.at(-1)])]
          .filter(Boolean)
          .join(" ")
          .slice(0, 350) +
        (m.files?.length ? " · " + m.files.map((f) => f.name).join(", ") : "")
      );
    });
  const [text, setText] = useState(
    chat.summary?.through === slice.at(-1)?.id && chat.summary
      ? chat.summary.text
      : [...new Set([...excerpts.slice(0, 3), ...excerpts.slice(-14)])]
          .join("\n")
          .slice(0, 5500),
  );
  return (
    <dialog className="groupReview summaryReview" ref={ref} onCancel={close}>
      <header>
        <h2>Сжать историю для модели</h2>
      </header>
      <section>
        <p>
          Черновик составлен локально из фрагментов первых {end} сообщений.
          Проверьте требования, решения и ограничения. Вместо этой части истории
          и её вложений в следующий запрос попадёт сводка. Оригиналы останутся в
          чате.
        </p>
        <textarea
          rows={14}
          value={text}
          onChange={(e) => setText(e.target.value)}
          maxLength={16000}
        />
      </section>
      <footer className="row spread">
        <button onClick={close}>Отмена</button>
        {chat.summary && (
          <button
            onClick={() => {
              save({ ...chat, summary: undefined });
              close();
            }}
          >
            Вернуть полную историю
          </button>
        )}
        <button
          disabled={!text.trim() || !end}
          className="primary"
          onClick={() => {
            save({ ...chat, summary: { text, through: slice.at(-1)!.id } });
            close();
          }}
        >
          Использовать сводку
        </button>
      </footer>
    </dialog>
  );
}
