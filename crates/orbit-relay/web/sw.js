const CACHE = "orbit-remote-shell-v18";
const SHELL = [
  "./",
  "./index.html",
  "./app.js",
  "./crypto.js",
  "./push.js",
  "./ui.js",
  "./term.js",
  "./vendor/noble-crypto.js",
  "./vendor/jsQR.min.js",
  "./vendor/xterm.mjs",
  "./vendor/xterm.css",
  "./vendor/addon-fit.mjs",
  "./manifest.webmanifest",
  "./icon.svg",
  "./icon-192.png",
  "./icon-512.png",
  "./fonts/inter-latin-wght-normal.woff2",
  "./fonts/jetbrains-mono-latin-wght-normal.woff2",
];

function isAppShellAsset(pathname) {
  if (pathname === "/" || pathname.endsWith("/index.html") || pathname.endsWith("/manifest.webmanifest")) {
    return true;
  }
  if (pathname.includes("/vendor/") || pathname.includes("/fonts/")) {
    return false;
  }
  return pathname.endsWith(".js") || pathname.endsWith(".css") || pathname.endsWith(".html");
}

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(SHELL.map((url) => new Request(url, { cache: "reload" }))))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(
        keys.filter((key) => key !== CACHE).map((key) => caches.delete(key)),
      ))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (
    request.method !== "GET"
    || url.origin !== self.location.origin
    || url.pathname === "/ws"
    || url.pathname.startsWith("/ws/")
    || url.pathname === "/sw.js"
  ) return;
  if (request.mode === "navigate") {
    event.respondWith(
      fetch(new Request(request.url, { cache: "no-cache" }))
        .then((response) => {
          if (response.ok) {
            const copy = response.clone();
            caches.open(CACHE).then((cache) => cache.put("./index.html", copy)).catch(() => {});
          }
          return response;
        })
        .catch(() => caches.match("./index.html")),
    );
    return;
  }
  if (isAppShellAsset(url.pathname)) {
    event.respondWith(
      fetch(new Request(request.url, { cache: "no-cache" }))
        .then((response) => {
          if (response.ok) {
            const copy = response.clone();
            caches.open(CACHE).then((cache) => cache.put(request, copy)).catch(() => {});
          }
          return response;
        })
        .catch(() => caches.match(request)),
    );
    return;
  }
  event.respondWith(caches.match(request).then((cached) => cached || fetch(request)));
});

// Web Push: the relay sends content-free wake-ups (no payload), so the text is
// generic. Browsers require a visible notification for every push, so we always
// show one; the shared tag makes a new one replace the previous.
self.addEventListener("push", (event) => {
  event.waitUntil(self.registration.showNotification("Orbit Remoto", {
    body: "Uma sessão do seu desktop precisa de você",
    icon: "./icon-192.png",
    badge: "./icon-192.png",
    tag: "orbit-remote",
    renotify: true,
    data: { url: "/index.html" },
  }));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const target = new URL(event.notification.data?.url ?? "/index.html", self.registration.scope).href;
  event.waitUntil((async () => {
    const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    const existing = windows.find((client) => new URL(client.url).origin === new URL(target).origin);
    if (existing) {
      await existing.focus();
      return;
    }
    await self.clients.openWindow(target);
  })());
});
