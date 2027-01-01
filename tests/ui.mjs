import { chromium } from "playwright";
import fs from "node:fs/promises";
import assert from "node:assert/strict";
import path from "node:path";
const bin = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
const browser = await chromium.launch({ executablePath: bin, headless: true });
const errors = [];
const page = await browser.newPage({ viewport: { width: 1366, height: 840 } });
page.setDefaultTimeout(5000);
page.on("pageerror", (err) => {
  errors.push(err.message);
  console.error(err.message);
});
const dialogs = [];
let allowDialog = true;
page.on("dialog", (d) => {
  dialogs.push(d.message());
  return allowDialog ? d.accept() : d.dismiss();
});
const snaps = ".local/screens";
await fs.mkdir(snaps, { recursive: true });
const shot = (name) => page.screenshot({ path: snaps + "/" + name + ".png" });
try {
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== "http://localhost:5173") {
      errors.push(url.origin);
      return route.abort();
    }
    const name = url.pathname === "/" ? "/index.html" : url.pathname;
    return route.fulfill({ path: path.join(process.cwd(), "dist", name) });
  });
  const retryPrompt = "Сколько минут в двух часах?";
  const prefix = "Расчёт\n\n~~~text\n2 ";
  const middle = "× 60 =";
  const ending = " 120\n~~~";
  const fakeKey = "nvapi-offline-test-placeholder";
  await page.addInitScript(
    ({ prompt, prefix, middle, ending, fakeKey }) => {
      let key = 0,
        callbacks = {},
        events = {},
        db = { chat: {}, project: {}, run: {}, settings: {}, offline: true };
      const continuing = location.search === "?continue";
      if (location.search === "?nvidia") {
        window.__nvidiaFixture = {
          db,
          hasKey: false,
          leaked: false,
          catalogs: [],
          chats: [],
        };
      }
      if (location.search === "?free") {
        window.__freeFixture = {
          db,
          keys: { openrouter: false, groq: false },
          catalogs: [],
          usage: [],
          chats: [],
          leaked: false,
        };
      }
      const access = location.search === "?access";
      const fullWindow = location.search === "?context";
      if (fullWindow || access || location.search === "?retry" || continuing) {
        const path = "C:\\models\\Reasoner.gguf";
        const config = {
          provider: "builtin",
          model: "Reasoner",
          baseUrl: "",
          context: 8192,
          maxTokens: fullWindow ? 100000 : 2048,
          reasoning: "on",
        };
        db.settings.main = {
          current: "saved",
          provider: "builtin",
          active: path,
          configs: { builtin: config },
          generations: { [path]: { ...config } },
          profiles: { [path]: { backend: "cpu", context: 8192, layers: 0 } },
          local: [
            {
              path,
              name: config.model,
              contextMax: 1048576,
              size: 1024 ** 3,
              estimate: 2 * 1024 ** 3,
            },
          ],
        };
        const at = Date.now() - 60000;
        db.chat.saved = {
          id: "saved",
          at,
          title: "Незавершённый ответ",
          messages: [
            { id: "question", at, role: "user", content: prompt },
            {
              id: "partial",
              at,
              role: "assistant",
              model: config.model,
              content: continuing || fullWindow ? prefix : "",
              reasoning: "Сначала переведу часы в минуты…",
              truncated: true,
              stats: fullWindow
                ? { inputTokens: 5694, outputTokens: 2498, context: 8192 }
                : { outputTokens: 2048 },
            },
          ],
        };
        window.__retryFixture = {
          db,
          calls: [],
          engine: {
            state: "ready",
            model: config.model,
            path,
            context: config.context,
            profile: { backend: "cpu", context: 8192, layers: 0 },
            layers: 0,
            backend: "cpu",
            log: [],
          },
        };
      }
      window.__access = { reads: 0, web: [], writes: 0, db };
      const folder = {
        dir: "C:\\test",
        settings: db.settings,
        scans: 0,
        watched: 0,
        imports: 0,
        drop: (paths) =>
          events["tauri://drag-drop"]({
            payload: { paths, position: { x: 200, y: 200 } },
          }),
        models: [],
      };
      window.__modelFolderFixture = folder;
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => {},
      };
      window.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main" },
        },
        transformCallback(f) {
          callbacks[++key] = f;
          return key;
        },
        unregisterCallback() {},
        async invoke(cmd, { op, data, event, handler }) {
          if (cmd === "plugin:event|listen") {
            events[event] = callbacks[handler];
            return handler;
          }
          if (cmd !== "rpc") return;
          const nv = window.__nvidiaFixture;
          if (nv && op !== "ai.key" && JSON.stringify(data)?.includes(fakeKey))
            nv.leaked = true;
          const free = window.__freeFixture;
          const freeProvider = free && Object.hasOwn(free.keys, data?.provider);
          if (
            free &&
            op !== "ai.key" &&
            JSON.stringify(data)?.includes(fakeKey)
          )
            free.leaked = true;
          switch (op) {
            case "db.read":
              return structuredClone(db);
            case "db.samples":
              return [];
            case "db.save":
              db[data.kind][data.id] = data.value;
              return null;
            case "db.remove":
              delete db[data.kind][data.id];
              return null;
            case "monitor":
              return { at: Date.now() };
            case "engine.load":
              if (!fullWindow) throw Error("Unexpected load");
              window.__retryFixture.lastLoad = structuredClone(data);
              return Object.assign(window.__retryFixture.engine, {
                context: data.context,
                profile: {
                  backend: data.backend,
                  context: data.context,
                  layers: data.layers,
                  threads: data.threads,
                },
                layers: data.layers,
              });
            case "engine.status":
              return (
                window.__retryFixture?.engine ?? { state: "idle", log: [] }
              );
            case "pick":
              if (data.kind === "project") return "C:\\sample";
              if (data.kind === "models") return folder.dir;
              throw Error("Unexpected picker: " + data.kind);
            case "ws.context":
              window.__access.reads++;
              return {
                paths: ["app.ts", "private.ts"],
                files: [
                  { path: "app.ts", text: "source_119", partial: false },
                  { path: "private.ts", text: "hidden_222", partial: true },
                ],
                truncated: true,
              };
            case "ws.tree":
              return { items: [], truncated: false };
            case "ws.read":
              return { path: data.path, original: null };
            case "ws.apply":
              window.__access.writes++;
              throw Error("Unexpected write");
            case "engine.webFile":
              window.__access.web.push(data.url);
              if (db.offline) throw Error("offline");
              return {
                name: "example.org/sample.md",
                content: "public_777 and tail_888",
              };
            case "engine.scan":
              if (data.path) {
                folder.imports++;
                return {
                  dir: "C:\\drop",
                  models: [
                    {
                      name: "Dropped",
                      path: "C:\\drop\\Dropped-00001-of-00002.gguf",
                      parts: 2,
                      size: 1024 ** 3,
                      estimate: 2 * 1024 ** 3,
                    },
                  ],
                };
              }
              if (!data?.dir) return { dir: "C:\\library", models: [] };
              if (data.dir !== folder.dir)
                throw Error("Unexpected model folder: " + data.dir);
              folder.scans++;
              if (data.watch === true) folder.watched++;
              return {
                dir: folder.dir,
                models:
                  data.watch === true ? structuredClone(folder.models) : [],
                rejected: [],
              };
            case "engine.recommend":
              if (fullWindow) window.__retryFixture.requested = data.context;
              return {
                hardware: { cores: 4, logical: 8, cuda: true },
                profile: {
                  backend: "mixed",
                  layers: 6,
                  threads: 4,
                  context: fullWindow ? data.context : 4096,
                },
                ram: 1024 ** 3,
                vram: 512 * 1024 ** 2,
                kv: 128 * 1024 ** 2,
              };
            case "engine.estimate":
              return {
                cpu: "Test",
                cores: 4,
                logical: 8,
                cuda: true,
                quant: "Q4_K_M",
                arch: "llama",
                totalRam: 16 * 1024 ** 3,
                totalVram: 4 * 1024 ** 3,
                ramReserve: 1024 ** 3,
                vramReserve: 512 * 1024 ** 2,
                maxGpu: 6,
                mixedLayers: 6,
                backend: data.backend,
                blocked:
                  data.backend === "gpu" ||
                  (fullWindow && data.context > 100000),
                canOverride: fullWindow && data.context > 100000,
                alternative:
                  fullWindow && data.context > 100000 && data.suggestAlternative
                    ? {
                        requested: data.context,
                        reduced: true,
                        modelLimit: 1048576,
                        profile: {
                          backend: "mixed",
                          layers: 4,
                          threads: 4,
                          context: 65536,
                        },
                        hardware: { cores: 4, logical: 8, cuda: true },
                        ram: 1e9,
                        vram: 1e9,
                        kv: 1e8,
                      }
                    : undefined,
                ram: 1024 ** 3,
                vram: 0,
                freeRam: 8 * 1024 ** 3,
                freeVram: 4 * 1024 ** 3,
                kv: 128 * 1024 ** 2,
                contextMax: 8192,
                totalLayers: 16,
                layers: data.layers ?? 0,
                warning:
                  data.backend === "gpu"
                    ? "Не хватает VRAM"
                    : fullWindow && data.context > 100000
                      ? "Экспериментальное расширение"
                      : null,
              };
            case "ai.key":
              if (freeProvider) {
                if ("key" in data)
                  free.keys[data.provider] = data.key === fakeKey;
                return { hasKey: free.keys[data.provider] };
              }
              if (nv && data.provider === "nvidia") {
                if ("key" in data) nv.hasKey = data.key === fakeKey;
                return { hasKey: nv.hasKey };
              }
              return { hasKey: false };
            case "ai.usage":
              if (free) free.usage.push(data.provider);
              if (
                db.offline ||
                data.provider !== "openrouter" ||
                !free?.keys.openrouter
              )
                throw Error("Unexpected quota request");
              return { limit: 50, remaining: 37 };
            case "ai.models":
              if (freeProvider) {
                free.catalogs.push(data.provider);
                const groq = data.provider === "groq";
                if (db.offline || (groq && !free.keys.groq))
                  throw Error("Catalog unavailable");
                return {
                  models: groq
                    ? [
                        {
                          id: "openai/gpt-oss-20b",
                          name: "GPT OSS",
                          context: 131072,
                          tools: true,
                          vision: false,
                        },
                      ]
                    : [
                        { id: "openrouter/free", name: "Free Router" },
                        {
                          id: "vendor/test-chat:free",
                          name: "Sample Model",
                          context: 8192,
                          tools: true,
                          vision: false,
                        },
                      ],
                };
              }
              if (nv && data.provider === "nvidia") {
                nv.catalogs.push(structuredClone(data));
                if (db.offline) throw Error("NVIDIA unavailable");
                return {
                  models: [
                    { id: "vendor/test-model", name: "First" },
                    { id: "nvidia/test-chat", name: "Second", context: 8192 },
                  ],
                };
              }
              return {
                models:
                  data.provider === "ollama"
                    ? [
                        {
                          id: "fixture-local",
                          name: "fixture-local",
                          tools: true,
                        },
                      ]
                    : [],
              };
            case "ai.chat":
              if (
                access ||
                (nv && data.messages.at(-1).content.includes("source_119"))
              ) {
                if (access)
                  window.__retryFixture.calls.push(structuredClone(data));
                else nv.chats.push(structuredClone(data));
                if (data.messages.at(-1).content.includes("ordinary snippet"))
                  return {
                    text: "```js\nconsole.log(42)\n```",
                    stats: { outputTokens: 10 },
                    edits: [],
                  };
                const block = (path) =>
                  [
                    "```blackcore-edit",
                    JSON.stringify({ path, content: "new text" }),
                    "```",
                  ].join("\n");
                return {
                  text: [
                    block("result.txt"),
                    block("../escape"),
                    block("private.ts"),
                  ].join("\n"),
                  stats: { outputTokens: 20 },
                  edits: [],
                  truncated: data.messages.at(-1).content.includes("cut-short"),
                };
              }
              if (free) {
                free.chats.push(structuredClone(data));
                if (db.offline || !free.keys[data.provider])
                  throw Error("Cloud chat unavailable");
                if (data.provider === "groq")
                  return {
                    text: "Ответ Groq",
                    stats: {
                      outputTokens: 10,
                      rateLimit: {
                        requestsLimit: 100,
                        requestsRemaining: 77,
                        tokensLimit: 8000,
                        tokensRemaining: 6789,
                      },
                    },
                    edits: [],
                  };
              }
              if (nv) {
                nv.chats.push(structuredClone(data));
                if (db.offline || !nv.hasKey) throw Error("NVIDIA unavailable");
              }
              window.__retryFixture?.calls.push(structuredClone(data));
              if (continuing) {
                const attempt = window.__retryFixture.calls.length;
                if (attempt === 1) throw Error("Не удалось продолжить ответ");
                const text = attempt === 2 ? middle : ending;
                events.delta({ payload: { id: data.id, text } });
                // Pause before the final result so the test can inspect the stream.
                if (attempt === 2)
                  await new Promise((resolve) => {
                    window.__releaseChunk = resolve;
                  });
                return {
                  text,
                  stats: { outputTokens: 4 },
                  truncated: attempt === 2,
                  edits: [],
                };
              }
              events.delta({
                payload: { id: data.id, text: "Тестовый ответ" },
              });
              return {
                text: "Тестовый ответ\\n\\n~~~js\\nconst x = 1\\n~~~".replaceAll(
                  "\\n",
                  "\n",
                ),
                stats: { outputTokens: 20 },
                edits: [],
              };
            case "network":
              db.offline = data.offline;
              return data.offline;
            default:
              throw Error(op);
          }
        },
      };
    },
    { prompt: retryPrompt, prefix, middle, ending, fakeKey },
  );
  await page.goto("http://localhost:5173");
  await page.waitForLoadState("networkidle");
  await shot("home");
  console.log((await page.locator("body").innerText()).slice(0, 600));
  const button = (name) => page.getByRole("button", { name, exact: true });
  await page.locator(".nav button").nth(0).click();
  await shot("library");
  await button("Папка").click();
  await page.waitForFunction(() => {
    const f = window.__modelFolderFixture;
    return f.scans > 0 && f.settings.modelFolders?.dirs?.includes(f.dir);
  });
  const libraryRows = page.locator(".liblist .item");
  assert.equal(await libraryRows.count(), 0);
  const refreshFolder = async (present) => {
    const previous = await page.evaluate((present) => {
      const f = window.__modelFolderFixture;
      const previous = f.watched;
      f.models = present
        ? [
            {
              path: f.dir + "\\Fixture-00001-of-00002.gguf",
              name: "Fixture",
              parts: 2,
              size: 512 * 1024 ** 2,
              estimate: 1024 ** 3,
              contextMax: 8192,
              totalLayers: 16,
            },
          ]
        : [];
      window.dispatchEvent(new Event("focus"));
      return previous;
    }, present);
    await page.waitForFunction(
      (count) => window.__modelFolderFixture.watched > count,
      previous,
      { timeout: 2000 }, // The 3.5 s polling interval must not mask a missing focus handler.
    );
  };
  await refreshFolder(true);
  const splitInfo = page.getByText("Файлов GGUF в наборе — 2");
  await splitInfo.waitFor();
  assert.equal(await libraryRows.count(), 1);
  assert.equal(await libraryRows.locator(".ell").innerText(), "Fixture");
  await button("Только видеопамять (GPU)").click();
  await button("Выбрать смешанный режим").waitFor();
  assert.ok(await button("Загрузить").isDisabled());
  await button("Выбрать смешанный режим").click();
  const slider = page.getByRole("slider", { name: "Слоёв на GPU" });
  await slider.press("ArrowRight");
  assert.equal(await slider.inputValue(), "7");
  await button("Автоподбор настроек").click();
  await button("Применить").waitFor();
  assert.equal(await slider.inputValue(), "7");
  assert.equal(await page.locator(".advanced").getAttribute("open"), null);
  await button("Применить").click();
  assert.equal(await slider.inputValue(), "6");
  await page.waitForFunction(() =>
    Object.values(window.__modelFolderFixture.settings.main.profiles).some(
      (v) => v.threads === 4 && v.layers === 6,
    ),
  );
  await page.locator(".advanced summary").click();
  assert.equal(await page.getByLabel("Потоки CPU").inputValue(), "4");
  await button("Только оперативная память (CPU)").click();
  assert.equal(await slider.count(), 0);
  console.log(
    "PASS. GPU preflight, mixed slider, recommendation preview, explicit apply, CPU.",
  );
  await refreshFolder(false);
  await splitInfo.waitFor({ state: "detached" });
  await libraryRows.waitFor({ state: "detached" });
  assert.deepEqual(
    await page.evaluate(
      () => window.__modelFolderFixture.settings.modelFolders.dirs,
    ),
    ["C:\\test"],
  );
  console.log(
    "PASS. Empty model folder saved, split GGUF added and removed on focus.",
  );
  await page.evaluate(() =>
    window.__modelFolderFixture.drop([
      "C:\\drop\\Dropped-00002-of-00002.gguf",
      "C:\\drop\\Dropped-00001-of-00002.gguf",
    ]),
  );
  await libraryRows.waitFor();
  assert.equal(await libraryRows.count(), 1);
  assert.equal(await libraryRows.locator(".ell").innerText(), "Dropped");
  assert.equal(
    await page.evaluate(() => window.__modelFolderFixture.imports),
    1,
  );
  console.log("PASS. Dropping both parts in reverse order imports just once.");
  await page.locator(".nav button").nth(1).click();
  await shot("connections");
  await page.locator(".nav button").nth(2).click();
  await shot("monitor");
  await page.locator(".back").click();
  await page.locator(".topmodel").click();
  await page.getByText("fixture-local", { exact: true }).click();
  await page.locator(".composer textarea").fill("Тест интерфейса");
  await page.locator(".composer textarea").press("Enter");
  await page.locator(".snippet").waitFor();
  await page.getByTitle("Панель проекта").click();
  await shot("chat");
  await page.getByTitle("Панель проекта").click();
  const input = page.locator(".composer textarea");
  await input.fill("Черновик");
  await page.locator("article.user").hover();
  await page.getByTitle("Редактировать", { exact: true }).click();
  assert.equal(await input.inputValue(), "Тест интерфейса");
  assert.ok(
    await page.locator(".assistant .msgtools button").last().isDisabled(),
  );
  await page.locator(".composeWrap > .spread button").click();
  assert.equal(await input.inputValue(), "Черновик");
  await input.fill("");
  await page.getByTitle("Действия с чатом").first().click();
  await page.getByTitle("Переименовать").click();
  await page.keyboard.press("Control+n");
  assert.equal(await page.locator(".history .navline").count(), 1);
  await page.locator(".pop input").fill("Диалог после переименования");
  await button("Сохранить").click();
  assert.ok(
    await page
      .getByText("Диалог после переименования", { exact: true })
      .isVisible(),
  );
  await page.locator(".create").click();
  await page.locator(".search input").fill("Тест интерфейса");
  assert.equal(await page.locator(".history .navline").count(), 1);
  await page.setViewportSize({ width: 840, height: 580 });
  await shot("small");
  await page.getByTitle("Панель проекта").click();
  await page.locator(".right").waitFor();
  assert.ok(await page.locator(".sidebar").isHidden());
  await input.fill("Проверка отправки при открытой панели");
  const panel = await page.locator(".right").boundingBox();
  const composer = await page.locator(".composer").boundingBox();
  assert.ok(panel && composer && composer.x + composer.width <= panel.x);
  await page.getByTitle("Отправить", { exact: true }).click({ trial: true });
  await shot("small-panel");
  await page.keyboard.press("Control+k");
  await page.locator(".search input:focus").waitFor();
  assert.ok(await page.locator(".right").isHidden());
  assert.equal(
    await page.locator(".search input").inputValue(),
    "Тест интерфейса",
  );
  assert.equal(
    await input.inputValue(),
    "Проверка отправки при открытой панели",
  );
  for (const i of [0, 1, 2, 3]) {
    await page.locator(".nav button").nth(i).click();
    assert.equal(
      await page
        .locator("main")
        .evaluate((el) => el.scrollWidth - el.clientWidth),
      0,
    );
  }
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Frontend navigation, mocked IPC, dialog, markdown, code, rename, search and small widths.",
  );

  await page.setViewportSize({ width: 1366, height: 840 });
  await page.goto("http://localhost:5173/?retry");
  const retry = button("Повторить без рассуждений");
  const resume = button("Продолжить ответ");
  await retry.waitFor();
  assert.equal(await resume.count(), 0);
  assert.equal(
    await page.evaluate(() => window.__retryFixture.calls.length),
    0,
  );
  await retry.click();
  await page.locator("article.assistant .snippet").waitFor();
  assert.equal(await page.locator("article.user").count(), 1);
  assert.equal(await page.locator("article.assistant").count(), 1);
  assert.equal(await retry.count(), 0);

  // Persist the current in-memory settings before checking both profiles.
  await page.getByTitle("Панель проекта").click();
  await page.waitForFunction(
    () => window.__retryFixture.db.settings.main.panel,
  );
  const { calls, db, engine } = await page.evaluate(
    () => window.__retryFixture,
  );
  assert.equal(calls.length, 1);
  const [request] = calls;
  assert.equal(request.provider, "builtin");
  assert.equal(request.model, engine.model);
  assert.equal(request.session, "saved");
  assert.equal(request.reasoning, "off");
  assert.equal(request.maxTokens, 2048);
  assert.deepEqual(
    request.messages
      .filter((m) => m.role !== "system")
      .map((m) => [m.role, m.content]),
    [["user", retryPrompt]],
  );
  assert.equal(db.settings.main.configs.builtin.reasoning, "on");
  assert.equal(db.settings.main.generations[engine.path].reasoning, "on");
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Retry without reasoning applies only to one builtin request.",
  );

  await page.goto("http://localhost:5173/?continue");
  await resume.waitFor();
  assert.equal(await retry.count(), 0);
  await input.fill("Черновик");
  assert.ok(await resume.isDisabled());
  await input.fill("");
  const checkSaved = async (count, content, truncated) => {
    await page.waitForFunction((count) => {
      const { calls, db } = window.__retryFixture;
      return calls.length === count && !db.chat.saved.messages.at(-1).pending;
    }, count);
    const messages = await page.evaluate(
      () => window.__retryFixture.db.chat.saved.messages,
    );
    assert.equal(messages.length, 2);
    assert.equal(messages[0].content, retryPrompt);
    assert.equal(messages[1].role, "assistant");
    assert.equal(messages[1].content, content);
    assert.equal(!!messages[1].truncated, truncated);
  };
  await checkSaved(0, prefix, true);
  await resume.click();
  await checkSaved(1, prefix, true);
  await resume.click();
  const code = page.locator("article.assistant .snippet pre code");
  await code.filter({ hasText: "2 × 60 =" }).waitFor();
  assert.equal(await code.textContent(), "2 × 60 =");
  await page.evaluate(() => window.__releaseChunk());
  await checkSaved(2, prefix + middle, true);
  await resume.click();
  await checkSaved(3, prefix + middle + ending, false);
  await resume.waitFor({ state: "detached" });
  assert.equal(await code.textContent(), "2 × 60 = 120");
  assert.equal(await page.locator("article.assistant").count(), 1);
  assert.equal(await page.locator("article.user").count(), 1);
  const resumed = await page.evaluate(() => window.__retryFixture);
  assert.equal(resumed.calls.length, 3);
  for (const [i, request] of resumed.calls.entries()) {
    assert.equal(request.provider, "builtin");
    assert.equal(request.model, resumed.engine.model);
    assert.equal(request.session, "saved");
    assert.equal(request.continueFinalMessage, true);
    assert.equal(request.tools, false);
    assert.deepEqual(
      request.messages
        .filter((m) => m.role !== "system")
        .map((m) => [m.role, m.content]),
      [
        ["user", retryPrompt],
        ["assistant", i === 2 ? prefix + middle : prefix],
      ],
    );
  }
  const saved = resumed.db.settings.main;
  assert.equal(saved.configs.builtin.reasoning, "on");
  assert.equal(saved.generations[resumed.engine.path].reasoning, "on");
  assert.equal(saved.configs.builtin.maxTokens, 2048);
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Continuations preserve one reply across errors and limits.",
  );

  await page.goto("http://localhost:5173/?context");
  const enlarge = button("Увеличить контекст");
  await enlarge.waitFor();
  assert.equal(await resume.count(), 0);
  assert.ok(
    (await page.locator("main").textContent()).includes(
      "Окно контекста заполнено",
    ),
  );
  await enlarge.click();
  const contextField = page.getByLabel("Контекст, токенов", { exact: true });
  assert.equal(await contextField.inputValue(), "8192");
  await button("Проверить 100 000").click();
  await button("Применить").waitFor();
  assert.equal(
    await page.evaluate(() => window.__retryFixture.requested),
    100000,
  );
  assert.equal(await contextField.inputValue(), "8192");
  await button("Применить").click();
  assert.equal(await contextField.inputValue(), "100000");
  await button("Автоподбор настроек").click();
  await button("Применить").waitFor();
  assert.equal(
    await page.evaluate(() => window.__retryFixture.requested),
    100000,
  );
  await page.waitForFunction(
    () =>
      window.__retryFixture.db.settings.main.profiles[
        window.__retryFixture.engine.path
      ].context === 100000,
  );
  assert.equal(
    await page.evaluate(() => window.__retryFixture.engine.context),
    8192,
  );
  console.log(
    "PASS. Full context, 100k preview, explicit apply, persisted target, running model unchanged.",
  );

  await contextField.fill("1500001");
  await contextField.blur();
  const decline = button("Оставить мой размер");
  await decline.waitFor();
  await button("Применить рекомендацию").waitFor();
  await shot("manual-context-warning");
  assert.equal(await contextField.inputValue(), "1500001");
  await decline.click();
  assert.equal(await page.locator(".advice").count(), 0);
  assert.equal(await contextField.inputValue(), "1500001");
  const customLoad = button("Перезагрузить с моим размером");
  allowDialog = false;
  await customLoad.click();
  assert.match(dialogs.at(-1), /Экспериментальное расширение/);
  assert.equal(
    await page.evaluate(() => window.__retryFixture.lastLoad),
    undefined,
  );
  assert.equal(await contextField.inputValue(), "1500001");
  allowDialog = true;
  await customLoad.click();
  await page.waitForFunction(
    () => window.__retryFixture.engine.context === 1500001,
  );
  const manual = await page.evaluate(() => window.__retryFixture);
  assert.equal(manual.lastLoad.confirmedContext, 1500001);
  assert.equal(
    manual.db.settings.main.profiles[manual.engine.path].confirmedContext,
    undefined,
  );
  await button("В чат").click();
  await resume.waitFor();
  assert.equal(await enlarge.count(), 0);
  console.log(
    "PASS. Arbitrary manual window, decline smaller suggestion, cancel, one-time consent and resume.",
  );

  await page.goto("http://localhost:5173/?access");
  const fixture = () => page.evaluate(() => window.__retryFixture);
  const accessState = () => page.evaluate(() => window.__access);
  await input.fill("Создай result.txt по app.ts");
  await button("Выбрать папку").click();
  const toggle = page.getByRole("switch", {
    name: "Автоподбор файлов проекта",
  });
  await toggle.waitFor();
  assert.equal(await input.inputValue(), "Создай result.txt по app.ts");
  assert.equal(await page.locator("article").count(), 2);
  await input.press("Enter");
  await page.locator(".proposal").waitFor();
  await page.locator(".ws-proposal").waitFor();
  const firstAccess = await fixture();
  assert.equal(firstAccess.calls.length, 1);
  assert.match(firstAccess.calls[0].messages.at(-1).content, /source_119/);
  assert.equal(firstAccess.calls[0].tools, false);
  assert.ok(!JSON.stringify(firstAccess.db).includes("source_119"));
  assert.equal(firstAccess.db.chat.saved.messages.at(-1).edits.length, 1);
  assert.equal(
    firstAccess.db.chat.saved.messages.at(-1).edits[0].path,
    "result.txt",
  );
  await page.locator(".project-sources summary").click();
  await shot("access-local");
  await toggle.click();
  await page.getByTitle("План", { exact: true }).click();
  await input.fill("Создай план");
  await input.press("Enter");
  await page.waitForFunction(() => window.__retryFixture.calls.length === 2);
  assert.doesNotMatch(
    JSON.stringify((await fixture()).calls[1]),
    /source_119|hidden_222/,
  );
  assert.equal((await fixture()).db.chat.saved.messages.at(-1).edits.length, 0);
  assert.equal((await accessState()).reads, 1);
  await page.getByTitle("Агент", { exact: true }).click();
  await input.fill("cut-short");
  await input.press("Enter");
  await page.waitForFunction(() => window.__retryFixture.calls.length === 3);
  assert.equal((await fixture()).db.chat.saved.messages.at(-1).edits.length, 0);
  assert.equal((await accessState()).writes, 0);
  await input.fill("https://example.org/sample.md");
  assert.deepEqual((await accessState()).web, []);
  await button("Прочитать ссылку").click();
  await button("Разрешить сеть").waitFor();
  assert.deepEqual((await accessState()).web, []);
  await button("Разрешить сеть").click();
  await page
    .locator(".access-dialog")
    .getByRole("button", { name: "Загрузить" })
    .waitFor();
  assert.deepEqual((await accessState()).web, []);
  await page
    .locator(".access-dialog")
    .getByRole("button", { name: "Загрузить" })
    .click();
  const preview = page.getByLabel("Текст по ссылке");
  await preview.waitFor();
  await shot("access-link");
  await preview.focus();
  await preview.press("Home");
  for (let i = 0; i < 10; i++) await preview.press("Shift+ArrowRight");
  await button("Добавить фрагмент").click();
  await input.press("Enter");
  await page.waitForFunction(() => window.__retryFixture.calls.length === 4);
  const webMessage = (await fixture()).calls[3].messages.at(-1).content;
  assert.match(webMessage, /public_777/);
  assert.doesNotMatch(webMessage, /tail_888/);
  assert.deepEqual((await accessState()).web, [
    "https://example.org/sample.md",
  ]);
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Attach a folder, ephemeral snapshot, tool-free proposals, no writes, plan, truncation, link preview and excerpt.",
  );
  await input.fill("ordinary snippet");
  await input.press("Enter");
  await button("В файл").click();
  await page.getByPlaceholder("src/index.ts").fill("src/log.js");
  await button("Сравнить").click();
  await page
    .locator("dialog")
    .getByText("src/log.js", { exact: true })
    .waitFor();
  await button("Применить").waitFor();
  await page.keyboard.press("Escape");
  assert.equal((await accessState()).writes, 0);
  console.log("PASS. Plain code to project diff without automatic write.");
  await page.goto("http://localhost:5173/?nvidia");
  await page.locator(".nav button").nth(1).click();
  await button("NVIDIA API").click();
  const secret = page.locator("#cn-secret");
  const check = button("Проверить подключение");
  const offline = page.getByRole("switch", { name: "Офлайн-режим" });
  assert.equal(await secret.getAttribute("type"), "password");
  assert.ok(await button("Получить ключ NVIDIA").isDisabled());
  assert.equal(await offline.getAttribute("aria-checked"), "true");
  assert.ok(await check.isDisabled());
  assert.equal(
    await page.evaluate(() => window.__nvidiaFixture.catalogs.length),
    0,
  );
  await offline.click();
  await check.click();
  await page
    .getByLabel("Модель", { exact: true })
    .selectOption("nvidia/test-chat");
  assert.ok(await button("В чат").isDisabled());
  assert.ok(await button("Получить ключ NVIDIA").isEnabled());
  await secret.fill(fakeKey);
  await button("Сохранить").click();
  await page.getByText("Сохранён в Windows", { exact: true }).waitFor();
  assert.equal(await secret.inputValue(), "");
  assert.equal(
    await page.getByLabel("Модель", { exact: true }).inputValue(),
    "nvidia/test-chat",
  );
  assert.ok(await button("В чат").isEnabled());
  await offline.click();
  await page.locator(".back").click();
  assert.match(await page.locator(".cloudline").innerText(), /NVIDIA API/);
  await input.fill("Тест облачного чата");
  await input.press("Enter");
  await page
    .getByRole("alert")
    .filter({ hasText: /автономном режиме/ })
    .waitFor();
  await page.keyboard.press("Escape");
  const sentChats = () =>
    page.evaluate(() => window.__nvidiaFixture.chats.length);
  assert.equal(await sentChats(), 0);
  await page.getByTitle("Автономный режим", { exact: true }).click();
  await page.getByTitle("Сеть разрешена", { exact: true }).waitFor();

  // Refusing once must preserve the draft and never start a request.
  dialogs.length = 0;
  allowDialog = false;
  await input.press("Enter");
  assert.equal(dialogs.length, 1);
  assert.ok(dialogs[0].includes("nvidia/test-chat"));
  assert.equal(await input.inputValue(), "Тест облачного чата");
  assert.equal(await sentChats(), 0);
  allowDialog = true;
  await input.press("Enter");
  await page.locator("article.assistant .snippet").waitFor();
  assert.equal(dialogs.length, 2);
  const nv = await page.evaluate(() => window.__nvidiaFixture);
  assert.equal(nv.catalogs.length, 1);
  assert.equal(nv.chats.length, 1);
  assert.equal(nv.chats[0].provider, "nvidia");
  assert.equal(nv.chats[0].model, "nvidia/test-chat");
  assert.equal(nv.chats[0].cloudConfirmed, true);
  assert.equal(nv.chats[0].messages.at(-1).content, "Тест облачного чата");
  assert.equal(nv.db.settings.main.configs.nvidia.model, "nvidia/test-chat");
  assert.ok(!("key" in nv.chats[0]) && !("key" in nv.catalogs[0]));
  assert.equal(nv.leaked, false);
  assert.ok(!JSON.stringify(nv.db).includes(fakeKey));
  assert.deepEqual(errors, []);
  console.log(
    "PASS. NVIDIA API key isolation, offline mode, catalog, model and chat confirmation.",
  );

  await button("Выбрать папку").click();
  await input.fill("Создай файл");
  assert.equal((await accessState()).reads, 0);
  await button("Подобрать файлы").click();
  const selectedFile = page.getByRole("checkbox", { name: "app.ts" });
  await selectedFile.check();
  await shot("access-picker");
  await button("Добавить в чат").click();
  assert.equal(await sentChats(), 1);
  await page.getByTitle("Агент", { exact: true }).click();
  allowDialog = false;
  await input.press("Enter");
  assert.equal(await sentChats(), 1);
  allowDialog = true;
  await input.press("Enter");
  await page.locator(".proposal").waitFor();
  const sentCloud = await page.evaluate(() =>
    window.__nvidiaFixture.chats.at(-1),
  );
  assert.match(JSON.stringify(sentCloud), /source_119/);
  assert.doesNotMatch(JSON.stringify(sentCloud), /hidden_222|C:.*sample/);
  assert.equal((await accessState()).reads, 1);
  assert.equal((await accessState()).writes, 0);
  assert.equal(sentCloud.tools, false);
  console.log(
    "PASS. Cloud selected files only, separate confirmation and edits without tools.",
  );
  await page.goto("http://localhost:5173/?free");
  const free = page.locator(".free-models");
  const openFree = () =>
    page
      .locator(".nav")
      .getByText("Бесплатные модели", { exact: true })
      .click();
  const refresh = free.getByRole("button", { name: "Обновить модели" });
  const chooseFree = free.getByRole("button", { name: "В чат" });
  const search = free.getByPlaceholder("Поиск по названию или ID");
  const freeState = () => page.evaluate(() => window.__freeFixture);
  const saveKey = async (provider) => {
    await free.getByRole("button", { name: "Настроить ключ" }).click();
    await page.locator(".cn-brand h2").filter({ hasText: provider }).waitFor();
    assert.equal(await secret.getAttribute("type"), "password");
    assert.equal(await button("Ввести вручную").count(), 0);
    await secret.fill(fakeKey);
    await button("Сохранить").click();
    await page.getByText("Сохранён в Windows", { exact: true }).waitFor();
    assert.equal(await secret.inputValue(), "");
    await openFree();
    await free.getByText(provider, { exact: true }).first().click();
  };
  await openFree();
  await refresh.waitFor();
  assert.ok(await refresh.isDisabled());
  await free.getByRole("button", { name: "Разрешить сеть" }).click();
  await refresh.click({ trial: true });
  assert.deepEqual((await freeState()).catalogs, []);
  await refresh.click();
  await free.getByText("Sample Model", { exact: true }).waitFor();
  assert.ok(await chooseFree.first().isDisabled());
  assert.deepEqual((await freeState()).usage, []);
  await saveKey("OpenRouter");
  await refresh.click();
  await free
    .getByText(/\b37\b/)
    .first()
    .waitFor();
  assert.equal(await chooseFree.count(), 2);
  await search.fill("sample");
  assert.equal(await chooseFree.count(), 1);
  await search.fill("TEST-CHAT");
  assert.equal(await chooseFree.count(), 1);
  await shot("free-openrouter");
  await chooseFree.click();
  await page.locator(".cloudline").filter({ hasText: "OpenRouter" }).waitFor();
  assert.equal((await freeState()).chats.length, 0);
  await input.fill("Проверка OpenRouter");
  await input.press("Enter");
  await page.locator("article.assistant .snippet").waitFor();
  const [routerChat] = (await freeState()).chats;
  assert.equal(routerChat.provider, "openrouter");
  assert.equal(routerChat.model, "vendor/test-chat:free");
  assert.equal(routerChat.cloudConfirmed, true);
  assert.ok(!routerChat.groqFreeConfirmed);

  await openFree();
  await free
    .getByText(/\b37\b/)
    .first()
    .waitFor();
  await free.getByText("Groq", { exact: true }).first().click();
  assert.ok(await refresh.isDisabled());
  await saveKey("Groq");
  await refresh.click();
  await free.getByText("GPT OSS", { exact: true }).waitFor();
  await chooseFree.click();
  await page.locator(".cloudline").filter({ hasText: "Groq" }).waitFor();
  dialogs.length = 0;
  allowDialog = false;
  await input.fill("Проверка Groq");
  await input.press("Enter");
  assert.ok(
    dialogs.some((message) => /Groq/.test(message) && /Free/.test(message)),
  );
  assert.equal((await freeState()).chats.length, 1);
  assert.equal(await input.inputValue(), "Проверка Groq");
  allowDialog = true;
  await input.press("Enter");
  await page
    .locator("article.assistant")
    .filter({ hasText: "Ответ Groq" })
    .waitFor();
  await openFree();
  await free.getByText("Groq", { exact: true }).first().click();
  await free
    .getByText(/\b77\b/)
    .first()
    .waitFor();
  assert.match((await free.innerText()).replace(/\s/g, ""), /6789/);
  await shot("free-groq");
  const result = await freeState();
  assert.deepEqual(result.catalogs, ["openrouter", "openrouter", "groq"]);
  assert.deepEqual(result.usage, ["openrouter"]);
  assert.equal(result.chats.length, 2);
  assert.equal(result.chats[1].provider, "groq");
  assert.equal(result.chats[1].model, "openai/gpt-oss-20b");
  assert.equal(result.chats[1].cloudConfirmed, true);
  assert.equal(result.chats[1].groqFreeConfirmed, true);
  assert.equal(result.leaked, false);
  assert.ok(!JSON.stringify(result.db).includes(fakeKey));
  // Credentials and per-account quota snapshots must be invalidated together.
  for (const name of ["Groq", "OpenRouter"]) {
    await free.getByRole("button", { name, exact: true }).click();
    await free.getByRole("button", { name: "Настроить ключ" }).click();
    await button("Удалить ключ").click();
    await page.locator(".cn-danger").click();
    await page
      .getByText("Сохранён в Windows", { exact: true })
      .waitFor({ state: "detached" });
    await openFree();
    await free.getByRole("button", { name, exact: true }).click();
    if (name === "Groq") {
      assert.equal(await chooseFree.count(), 0);
      assert.ok(await refresh.isDisabled());
    } else {
      assert.equal(await chooseFree.count(), 2);
      assert.ok(await chooseFree.first().isDisabled());
    }
    assert.doesNotMatch(
      await free.locator(".free-limits").innerText(),
      /\b(37|77)\b/,
    );
    assert.equal(await free.locator(".free-balance").count(), 0);
  }
  assert.deepEqual((await freeState()).usage, ["openrouter"]);
  assert.deepEqual(errors, []);
  console.log(
    "PASS. OpenRouter and Groq catalogs, search, offline mode, isolated keys, quota and consent.",
  );
} finally {
  await browser.close();
}
