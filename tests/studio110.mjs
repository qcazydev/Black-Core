// Real Black Core IPC, filesystem, Windows WebView and Cargo. Scripted localhost tool replies.
import { launch, errors } from "./window.mjs";
import { DatabaseSync } from "node:sqlite";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";
import fs from "node:fs/promises";
import assert from "node:assert/strict";
import path from "node:path";
import { setTimeout as wait } from "node:timers/promises";
const profile = "dev.qcazy.blackcore.studio110";
const dir = path.join(process.env.LOCALAPPDATA, profile);
const root = await fs.mkdtemp(path.resolve(".local/studio110-"));
const file = (f) => path.join(root, f);
await fs.mkdir(dir, { recursive: true });
await fs.writeFile(file("calc.rs"), "pub const RESULT:u32=1;\n");
await fs.writeFile(
  file("Cargo.toml"),
  '[package]\nname="check"\nversion="0.0.1"\nedition="2021"\n[lib]\npath="calc.rs"\n',
);
await fs.writeFile(file(".env"), "PRIVATE=hidden");
const db = new DatabaseSync(path.join(dir, "black-core.sqlite3"));
db.exec("CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY NOT NULL)");
db.prepare("INSERT OR IGNORE INTO roots VALUES (?)").run(root);
db.close();
const step = (op, value = "") => ["project_step", { op, value }];
const edit = (path, content) => [
  "propose_edit",
  { path, content, delete: false },
];
const sequence = [
  "Изучу проект и проверю сборку.",
  [step("tree"), step("search", "RESULT"), step("read", "calc.rs")],
  [
    edit("calc.rs", "pub const RESULT:u32=(;\n"),
    edit("about.md", "Проверка\n"),
  ],
  [step("test", "cargo build --offline")],
  [edit("calc.rs", "pub const RESULT:u32=2;\n")],
  [step("test", "cargo build --offline")],
  "Исправление проверено.",
];
const requests = [];
let waitingForCancel;
const reachedRequest = new Promise((resolve) => {
  waitingForCancel = resolve;
});
const server = createServer(async (req, res) => {
  if (req.method !== "POST") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end('{"data":[]}');
    return;
  }
  let text = "";
  req.setEncoding("utf8");
  for await (const data of req) text += data;
  const answer = sequence[requests.length] || "Готово.";
  requests.push(JSON.parse(text));
  if (answer === "wait-for-cancel") {
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.write(": awaiting cancellation\n\n");
    waitingForCancel();
    return;
  }
  const calls = Array.isArray(answer);
  const delta = calls
    ? {
        tool_calls: answer.map(([name, args], index) => ({
          index,
          id: "call_" + index,
          type: "function",
          function: { name, arguments: JSON.stringify(args) },
        })),
      }
    : { content: answer };
  res.writeHead(200, { "content-type": "text/event-stream" });
  res.write(
    "data: " +
      JSON.stringify({ choices: [{ index: 0, delta, finish_reason: null }] }) +
      "\n\n",
  );
  res.end(
    "data: " +
      JSON.stringify({
        choices: [
          { index: 0, delta: {}, finish_reason: calls ? "tool_calls" : "stop" },
        ],
        usage: { prompt_tokens: 500, completion_tokens: 100 },
      }) +
      "\n\ndata: [DONE]\n\n",
  );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { page, rpc, shot, close } = await launch(
  process.env.BLACK_CORE_STUDIO_EXE ||
    path.resolve(".local/studio110-debug.exe"),
);
const button = (name) => page.getByRole("button", { name, exact: true });
const dialogs = [];
page.on("dialog", async (d) => {
  dialogs.push(d.message());
  await d.accept();
});
const get = (f) => fs.readFile(file(f), "utf8");
const id = randomUUID(),
  project = {
    id,
    root,
    name: "Проверка",
    instructions: "",
    memory: { constraints: "TASK-319" },
    skills: ["test"],
  };
const chat = { id, project: id, title: "Студия", at: Date.now(), messages: [] };
const pc = {
  provider: "compatible",
  model: "Studio fixture",
  maxTokens: 1024,
  context: 32768,
  supportsTools: true,
  baseUrl: "http://127.0.0.1:" + server.address().port + "/v1",
};
const save = (kind, id, value) => rpc("db.save", { kind, id, value });
try {
  await page.locator(".sidebar").waitFor();
  assert.ok((await rpc("engine.scan")).dir.toLowerCase().includes(profile));
  await rpc("network", { offline: false });
  await save("project", id, project);
  await save("chat", id, chat);
  await save("settings", "main", {
    current: id,
    provider: "compatible",
    autoLoad: false,
    panel: true,
    configs: { compatible: pc },
  });
  await save("settings", "skills", {
    items: [
      {
        id: "test",
        name: "build",
        description: "Сборка",
        instructions: "BUILD-419",
        requiresTools: true,
      },
    ],
  });
  await page.reload();
  await page.locator(".sidebar").waitFor();
  await assert.rejects(rpc("ws.agentRead", { root, path: "../outside" }));
  await assert.rejects(rpc("ws.agentRead", { root, path: ".env" }));
  await assert.rejects(
    rpc("ws.run", {
      root,
      command: "Cargo install",
      confirmed: true,
      id: randomUUID(),
      agent: true,
    }),
  );
  await button("Навыки").click();
  await page.locator(".knowledge article input:checked").waitFor();
  await shot("110-skills");
  await button("К диалогу").click();
  await page.locator(".topmodel").click();
  await page.locator(".quickProfile select").first().selectOption("code");
  await page.locator(".quickProfile button").click();
  await button("Агент").click();
  const send = async (text) => {
    const box = page.locator(".composer textarea");
    await box.fill(text);
    await box.press("Enter");
  };
  await send("/skill build Обнови calc.rs и about.md. Проверь сборку.");
  for (const size of [2, 1]) {
    const dialog = page.locator("dialog.groupReview[open]");
    await dialog.waitFor({ timeout: 8000 });
    assert.equal(await dialog.locator("input").count(), size);
    if (size === 2) await shot("110-diff");
    await dialog.locator("button.primary").click();
  }
  await page
    .locator(".agentTrace")
    .getByText(/Завершено/)
    .first()
    .waitFor({ timeout: 15000 });
  await shot("110-agent");
  assert.equal(requests.length, 7);
  assert.match(requests[0].messages[0].content, /TASK-319/);
  assert.match(requests[0].messages[0].content, /BUILD-419/);
  assert.equal(requests[1].tools.length, 2);
  assert.match(requests[4].messages.at(-1).content, /error/);
  assert.match(requests[6].messages.at(-1).content, /"ok":true/);
  assert.equal(await get("calc.rs"), "pub const RESULT:u32=2;\n");
  assert.equal(await get("about.md"), "Проверка\n");
  const points = await rpc("ws.checkpoints", { root });
  assert.equal(points.length, 2);
  assert.equal(points[1].paths.length, 2);
  assert.equal(
    dialogs.filter((s) => s.includes("cargo build --offline")).length,
    2,
  );
  await fs.writeFile(file("calc.rs"), "external\n");
  await assert.rejects(
    rpc("ws.undoGroup", { root, id: points[0].id, confirmed: true }),
  );
  assert.equal(await get("calc.rs"), "external\n");
  await fs.writeFile(file("calc.rs"), "pub const RESULT:u32=2;\n");
  await button("Журнал").click();
  for (let i = 0; i < 2; i++) {
    await page.locator(".pointList article button").first().click();
    await button("Подтвердить откат").click();
    await page.waitForFunction(
      (count) =>
        document.querySelectorAll(".pointList article button").length === count,
      1 - i,
      { timeout: 5000 },
    );
  }
  assert.equal(await get("calc.rs"), "pub const RESULT:u32=1;\n");
  await assert.rejects(get("about.md"));
  await page.locator(".topinfo").click();
  await button("Сжать историю").click();
  await page.locator(".summaryReview textarea").fill("Сводка TASK-123");
  await button("Использовать сводку").click();
  await wait(600);
  await page.reload();
  await page.locator(".sidebar").waitFor();
  const state = await rpc("db.read");
  assert.equal(state.chat[id].messages.length, 2);
  assert.equal(state.chat[id].summary.text, "Сводка TASK-123");
  assert.equal(state.settings.main.configs.compatible.maxTokens, 4096);
  assert.ok(
    Object.values(state.settings.main.presets).some((p) => p.active === "code"),
  );
  await button("Чат").click();
  await send("Покажи требования.");
  await page.waitForFunction(
    () => document.querySelectorAll(".assistant").length > 1,
  );
  await wait(700);
  assert.match(requests.at(-1).messages[0].content, /TASK-123/);
  assert.equal(requests.at(-1).messages.length, 2);
  sequence.push(
    "Готово.",
    "План.",
    [edit("reject.md", "Результат")],
    "План.",
    [edit("keep.txt", "Сохранено"), edit("skip.txt", "Пропустить")],
    "План.",
    [step("read", "calc.rs"), edit("calc.rs", "не должно сохраниться")],
    "Остановлено.",
    "wait-for-cancel",
  );
  await button("Агент").click();
  await send("Создай reject.md");
  await button("Отклонить все").click();
  await page.getByTitle("Отправить", { exact: true }).waitFor();
  await assert.rejects(get("reject.md"));
  await send("Создай keep.txt и skip.txt");
  const selection = page.locator("dialog.groupReview[open]");
  await selection.locator("input").last().uncheck();
  await selection.locator("button.primary").click();
  await page.getByTitle("Отправить", { exact: true }).waitFor();
  assert.equal(await get("keep.txt"), "Сохранено");
  await assert.rejects(get("skip.txt"));
  await send("Не изменяй calc.rs без чтения.");
  await page.getByTitle("Отправить", { exact: true }).waitFor();
  await wait(400);
  assert.match(JSON.stringify(requests.at(-1)), /Сначала прочитайте/);
  assert.equal(await get("calc.rs"), "pub const RESULT:u32=1;\n");
  await send("Проверка отмены задачи");
  await Promise.race([
    reachedRequest,
    wait(5000, undefined, { ref: false }).then(() => {
      throw Error("The agent did not request its plan");
    }),
  ]);
  await page.getByTitle("Остановить", { exact: true }).click();
  await page
    .getByTitle("Отправить", { exact: true })
    .waitFor({ timeout: 5000 });
  await page
    .locator(".agentTrace")
    .last()
    .getByText(/Остановлено/)
    .first()
    .waitFor({ timeout: 5000 });
  await wait(450);
  assert.ok((await rpc("db.read")).chat[id].messages.at(-1).cancelled);
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Native app, localhost scripted tools, real Cargo build failure → repair, checks, two checkpoints, conflict and rollback, skills and summary persistence, rejection, selective edits and agent cancellation.",
  );
} catch (e) {
  console.error(e, requests[4]?.messages.at(-1));
  console.error(
    "Requests",
    requests.length,
    dialogs,
    errors,
    (await page.locator("body").innerText()).slice(-1700),
  );
  await shot("110-failure");
  throw e;
} finally {
  server.closeAllConnections();
  server.close();
  await close();
}
