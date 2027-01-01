import { chromium } from "playwright";
import { spawn } from "node:child_process";
import net from "node:net";
import fs from "node:fs/promises";
import path from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";
const root = process.cwd();
const shots = path.join(root, ".local/screens");
await fs.mkdir(shots, { recursive: true });
const service = net.createServer();
await new Promise((r) => service.listen(0, "127.0.0.1", r));
const port = service.address().port;
await new Promise((r) => service.close(r));
const prefix = "http://127.0.0.1:" + port;
export const errors = [];
export async function launch(
  exe = path.join(root, "src-tauri/target/debug/black-core.exe"),
) {
  const child = spawn(exe, [], {
    cwd: path.dirname(exe),
    windowsHide: true,
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        "--remote-debugging-address=127.0.0.1 --remote-debugging-port=" + port,
      WEBVIEW2_USER_DATA_FOLDER: path.join(
        root,
        ".local/qa-webview",
        String(process.pid),
      ),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  child.stderr.on("data", (b) => console.log(b.toString().slice(-800)));
  let browser, page;
  for (let i = 0; i < 100 && !page; i++) {
    if (child.exitCode !== null)
      throw Error("Приложение завершилось " + child.exitCode);
    try {
      if (!browser)
        browser = await chromium.connectOverCDP(prefix, { timeout: 1700 });
      page = browser
        .contexts()
        .flatMap((c) => c.pages())
        .find(
          (p) =>
            p.url().startsWith("http://tauri.localhost") ||
            p.url().startsWith("https://tauri.localhost"),
        );
    } catch {}
    await wait(180);
  }
  if (!page) {
    child.kill();
    throw Error("Не найдено тестовое окно Black Core");
  }
  page.on("pageerror", (err) => errors.push(err.message));
  page.setDefaultTimeout(25000);
  const rpc = (op, data = {}) =>
    page.evaluate(
      ({ op, data }) => window.__TAURI_INTERNALS__.invoke("rpc", { op, data }),
      { op, data },
    );
  const shot = (name) =>
    page.screenshot({ path: path.join(shots, "native-" + name + ".png") });
  const close = async () => {
    await page
      .locator(".windowBtns")
      .getByTitle("Закрыть", { exact: true })
      .last()
      .click()
      .catch(() => {});
    for (let i = 0; i < 60 && child.exitCode === null; i++) await wait(100);
    if (child.exitCode === null) {
      child.kill();
      throw Error("Выход приложения завис");
    }
    await browser.close().catch(() => {});
    assert.equal(child.exitCode, 0);
  };
  return { page, child, rpc, shot, close };
}
