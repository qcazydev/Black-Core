// Opt-in public Hub test. Use an isolated debug build (see docs/CATALOG.md).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import path from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { launch, errors } from "./window.mjs";
const executable = process.argv[2] && path.resolve(process.argv[2]);
const repo = "bartowski/SmolLM2-135M-Instruct-GGUF";
const file = "SmolLM2-135M-Instruct-Q4_K_M.gguf";
const sha = "2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d";
const cfg = { query: "SmolLM2-135M-Instruct-GGUF", author: "bartowski" };
let app;
async function start() {
  app = await launch(executable);
  await app.page.locator(".sidebar").waitFor();
  const result = await app.rpc("engine.scan");
  assert.equal(
    path.basename(path.dirname(result.dir)),
    "dev.qcazy.blackcore.catalog110",
    "Never run catalogue tests against a real profile",
  );
  return result;
}
const call = (name, data) => app.rpc("engine.catalog." + name, data);
const network = (offline) => app.rpc("network", { offline });
const task = async (id) => (await call("queue")).tasks.find((t) => t.id === id);
async function until(id, condition, timeout = 90000) {
  const expires = Date.now() + timeout;
  while (Date.now() < expires) {
    const row = await task(id);
    if (condition(row)) return row;
    if (row?.state === "failed") throw Error(row.error);
    await wait(100);
  }
  throw Error("Timed out: " + JSON.stringify(await task(id)));
}
let original;
try {
  const lib = await start();
  original = (await app.rpc("db.read")).offline;
  await network(true);
  await assert.rejects(call("search", cfg), /офлайн/);
  const hw = await call("hardware");
  assert.ok(hw.freeRam > 0 && hw.ramReserve > 0);
  await network(false);
  const results = await call("search", cfg);
  const m = results.models.find((m) => m.repo === repo);
  assert.ok(
    m && !m.error,
    JSON.stringify(results.models.map((m) => [m.repo, m.error])),
  );
  assert.equal(m.license, "apache-2.0");
  assert.ok(m.variants.some((v) => v.file === file && v.size === 105454432));
  const pinned = { repo, revision: m.revision };
  const description = await call("description", pinned);
  console.log(
    "Public Hub",
    repo,
    m.revision,
    m.context,
    m.parameters,
    m.license,
    m.variants.length,
    description.length,
  );
  const spec = { ...pinned, file };
  const existing = lib.models.find((m) => path.basename(m.path) === file);
  let result = existing;
  if (!existing) {
    const restored = (await call("queue")).tasks.find(
      (t) => t.repo === repo && t.file === file,
    );
    const id = restored?.id || (await call("download", spec)).id;
    if (restored?.bytes) {
      console.log("Resuming earlier test after", restored.bytes);
    } else {
      if (restored) await call("control", { id, action: "resume" });
      await until(id, (t) => t?.state === "downloading" && t.bytes > 0);
      await call("control", { id, action: "pause" });
      const pause = await until(id, (t) => t?.state === "paused");
      assert.ok(pause.bytes > 0 && pause.bytes < pause.total);
      assert.ok(
        !(await app.rpc("engine.scan")).models.some(
          (m) => path.basename(m.path) === file,
        ),
      );
      console.log("Paused after", pause.bytes);
      await app.close();
      app = undefined;
      await start();
      const saved = await task(id);
      assert.equal(saved.state, "paused");
      assert.ok(saved.bytes >= pause.bytes);
      await network(false);
      await call("control", { id, action: "resume" });
      await until(
        id,
        (t) => t.state === "downloading" && t.bytes > saved.bytes,
      );
      await network(true);
      const interrupted = await until(id, (t) => t.state === "paused");
      console.log("Offline interruption", interrupted.bytes);
      assert.ok(interrupted.bytes > saved.bytes);
      await assert.rejects(call("control", { id, action: "resume" }), /офлайн/);
      await network(false);
    }
    await call("control", { id, action: "resume" });
    result = await until(id, (t) => t.state === "done", 720000);
    assert.equal(result.bytes, result.total);
    assert.ok(
      (await app.rpc("engine.scan")).models.some((m) => m.path === result.path),
    );
    console.log("Resumed into the model library", result.bytes);
  } else console.log("Already downloaded, skipping pause/interrupt sequence");
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(result.path)) hash.update(chunk);
  assert.equal(hash.digest("hex"), sha);
  await assert.rejects(call("download", spec), /уже есть/);
  const alt = m.variants.find(
    (v) =>
      v.file !== file &&
      !lib.models.some((m) => path.basename(m.path) === v.file),
  );
  if (alt) {
    const { id } = await call("download", { ...pinned, file: alt.file });
    await call("control", { id, action: "cancel" });
    await until(id, (t) => !t, 30000);
    assert.ok(
      !(await app.rpc("engine.scan")).models.some(
        (m) => path.basename(m.path) === alt.file,
      ),
    );
  }
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Public metadata, SHA-256, library import, no overwrite and cancel.",
  );
} finally {
  if (app) {
    if (typeof original === "boolean") await network(original).catch(() => {});
    await app.close();
  }
}
