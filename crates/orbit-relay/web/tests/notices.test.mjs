import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

// notices.js is a classic script: the service worker loads it with importScripts
// and it publishes its functions on self.orbitNotices.
async function notices(self = {}) {
  vm.runInNewContext(await readFile(new URL("../notices.js", import.meta.url), "utf8"), { self });
  return self.orbitNotices;
}

// Objects built inside the vm carry that realm's prototypes; compare plain copies.
const plain = (value) => JSON.parse(JSON.stringify(value));

const good = { kind: "permission", host: "ab12", session: "11-22", tab: "Claude", project: "loja", detail: "npm test" };

test("every reason has its own sentence in both languages", async () => {
  const { noticeOf } = await notices();
  const sentences = {
    permission: ["Claude pede sua permissão", "Claude asks for your permission"],
    question: ["Claude fez uma pergunta", "Claude has a question"],
    plan: ["Claude tem um plano para você aprovar", "Claude has a plan for you to approve"],
    finished: ["Claude terminou", "Claude is done"],
    waiting: ["Claude está esperando você", "Claude is waiting for you"],
    ended: ["Claude foi encerrado", "Claude was closed"],
  };
  for (const [kind, [pt, en]] of Object.entries(sentences)) {
    assert.equal(noticeOf({ ...good, kind }, "pt").title, pt);
    assert.equal(noticeOf({ ...good, kind }, "en").title, en);
  }
  // An unknown language falls back to English, like a missing one.
  assert.equal(noticeOf(good, "fr").title, sentences.permission[1]);
  assert.equal(noticeOf(good).title, sentences.permission[1]);
});

test("a notice points back at the tab and replaces the previous one from it", async () => {
  const { noticeOf } = await notices();
  const { options } = noticeOf(good, "pt");
  assert.equal(options.body, "loja\nnpm test");
  assert.equal(options.tag, "orbit-11-22");
  assert.equal(options.icon, "./icon-192.png");
  assert.equal(options.badge, "./icon-192.png");
  assert.equal(options.renotify, true);
  assert.deepEqual(plain(options.data), { url: "/index.html#abrir=ab12.11-22", host: "ab12", session: "11-22" });
});

test("the body keeps whichever of project and detail arrived", async () => {
  const { noticeOf } = await notices();
  assert.equal(noticeOf({ ...good, detail: undefined }).options.body, "loja");
  assert.equal(noticeOf({ ...good, project: undefined }).options.body, "npm test");
  assert.equal(noticeOf({ ...good, project: "", detail: "" }).options.body, "");
  assert.equal(noticeOf({ ...good, project: null, detail: null }).options.body, "");
});

test("without a tab name the notice speaks of Orbit", async () => {
  const { noticeOf } = await notices();
  for (const tab of [undefined, null, ""]) {
    assert.equal(noticeOf({ ...good, tab }, "pt").title, "Orbit pede sua permissão");
  }
  assert.equal(noticeOf({ ...good, tab: 42 }, "pt").title, "42 pede sua permissão");
});

test("no data, an unknown reason or odd ids make a generic notice", async () => {
  const { noticeOf } = await notices();
  const generic = {
    title: "Orbit Remoto",
    options: {
      icon: "./icon-192.png",
      badge: "./icon-192.png",
      renotify: true,
      body: "Uma sessão do seu desktop precisa de você",
      tag: "orbit-remote",
      data: { url: "/index.html" },
    },
  };
  const odd = [
    null,
    undefined,
    "x",
    42,
    {},
    { ...good, kind: undefined },
    { ...good, kind: "unknown" },
    // The other texts are not reasons, even though they exist.
    { ...good, kind: "generic" },
    { ...good, kind: "title" },
    { ...good, kind: "toString" },
    { ...good, session: undefined },
    { ...good, host: undefined },
    { ...good, session: "" },
    { ...good, host: "" },
    { ...good, session: "1.2" },
    { ...good, host: "a/b" },
    { ...good, session: "a b" },
    { ...good, host: "a#b" },
    { ...good, session: "s".repeat(65) },
    { ...good, host: "h".repeat(65) },
  ];
  for (const data of odd) {
    assert.deepEqual(plain(noticeOf(data, "pt")), generic);
  }
  assert.equal(noticeOf(null, "en").title, "Orbit Remote");
  assert.equal(noticeOf(null, "en").options.body, "A session on your desktop needs you");
  // Ids at the size limit, with underscores and dashes, are fine.
  const limit = { ...good, host: "h".repeat(64), session: `s_${"-".repeat(62)}` };
  assert.equal(noticeOf(limit).options.tag, `orbit-${limit.session}`);
});

