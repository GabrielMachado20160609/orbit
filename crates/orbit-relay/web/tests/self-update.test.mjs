import assert from "node:assert/strict";
import test from "node:test";

import {
  SelfUpdateController,
  normalizeSelfUpdatePhase,
  renderSelfUpdatePanel,
} from "../self-update.js";

test("normalizeSelfUpdatePhase handles all known phases and falls back to unknown", () => {
  assert.deepEqual(normalizeSelfUpdatePhase({ kind: "idle" }), { kind: "idle" });
  assert.deepEqual(normalizeSelfUpdatePhase({ kind: "downloading", percent: 142 }), {
    kind: "downloading",
    percent: 100,
  });
  assert.deepEqual(normalizeSelfUpdatePhase({ kind: "downloading", percent: -5 }), {
    kind: "downloading",
    percent: 0,
  });
  assert.deepEqual(
    normalizeSelfUpdatePhase({ kind: "unsupported", reason: "winget", command: "  winget upgrade  " }),
    { kind: "unsupported", reason: "winget", command: "winget upgrade" },
  );
  assert.deepEqual(normalizeSelfUpdatePhase({ kind: "failed", code: "checksum" }), {
    kind: "failed",
    code: "checksum",
  });
  assert.deepEqual(normalizeSelfUpdatePhase({ kind: "future_phase_v9" }), { kind: "unknown" });
  assert.deepEqual(normalizeSelfUpdatePhase(null), { kind: "unknown" });
});

test("clean update flow confirms first, never sends url/version, and completes on reconnect Hello", () => {
  const sent = [];
  const controller = new SelfUpdateController({
    send: (msg) => {
      sent.push(msg);
      return true;
    },
  });

  assert.equal(controller.check({ openConfirm: true }), true);
  assert.deepEqual(sent, [{ type: "check_self_update" }]);
  assert.equal(controller.phase.kind, "checking");

  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      active_agents: 0,
      active_commands: 0,
      unsaved_files: 0,
      phase: { kind: "available" },
    },
  });
  assert.equal(controller.confirmOpen, true);
  assert.equal(controller.canStart(), true);

  assert.equal(controller.start(), true);
  assert.deepEqual(sent[1], { type: "start_self_update", interrupt_sessions: false });
  assert.deepEqual(Object.keys(sent[1]).sort(), ["interrupt_sessions", "type"]);

  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      phase: { kind: "downloading", percent: 45 },
    },
  });
  assert.match(renderSelfUpdatePanel({ controller, hostName: "Mac Studio" }), /45%/);

  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      phase: { kind: "verifying" },
    },
  });
  assert.match(renderSelfUpdatePanel({ controller, hostName: "Mac Studio" }), /data-upd-panel="verifying"/);

  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      phase: { kind: "restarting" },
    },
  });
  assert.equal(controller.isRestarting(), true);
  // Disconnecting during restart keeps the restarting state intact.
  controller.onDisconnect();
  assert.equal(controller.isRestarting(), true);

  // Reconnecting with the updated version marks the update complete.
  controller.onHello({ appVersion: "0.107.0" });
  assert.equal(controller.updatedVersion, "0.107.0");
  assert.equal(controller.isRestarting(), false);
  assert.match(renderSelfUpdatePanel({ controller, hostName: "Mac Studio" }), /v0\.107\.0/);
  controller.clear(false);
});

test("unsaved files hard-block start and active sessions require explicit opt-in checkbox", () => {
  const sent = [];
  const controller = new SelfUpdateController({
    send: (msg) => {
      sent.push(msg);
      return true;
    },
  });

  controller.check({ openConfirm: true });
  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      active_agents: 2,
      active_commands: 1,
      unsaved_files: 3,
      phase: { kind: "available" },
    },
  });
  assert.equal(controller.canStart(), false);
  assert.equal(controller.start(), false);
  const unsavedHtml = renderSelfUpdatePanel({ controller, hostName: "Mac Studio" });
  assert.match(unsavedHtml, /data-upd-panel="unsaved"/);
  assert.doesNotMatch(unsavedHtml, /data-action="self-update-start"/);

  // Once files are saved, active sessions still require opt-in.
  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      active_agents: 2,
      active_commands: 1,
      unsaved_files: 0,
      phase: { kind: "available" },
    },
  });
  assert.equal(controller.canStart(), false);
  assert.equal(controller.start(), false);
  const activeHtml = renderSelfUpdatePanel({ controller, hostName: "Mac Studio" });
  assert.match(activeHtml, /data-action="self-update-interrupt"/);
  assert.match(activeHtml, /data-action="self-update-start" disabled/);

  controller.setInterruptChecked(true);
  assert.equal(controller.canStart(), true);
  assert.equal(controller.start(), true);
  assert.deepEqual(sent.at(-1), { type: "start_self_update", interrupt_sessions: true });
  controller.clear(false);
});

test("reconnecting on old version after restart does not report updated", () => {
  const controller = new SelfUpdateController({ send: () => true });
  controller.onStatus({
    status: {
      current_version: "0.106.0",
      target_version: "0.107.0",
      phase: { kind: "restarting" },
    },
  });
  controller.onHello({ appVersion: "0.106.0" });
  assert.equal(controller.updatedVersion, "");
  assert.equal(controller.phase.kind, "failed");
  controller.clear(false);
});

test("renders all failed codes, unsupported reasons, disabled, unknown, and escapes untrusted text", () => {
  const controller = new SelfUpdateController({ send: () => true });

  for (const code of [
    "offline",
    "no_asset",
    "signature",
    "checksum",
    "version_mismatch",
    "disk",
    "install",
    "rolled_back",
  ]) {
    controller.onStatus({
      status: {
        current_version: "0.106.0",
        phase: { kind: "failed", code },
      },
    });
    const html = renderSelfUpdatePanel({ controller, hostName: "Mac Studio" });
    assert.match(html, /data-upd-panel="failed"/, code);
  }

  for (const reason of ["winget", "system_package", "container", "read_only", "platform"]) {
    controller.onStatus({
      status: {
        current_version: "0.106.0",
        target_version: "0.107.0",
        phase: { kind: "unsupported", reason, command: "<script>alert(1)</script>" },
      },
    });
    const html = renderSelfUpdatePanel({
      controller,
      hostName: "<b>Host</b>",
      hostKind: reason === "container" || reason === "read_only" ? "server" : "desktop",
    });
    assert.match(html, /data-upd-panel="unsupported"/, reason);
    assert.doesNotMatch(html, /<script>/);
    assert.match(html, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  }

  controller.onStatus({
    status: {
      current_version: "0.106.0",
      phase: { kind: "future_unknown_phase" },
    },
  });
  assert.match(renderSelfUpdatePanel({ controller }), /data-upd-panel="unknown"/);

  controller.onDisabled();
  assert.match(renderSelfUpdatePanel({ controller }), /data-upd-panel="disabled"/);
  controller.clear(false);
});
