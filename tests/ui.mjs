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
page.on("dialog", (d) => d.accept());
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
  await page.addInitScript(() => {
    let key = 0,
      callbacks = {},
      events = {},
      db = { chat: {}, project: {}, run: {}, settings: {}, offline: true };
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
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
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
          case "engine.status":
            return { state: "idle", log: [] };
          case "pick":
            if (data.kind === "models") return folder.dir;
            throw Error("Unexpected picker: " + data.kind);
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
              models: data.watch === true ? structuredClone(folder.models) : [],
              rejected: [],
            };
          case "engine.estimate":
            return {
              ram: 1024 ** 3,
              vram: 0,
              freeRam: 8 * 1024 ** 3,
              freeVram: 4 * 1024 ** 3,
              kv: 128 * 1024 ** 2,
              contextMax: 8192,
              totalLayers: 16,
              layers: 0,
              warning: null,
            };
          case "ai.key":
            return { hasKey: false };
          case "ai.models":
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
            events.delta({ payload: { id: data.id, text: "Тестовый ответ" } });
            return {
              text: "Тестовый ответ\\n\\n~~~js\\nconst x = 1\\n~~~".replaceAll(
                "\\n",
                "\n",
              ),
              stats: { outputTokens: 20 },
              edits: [],
            };
          case "network":
            return data.offline;
          default:
            throw Error(op);
        }
      },
    };
  });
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
  for (const i of [0, 1, 2]) {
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
} finally {
  await browser.close();
}