// A minimal IndexedDB: open() hands back a request the test settles by hand.
function fakeIndexedDb({ stored, openError = false, readError = false, transactionThrows = false } = {}) {
  const opened = [];
  const created = [];
  let closed = false;
  return {
    opened,
    created,
    get closed() {
      return closed;
    },
    open(name, version) {
      opened.push([name, version]);
      const request = {};
      queueMicrotask(() => {
        if (openError) {
          request.onerror();
          return;
        }
        request.result = {
          createObjectStore: (store, options) => created.push([store, options]),
          transaction: () => {
            if (transactionThrows) throw new Error("no store");
            const transaction = {};
            const read = {};
            queueMicrotask(() => {
              if (readError) {
                read.onerror();
              } else {
                read.result = stored === undefined ? undefined : { key: "language", value: stored };
                read.onsuccess();
              }
              transaction.oncomplete?.();
            });
            return { objectStore: () => ({ get: () => Object.assign(read, { transaction }) }) };
          },
          close: () => {
            closed = true;
          },
        };
        request.onupgradeneeded?.();
        request.onsuccess();
      });
      return request;
    },
  };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("the stored language wins over the browser's", async () => {
  const indexedDB = fakeIndexedDb({ stored: "en" });
  const { language } = await notices({ navigator: { language: "pt-BR" }, indexedDB });
  assert.equal(await language(), "en");
  assert.deepEqual(indexedDB.opened, [["orbit-remote", 1]]);
  await settle();
  assert.equal(indexedDB.closed, true);
});

test("without a stored language, the browser's decides", async () => {
  for (const [browser, expected] of [["pt-BR", "pt"], ["pt", "pt"], ["PT-pt", "pt"], ["en-US", "en"], ["fr", "en"], [undefined, "en"]]) {
    const { language } = await notices({ navigator: { language: browser }, indexedDB: fakeIndexedDb() });
    assert.equal(await language(), expected, `browser language ${browser}`);
  }
  const { language } = await notices({ indexedDB: fakeIndexedDb() });
  assert.equal(await language(), "en");
});

test("a database that fails still answers with the browser's language", async () => {
  for (const options of [{ openError: true }, { readError: true }, { transactionThrows: true }]) {
    const { language } = await notices({ navigator: { language: "pt-BR" }, indexedDB: fakeIndexedDb(options) });
    assert.equal(await language(), "pt");
  }
});

test("without IndexedDB, or when open() throws, the browser's language answers", async () => {
  const missing = await notices({ navigator: { language: "pt-BR" } });
  assert.equal(await missing.language(), "pt");
  const throwing = {
    open() {
      throw new Error("blocked");
    },
  };
  const blocked = await notices({ navigator: { language: "en-US" }, indexedDB: throwing });
  assert.equal(await blocked.language(), "en");
});

test("the first open creates the records store", async () => {
  const indexedDB = fakeIndexedDb({ stored: "pt" });
  const { language } = await notices({ navigator: { language: "en-US" }, indexedDB });
  assert.equal(await language(), "pt");
  assert.deepEqual(plain(indexedDB.created), [["records", { keyPath: "key" }]]);
});

test("an unknown language falls back to English", async () => {
  const { noticeOf } = await notices();
  for (const language of [undefined, "fr", ""]) {
    assert.equal(noticeOf(null, language).title, "Orbit Remote");
  }
});
