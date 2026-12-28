import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

import { EN } from "../en.js";
import { browserLanguage, languageMode, translate } from "../i18n.js";

const web = new URL("../", import.meta.url);
const holes = (text) => [...text.matchAll(/\{\d\}/g)].map(([hole]) => hole).sort();

test("every phrase of the app has an English version", async () => {
  const used = new Set();
  const files = (await readdir(web)).filter((name) => name.endsWith(".js") && name !== "en.js" && name !== "i18n.js");
  for (const name of files) {
    const source = await readFile(new URL(name, web), "utf8");
    for (const [, phrase] of source.matchAll(/\bt\(("(?:[^"\\]|\\.)*")/g)) used.add(JSON.parse(phrase));
  }
  assert.ok(used.size > 300);
  assert.deepEqual([...used].filter((phrase) => !Object.hasOwn(EN, phrase)), []);
  assert.deepEqual(Object.keys(EN).filter((phrase) => !used.has(phrase)), []);
});

test("en.js declares each phrase once", async () => {
  // A duplicate key is silently overwritten when the object is built, so
  // EN alone cannot reveal it: read the keys from the source text.
  const source = await readFile(new URL("en.js", web), "utf8");
  const keys = [...source.matchAll(/^\s*("(?:[^"\\]|\\.)*")\s*:/gm)].map(([, key]) => JSON.parse(key));
  assert.ok(keys.length > 300);
  assert.equal(keys.length, Object.keys(EN).length);
  assert.deepEqual(keys.filter((key, index) => keys.indexOf(key) !== index), []);
});

test("translations keep the values and are safe inside attributes", () => {
  for (const [phrase, english] of Object.entries(EN)) {
    assert.deepEqual(holes(english), holes(phrase), phrase);
    assert.doesNotMatch(english, /["<>]/, phrase);
  }
});

test("translate fills the values and keeps untranslated phrases", () => {
  assert.equal(translate("en", "Voltar"), "Back");
  assert.equal(translate("pt", "Voltar"), "Voltar");
  assert.equal(translate("en", "{0} · {1} abas", ["$&", 0]), "$& · 0 tabs");
  assert.equal(translate("en", "Sem tradução {0}", ["x"]), "Sem tradução x");
  assert.equal(translate("en", "toString"), "toString");
});

test("the language follows the browser unless one is picked", () => {
  assert.equal(browserLanguage("pt-BR"), "pt");
  assert.equal(browserLanguage("pt"), "pt");
  assert.equal(browserLanguage("en-US"), "en");
  assert.equal(browserLanguage("ptx"), "en");
  assert.equal(browserLanguage(undefined), "en");
  assert.equal(browserLanguage(""), "en");
  assert.equal(browserLanguage("de-DE"), "en");
  assert.equal(languageMode("en"), "en");
  assert.equal(languageMode("fr"), "system");
  assert.equal(languageMode(null), "system");
});

test("notices speak both languages", async () => {
  const self = {};
  vm.runInNewContext(await readFile(new URL("notices.js", web), "utf8"), { self });
  const { noticeOf } = self.orbitNotices;
  for (const kind of ["permission", "question", "plan", "finished", "waiting", "ended"]) {
    const data = { kind, host: "h", session: "s", tab: "Claude" };
    const [pt, en] = [noticeOf(data, "pt").title, noticeOf(data, "en").title];
    assert.match(pt, /^Claude /);
    assert.match(en, /^Claude /);
    assert.notEqual(pt, en);
  }
  assert.equal(noticeOf(null, "en").title, "Orbit Remote");
  assert.equal(noticeOf({ kind: "title", host: "h", session: "s" }, "en").title, "Orbit Remote");
});
