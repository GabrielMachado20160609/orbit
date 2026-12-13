import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import {
  authProof,
  createSession,
  decodeBase64,
  encodeBase64,
  identityId,
  pairingProof,
  publicKey,
  safetyNumber,
} from "../crypto.js";

const vectors = JSON.parse(
  await readFile(new URL("./vectors.json", import.meta.url), "utf8"),
);
const { inputs, expected } = vectors;

function session(role) {
  const isDesktop = role === "desktop";
  return createSession({
    role,
    localStaticSecret: decodeBase64(isDesktop ? inputs.desktop_secret : inputs.device_secret),
    localEphemeralSecret: decodeBase64(
      isDesktop ? inputs.desktop_ephemeral_secret : inputs.device_ephemeral_secret,
    ),
    peerStaticPublic: publicKey(decodeBase64(isDesktop ? inputs.device_secret : inputs.desktop_secret)),
    peerEphemeralPublic: publicKey(
      decodeBase64(isDesktop ? inputs.device_ephemeral_secret : inputs.desktop_ephemeral_secret),
    ),
  });
}

test("identity, relay challenge and pairing proofs match Rust", () => {
  const deviceSecret = decodeBase64(inputs.device_secret);
  const devicePublic = publicKey(deviceSecret);
  const relayPublic = publicKey(decodeBase64(inputs.relay_secret));

  assert.equal(identityId(devicePublic), expected.device_id);
  assert.equal(
    encodeBase64(authProof(
      deviceSecret,
      devicePublic,
      relayPublic,
      decodeBase64(inputs.relay_nonce),
    ), true),
    expected.auth_proof,
  );
  assert.equal(
    encodeBase64(pairingProof(
      decodeBase64(inputs.pairing_secret),
      publicKey(decodeBase64(inputs.desktop_secret)),
      devicePublic,
      publicKey(decodeBase64(inputs.device_ephemeral_secret)),
      inputs.pairing_code,
    ), true),
    expected.pairing_proof,
  );
});

test("session keys, prefixes and ciphertexts match Rust vectors", () => {
  const desktop = session("desktop");
  const device = session("device");
  const d2m = desktop.material.d2m;
  const m2d = desktop.material.m2d;

  assert.equal(encodeBase64(d2m.subarray(0, 32), true), expected.d2m_key);
  assert.equal(encodeBase64(d2m.subarray(32), false), expected.d2m_nonce_prefix);
  assert.equal(encodeBase64(m2d.subarray(0, 32), true), expected.m2d_key);
  assert.equal(encodeBase64(m2d.subarray(32), false), expected.m2d_nonce_prefix);

  const messages = [
    { type: "hello", version: 1, device_name: "Browser test" },
    { type: "list_workspaces" },
  ];
  for (const [index, message] of messages.entries()) {
    const ciphertext = desktop.encryptBytes(new TextEncoder().encode(JSON.stringify(message)));
    assert.equal(ciphertext, expected.ciphertexts[index]);
    assert.deepEqual(device.decryptMessage(ciphertext), message);
  }

  const reply = { type: "input", session_id: "session-1", data: "pwd\n" };
  assert.deepEqual(
    desktop.decryptMessage(device.encryptMessage(reply)),
    reply,
  );
});

test("decrypt rejects duplicate and modified ciphertexts", () => {
  const desktop = session("desktop");
  const device = session("device");
  const ciphertext = desktop.encryptBytes(new TextEncoder().encode("terminal"));
  assert.equal(new TextDecoder().decode(device.decryptBytes(ciphertext)), "terminal");
  assert.throws(() => device.decryptBytes(ciphertext), /repetida/);

  const second = desktop.encryptBytes(new TextEncoder().encode("modified"));
  const bytes = decodeBase64(second);
  bytes[bytes.length - 1] ^= 1;
  assert.throws(() => device.decryptBytes(encodeBase64(bytes)), /decrypt|authenticate|tag/i);
});

test("safety number matches Rust and depends on both keys", () => {
  const desktopPublic = publicKey(decodeBase64(inputs.desktop_secret));
  const devicePublic = publicKey(decodeBase64(inputs.device_secret));
  const number = safetyNumber(desktopPublic, devicePublic);
  assert.equal(number, expected.safety_number);
  assert.match(number, /^\d{4}-\d{4}-\d{4}-\d{4}$/);
  assert.notEqual(safetyNumber(devicePublic, desktopPublic), number);
});
