// Run with TAURI_CONFIG.identifier=dev.qcazy.blackcore.context108 in a separate debug build.
import { launch, errors } from "./window.mjs";
import { randomUUID } from "node:crypto";
import assert from "node:assert/strict";
import path from "node:path";

const { page, rpc, close } = await launch();
let isolated = false;
try {
  await page.locator(".sidebar").waitFor();
  const lib = await rpc("engine.scan");
  assert.ok(
    lib.dir.toLowerCase().includes("dev.qcazy.blackcore.context108"),
    lib.dir,
  );
  isolated = true;
  const big = process.env.BLACK_CORE_TEST_GGUF;
  const {
    models: [model],
  } = await rpc("engine.scan", {
    path: big || path.resolve(".local/models/Qwen3-0.6B-Q8_0.gguf"),
  });
  const target = big ? 100000 : 16384;
  const rec = await rpc("engine.recommend", {
    path: model.path,
    context: target,
  });
  console.log(model.name, model.contextMax, JSON.stringify(rec));
  assert.equal(rec.profile?.context, target, rec.warning);
  const state = await rpc("engine.load", { path: model.path, ...rec.profile });
  console.log(
    "Loaded",
    state.model,
    state.backend,
    state.layers,
    state.context,
    state.loadMs,
  );
  assert.equal(state.state, "ready");
  assert.ok(state.context >= target);
  assert.equal(state.profile.context, target);
  const chat = (content, maxTokens) =>
    rpc("ai.chat", {
      provider: "builtin",
      session: randomUUID(),
      id: randomUUID(),
      model: state.model,
      // Simulate the old saved 8k profile. The running engine is authoritative.
      context: 8192,
      maxTokens,
      temperature: 0,
      reasoning: "off",
      messages: [{ role: "user", content }],
    });
  const result = await chat(
    " hello".repeat(9000) + "\nReply only 42. /no_think",
    16,
  );
  console.log("Long prompt", result.stats);
  assert.equal(result.stats.context, state.context);
  assert.ok(result.stats.inputTokens > 8192);
  assert.ok(result.stats.outputTokens > 0 && !result.cancelled);
  const short = await chat("Return only the word HELLO. /no_think", 100000);
  assert.ok(short.text && short.stats.outputTokens > 0 && !short.cancelled);
  console.log("Large output limit", short.stats);
  if (!big) {
    const prompt = (n) =>
      " hello".repeat(n) +
      "\nList integers from 1 to 2000, one per line. /no_think";
    const baseline = await chat(prompt(1), 2);
    const edge = await chat(
      prompt(state.context - baseline.stats.inputTokens + 1 - 3),
      100000,
    );
    console.log(
      "Full window",
      edge.stats.inputTokens,
      edge.stats.outputTokens,
      edge.truncated,
    );
    assert.ok(edge.truncated);
    assert.equal(
      edge.stats.inputTokens + edge.stats.outputTokens,
      state.context,
    );
  }
  await assert.rejects(
    chat(" test".repeat(state.context + 256), 32),
    /Контекст заполнен/,
  );
  assert.equal((await rpc("engine.unload")).state, "idle");
  if (!big) {
    // Test an above-training-window request only on a small CPU model with
    // sufficient memory. This checks allocation, not extended-context quality.
    const manual = {
      path: path.resolve(".local/models/SmolLM2-135M-Instruct-Q4_K_M.gguf"),
      context: 100000,
      backend: "cpu",
      layers: 0,
      threads: 4,
    };
    const plan = await rpc("engine.estimate", {
      ...manual,
      suggestAlternative: true,
    });
    console.log(
      "Manual preview",
      plan.contextMax,
      plan.ram,
      plan.freeRam,
      plan.alternative?.profile,
    );
    assert.ok(
      plan.canOverride && plan.alternative.profile.context < manual.context,
    );
    assert.ok(plan.fullRam + plan.ramReserve < plan.freeRam);
    await assert.rejects(rpc("engine.load", manual), /GGUF/);
    const custom = await rpc("engine.load", {
      ...manual,
      confirmedContext: manual.context,
    });
    console.log(
      "Manual window",
      custom.model,
      custom.profile.context,
      custom.context,
    );
    assert.equal(custom.profile.context, manual.context);
    assert.ok(custom.context >= manual.context);
    const answer = await rpc("ai.chat", {
      provider: "builtin",
      session: randomUUID(),
      id: randomUUID(),
      model: custom.model,
      context: 8192,
      maxTokens: 12,
      temperature: 0,
      messages: [
        { role: "user", content: " one".repeat(9000) + "\nWhat is 2 + 2?" },
      ],
    });
    console.log(
      "Manual generation",
      answer.stats.context,
      answer.stats.inputTokens,
      answer.stats.outputTokens,
    );
    assert.equal(answer.stats.context, custom.context);
    assert.ok(answer.stats.inputTokens > plan.contextMax);
    assert.ok(answer.stats.outputTokens > 0 && !answer.cancelled);
    await rpc("engine.unload");
    await assert.rejects(rpc("engine.load", manual), /GGUF/);
  }
  assert.deepEqual(errors, []);
  console.log(
    "PASS. Long prompt, oversized output limit, overflow guard and unload.",
  );
} finally {
  if (isolated) await rpc("engine.unload").catch(() => {});
  await close();
}
