import { useEffect, useRef, useState } from "react";
import {
  ArrowUpRight,
  Check,
  ChevronRight,
  CircleAlert,
  Cloud,
  Cpu,
  Database,
  KeyRound,
  Network,
  RefreshCw,
  Server,
  ShieldCheck,
  Trash2,
  Wifi,
  WifiOff,
} from "lucide-react";
import {
  cloud,
  isFreeProvider,
  goTrainingNotice,
  unencryptedRemote,
  num,
  providers,
  rpc,
  when,
  type Config,
  type Configs,
  type Model,
  type Provider,
} from "./api";
import "./connections.css";

type Props = {
  configs: Configs;
  selected: Provider;
  onSelect: (provider: Provider) => void;
  onChange: (config: Config) => void;
  models: Partial<Record<Provider, Model[]>>;
  discover: (cfg: Config) => Promise<Model[]>;
  offline: boolean;
  onNetwork: (offline: boolean) => void;
  onLibrary: () => void;
  localContext: number | null;
  onFree: () => void;
  onKeyChanged: (provider: Provider) => void;
  generating: boolean;
  onChat: () => void;
  onError: (message: string) => void;
};

const groups: [string, Provider[]][] = [
  ["На компьютере", ["builtin"]],
  ["Серверы", ["lmstudio", "ollama", "compatible"]],
  ["Облако", ["opencode", "nvidia", "openai", "anthropic", "gemini"]],
  ["Бесплатный доступ", ["openrouter", "groq"]],
];
const effortNames: Record<string, string> = {
  off: "Выключены",
  on: "Включены",
  false: "Выключены",
  true: "Включены",
  none: "Без рассуждений",
  minimal: "Минимальный",
  low: "Низкий",
  medium: "Средний",
  high: "Высокий",
  xhigh: "Очень высокий",
  max: "Максимальный",
};
const meterNames = { rolling: "5 часов", weekly: "Неделя", monthly: "Месяц" };
type Meter = keyof typeof meterNames;
type Quota = Record<
  Meter,
  { percent: number; resetsAt: string; status: string } | null
>;
const cloudInfo: Partial<Record<Provider, string>> = {
  openrouter:
    "Для просмотра бесплатных моделей ключ не нужен. Сохраните ключ для чата и проверки дневной квоты.",
  groq: "Выберите ключ организации на тарифе Free. На других тарифах Groq может взимать плату за те же модели.",
  opencode:
    "Для задач программирования нужен ключ OpenCode Console с доступом к Go. Все модели расходуют общую квоту.",
  nvidia:
    "Модели работают в облаке NVIDIA. Список доступен без ключа. Для чата сохраните ключ с build.nvidia.com и выберите модель.",
  openai:
    "Для генерации используется OpenAI Responses. Укажите ключ проекта с доступом к нужной модели.",
  anthropic: "Используйте ключ Anthropic Console с доступом к Messages API.",
  gemini: "Используйте ключ Google AI Studio для Gemini API.",
};
const capability = (value?: boolean | null) =>
  value == null ? "Недоступно" : value ? "Да" : "Нет";

function Setting({
  label,
  value,
  min = 0,
  max,
  integer = false,
  optional = false,
  onCommit,
  placeholder,
}: {
  label: string;
  value?: number;
  min?: number;
  max?: number;
  integer?: boolean;
  optional?: boolean;
  onCommit: (value: number | undefined) => void;
  placeholder?: string;
}) {
  const [text, setText] = useState(value?.toString() ?? "");
  const [error, setError] = useState("");
  useEffect(() => {
    setText(value?.toString() ?? "");
    setError("");
  }, [value]);
  function commit() {
    const raw = text.trim().replace(",", ".");
    if (!raw && optional) {
      if (value != null) onCommit(undefined);
      setError("");
      return;
    }
    const n = Number(raw);
    if (
      !/^(?:\d+(?:\.\d*)?|\.\d+)$/.test(raw) ||
      !Number.isFinite(n) ||
      n < min ||
      (max != null && n > max) ||
      (integer && !Number.isSafeInteger(n))
    ) {
      setError(
        (integer ? "Целое число от " : "Число от ") +
          min +
          (max == null ? "" : " до " + max),
      );
      return;
    }
    if (value !== n) onCommit(n);
    setText(String(n));
    setError("");
  }
  return (
    <label className="cn-field">
      {label}
      <input
        className="mono"
        inputMode={integer ? "numeric" : "decimal"}
        value={text}
        placeholder={placeholder ?? "По умолчанию"}
        aria-invalid={Boolean(error)}
        onChange={(e) => {
          setText(e.target.value);
          setError("");
        }}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") {
            setText(value?.toString() ?? "");
            setError("");
          }
        }}
      />
      {error && <span className="cn-failure">{error}</span>}
    </label>
  );
}

