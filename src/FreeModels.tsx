import { useEffect, useState } from "react";
import {
  ArrowUpRight,
  Check,
  ChevronRight,
  KeyRound,
  RefreshCw,
  Search,
  ShieldCheck,
  Wifi,
  WifiOff,
} from "lucide-react";
import {
  freeProviders,
  num,
  providers,
  rpc,
  when,
  type Config,
  type Configs,
  type FreeProvider,
  type Model,
  type Provider,
  type RateLimit,
  type RouterQuota,
} from "./api";
import "./connections.css";
import "./freeModels.css";

type Props = {
  configs: Configs;
  selected: Provider;
  models: Partial<Record<Provider, Model[]>>;
  discover: (cfg: Config) => Promise<Model[]>;
  offline: boolean;
  busy: boolean;
  groqLimits: Record<string, { at: number; limit: RateLimit }>;
  routerQuota?: RouterQuota & { at: number };
  refreshRouterQuota: () => Promise<void>;
  enableNetwork: () => void;
  configure: (provider: FreeProvider) => void;
  choose: (provider: FreeProvider, id: string) => void;
};

function available(left: number | null, total: number | null) {
  if (left == null) return "Нет данных";
  return num(left, 0) + (total == null ? "" : " из " + num(total, 0));
}

function Catalog({
  provider,
  configs,
  selected,
  models,
  groqLimits,
  routerQuota,
  refreshRouterQuota,
  offline,
  busy,
  configure,
  discover,
  choose,
}: Props & { provider: FreeProvider }) {
  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [keyError, setKeyError] = useState("");
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const quota = hasKey ? routerQuota : undefined;
  const [quotaError, setQuotaError] = useState("");
  const router = provider === "openrouter";
  const list = models[provider];
  const term = query.trim().toLowerCase();
  const matches = list?.filter(
    (m) => !term || (m.name + " " + m.id).toLowerCase().includes(term),
  );
  const locked =
    loading || offline || (!router && !hasKey) || (hasKey == null && !keyError);
  useEffect(() => {
    let active = true;
    rpc<{ hasKey: boolean }>("ai.key", { provider })
      .then((result) => {
        if (active) setHasKey(result.hasKey);
      })
      .catch((e) => {
        if (active) setKeyError(String(e));
      });
    return () => {
      active = false;
    };
  }, [provider]);

  async function refresh() {
    if (locked) return;
    setLoading(true);
    setError("");
    setQuotaError("");
    const catalog = discover(configs[provider]).catch((e) =>
      setError(String(e)),
    );
    const usage =
      router && hasKey
        ? refreshRouterQuota().catch((e) => setQuotaError(String(e)))
        : undefined;
    await Promise.all([catalog, usage]);
    setLoading(false);
  }

  return (
    <>
      <div className="cn-row free-account">
        <div>
          <h2>
            {router ? "Бесплатные варианты OpenRouter" : "Тариф Groq Free"}
          </h2>
          <p className="cn-note">
            {router
              ? "В списке только модели с нулевой ценой. При исчерпании лимита платные модели не подключаются."
              : "Бесплатно только для организаций на тарифе Free. На других тарифах за запросы может взиматься плата."}
          </p>
        </div>
        <div className="free-key">
          <button
            className="cn-control"
            disabled={busy}
            onClick={() => configure(provider)}
          >
            <KeyRound />
            Настроить ключ
          </button>
          {hasKey && (
            <span className="cn-status">
              <ShieldCheck /> Ключ сохранён
            </span>
          )}
        </div>
      </div>
      {keyError && (
        <p role="alert" className="cn-failure">
          {keyError}
        </p>
      )}
      <section className="free-limits" aria-label="Лимиты провайдера">
        <div>
          <span>Запросы в минуту</span>
          <strong className="mono">{router ? "20" : "10"}</strong>
        </div>
        <div>
          <span>Запросы в сутки</span>
          <strong className="mono">
            {router
              ? quota?.limit == null
                ? "50"
                : num(quota.limit, 0)
              : "100"}
          </strong>
        </div>
        {router ? (
          <div>
            <span>Осталось на сутки</span>
            <strong className="mono">
              {quota?.remaining != null ? num(quota.remaining, 0) : "—"}
            </strong>
          </div>
        ) : (
          <>
            <div>
              <span>Токены в минуту</span>
              <strong className="mono">{num(8000, 0)}</strong>
            </div>
            <div>
              <span>Токены в сутки</span>
              <strong className="mono">{num(200000, 0)}</strong>
            </div>
          </>
        )}
      </section>
      <div className="cn-row free-source" aria-live="polite">
        <p className="cn-note">
          {router
            ? quota?.remaining != null
              ? "Остаток по данным OpenRouter на " +
                when(quota.at) +
                (quota.limit == null
                  ? ". Суточный лимит указан для базового тарифа."
                  : ". Для проверки обновите модели.")
              : quota
                ? "OpenRouter не сообщил остаток по ключу. Лимиты зависят от аккаунта."
                : "Базовые лимиты могут отличаться от ваших. " +
                  (hasKey
                    ? "Обновите модели для проверки квоты."
                    : "Для проверки квоты и чата нужен ключ.")
            : "Стандартные лимиты Free. Остаток для каждой модели берётся из её последнего ответа в этом сеансе."}
        </p>
        {!router && (
          <button
            className="cn-link"
            disabled={offline}
            onClick={() =>
              void rpc("groq.limits").catch((e) => setError(String(e)))
            }
          >
            Лимиты организации <ArrowUpRight />
          </button>
        )}
      </div>
      {quotaError && (
        <p role="alert" className="cn-failure">
          Не удалось проверить квоту. {quotaError}
        </p>
      )}
      <div className="cn-row free-tools">
        <h3>Модели {matches && <span>{matches.length}</span>}</h3>
        {Boolean(list?.length) && (
          <label className="free-search">
            <Search />
            <input
              type="search"
              aria-label="Поиск моделей"
              placeholder="Поиск по названию или ID"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
        )}
        <button
          className="cn-control primary"
          disabled={locked}
          onClick={() => void refresh()}
        >
          <RefreshCw className={loading ? "cn-spin" : ""} />
          Обновить модели
        </button>
      </div>
      {error && (
        <p role="alert" className="cn-failure">
          {error}
          {list?.length ? " Показан предыдущий список." : ""}
        </p>
      )}
      <div aria-busy={loading}>
        {!matches?.length ? (
          <p className="free-empty" role="status">
            {loading
              ? "Загружаем каталог…"
              : offline
                ? "Для загрузки каталога разрешите доступ к сети."
                : !router && !hasKey
                  ? "Сохраните ключ Groq, затем нажмите «Обновить модели»."
                  : error
                    ? "Повторите попытку после устранения ошибки."
                    : !list
                      ? "Нажмите «Обновить модели», чтобы получить каталог " +
                        providers[provider] +
                        (router ? " без ключа." : ".")
                      : !list.length
                        ? "Провайдер не вернул доступных бесплатных моделей."
                        : "Совпадений нет. Измените запрос."}
          </p>
        ) : (
          <ul className="free-list">
            {matches.map((m) => {
              const entry = !router && hasKey ? groqLimits[m.id] : undefined;
              const active =
                selected === provider && configs[provider].model === m.id;
              return (
                <li key={m.id}>
                  <div>
                    <div className="free-name">
                      <b>{m.name || m.id}</b>
                      {active && <Check aria-label="Выбрана" />}
                    </div>
                    {m.name && m.name !== m.id && (
                      <p className="mono">{m.id}</p>
                    )}
                    {m.id === "openrouter/free" && (
                      <p>Автоматический выбор среди бесплатных моделей</p>
                    )}
                    {entry && (
                      <p className="free-balance">
                        Осталось на {when(entry.at)} · запросов на сутки{" "}
                        {available(
                          entry.limit.requestsRemaining,
                          entry.limit.requestsLimit,
                        )}{" "}
                        · токенов на минуту{" "}
                        {available(
                          entry.limit.tokensRemaining,
                          entry.limit.tokensLimit,
                        )}
                      </p>
                    )}
                  </div>
                  <div className="free-spec">
                    <span>
                      {m.context
                        ? num(m.context, 0, " ток.")
                        : "Контекст неизвестен"}
                    </span>
                    <span>
                      {[m.vision && "Изображения", m.tools && "Инструменты"]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </div>
                  <button
                    className="cn-control"
                    disabled={!hasKey || busy || offline || loading}
                    onClick={() => choose(provider, m.id)}
                    title={
                      !hasKey
                        ? "Сохраните ключ для чата"
                        : offline
                          ? "Разрешите сеть для чата"
                          : undefined
                    }
                  >
                    В чат <ChevronRight />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </>
  );
}

export default function FreeModels(props: Props) {
  const [provider, setProvider] = useState<FreeProvider>(
    props.selected === "groq" ? "groq" : "openrouter",
  );
  return (
    <div className="cn-root free-models">
      <div className="cn-header">
        <h1>Бесплатные модели</h1>
        {props.offline ? (
          <button className="cn-control" onClick={props.enableNetwork}>
            <WifiOff />
            Разрешить сеть
          </button>
        ) : (
          <span className="cn-status">
            <Wifi /> Сеть разрешена
          </span>
        )}
      </div>
      <div className="free-content">
        <div className="free-tabs" role="group" aria-label="Облачный провайдер">
          {freeProviders.map((p) => (
            <button
              key={p}
              aria-pressed={p === provider}
              onClick={() => setProvider(p)}
            >
              {providers[p]}
            </button>
          ))}
        </div>
        <Catalog key={provider} provider={provider} {...props} />
      </div>
    </div>
  );
}
