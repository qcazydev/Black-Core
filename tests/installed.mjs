// Read-only smoke test of the release installed by scripts/installer-test.ps1.
import { launch, errors } from "./window.mjs";
import path from "node:path";
import assert from "node:assert/strict";
import { setTimeout as wait } from "node:timers/promises";
import { randomUUID } from "node:crypto";
const root = process.cwd();
const app = await launch(path.join(root, ".local/qa-install/black-core.exe"));
try {
  const { page, rpc } = app;
  await page.locator(".sidebar").waitFor();
  await wait(1600);
  assert.equal((await rpc("db.read")).offline, true);
  assert.equal((await rpc("engine.status")).state, "idle");
  const models = (
    await rpc("engine.scan", { dir: path.join(root, ".local/models") })
  ).models;
  const model = models.find((m) => m.name.includes("Qwen3-0.6B"));
  assert.ok(model);
  const state = await rpc("engine.load", {
    path: model.path,
    backend: "auto",
    context: 2048,
    threads: 6,
  });
  assert.equal(state.state, "ready");
  const response = await rpc("ai.chat", {
    provider: "builtin",
    session: randomUUID(),
    id: randomUUID(),
    model: state.model,
    context: 2048,
    maxTokens: 64,
    temperature: 0,
    messages: [
      { role: "user", content: "Reply with the single word HELLO. /no_think" },
    ],
  });
  assert.ok(
    response.text && response.stats.outputTokens > 0 && !response.cancelled,
  );
  const hw = await rpc("monitor");
  console.log(
    "Installed build",
    state.model,
    state.backend,
    state.layers,
    state.loadMs,
    response.stats,
    hw.ramTotal,
    hw.gpuName,
  );
  assert.equal((await rpc("engine.unload")).state, "idle");
  await app.shot("installed");
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Installed release, bundled local engine, generation, unload.",
  );
} finally {
  await app.close();
}
