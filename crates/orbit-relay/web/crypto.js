import {
  blake3,
  chacha20poly1305,
  hkdf,
  sha256,
  x25519,
} from "./vendor/noble-crypto.js";

const ID_DOMAIN = utf8("orbit-id-v1");
const SAFETY_DOMAIN = utf8("orbit-safety-v1");
const AUTH_DOMAIN = utf8("orbit-relay-auth-v1");
const PAIRING_DOMAIN = utf8("orbit-pairing-proof-v1");
const E2EE_SALT_DOMAIN = utf8("orbit-e2ee-salt-v1");
const E2EE_AAD_DOMAIN = utf8("orbit-e2ee-aad-v1");
const D2M_INFO = utf8("orbit-e2ee-v1-d2m");
const M2D_INFO = utf8("orbit-e2ee-v1-m2d");
function utf8(value) {
  return new TextEncoder().encode(value);
}

function concat(...parts) {
  const length = parts.reduce((sum, part) => sum + part.length, 0);
  const result = new Uint8Array(length);
  let offset = 0;
  for (const part of parts) {
    result.set(part, offset);
    offset += part.length;
  }
  return result;
}

function bytesToHex(bytes) {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function encodeBase64(bytes, urlSafe = false) {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  const encoded = btoa(binary);
  return urlSafe
    ? encoded.replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "")
    : encoded;
}

export function decodeBase64(value) {
  const normalized = value.replaceAll("-", "+").replaceAll("_", "/");
  const padded = normalized + "=".repeat((4 - (normalized.length % 4)) % 4);
  const binary = atob(padded);
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

function asKey(value) {
  const bytes = typeof value === "string" ? decodeBase64(value) : value;
  if (!(bytes instanceof Uint8Array) || bytes.length !== 32) {
    throw new Error("A chave precisa ter 32 bytes.");
  }
  return bytes;
}

function assertContributory(shared) {
  if (shared.every((byte) => byte === 0)) {
    throw new Error("Segredo X25519 inválido (shared secret nulo).");
  }
  return shared;
}

export function publicKey(secret) {
  return x25519.getPublicKey(asKey(secret));
}

export function identityId(publicKeyBytes) {
  return bytesToHex(sha256(concat(ID_DOMAIN, asKey(publicKeyBytes))).subarray(0, 16));
}

// Same digits as `safety_number` in orbit-remote-client: four groups of four
// taken from the first 16 bytes of SHA-256(domain || desktop || device).
export function safetyNumber(desktopPublic, devicePublic) {
  const digest = sha256(concat(SAFETY_DOMAIN, asKey(desktopPublic), asKey(devicePublic)));
  const view = new DataView(digest.buffer, digest.byteOffset, 16);
  const groups = [];
  for (let offset = 0; offset < 16; offset += 4) {
    groups.push(String(view.getUint32(offset, false) % 10000).padStart(4, "0"));
  }
  return groups.join("-");
}

export function createIdentity() {
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const pub = publicKey(secret);
  return {
    secret: encodeBase64(secret, true),
    publicKey: encodeBase64(pub, true),
    id: identityId(pub),
  };
}

export function authProof(secret, clientPublic, relayEphemeral, nonce, role = "device") {
  const sk = asKey(secret);
  const clientPub = asKey(clientPublic);
  const relayPub = asKey(relayEphemeral);
  const nonceBytes = asKey(nonce);
  const shared = assertContributory(x25519.getSharedSecret(sk, relayPub));
  const info = concat(AUTH_DOMAIN, utf8(role), clientPub, relayPub);
  return hkdf(sha256, shared, nonceBytes, info, 32);
}

export function pairingProof(secret, desktopPublic, devicePublic, deviceEphemeral, code) {
  const normalized = code.replace(/[^A-Za-z0-9]/g, "").toUpperCase();
  const codeBytes = utf8(normalized);
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, codeBytes.length, true);
  return blake3(
    concat(
      PAIRING_DOMAIN,
      length,
      codeBytes,
      asKey(desktopPublic),
      asKey(devicePublic),
      asKey(deviceEphemeral),
    ),
    { key: asKey(secret) },
  );
}

function makeNonce(prefix, counter) {
  const nonce = new Uint8Array(12);
  nonce.set(prefix, 0);
  new DataView(nonce.buffer).setBigUint64(4, counter, true);
  return nonce;
}

function makeAad(direction, binding, counter) {
  const aad = new Uint8Array(41);
  aad[0] = direction;
  aad.set(binding, 1);
  new DataView(aad.buffer).setBigUint64(33, counter, true);
  return aad;
}

