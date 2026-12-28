// App language. English is the default and fallback; Portuguese is used when picked or when the
// browser asks for it. Phrases are Portuguese keys in the code, as on the desktop: `t("Voltar")`,
// with English in en.js. Changing the language reloads the page, so it never changes while open.

import { EN } from "./en.js";

const LANGUAGE_KEY = "orbit-language";

/** "system", "pt" or "en", as stored by Settings. */
export function languageMode(value) {
  return value === "pt" || value === "en" ? value : "system";
}

/** A browser's language: Portuguese if it is the first choice, otherwise English. */
export function browserLanguage(tag) {
  return /^pt\b/i.test(tag ?? "") ? "pt" : "en";
}

export function savedLanguageMode() {
  try {
    return languageMode(localStorage.getItem(LANGUAGE_KEY));
  } catch {
    return "system";
  }
}

export function saveLanguageMode(mode) {
  try {
    localStorage.setItem(LANGUAGE_KEY, languageMode(mode));
  } catch {
    // Without storage the app follows the browser.
  }
}

function currentLanguage() {
  // Source-key mode, not a user-facing default: outside a browser (the Node tests) the phrases come
  // out as written, which is what the tests assert. Every browser goes through the choice below.
  if (typeof document === "undefined") return "pt";
  const mode = savedLanguageMode();
  return mode === "system" ? browserLanguage(navigator.language) : mode;
}

export const language = currentLanguage();

/** The phrase in `lang`, with `{0}`, `{1}`… replaced by the values. Untranslated phrases come out as written. */
export function translate(lang, text, values = []) {
  const phrase = (lang === "en" && Object.hasOwn(EN, text)) ? EN[text] : text;
  return values.length ? phrase.replace(/\{(\d)\}/g, (all, index) => values[index] ?? all) : phrase;
}

export function t(text, ...values) {
  return translate(language, text, values);
}
