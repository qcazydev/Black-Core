// Launch only a debug build with the isolated dev.qcazy.blackcore.perf110 identifier.
import assert from "node:assert/strict";
import path from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { launch, errors } from "./window.mjs";

const exe = process.env.BLACK_CORE_PERF_EXE;
const identifier = "dev.qcazy.blackcore.perf110";
assert.ok(
  exe &&
    path.isAbsolute(exe) &&
    !exe.toLowerCase().includes("c:\\black core\\"),
  "Укажите BLACK_CORE_PERF_EXE с абсолютным путём к отдельной тестовой сборке.",
);
const { page, rpc, shot, close } = await launch(exe);
const widget = page.locator("details.perf");
const button = (name) => widget.getByRole("button", { name, exact: true });
let isolated = false;
try {
  await page.locator(".sidebar").waitFor();
  const standard = await rpc("engine.scan");
  assert.ok(
    standard.dir.toLowerCase().split(/[\\/]/).includes(identifier),
    standard.dir,
  );
  isolated = true;
  const target = path.resolve(".local/models/Qwen3-0.6B-Q8_0.gguf");
  const {
    models: [model],
  } = await rpc("engine.scan", { path: target });
  const profile = { backend: "cpu", threads: 2, context: 2048, layers: 0 };
  const prefs = (await rpc("db.read")).settings.main;
  await rpc("db.save", {
    kind: "settings",
    id: "main",
    value: {
      ...prefs,
      provider: "builtin",
      active: model.path,
      autoLoad: false,
      idleMinutes: 0,
      local: [model],
      profiles: { [model.path]: profile },
    },
  });
  await page.reload();
  await page.locator(".nav button").first().click();
  await widget.locator("summary").click();
  const saved = async () => (await rpc("db.read")).settings.main;
  const previous = await rpc("engine.load", { path: model.path, ...profile });
  assert.equal(previous.state, "ready");
  const start = Date.now();
  await button("Запустить тест").click();
  await button("Остановить тест").waitFor();
  await button("Запустить тест").waitFor({ timeout: 300000 });
  const err = await widget.getByRole("alert").allTextContents();
  assert.deepEqual(err, []);
  const loaded = await rpc("engine.status");
  assert.equal(loaded.state, "ready");
  assert.equal(loaded.path, previous.path);
  assert.notEqual(loaded.pid, previous.pid);
  assert.deepEqual(loaded.profile, previous.profile);
  assert.deepEqual((await saved()).profiles[model.path], profile);
  const runs = Object.values((await rpc("db.read")).run).filter(
    (r) => r.at >= start && r.bench,
  );
  assert.ok(runs.length >= 4 && runs.length % 2 === 0);
  assert.equal(new Set(runs.map((r) => r.bench)).size, 1);
  assert.equal(new Set(runs.map((r) => r.model)).size, runs.length / 2);
  assert.equal(await widget.locator(".perf-data").count(), runs.length);
  assert.ok(runs.some((r) => r.model.includes("CPU")));
  const estimate = await rpc("engine.estimate", {
    path: model.path,
    ...profile,
  });
  if (
    estimate.cuda &&
    estimate.maxGpu === estimate.totalLayers &&
    estimate.totalLayers > 1
  ) {
    assert.ok(runs.some((r) => r.model.includes(" · GPU · ")));
    assert.ok(runs.some((r) => r.model.includes(" · RAM + VRAM · ")));
  }
  for (const r of runs) {
    assert.equal(r.provider, "builtin");
    assert.equal(r.cancelled, false);
    for (const k of ["promptTps", "tps", "ttftMs", "outputTokens"])
      assert.ok(
        Number.isFinite(r.stats[k]) && r.stats[k] > 0,
        k + " / " + r.model,
      );
    console.log(
      "MEASURE",
      r.model,
      r.stats.promptTps,
      r.stats.tps,
      r.stats.ttftMs,
      r.stats.outputTokens,
    );
  }
  const memory = await widget.locator(".perf-data").allTextContents();
  assert.ok(memory.every((v) => !v.includes("RAM процесса Недоступно")));
  console.log("MEMORY", memory[0]);
  await widget.locator(".perf-best").scrollIntoViewIfNeeded();
  await shot("perf110");
  await button("Применить профиль").click();
  await button("Профиль сохранён").waitFor();
  await wait(450);
  const changed = (await saved()).profiles[model.path];
  assert.notDeepEqual(changed, profile);
  assert.equal((await rpc("engine.status")).pid, loaded.pid);
  console.log("APPLY", changed);
  await button("Запустить тест").click();
  await widget.getByRole("status").filter({ hasText: "Прогон 1" }).waitFor();
  await button("Остановить тест").click();
  await widget
    .getByRole("alert")
    .filter({ hasText: "Тест остановлен" })
    .waitFor();
  assert.equal((await rpc("engine.status")).pid, null);
  assert.deepEqual((await saved()).profiles[model.path], changed);
  await button("Запустить тест").click();
  await widget.getByRole("status").filter({ hasText: "Прогон 1" }).waitFor();
  await page.locator(".nav button").nth(1).click();
  await widget.waitFor({ state: "detached" });
  await page.locator(".create:enabled").waitFor();
  assert.equal((await rpc("engine.status")).pid, null);
  assert.deepEqual((await saved()).profiles[model.path], changed);
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Real GGUF, repeated profiles, measured timings and memory, restore, explicit apply, cancellation and navigation cleanup.",
  );
} finally {
  if (isolated) {
    await rpc("ai.cancel").catch(() => {});
    await rpc("engine.unload").catch(() => {});
  }
  await close();
}
