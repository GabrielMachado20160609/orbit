import assert from "node:assert/strict";
import test from "node:test";

import { AgentChoices, renderAgentChoices, startFailure } from "../agent-options.js";

const helpers = { escapeHtml: (text) => String(text).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;") };
const OFFER = {
  workspace_id: "w1",
  agents: [{ agent: "claude", models: ["sonnet", "opus"], default_model: "sonnet" }, { agent: "codex", models: ["gpt-5"] }, { agent: "agy" }],
  worktree: true,
};

function offered(more = {}) {
  const choices = new AgentChoices();
  choices.ask("w1");
  choices.onOptions({ ...OFFER, ...more });
  return choices;
}

test("an older computer gets the request it knows", () => {
  const choices = new AgentChoices();
  Object.assign(choices, { model: "opus", isolate: true });
  assert.equal(choices.names().length, 4);
  assert.deepEqual(choices.request(""), {});
  assert.deepEqual(choices.request("codex"), { provider: "codex" });
  assert.equal(renderAgentChoices(choices, "", helpers), "");
});

test("each project is asked once, and again after a new connection", () => {
  const choices = new AgentChoices();
  assert.equal(choices.ask(null), null);
  assert.deepEqual(choices.ask("w1"), { type: "list_agent_options", workspace_id: "w1" });
  assert.equal(choices.ask("w1"), null);
  assert.equal(choices.onOptions(OFFER), true);
  choices.refresh();
  assert.ok(choices.ask("w1"));
  // What it said before stays on the screen while it answers.
  assert.equal(choices.names().length, 3);
  // The answer of the project before does not count for the next one.
  assert.ok(choices.ask("w2"));
  assert.equal(choices.onOptions(OFFER), false);
  assert.equal(choices.worktree, null);
});

test("only what is on the screen goes in the request", () => {
  const choices = offered();
  assert.deepEqual(choices.names().map(([id]) => id), ["claude", "codex", "agy"]);
  assert.deepEqual(choices.request(""), { provider: "claude" });
  Object.assign(choices, { model: "opus", isolate: true });
  assert.deepEqual(choices.request("claude"), { provider: "claude", model: "opus", isolate: true });
  // Another agent does not take that model, and one that is not installed is not on the list.
  assert.deepEqual(choices.request("codex"), { provider: "codex", isolate: true });
  assert.deepEqual(choices.request("qwen"), { provider: "claude", model: "opus", isolate: true });
  assert.deepEqual(choices.request("agy"), { provider: "agy", isolate: true });
  for (const worktree of [false, undefined]) {
    const none = offered({ worktree });
    none.isolate = true;
    assert.deepEqual(none.request("claude"), { provider: "claude" });
    assert.doesNotMatch(renderAgentChoices(none, "claude", helpers), /data-agent-isolate/);
  }
});

test("the form shows the default of the computer and escapes names", () => {
  const choices = offered();
  choices.model = "opus";
  const html = renderAgentChoices(choices, "claude", helpers);
  assert.match(html, /<option value="" >Padrão \(sonnet\)<\/option>/);
  assert.match(html, /<option value="opus" selected>opus<\/option>/);
  assert.match(html, /data-agent-isolate="1" aria-pressed="false"/);
  assert.match(renderAgentChoices(choices, "codex", helpers), /<option value="" selected>Padrão do agente<\/option>/);
  assert.doesNotMatch(renderAgentChoices(choices, "agy", helpers), /agent-model/);
  const odd = offered({ agents: [{ agent: "claude", models: ['"><b>'] }] });
  assert.doesNotMatch(renderAgentChoices(odd, "claude", helpers), /<b>/);
});

test("a refusal says why, and other errors stay as they were", () => {
  assert.match(startFailure({ code: "worktree_failed", message: "sem commits" }), /o agente não abriu: sem commits$/);
  assert.match(startFailure({ code: "model_unavailable", message: "x" }), /Escolha outro/);
  assert.equal(startFailure({ code: "internal_error", message: "x" }), "");
  assert.equal(startFailure({ code: "toString" }), "");
});