export function createSession({
  role,
  localStaticSecret,
  localEphemeralSecret,
  peerStaticPublic,
  peerEphemeralPublic,
}) {
  if (role !== "desktop" && role !== "device") throw new Error("Papel E2EE desconhecido.");
  const localStatic = asKey(localStaticSecret);
  const localEphemeral = asKey(localEphemeralSecret);
  const peerStatic = asKey(peerStaticPublic);
  const peerEphemeral = asKey(peerEphemeralPublic);
  const localStaticPublic = publicKey(localStatic);
  const localEphemeralPublic = publicKey(localEphemeral);
  const desktopPublic = role === "desktop" ? localStaticPublic : peerStatic;
  const devicePublic = role === "device" ? localStaticPublic : peerStatic;
  const desktopEphemeral = role === "desktop" ? localEphemeralPublic : peerEphemeral;
  const deviceEphemeral = role === "device" ? localEphemeralPublic : peerEphemeral;

  const staticDh = assertContributory(x25519.getSharedSecret(localStatic, peerStatic));
  const ephemeralDh = assertContributory(x25519.getSharedSecret(localEphemeral, peerEphemeral));
  const salt = sha256(
    concat(E2EE_SALT_DOMAIN, desktopPublic, devicePublic, desktopEphemeral, deviceEphemeral),
  );
  const binding = sha256(
    concat(E2EE_AAD_DOMAIN, desktopPublic, devicePublic, desktopEphemeral, deviceEphemeral),
  );
  const material = concat(staticDh, ephemeralDh);
  const d2m = hkdf(sha256, material, salt, D2M_INFO, 36);
  const m2d = hkdf(sha256, material, salt, M2D_INFO, 36);
  const sending = role === "desktop" ? d2m : m2d;
  const receiving = role === "desktop" ? m2d : d2m;

  let sendCounter = 0n;
  let highestReceived = 0n;
  let replayBitmap = 0n;
  const sendDirection = role === "desktop" ? 1 : 2;
  const receiveDirection = role === "desktop" ? 2 : 1;

  function checkReplay(counter) {
    if (counter === 0n) throw new Error("Replay de mensagem com contador zero.");
    if (counter > highestReceived) return;
    const delta = highestReceived - counter;
    if (delta >= 64n || ((replayBitmap >> delta) & 1n) !== 0n) {
      throw new Error(`Mensagem repetida ou fora da janela: ${counter}.`);
    }
  }

  function recordReplay(counter) {
    if (counter > highestReceived) {
      const shift = counter - highestReceived;
      replayBitmap = shift >= 64n ? 1n : ((replayBitmap << shift) | 1n) & ((1n << 64n) - 1n);
      highestReceived = counter;
    } else {
      replayBitmap |= 1n << (highestReceived - counter);
    }
  }

  return {
    encryptBytes(plaintext) {
      if (sendCounter === 0xffffffffffffffffn) throw new Error("Contador E2EE esgotado.");
      const counter = ++sendCounter;
      const sealed = chacha20poly1305(
        sending.subarray(0, 32),
        makeNonce(sending.subarray(32, 36), counter),
        makeAad(sendDirection, binding, counter),
      ).encrypt(plaintext);
      const frame = new Uint8Array(8 + sealed.length);
      new DataView(frame.buffer).setBigUint64(0, counter, true);
      frame.set(sealed, 8);
      return encodeBase64(frame);
    },
    decryptBytes(encoded) {
      const frame = decodeBase64(encoded);
      if (frame.length < 24) throw new Error("Ciphertext E2EE incompleto.");
      const counter = new DataView(frame.buffer, frame.byteOffset, frame.byteLength).getBigUint64(0, true);
      checkReplay(counter);
      const plaintext = chacha20poly1305(
        receiving.subarray(0, 32),
        makeNonce(receiving.subarray(32, 36), counter),
        makeAad(receiveDirection, binding, counter),
      ).decrypt(frame.subarray(8));
      recordReplay(counter);
      return plaintext;
    },
    encryptMessage(message) {
      return this.encryptBytes(utf8(JSON.stringify(message)));
    },
    decryptMessage(encoded) {
      return JSON.parse(new TextDecoder().decode(this.decryptBytes(encoded)));
    },
    material: { d2m, m2d, binding },
  };
}

export function randomKey() {
  return crypto.getRandomValues(new Uint8Array(32));
}

export function toWebSocketUrl(value) {
  const url = new URL(value);
  if (!["http:", "https:", "ws:", "wss:"].includes(url.protocol)) {
    throw new Error("Use um endereço http(s) ou ws(s) do Orbit Relay.");
  }
  url.protocol = url.protocol === "https:" || url.protocol === "wss:" ? "wss:" : "ws:";
  url.pathname = "/ws/device";
  url.search = "";
  url.hash = "";
  return url.toString();
}
