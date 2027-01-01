// Desktop regression tests, for use only with the isolated Windows debug build.
import { launch, errors } from "./window.mjs";
import path from "node:path";
import fs from "node:fs/promises";
import assert from "node:assert/strict";
import { setTimeout as wait } from "node:timers/promises";
const root = process.cwd(),
  models = path.join(root, ".local/models");
let app = await launch();
try {
  const { page, rpc, shot } = app;
  await page.locator(".sidebar").waitFor();
  const disk = await rpc("engine.scan");
  assert.ok(
    disk.dir.toLowerCase().includes("dev.qcazy.blackcore.test"),
    "Нужен изолированный профиль",
  );
  const data = await rpc("db.read");
  if (!data.offline) await rpc("network", { offline: true });
  await assert.rejects(rpc("ai.models", { provider: "opencode" }), /Офлайн/);
  await assert.rejects(
    rpc("engine.download", { url: "https://example.com/unreachable.gguf" }),
    /автономном/,
  );
  await assert.rejects(
    rpc("ai.models", { provider: "compatible", baseUrl: "http://127.0.0.1:1" }),
  );
  await assert.rejects(rpc("ws.tree", { root: path.join(root, ".local") }));
  const listing = (await rpc("engine.scan", { dir: models })).models;
  assert.ok(listing.length);
  const model = listing.find((m) => m.name.includes("0.6B")) || listing[0];
  const second = listing.find((m) => m.name.includes("SmolLM2"));
  const single = await rpc("engine.scan", { path: model.path });
  assert.equal(single.models[0].path, model.path);
  if (process.env.BLACK_CORE_TEST_DOWNLOAD === "1") {
    // Explicitly opt in only for this test. Never send a chat or workspace.
    await rpc("network", { offline: false });
    try {
      const request = rpc("engine.download", {
        url: "https://huggingface.co/Qwen/Qwen3-0.6B-GGUF/resolve/23749fefcc72300e3a2ad315e1317431b06b590a/Qwen3-0.6B-Q8_0.gguf",
        sha256:
          "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031",
      }).catch((e) => String(e));
      const partial = async () =>
        (await fs.readdir(disk.dir).catch(() => [])).filter((f) =>
          f.endsWith(".part"),
        );
      let fetched = false;
      for (let i = 0; i < 200; ++i) {
        const files = await partial();
        if (
          files.length &&
          (await fs.stat(path.join(disk.dir, files[0]))).size > 0
        ) {
          fetched = true;
          break;
        }
        await wait(150);
      }
      await rpc("network", { offline: true });
      const response = await request;
      assert.match(response, /отменено|автономном/);
      assert.ok(fetched);
      assert.equal((await partial()).length, 0);
      console.log(
        "PASS. Received model bytes, stopped via offline switch, temporary file removed.",
      );
    } finally {
      await rpc("network", { offline: true });
    }
  }
  await rpc("db.save", {
    kind: "settings",
    id: "main",
    value: {
      ...data.settings.main,
      autoLoad: false,
      local: listing,
      active: model.path,
      profiles: { [model.path]: { backend: "cpu", context: 4096 } },
      provider: "builtin",
      panel: false,
    },
  });
  await page.reload();
  await page.locator(".sidebar").waitFor();
  await page.locator(".create").click();
  await page.getByTitle("Чат", { exact: true }).click();
  await wait(2600);
  const sample = await rpc("monitor");
  console.log("Показания", sample);
  assert.ok(sample.ramTotal > 0 && sample.cpu >= 0 && sample.gpuName);
  await shot("home");
  await page.locator(".nav button").nth(0).click();
  await page
    .getByText("Только оперативная память (CPU)", { exact: true })
    .click();
  await page.getByRole("button", { name: "Загрузить", exact: true }).click();
  await page
    .getByRole("button", { name: "В чат", exact: true })
    .click({ timeout: 110000 });
  await page
    .locator(".composer textarea")
    .fill("Ответь одним словом ПРИВЕТ. /no_think");
  await page.locator(".composer textarea").press("Enter");
  await page
    .locator(".assistant .footstats")
    .last()
    .waitFor({ timeout: 90000 });
  await page
    .getByTitle("Отправить", { exact: true })
    .waitFor({ timeout: 90000 });
  let result;
  for (let i = 0; i < 60; i++) {
    result = await rpc("db.read");
    const reply = result.chat[result.settings.main.current]?.messages.at(-1);
    if (reply?.role === "assistant" && !reply.pending) break;
    await wait(100);
  }
  const current = result.chat[result.settings.main.current];
  const last = current.messages.at(-1);
  console.log("Генерация", last.content.slice(-100), last.stats);
  assert.ok(last.content && last.stats.outputTokens > 0 && !last.error);
  await shot("chat");
  await page
    .locator(".composer textarea")
    .fill("List 1000 cities, each on one line.");
  await page.locator(".composer textarea").press("Enter");
  await page.getByTitle("Остановить", { exact: true }).waitFor();
  await wait(400);
  await page.getByTitle("Остановить", { exact: true }).click();
  await page
    .getByText("Остановлено пользователем", { exact: true })
    .last()
    .waitFor();
  await page.locator(".nav button").nth(2).click();
  await wait(1000);
  await shot("monitor");
  if (second) {
    await page.getByRole("button", { name: "Сравнение", exact: true }).click();
    const choices = page.locator(".mon-choices label");
    for (const entry of [model, second]) {
      await choices.filter({ hasText: entry.name }).locator("input").check();
    }
    await page
      .locator(".mon-task textarea")
      .fill("Reply with the word HELLO. /no_think");
    await page.getByRole("button", { name: "Сравнить", exact: true }).click();
    // Older comparisons remain visible while the next model is loading.
    await page
      .getByRole("button", { name: "Сравнить", exact: true })
      .waitFor({ timeout: 110000 });
    let rows = [];
    for (let i = 0; i < 60; i++) {
      rows = Object.values((await rpc("db.read")).run).filter(
        (r) => r.bench && !result.run[r.id],
      );
      if (rows.length === 2) break;
      await wait(100);
    }
    console.log(
      "Сравнение",
      rows.map((r) => [r.model, r.stats.tps, r.stats.outputTokens]),
    );
    assert.equal(rows.length, 2);
    assert.equal(rows[0].bench, rows[1].bench);
    assert.ok(rows.every((r) => r.stats.outputTokens > 0 && !r.cancelled));
    const status = await rpc("engine.status");
    assert.equal(status.model, second.name);
    console.log(
      "После переключения",
      status.model,
      status.backend,
      status.layers,
    );
    await shot("comparison");
  }
  await page.locator(".nav button").nth(0).click();
  await page.getByText("Оперативная память", { exact: true }).waitFor();
  await shot("library");
  await page.getByRole("button", { name: "Выгрузить", exact: true }).click();
  await page.getByRole("button", { name: "Загрузить", exact: true }).waitFor();
  assert.equal((await rpc("engine.status")).state, "idle");
  await app.close();
  app = await launch();
  await app.page.locator(".sidebar").waitFor();
  const restored = await app.rpc("db.read");
  assert.equal(restored.chat[current.id].messages[1].content, last.content);
  assert.equal(restored.chat[current.id].messages.at(-1).cancelled, true);
  assert.equal(restored.offline, true);
  assert.deepEqual(errors, []);
  await app.close();
  console.log(
    "PASS. Native Tauri session, local inference, offline policy, restore, shutdown.",
  );
} catch (e) {
  console.error(e);
  if (app.child.exitCode === null) {
    console.error(
      (
        await app.page
          .locator("body")
          .innerText({ timeout: 3000 })
          .catch(() => "")
      ).slice(-1000),
    );
    await app.shot("failure").catch(() => {});
    app.child.kill();
  }
  process.exitCode = 1;
}