function Generation({
  cfg,
  model,
  change,
  remote,
}: {
  cfg: Config;
  model?: Model;
  change: (patch: Partial<Config>) => void;
  remote: boolean;
}) {
  const customEffort =
    !model?.reasoning?.length &&
    ["openai", "compatible", "gemini", "anthropic"].includes(cfg.provider);
  const nvidiaQwen =
    cfg.provider === "nvidia" && cfg.model === "qwen/qwen4-35b-a3b";
  const levels = nvidiaQwen
    ? ["off", "on"]
    : customEffort
      ? cfg.provider === "gemini"
        ? ["minimal", "low", "medium", "high"]
        : ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
      : (model?.reasoning ?? []);
  const direct = ["off", "none", "false"].includes(cfg.reasoning || "");
  return (
    <>
      <section className="cn-block">
        <h3>Генерация</h3>
        <div className="cn-grid">
          <Setting
            label="Температура"
            optional
            max={cfg.provider === "anthropic" || nvidiaQwen ? 1 : 2}
            value={cfg.temperature}
            onCommit={(temperature) => change({ temperature })}
          />
          <Setting
            label="Top-p"
            optional
            max={1}
            value={cfg.topP}
            onCommit={(topP) => change({ topP })}
          />
          <Setting
            label="Лимит токенов ответа"
            integer
            min={1}
            value={cfg.maxTokens}
            onCommit={(n) => change({ maxTokens: n! })}
          />
          {cfg.provider === "ollama" && (
            <Setting
              label="Окно контекста"
              integer
              min={1}
              max={model?.context ?? undefined}
              value={cfg.context}
              onCommit={(n) => change({ context: n! })}
            />
          )}
          <label className="cn-field">
            Уровень рассуждений
            <select
              value={cfg.reasoning ?? ""}
              disabled={!levels.length}
              onChange={(e) =>
                change({ reasoning: e.target.value || undefined })
              }
            >
              <option value="">
                {levels.length ? "По умолчанию" : "Недоступно"}
              </option>
              {levels.map((s) => (
                <option key={s} value={s}>
                  {(cfg.provider === "builtin" || nvidiaQwen) && s === "off"
                    ? "Без рассуждений"
                    : (effortNames[s] ?? s)}
                </option>
              ))}
            </select>
          </label>
        </div>
        {cfg.provider === "builtin" && (
          <div>
            {!direct && (
              <label className="cn-confirm">
                <input
                  type="checkbox"
                  checked={cfg.limitReasoning !== false}
                  onChange={(e) => change({ limitReasoning: e.target.checked })}
                />
                Ограничивать рассуждение половиной лимита ответа
              </label>
            )}
            <p className="cn-note">
              {direct
                ? "Модель получит запрос без этапа рассуждения."
                : cfg.limitReasoning === false
                  ? "Рассуждение и итоговый текст расходуют общий лимит ответа."
                  : "Если шаблон поддерживает ограничение, на рассуждение отводится до половины доступного бюджета ответа."}{" "}
              Окно контекста задаёт объём всей переписки вместе с ответом.
            </p>
          </div>
        )}
        <p className="cn-note">
          Оставьте температуру и Top-p пустыми для настроек провайдера.
          {customEffort &&
            " Меняйте уровень рассуждений, только если его поддерживает модель."}
        </p>
      </section>
      {remote && (
        <section className="cn-block">
          <h3>Тариф за миллион токенов</h3>
          <div className="cn-grid">
            <Setting
              label="Входные, $"
              optional
              value={cfg.inputPrice}
              placeholder={num(model?.inputPrice, 6)}
              onCommit={(inputPrice) => change({ inputPrice })}
            />
            <Setting
              label="Выходные, $"
              optional
              value={cfg.outputPrice}
              placeholder={num(model?.outputPrice, 6)}
              onCommit={(outputPrice) => change({ outputPrice })}
            />
          </div>
          <p className="cn-note">
            Введённый тариф нужен для оценки. Если провайдер сообщает сумму
            списания, показывается она.
          </p>
        </section>
      )}
    </>
  );
}

