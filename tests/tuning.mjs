// Run only with a separate Tauri identifier. This test never changes the installation.
import { launch, errors } from "./window.mjs";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";

const { page, rpc, shot, close } = await launch();
const button = (name) => page.getByRole("button", { name, exact: true });
const save = (kind, id, value) => rpc("db.save", { kind, id, value });
const start = async () => {
  await page.reload();
  await page.locator(".sidebar").waitFor();
};
let isolated = false;
try {
  await page.locator(".sidebar").waitFor();
  const lib = await rpc("engine.scan");
  assert.ok(
    lib.dir.toLowerCase().includes("dev.qcazy.blackcore.tuning106"),
    lib.dir,
  );
  isolated = true;
  const {
    models: [small],
  } = await rpc("engine.scan", {
    path: path.resolve(".local/models/Qwen3-0.6B-Q8_0.gguf"),
  });
  const big =
    process.env.BLACK_CORE_TEST_GGUF &&
    (await rpc("engine.scan", { path: process.env.BLACK_CORE_TEST_GGUF }))
      .models[0];
  const root = await fs.mkdtemp(path.resolve(".local", "project-106-"));
  const file = path.join(root, "example.md");
  await fs.writeFile(file, "Keep this file");
  const project = { id: "test106", name: "Sample", root, instructions: "" };
  const chat = {
    id: "chat106",
    project: project.id,
    title: "Сохранить чат",
    at: Date.now(),
    messages: [
      { id: "one", role: "user", content: "Оставить историю", at: Date.now() },
    ],
    draft: "Черновик",
  };
  await save("project", project.id, project);
  await save("chat", chat.id, chat);
  await save("settings", "main", {
    ...(await rpc("db.read")).settings.main,
    provider: "builtin",
    panel: false,
    current: chat.id,
    local: [small, ...(big ? [big] : [])],
    autoLoad: false,
    active: small.path,
    profiles: { [small.path]: { backend: "cuda", layers: 9, context: 4096 } },
  });
  await start();
  const menu = button("Действия с проектом Sample");
  await menu.click();
  await shot("project106");
  page.once("dialog", (d) => d.dismiss());
  await button("Удалить из Black Core").click();
  assert.ok((await rpc("db.read")).project.test106);
  await page.locator(".composer textarea").fill("Изменённый черновик");
  await menu.click();
  page.once("dialog", (d) => d.accept());
  await button("Удалить из Black Core").click();
  await menu.waitFor({ state: "detached" });
  await start();
  const saved = await rpc("db.read");
  assert.equal(saved.project.test106, undefined);
  assert.equal(saved.chat.chat106.project, undefined);
  assert.deepEqual(saved.chat.chat106.messages, chat.messages);
  assert.equal(saved.chat.chat106.draft, "Изменённый черновик");
  assert.equal(saved.settings.main.panel, false);
  assert.equal(await fs.readFile(file, "utf8"), "Keep this file");
  console.log("PASS. Cancel, forget, reopen, chat, draft and disk file.");
  await page.locator(".nav button").nth(0).click();
  const slider = page.getByRole("slider", { name: "Слоёв на GPU" });
  await slider.waitFor();
  assert.equal(await slider.inputValue(), "9");
  await button("Автоподбор настроек").click();
  await button("Применить").waitFor();
  await page.locator(".memoryGrid").waitFor();
  await shot("tuning106");
  assert.equal(await slider.inputValue(), "9");
  await button("Применить").click();
  await button("Загрузить").click();
  await button("В чат").waitFor({ timeout: 60000 });
  const running = await rpc("engine.status");
  assert.equal(running.layers, small.totalLayers);
  const usage = await rpc("engine.estimate", {
    path: small.path,
    backend: "gpu",
  });
  console.log("Active RAM and GPU buffers", usage.heldRam, usage.heldVram);
  assert.ok(usage.heldRam > 0 && usage.heldVram > 0);
  const generating = rpc("ai.chat", {
    id: "guard",
    session: "guard",
    provider: "builtin",
    model: small.name,
    maxTokens: 1024,
    messages: [
      {
        role: "user",
        content: "List integers from 1 through 2000, one per line.",
      },
    ],
  });
  try {
    await wait(120);
    await assert.rejects(rpc("engine.unload"), /окончания генерации/);
    await assert.rejects(
      rpc("engine.load", { path: small.path, backend: "cpu" }),
      /окончания генерации/,
    );
    assert.equal((await rpc("engine.status")).pid, running.pid);
  } finally {
    await rpc("ai.cancel", { id: "guard" });
  }
  assert.ok((await generating).cancelled);
  console.log(
    "PASS. Active generation rejects both reload and unload until stopped.",
  );
  await button("Только оперативная память (CPU)").click();
  await page.getByText(/Настройки сохранены/).waitFor();
  assert.equal((await rpc("engine.status")).pid, running.pid);
  page.once("dialog", (d) => d.dismiss());
  await button("Перезагрузить").click();
  assert.equal((await rpc("engine.status")).pid, running.pid);
  page.once("dialog", (d) => d.accept());
  await button("Перезагрузить").click();
  for (let i = 0; i < 100; i++) {
    const current = await rpc("engine.status");
    if (current.state === "ready" && current.pid !== running.pid) break;
    await wait(120);
  }
  const cpu = await rpc("engine.status");
  assert.equal(cpu.layers, 0);
  assert.equal(cpu.backend, "cpu");
  assert.notEqual(cpu.pid, running.pid);
  console.log(
    "PASS. Migration, preview, apply, GPU start, CPU reload with cancel.",
  );
  if (big) {
    await page
      .locator(".liblist button")
      .filter({ hasText: big.name })
      .first()
      .click();
    await button("Только видеопамять (GPU)").click();
    await button("Выбрать смешанный режим").waitFor();
    await button("Выбрать смешанный режим").scrollIntoViewIfNeeded();
    await shot("large106");
    await assert.rejects(
      rpc("engine.load", { path: big.path, backend: "gpu" }),
      /не поместится/,
    );
    assert.equal((await rpc("engine.status")).pid, cpu.pid);
    await button("Выбрать смешанный режим").click();
    await slider.waitFor();
    await button("Автоподбор настроек").click();
    await page.locator(".advice").waitFor();
    console.log("Qwen", await page.locator(".advice").innerText());
    await button("Применить").waitFor();
    await shot("mixed106");
    await button("Применить").click();
    page.once("dialog", (d) => d.accept());
    await button("Переключить").click();
    await button("В чат").waitFor({ timeout: 120000 });
    const mixed = await rpc("engine.status");
    const profile = (await rpc("db.read")).settings.main.profiles[big.path];
    assert.equal(mixed.profile.backend, "mixed");
    assert.equal(mixed.layers, profile.layers);
    assert.equal(mixed.context, profile.context);
    console.log(
      "PASS. Actual large model loaded with recommended profile",
      JSON.stringify(profile),
      mixed.loadMs,
    );
    await page.locator(".runtimeInfo").scrollIntoViewIfNeeded();
    await wait(2200);
    await shot("running106");
  }
  await button("Выгрузить").click();
  await button("Выгрузить").waitFor({ state: "detached" });
  assert.equal((await rpc("engine.status")).state, "idle");
  await start();
  assert.equal(
    (await rpc("db.read")).settings.main.profiles[small.path].backend,
    "cpu",
  );
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Existing model remains active after rejected GPU load, unload, persistent settings.",
  );
} finally {
  if (isolated) await rpc("engine.unload").catch(() => {});
  await close();
}
