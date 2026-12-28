// Notification texts (Web Push). Classic script: the service worker loads it with importScripts.
// The computer sends the reason and the names; the sentence is built here, in the phone's language.
(() => {
  const TEXTS = {
    pt: {
      generic: "Uma sessão do seu desktop precisa de você",
      permission: (tab) => `${tab} pede sua permissão`,
      question: (tab) => `${tab} fez uma pergunta`,
      plan: (tab) => `${tab} tem um plano para você aprovar`,
      finished: (tab) => `${tab} terminou`,
      waiting: (tab) => `${tab} está esperando você`,
      ended: (tab) => `${tab} foi encerrado`,
      title: "Orbit Remoto",
    },
    en: {
      generic: "A session on your desktop needs you",
      permission: (tab) => `${tab} asks for your permission`,
      question: (tab) => `${tab} has a question`,
      plan: (tab) => `${tab} has a plan for you to approve`,
      finished: (tab) => `${tab} is done`,
      waiting: (tab) => `${tab} is waiting for you`,
      ended: (tab) => `${tab} was closed`,
      title: "Orbit Remote",
    },
  };

  const ID = /^[\w-]{1,64}$/;

  /** Notification title and options. A generic notice without data (old relay) or with odd data. */
  function noticeOf(data, language) {
    const texts = TEXTS[language] ?? TEXTS.en;
    const base = { icon: "./icon-192.png", badge: "./icon-192.png", renotify: true };
    const headline = Object.hasOwn(texts, data?.kind) && typeof texts[data.kind] === "function" && texts[data.kind];
    if (!headline || !ID.test(data.session ?? "") || !ID.test(data.host ?? "")) {
      return {
        title: texts.title,
        options: { ...base, body: texts.generic, tag: "orbit-remote", data: { url: "/index.html" } },
      };
    }
    return {
      title: headline(String(data.tab || "Orbit")),
      options: {
        ...base,
        body: [data.project, data.detail].filter(Boolean).join("\n"),
        // A new notice for the same tab replaces the previous one.
        tag: `orbit-${data.session}`,
        data: { url: `/index.html#abrir=${data.host}.${data.session}`, host: data.host, session: data.session },
      },
    };
  }

  /** Language the app saved; before the app was ever opened, the browser's. */
  function language() {
    const fallback = /^pt\b/i.test(self.navigator?.language ?? "") ? "pt" : "en";
    return new Promise((resolve) => {
      let request;
      try {
        request = self.indexedDB.open("orbit-remote", 1);
      } catch {
        // Without IndexedDB (or with open() throwing), the browser's language applies.
        resolve(fallback);
        return;
      }
      request.onupgradeneeded = () => request.result.createObjectStore("records", { keyPath: "key" });
      request.onerror = () => resolve(fallback);
      request.onsuccess = () => {
        const database = request.result;
        try {
          const read = database.transaction("records").objectStore("records").get("language");
          read.onsuccess = () => resolve(read.result?.value ?? fallback);
          read.onerror = () => resolve(fallback);
          read.transaction.oncomplete = () => database.close();
        } catch {
          resolve(fallback);
        }
      };
    });
  }

  self.orbitNotices = { language, noticeOf };
})();
