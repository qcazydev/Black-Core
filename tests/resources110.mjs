// Separate debug identifier is mandatory. Real llama.cpp, CUDA and native UI.
import { launch, errors } from "./window.mjs";
import { randomUUID } from "node:crypto";
import assert from "node:assert/strict";
import { setTimeout as wait } from "node:timers/promises";
import path from "node:path";
const { page, rpc, shot, close } = await launch(
  process.env.BLACK_CORE_RESOURCE_EXE ||
    path.resolve(
      process.env.BLACK_CORE_TEST_IDLE === "1"
        ? ".local/idle110-debug.exe"
        : ".local/resource110-debug.exe",
    ),
);
const ready = () =>
  page
    .getByText("Подключено", { exact: true })
    .first()
    .waitFor({ timeout: 80000 });
const button = (name) => page.getByRole("button", { name, exact: true });
const top = page.locator(".topmodel");
const chat = {
  id: randomUUID(),
  title: "Пример",
  messages: [],
  at: Date.now(),
};
const dialogs = [];
let safe = false;
let accept = false;
page.on("dialog", async (d) => {
  dialogs.push(d.message());
  if (accept) await d.accept();
  else await d.dismiss();
});
const assertGone = (pid) =>
  assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
try {
  await page.locator(".sidebar").waitFor();
  assert.ok(
    (await rpc("engine.scan")).dir
      .toLowerCase()
      .includes(
        process.env.BLACK_CORE_TEST_IDLE === "1"
          ? "dev.qcazy.blackcore.idle110"
          : "dev.qcazy.blackcore.resource110",
      ),
  );
  safe = true;
  await rpc("network", { offline: true });
  const {
    models: [m],
  } = await rpc("engine.scan", {
    path: path.resolve(".local/models/Qwen3-0.6B-Q8_0.gguf"),
  });
  const gpu = {
    context: 8192,
    backend: "gpu",
    threads: 6,
    layers: m.totalLayers,
  };
  const cfg = {
    provider: "builtin",
    baseUrl: "",
    model: m.name,
    maxTokens: 4000,
    context: 8192,
    reasoning: "off",
  };
  await rpc("db.save", { kind: "chat", id: chat.id, value: chat });
  await rpc("db.save", {
    kind: "settings",
    id: "main",
    value: {
      current: chat.id,
      provider: "builtin",
      active: m.path,
      autoLoad: true,
      idleMinutes: 0,
      local: [m],
      profiles: { [m.path]: gpu },
      generations: { [m.path]: cfg },
    },
  });
  await page.reload();
  await ready();
  const first = await rpc("engine.status");
  assert.ok(first.pid);
  console.log("Loaded", m.name, first.backend, first.pid);
  await assert.rejects(rpc("engine.unload", { pid: first.pid + 3 }));
  const tools = await rpc("ai.chat", {
    ...cfg,
    id: randomUUID(),
    session: chat.id,
    maxTokens: 220,
    agent: true,
    tools: true,
    messages: [
      {
        role: "user",
        content:
          "Call project_step with op read and value README.md now. Do not write any prose.",
      },
    ],
  }).catch((e) => ({ error: String(e) }));
  console.log(
    "Real Qwen tool response",
    JSON.stringify(tools.steps || tools.error || tools.text?.slice(0, 120)),
    tools.stats?.outputTokens,
  );
  const box = page.locator(".composer textarea");
  await box.fill(
    "word ".repeat(3100) +
      "Write a list of the numbers 1 to 3000 with English names in order, one per line.",
  );
  await box.press("Enter");
  await page.getByTitle("Остановить", { exact: true }).waitFor();
  await top.click();
  await page.locator(".releaseBtn").click();
  assert.ok(dialogs.at(-1)?.includes("Остановить"));
  assert.equal((await rpc("engine.status")).pid, first.pid);
  accept = true;
  await page.locator(".releaseBtn").click();
  await page.locator(".memoryRead").waitFor();
  console.log(await page.locator(".memoryRead").innerText());
  assertGone(first.pid);
  assert.equal((await rpc("engine.status")).state, "idle");
  await shot("110-release");
  await page
    .locator(".pop")
    .getByRole("button", { name: "Загрузить снова" })
    .click();
  await ready();
  const next = await rpc("engine.status");
  assert.ok(next.pid && next.pid !== first.pid);
  let db = await rpc("db.read");
  assert.equal(db.settings.main.active, m.path);
  assert.equal(db.chat[chat.id].messages.length, 2);
  assert.equal(db.settings.main.generations[m.path].maxTokens, 4000);
  await top.click();
  await page.locator(".quickProfile select").first().selectOption("fast");
  await shot("110-presets");
  await page.locator(".quickProfile button").click();
  await page.locator(".quickProfile").waitFor({ state: "detached" });
  await ready();
  await wait(450);
  db = await rpc("db.read");
  assert.equal(db.settings.main.presets[m.path].active, "fast");
  assert.equal(db.settings.main.generations[m.path].maxTokens, 512);
  const current = await rpc("engine.status");
  assert.equal(current.context, 4096);
  assertGone(next.pid);
  const released = (await rpc("engine.unload", { pid: current.pid })).released;
  assertGone(current.pid);
  console.log("GPU", released);
  assert.ok(released.resident > 0 && released.vramBefore > released.vramAfter);
  const cpu = await rpc("engine.load", {
    path: m.path,
    backend: "cpu",
    context: 2048,
    threads: 4,
    layers: 0,
  });
  assert.equal(cpu.state, "ready");
  const reply = await rpc("ai.chat", {
    ...cfg,
    model: cpu.model,
    context: 2048,
    maxTokens: 32,
    id: randomUUID(),
    session: chat.id,
    messages: [{ role: "user", content: "Give only the number equal to 2+2." }],
  });
  assert.ok(reply.stats.outputTokens > 0);
  console.log("CPU reply", reply.text, reply.stats.tps);
  const out = (await rpc("engine.unload", { pid: cpu.pid })).released;
  assertGone(cpu.pid);
  console.log("CPU", out);
  assert.ok(out.resident > 0);
  if (process.env.BLACK_CORE_TEST_IDLE === "1") {
    await rpc("db.save", {
      kind: "settings",
      id: "main",
      value: { ...db.settings.main, idleMinutes: 1, autoLoad: true },
    });
    await page.reload();
    await ready();
    const waiting = await rpc("engine.status");
    await page.locator(".windowBtns").getByTitle("Свернуть").click();
    await page
      .locator(".composeWrap")
      .getByRole("button", { name: "Загрузить снова" })
      .waitFor({ timeout: 80000 });
    assertGone(waiting.pid);
    assert.equal((await rpc("engine.status")).state, "idle");
    console.log("PASS. Idle unload with one minute of real inactivity.");
  }
  await rpc("db.save", {
    kind: "settings",
    id: "main",
    value: { ...db.settings.main, autoLoad: false },
  });
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Release confirmation and refusal, own PID, memory, reload, preset persistence and live CPU/GPU.",
  );
} catch (e) {
  console.error(
    errors,
    dialogs,
    (await page.locator("body").innerText()).slice(-800),
  );
  await shot("110-resource-failure");
  throw e;
} finally {
  await page.keyboard.press("Escape").catch(() => {});
  if (safe) await rpc("engine.unload").catch(() => {});
  await close();
}