function GoQuota({
  quota,
  loading,
  error,
  blocked,
  refresh,
}: {
  quota: Quota | null;
  loading: boolean;
  error: string;
  blocked: boolean;
  refresh: () => void;
}) {
  return (
    <section className="cn-block">
      <div className="cn-row">
        <h3>Общая квота Go</h3>
        <button
          className="cn-control"
          disabled={loading || blocked}
          onClick={refresh}
        >
          <RefreshCw className={loading ? "cn-spin" : ""} />
          Обновить
        </button>
      </div>
      <div className="cn-meters">
        {(Object.keys(meterNames) as Meter[]).map((name) => {
          const meter = quota?.[name];
          const reset = Date.parse(meter?.resetsAt ?? "");
          return (
            <div key={name} className="cn-meter">
              <span>{meterNames[name]}</span>
              {meter ? (
                <>
                  <div
                    className="cn-track"
                    role="meter"
                    aria-label={meterNames[name]}
                    aria-valuenow={meter.percent}
                    aria-valuemin={0}
                    aria-valuemax={100}
                  >
                    <div
                      className={
                        meter.status === "rate-limited" ? "cn-limit" : ""
                      }
                      style={{ width: meter.percent + "%" }}
                    />
                  </div>
                  <span className="mono">{meter.percent}%</span>
                  <span>
                    Сброс {Number.isFinite(reset) ? when(reset) : "недоступен"}
                  </span>
                </>
              ) : (
                <span className="cn-missing">
                  {loading ? "Запрос…" : "Недоступно"}
                </span>
              )}
            </div>
          );
        })}
      </div>
      {error && (
        <p role="alert" className="cn-failure">
          {error}
        </p>
      )}
      <p className="cn-note">
        Показана использованная доля. При включённой оплате с баланса в Console
        запросы сверх лимита могут стоить денег.
      </p>
    </section>
  );
}

function validAddress(value: string) {
  try {
    const u = new URL(value);
    return (
      ["http:", "https:"].includes(u.protocol) &&
      !u.username &&
      !u.password &&
      !u.search &&
      !u.hash
    );
  } catch {
    return false;
  }
}

