// Run only with a debug build whose identifier is dev.qcazy.blackcore.access107.
// Test data lives in a separate profile. No real cloud model or API keys required.
import { launch, errors } from "./window.mjs";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";
import path from "node:path";
import fs from "node:fs/promises";
const profile = "dev.qcazy.blackcore.access107";
const dir = path.join(process.env.LOCALAPPDATA, profile);
const root = await fs.mkdtemp(path.join(process.cwd(), ".local", "access-"));
const model = path.resolve(
  process.env.BC_TEST_GGUF || ".local/models/Qwen3-0.6B-Q8_0.gguf",
);
await fs.access(model);
await fs.mkdir(dir, { recursive: true });
await fs.writeFile(path.join(root, "main.py"), "label = 'PEAR-872'\n");
await fs.writeFile(path.join(root, ".env"), "EXCLUDED_VALUE=never");
const db = new DatabaseSync(path.join(dir, "black-core.sqlite3"));
db.exec("CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY NOT NULL)");
db.prepare("INSERT OR IGNORE INTO roots VALUES (?)").run(root);
// Prevent an old test model from reloading before the new profile is seeded.
if (db.prepare("SELECT 1 FROM sqlite_schema WHERE name='docs'").get()) {
  db.exec(
    "UPDATE docs SET value=json_set(value, '$.autoLoad', json('false')) WHERE kind='settings' AND id='main'",
  );
}
db.close();
const { page, rpc, shot, close } = await launch();
let safe = false;
try {
  await page.locator(".sidebar").waitFor();
  const lib = await rpc("engine.scan");
  assert.ok(lib.dir.toLowerCase().includes(profile));
  safe = true;
  await rpc("network", { offline: true });
  const project = { id: "sample", root, name: "Пример", instructions: "" };
  const chat = {
    id: "review",
    project: project.id,
    title: "Проверка проекта",
    at: Date.now(),
    messages: [],
  };
  const save = (kind, id, value) => rpc("db.save", { kind, id, value });
  await save("project", project.id, project);
  await save("chat", chat.id, chat);
  await assert.rejects(
    rpc("ws.context", {
      root: path.dirname(root),
      query: "main.py",
      budget: 4096,
    }),
    /доступ/,
  );
  const sample = await rpc("ws.context", {
    root,
    query: "main.py",
    budget: 4096,
  });
  assert.equal(sample.files[0].text, "label = 'PEAR-872'\n");
  assert.ok(!JSON.stringify(sample).includes("EXCLUDED_VALUE"));
  const url = "https://github.com/qcazydev/Black-Core/blob/main/README.md";
  await assert.rejects(rpc("engine.webFile", { url }), /сет/);
  if (process.env.BC_TEST_NETWORK) {
    await rpc("network", { offline: false });
    try {
      await assert.rejects(
        rpc("engine.webFile", { url: "https://127.0.0.1/file" }),
        /локальных/,
      );
      const web = await rpc("engine.webFile", { url });
      assert.ok(web.content.includes("Black Core"));
      console.log("PASS. HTTPS", web.name, web.content.length);
    } finally {
      await rpc("network", { offline: true });
    }
  }
  const rec = await rpc("engine.recommend", { path: model });
  assert.ok(rec.profile, rec.warning || "No recommended profile");
  const name = path.basename(model).replace(/(-00001-of-00002)?\.gguf$/i, "");
  const cfg = {
    provider: "builtin",
    model: name,
    baseUrl: "",
    temperature: 0,
    context: rec.profile.context,
    maxTokens: 1024,
    reasoning: "off",
  };
  await save("settings", "modelFolders", { dirs: [path.dirname(model)] });
  await save("settings", "main", {
    current: chat.id,
    provider: "builtin",
    autoLoad: true,
    panel: true,
    active: model,
    profiles: { [model]: rec.profile },
    configs: { builtin: cfg },
    generations: { [model]: cfg },
  });
  await page.reload();
  await page.locator(".sidebar").waitFor();
  await page
    .getByText("Подключено", { exact: true })
    .first()
    .waitFor({ timeout: 95000 });
  const state = await rpc("engine.status");
  assert.equal(state.state, "ready");
  console.log("Loaded", state.model, state.context, state.backend);
  const input = page.locator(".composer textarea");
  const send = async (text) => {
    await input.fill(text);
    await input.press("Enter");
    await page
      .getByTitle("Отправить", { exact: true })
      .waitFor({ timeout: 95000 });
    await wait(450);
    const answer = (await rpc("db.read")).chat.review.messages.at(-1);
    console.log(
      "Answer",
      answer.content.slice(0, 200),
      answer.edits?.map((e) => e.path),
      answer.projectContext,
    );
    assert.ok(!answer.error && answer.stats?.outputTokens > 0, answer.error);
    return answer;
  };
  const first = await send(
    "Посмотри в main.py и назови значение переменной label. Ответь только значением.",
  );
  assert.ok(first.content.includes("PEAR-872"));
  assert.equal(first.projectContext.files[0].path, "main.py");
  const second = await send(
    "Создай файл result.txt, запиши туда значение label из main.py.",
  );
  await shot("access");
  assert.equal(second.edits?.[0]?.path, "result.txt");
  assert.ok(second.edits[0].content.includes("PEAR-872"));
  await assert.rejects(fs.access(path.join(root, "result.txt")), {
    code: "ENOENT",
  });
  await page.locator(".proposal").last().click();
  if (!(await page.locator(".ws-proposal").count()))
    await page.getByText("Правки", { exact: false }).last().click();
  await page.locator(".ws-proposal").first().click();
  await page.getByRole("button", { name: "Применить", exact: true }).click();
  await wait(500);
  assert.ok(
    (await fs.readFile(path.join(root, "result.txt"), "utf8")).includes(
      "PEAR-872",
    ),
  );
  const third = await send(
    "Измени main.py. Замени значение label на PEAR-999, остальной код сохрани.",
  );
  assert.equal(third.edits?.[0]?.path, "main.py");
  assert.ok(third.edits[0].content.includes("PEAR-999"));
  const file = path.join(root, "main.py");
  assert.equal(await fs.readFile(file, "utf8"), "label = 'PEAR-872'\n");
  await page.locator(".proposal").last().click();
  await page.locator(".ws-proposal").first().click();
  await page.getByRole("button", { name: "Применить", exact: true }).click();
  await wait(450);
  assert.ok((await fs.readFile(file, "utf8")).includes("PEAR-999"));
  if (process.env.BC_TEST_NETWORK) {
    await page
      .getByRole("switch", { name: "Автоподбор файлов проекта" })
      .click();
    await page
      .getByRole("button", { name: "Файл по ссылке", exact: true })
      .click();
    await page
      .getByLabel("Ссылка HTTPS")
      .fill(url.replace("README.md", "package.json"));
    page.once("dialog", async (d) => d.accept());
    await page
      .getByRole("button", { name: "Разрешить сеть", exact: true })
      .click();
    await page
      .locator(".access-dialog")
      .getByRole("button", { name: "Загрузить", exact: true })
      .click();
    const text = await page
      .getByLabel("Текст по ссылке")
      .inputValue({ timeout: 30000 });
    const version = JSON.parse(text).version;
    await shot("access-https");
    await page
      .getByRole("button", { name: "Добавить в чат", exact: true })
      .click();
    await page.getByTitle("Сеть разрешена", { exact: true }).click();
    await page.getByTitle("Автономный режим", { exact: true }).waitFor();
    const webAnswer = await send(
      "Чему равно поле version из приложенного package.json? Назови только номер версии.",
    );
    assert.ok(webAnswer.content.includes(version));
    assert.ok(!webAnswer.projectContext);
    console.log(
      "PASS. GitHub text attached from preview, then read by the offline model.",
    );
  }
  assert.deepEqual(errors, []);
  console.log("PASS. Native project, GGUF, file preview and approved write.");
} catch (e) {
  await shot("access-failed");
  console.error(e);
  process.exitCode = 1;
} finally {
  if (safe) {
    await rpc("network", { offline: true });
    await rpc("engine.unload");
  }
  await close();
}
