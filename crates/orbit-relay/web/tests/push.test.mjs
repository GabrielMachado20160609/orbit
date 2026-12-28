import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

import {
  base64UrlToBytes,
  createPushKey,
  openTargetOf,
  pushSupported,
  pushTarget,
  registerFrame,
  relayHttpBase,
  sameKey,
} from "../push.js";

test("pushSupported needs service worker, PushManager and Notification", () => {
  const full = { navigator: { serviceWorker: {} }, PushManager: {}, Notification: {} };
  assert.equal(pushSupported(full), true);
  const noPush = { navigator: { serviceWorker: {} }, Notification: {} };
  assert.equal(pushSupported(noPush), false);
  assert.equal(pushSupported({ navigator: {}, PushManager: {}, Notification: {} }), false);
  assert.equal(pushSupported(null), false);
});

test("base64url decoding and key comparison", () => {
  const bytes = base64UrlToBytes("BAUG-_8");
  assert.deepEqual(Array.from(bytes), [4, 5, 6, 251, 255]);
  assert.equal(sameKey(bytes.buffer, new Uint8Array([4, 5, 6, 251, 255])), true);
  assert.equal(sameKey(bytes.buffer, new Uint8Array([4, 5, 6])), false);
  assert.equal(sameKey(null, bytes), false);
});

test("relayHttpBase maps ws(s) and http(s) relay URLs to an origin", () => {
  assert.equal(relayHttpBase("wss://relay.example.com/ws/device"), "https://relay.example.com");
  assert.equal(relayHttpBase("ws://127.0.0.1:8787/ws/device?x=1"), "http://127.0.0.1:8787");
  assert.equal(relayHttpBase("https://relay.example.com/path/"), "https://relay.example.com");
});

test("registerFrame matches the relay wire format and rejects incomplete subscriptions", () => {
  const sub = { toJSON: () => ({ endpoint: "https://p/x", keys: { p256dh: "k", auth: "a" } }) };
  assert.deepEqual(registerFrame(sub), {
    type: "register_push",
    subscription: { endpoint: "https://p/x", p256dh: "k", auth: "a" },
  });
  assert.throws(() => registerFrame({ endpoint: "https://p/x", keys: {} }));
});

test("the phone makes its own push key and hands it to the computer", async () => {
  const { secret, publicKey } = await createPushKey();
  assert.equal(base64UrlToBytes(secret).length, 32);
  assert.equal(publicKey.length, 65);
  assert.equal(publicKey[0], 4);
  const sub = { endpoint: "https://p/x", keys: { p256dh: "k", auth: "a" } };
  assert.deepEqual(pushTarget(sub, secret), {
    type: "set_push",
    target: { endpoint: "https://p/x", p256dh: "k", auth: "a", vapid_key: secret },
  });
  assert.throws(() => pushTarget({ endpoint: "https://p/x" }, secret));
});

async function notices() {
  const self = {};
  vm.runInNewContext(await readFile(new URL("../notices.js", import.meta.url), "utf8"), { self });
  return self.orbitNotices;
}

test("a notice says who needs the person, where and why", async () => {
  const { noticeOf } = await notices();
  const data = { kind: "permission", host: "ab12", session: "11-22", tab: "Claude", project: "loja", detail: "npm test" };
  const { title, options } = noticeOf(data, "pt");
  assert.equal(title, "Claude pede sua permissão");
  assert.equal(options.body, "loja\nnpm test");
  assert.equal(options.tag, "orbit-11-22");
  assert.deepEqual(openTargetOf(new URL(options.data.url, "https://relay.example").hash), { host: "ab12", session: "11-22" });
  assert.equal(noticeOf({ ...data, kind: "ended", detail: undefined }).options.body, "loja");
});

test("a notice without a reason, or with odd data, is generic", async () => {
  const { noticeOf } = await notices();
  const good = { kind: "finished", host: "ab12", session: "11", tab: "Claude" };
  for (const data of [null, undefined, "x", {}, { ...good, kind: "toString" }, { ...good, kind: "generic" }, { ...good, session: "1.2#x" }, { ...good, host: "a b" }]) {
    const { title, options } = noticeOf(data, "pt");
    assert.equal(title, "Orbit Remoto");
    assert.equal(options.body, "Uma sessão do seu desktop precisa de você");
    assert.equal(options.data.url, "/index.html");
  }
  assert.equal(openTargetOf(""), null);
  assert.equal(openTargetOf("#pair=x"), null);
  assert.equal(openTargetOf("#abrir=ab12"), null);
});