function Connection(props: Props) {
  const {
    selected,
    configs,
    onChange,
    models,
    discover,
    offline,
    onLibrary,
    onError,
  } = props;
  const cfg = configs[selected];
  const builtin = selected === "builtin";
  const go = selected === "opencode";
  const nvidia = selected === "nvidia";
  const free = isFreeProvider(selected);
  const publicCatalog = nvidia || selected === "openrouter";
  const remote = cloud(cfg);
  const editable = ["lmstudio", "ollama", "compatible"].includes(selected);
  const [address, setAddress] = useState(cfg.baseUrl);
  const edited = address.trim() !== cfg.baseUrl;
  const [addressError, setAddressError] = useState("");
  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [keyBusy, setKeyBusy] = useState(false);
  const [removing, setRemoving] = useState(false);
  const secret = useRef<HTMLInputElement>(null);
  const [keyError, setKeyError] = useState("");
  const [checking, setChecking] = useState(false);
  const [info, setInfo] = useState("");
  const [failure, setFailure] = useState("");
  const [stale, setStale] = useState(false);
  const [quota, setQuota] = useState<Quota | null>(null);
  const [quotaBusy, setQuotaBusy] = useState(false);
  const [quotaError, setQuotaError] = useState("");
  const [manual, setManual] = useState(false);
  const list = stale ? [] : (models[selected] ?? []);
  const model = list.find((m) => m.id === cfg.model);
  const [draft, setDraft] = useState(cfg.model);
  const change = (patch: Partial<Config>) => onChange({ ...cfg, ...patch });
  const blocked =
    (offline && remote) ||
    (!editable && !go && !publicCatalog && !hasKey) ||
    edited ||
    keyBusy;
  const connection = { provider: selected, baseUrl: cfg.baseUrl };
  const busy = checking || quotaBusy || keyBusy;
  const useManual = !free && (manual || !list.length);
  const keyLocked = busy || edited || (free && props.generating);
  const current = useRef(true);
  useEffect(() => {
    current.current = true;
    return () => {
      current.current = false;
    };
  }, []);
  useEffect(() => {
    setDraft(cfg.model);
  }, [cfg.model]);
  useEffect(() => {
    if (builtin) return;
    let active = true;
    setHasKey(null);
    setKeyError("");
    rpc<{ hasKey: boolean }>("ai.key", {
      provider: selected,
      baseUrl: cfg.baseUrl,
    })
      .then((result) => {
        if (active) setHasKey(result.hasKey);
      })
      .catch((e) => {
        if (active) setKeyError(String(e));
      });
    return () => {
      active = false;
    };
  }, [selected, cfg.baseUrl, builtin]);

  function saveAddress() {
    if (!validAddress(address.trim())) {
      setAddressError("Укажите адрес HTTP(S) без ключа, пароля и параметров.");
      return;
    }
    setStale(true);
    setManual(false);
    setInfo("");
    setFailure("");
    setRemoving(false);
    setAddressError("");
    setAddress(address.trim());
    change({
      baseUrl: address.trim(),
      model: "",
      supportsTools: undefined,
      reasoning: undefined,
      inputPrice: undefined,
      outputPrice: undefined,
    });
  }
  async function saveKey(remove = false) {
    if (!remove && !secret.current?.value.trim()) {
      setKeyError("Введите ключ API.");
      return;
    }
    setKeyError("");
    setKeyBusy(true);
    const key = remove ? "" : secret.current!.value.trim();
    if (secret.current) secret.current.value = "";
    try {
      const result = await rpc<{ hasKey: boolean }>("ai.key", {
        ...connection,
        key,
      });
      setHasKey(result.hasKey);
      props.onKeyChanged(selected);
      if (nvidia) return;
      setQuota(null);
      setQuotaError("");
      setInfo("");
      setFailure("");
      setStale(selected !== "openrouter");
    } catch (e) {
      setKeyError(String(e));
    } finally {
      setKeyBusy(false);
      setRemoving(false);
    }
  }
  async function refresh() {
    setQuotaBusy(true);
    setQuotaError("");
    try {
      setQuota(await rpc<Quota>("ai.usage", connection));
    } catch (e) {
      setQuota(null);
      setQuotaError(String(e));
    } finally {
      setQuotaBusy(false);
    }
  }
  function choose(id: string) {
    if (id.length > 1024) {
      onError("Слишком длинный идентификатор модели.");
      return;
    }
    setDraft(id);
    if (id === cfg.model) return;
    change({
      model: id,
      reasoning: undefined,
      supportsTools: undefined,
      inputPrice: undefined,
      outputPrice: undefined,
    });
  }
  async function check() {
    setChecking(true);
    setInfo("");
    setFailure("");
    try {
      const available = await discover(cfg);
      if (!current.current) return;
      setStale(false);
      setInfo(
        available.length
          ? (nvidia
              ? "Публичный каталог NVIDIA. Моделей — "
              : (go && !hasKey) || selected === "openrouter"
                ? "Общедоступный каталог. Чат-моделей — "
                : "Сервер ответил. Найдено моделей — ") + available.length
          : "Сервер ответил. Список моделей пуст.",
      );
      if (available.length) {
        if (!remote && !cfg.model) choose(available[0].id);
        setManual(false);
      }
      if (go && hasKey) await refresh();
    } catch (e) {
      setFailure(String(e));
      setStale(true);
    } finally {
      setChecking(false);
    }
  }
  return (
    <div className="cn-detail">
      <div className="cn-brand">
        <h2>{providers[selected]}</h2>
        {remote ? (
          <span>
            <Cloud />
            Удалённый сервер
          </span>
        ) : (
          <span>
            <Cpu />
            Этот компьютер
          </span>
        )}
      </div>
      {unencryptedRemote(cfg) && (
        <p role="alert" className="cn-failure">
          <CircleAlert />
          Сервер использует HTTP без шифрования. Для защиты данных укажите адрес
          HTTPS. Передача ключа по этому адресу заблокирована.
        </p>
      )}
      {builtin ? (
        <section className="cn-block">
          <div className="cn-row">
            <div>
              <h3>Встроенный движок</h3>
              <p className="cn-note">
                {cfg.model || "Выберите файл GGUF в библиотеке моделей."}
              </p>
            </div>
            <button className="cn-control primary" onClick={onLibrary}>
              <Database />
              Настроить контекст
              <ArrowUpRight />
            </button>
          </div>
          <p className="cn-note">
            {props.localContext
              ? `Сейчас загружено окно на ${num(props.localContext, 0)} токенов. `
              : "Модель выгружена. "}
            В окно входят история, вложения, рассуждения и ответ. Измените
            размер в «Локальных моделях» и загрузите модель заново.
          </p>
          {props.localContext && cfg.maxTokens >= props.localContext ? (
            <p role="status" className="warnbox">
              Лимит ответа {num(cfg.maxTokens, 0)} не увеличивает окно. Для
              ответа останется меньше {num(props.localContext, 0)} токенов после
              обработки запроса.
            </p>
          ) : null}
        </section>
      ) : (
        <>
          <section className="cn-block">
            {cloudInfo[selected] && (
              <p className="cn-description">{cloudInfo[selected]}</p>
            )}
            {(nvidia || free) && (
              <div className="cn-row">
                <button
                  className="cn-link"
                  disabled={offline}
                  title={
                    offline
                      ? "Сначала выключите офлайн-режим"
                      : "Открыть страницу ключей в браузере"
                  }
                  onClick={() =>
                    void rpc(selected + ".keys").catch((e) =>
                      onError(String(e)),
                    )
                  }
                >
                  Получить ключ {nvidia ? "NVIDIA" : providers[selected]}{" "}
                  <ArrowUpRight />
                </button>
                <span className="cn-note mono">
                  {nvidia
                    ? "integrate.api.nvidia.com"
                    : selected === "openrouter"
                      ? "openrouter.ai"
                      : "api.groq.com"}
                </span>
              </div>
            )}
            {editable && (
              <div className="cn-group">
                <label className="cn-field">
                  Адрес сервера
                  <input
                    spellCheck={false}
                    autoComplete="off"
                    className="mono"
                    value={address}
                    disabled={busy}
                    onChange={(e) => {
                      setAddress(e.target.value);
                      setAddressError("");
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && edited) saveAddress();
                      if (e.key === "Escape") {
                        setAddress(cfg.baseUrl);
                        setAddressError("");
                      }
                    }}
                  />
                </label>
                {edited && (
                  <div className="cn-actions">
                    <button
                      className="cn-control"
                      onClick={() => {
                        setAddress(cfg.baseUrl);
                        setAddressError("");
                      }}
                    >
                      Отмена
                    </button>
                    <button
                      className="cn-control primary"
                      onClick={saveAddress}
                    >
                      Сохранить адрес
                    </button>
                  </div>
                )}
                {addressError && (
                  <span className="cn-failure" role="alert">
                    {addressError}
                  </span>
                )}
              </div>
            )}
            <div className="cn-group">
              <div className="cn-row">
                <label htmlFor="cn-secret">
                  Ключ API{editable ? " · при необходимости" : ""}
                </label>
                {hasKey && (
                  <span className="cn-status">
                    <ShieldCheck />
                    Сохранён в Windows
                  </span>
                )}
              </div>
              <div className="cn-actions">
                <input
                  ref={secret}
                  key={cfg.baseUrl}
                  type="password"
                  id="cn-secret"
                  autoComplete="new-password"
                  spellCheck={false}
                  disabled={keyLocked || removing}
                  placeholder={
                    hasKey
                      ? "Введите новый ключ для замены"
                      : "Вставьте свой ключ"
                  }
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void saveKey();
                  }}
                />
                {removing ? (
                  <>
                    <button
                      className="cn-control"
                      disabled={busy}
                      onClick={() => setRemoving(false)}
                    >
                      Отмена
                    </button>
                    <button
                      className="cn-control cn-danger"
                      disabled={keyLocked}
                      onClick={() => void saveKey(true)}
                    >
                      Удалить ключ
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      className="cn-control"
                      disabled={keyLocked}
                      onClick={() => void saveKey()}
                    >
                      <KeyRound />
                      Сохранить
                    </button>
                    {hasKey && (
                      <button
                        className="cn-control"
                        title="Удалить ключ"
                        aria-label="Удалить ключ"
                        disabled={keyLocked}
                        onClick={() => setRemoving(true)}
                      >
                        <Trash2 />
                      </button>
                    )}
                  </>
                )}
              </div>
              {keyError && (
                <span className="cn-failure" role="alert">
                  {keyError}
                </span>
              )}
              {!hasKey && (
                <p className="cn-note">
                  Ключ хранится в диспетчере учётных данных Windows для этого
                  адреса.
                </p>
              )}
            </div>
            <div className="cn-row">
              <button
                className="cn-control primary"
                disabled={blocked || checking || quotaBusy || removing}
                onClick={() => void check()}
              >
                <RefreshCw className={checking ? "cn-spin" : ""} />
                {checking ? "Проверка…" : "Проверить подключение"}
              </button>
              <span className="cn-note" aria-live="polite">
                {offline && remote
                  ? "Отключите офлайн-режим для проверки."
                  : info ||
                    (publicCatalog
                      ? "Проверяется доступность каталога. Ключ проверяется при отправке сообщения."
                      : "Без запроса к модели")}
              </span>
            </div>
            {failure && (
              <div className="cn-failure" role="alert">
                <CircleAlert />
                {failure}
              </div>
            )}
          </section>
          {go && (
            <GoQuota
              quota={quota}
              loading={quotaBusy}
              error={quotaError}
              blocked={blocked || !hasKey || checking || removing}
              refresh={() => void refresh()}
            />
          )}
          <section className="cn-block">
            <div className="cn-row">
              <h3>Модель</h3>
              {free && (
                <button
                  className="cn-link"
                  disabled={busy}
                  onClick={props.onFree}
                >
                  Модели и лимиты <ChevronRight />
                </button>
              )}
              {!free && list.length > 0 && (
                <button
                  className="cn-link"
                  disabled={busy}
                  onClick={() => {
                    if (useManual) {
                      setManual(false);
                    } else {
                      setDraft(cfg.model);
                      setManual(true);
                    }
                  }}
                >
                  {useManual ? "Выбрать из списка" : "Ввести вручную"}
                </button>
              )}
            </div>
            {useManual ? (
              <div className="cn-actions">
                <input
                  className="mono"
                  value={draft}
                  aria-label="Идентификатор модели"
                  placeholder={
                    nvidia
                      ? "Например, qwen/qwen4-35b-a3b"
                      : "Идентификатор модели"
                  }
                  disabled={busy || edited}
                  spellCheck={false}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && draft.trim()) choose(draft.trim());
                    if (e.key === "Escape") setDraft(cfg.model);
                  }}
                />
                {draft.trim() !== cfg.model && (
                  <button
                    className="cn-control"
                    disabled={busy || edited || !draft.trim()}
                    onClick={() => choose(draft.trim())}
                  >
                    <Check />
                    Выбрать
                  </button>
                )}
              </div>
            ) : (
              <select
                value={cfg.model}
                disabled={busy || edited || !list.length}
                aria-label="Модель"
                onChange={(e) => choose(e.target.value)}
              >
                {!cfg.model && <option value="">Выберите модель</option>}
                {cfg.model && !model && (
                  <option value={cfg.model}>
                    {cfg.model} {free ? "(сохранена)" : "(вручную)"}
                  </option>
                )}
                {list.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name === m.id ? m.id : m.name + " (" + m.id + ")"}
                    {go && m.training === true ? " — обучение на запросах" : ""}
                  </option>
                ))}
              </select>
            )}
            {(nvidia || free) && cfg.model && (
              <div className="cn-row">
                <span className="cn-note">
                  {!hasKey
                    ? "Для отправки сообщений сохраните ключ " +
                      (nvidia ? "NVIDIA" : providers[selected]) +
                      "."
                    : offline
                      ? "Для чата выключите офлайн-режим."
                      : "Доступ к выбранной модели зависит от вашей учётной записи " +
                        (nvidia ? "NVIDIA" : providers[selected]) +
                        "."}
                </span>
                <button
                  className="cn-control primary"
                  disabled={!hasKey || offline || busy}
                  onClick={props.onChat}
                >
                  В чат <ChevronRight />
                </button>
              </div>
            )}
          </section>
        </>
      )}
      {cfg.model && (
        <section className="cn-model">
          {go && goTrainingNotice(model) && (
            <p
              className={model?.training ? "cn-failure" : "cn-note"}
              role="status"
            >
              {model?.training && <CircleAlert />}
              {goTrainingNotice(model)}
            </p>
          )}
          <dl>
            <div>
              <dt>Контекст</dt>
              <dd className="mono">
                {builtin && !props.localContext
                  ? "Не загружена"
                  : num(builtin ? props.localContext : model?.context, 0)}
              </dd>
            </div>
            <div>
              <dt>Изображения</dt>
              <dd>{capability(model?.vision)}</dd>
            </div>
            <div>
              <dt>Инструменты</dt>
              <dd>{capability(model?.tools)}</dd>
            </div>
          </dl>
          {model?.tools == null && (
            <label className="cn-confirm">
              <input
                type="checkbox"
                checked={Boolean(cfg.supportsTools)}
                onChange={(e) => change({ supportsTools: e.target.checked })}
              />
              Подтверждаю, что модель поддерживает вызов инструментов
            </label>
          )}
        </section>
      )}
      <Generation
        key={cfg.model}
        cfg={cfg}
        model={model}
        remote={remote && !free}
        change={change}
      />
    </div>
  );
}

export default function Connections(props: Props) {
  const { selected, onSelect, offline, onNetwork } = props;
  return (
    <div className="cn-root">
      <div className="cn-header">
        <h1>Подключения</h1>
        <button
          className="cn-control"
          role="switch"
          aria-checked={offline}
          aria-label="Офлайн-режим"
          onClick={() => onNetwork(!offline)}
        >
          {offline ? <WifiOff /> : <Wifi />} Офлайн-режим{" "}
          <span className="cn-toggle" aria-hidden />
        </button>
      </div>
      <div className="cn-layout">
        <nav className="cn-nav" aria-label="Провайдеры">
          {groups.map(([group, members], index) => (
            <div key={group}>
              <div className="cn-caption">
                {index === 0 ? <Cpu /> : index === 1 ? <Server /> : <Cloud />}
                {group}
              </div>
              {members.map((provider) => (
                <button
                  key={provider}
                  aria-current={provider === selected ? "page" : undefined}
                  onClick={() => onSelect(provider)}
                >
                  {providers[provider]}
                  {provider === selected && <ChevronRight />}
                </button>
              ))}
            </div>
          ))}
        </nav>
        <label className="cn-compact">
          <Network />
          Провайдер
          <select
            value={selected}
            onChange={(e) => onSelect(e.target.value as Provider)}
          >
            {groups.map(([g, ps]) => (
              <optgroup key={g} label={g}>
                {ps.map((p) => (
                  <option key={p} value={p}>
                    {providers[p]}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <Connection key={selected} {...props} />
      </div>
    </div>
  );
}
