// Orbit: página do produto. Sem build e sem dependências.
(() => {
  "use strict";
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v));

  /* ---------- journey ----------
     The scroll drives the camera in cosmos.js. Without WebGL2, or with reduced
     motion, the same stops are plain sections over still frames of the scene. */
  const journey = $("[data-journey]"), header = $(".top");
  const RUN = [.3, .45, 1], WAIT = [1, .5, .08], DONE = [.15, .8, .45];
  const STATUS = [["Working", "run"], ["Needs you", "wait"], ["Finished", "done"]];
  const STEPS = [[0, 0, 0, 0, 0, 0], [1, 0, 2, 0, 0, 2], [0, 2, 2, 2, 0, 2]]; // status of each agent at each stop
  let trip = null;
  const startTrip = () => {
    const canvas = $("canvas", journey), stage = $(".stage", journey), tags = $$(".tag", journey);
    const stops = $$("[data-stop]", journey).map((el) => { const [a, b] = el.dataset.stop.split(" ").map(Number); return { el, a, b, at: +el.dataset.at }; });
    let scene = null, now = null, raf = 0, seen = true, last = 0, slow = 0, count = 0, shown = 0;
    const alert = tags.map(() => 0);
    const room = () => journey.offsetHeight - stage.offsetHeight;
    const progress = () => clamp(-journey.getBoundingClientRect().top / Math.max(1, room()));
    const paint = (p) => {
      for (const s of stops) {
        const fade = .035, v = Math.min(s.a <= 0 ? 1 : clamp((p - s.a) / fade), clamp((s.b - p) / fade));
        const rise = p < s.at ? 1 - v : v - 1;
        s.el.style.setProperty("--o", v.toFixed(3)); s.el.style.setProperty("--y", rise.toFixed(3));
        s.el.classList.toggle("is-on", v > .5);
      }
      const step = p < .6 ? 0 : p < .735 ? 1 : 2;
      tags.forEach((t, i) => {
        const [name, kind] = STATUS[STEPS[step][i]];
        if (t.dataset.kind !== kind) { t.dataset.kind = kind; t.lastElementChild.textContent = name; }
      });
      return step;
    };
    const frame = (t) => {
      raf = 0; if (!seen || document.hidden) return;
      raf = requestAnimationFrame(frame);
      const goal = progress(), dt = Math.min(100, t - last);
      now ??= goal;
      const idle = Math.abs(goal - now) < .00005;
      if (idle && dt < 30) return; // standing still: half the frames are enough
      last = t;
      now = idle ? goal : now + (goal - now) * (1 - Math.exp(-dt / 110));
      const step = paint(now);
      if (!scene) return;
      const states = STEPS[step].map((s, i) => {
        alert[i] += ((s === 1 ? 1 : 0) - alert[i]) * (1 - Math.exp(-dt / 220));
        return { alert: alert[i] * (.82 + .18 * Math.sin(t / 420)), color: [RUN, WAIT, DONE][s] };
      });
      scene.draw(now, t / 1000, states);
      if (!shown++) canvas.classList.add("is-ready");
      const w = stage.clientWidth, h = canvas.clientHeight, tall = w / Math.max(1, h) < .95, open = clamp((now - .44) / .03) * clamp((.86 - now) / .03);
      const boxes = scene.labels.map((l, i) => {
        const gap = tall ? 6 : 12, th = tags[i].offsetHeight, half = tags[i].offsetWidth / 2;
        const x = l.x * w, y = l.far ? (l.y - l.r) * h - th - (tall ? 6 : 10) : (l.y + l.r) * h + (i === 0 ? gap + alert[0] * l.r * h * .6 : gap);
        return { x, y, half, th, far: l.far, on: l.on, ok: x > half + 8 && x < w - half - 8 && y < h - 50 };
      });
      if (tall && open > .01) {
        const minY = header.offsetHeight + 8, maxY = h - 56;
        for (let pass = 0; pass < 3; pass++) {
          for (let i = 0; i < boxes.length; i++) {
            const a = boxes[i]; if (!a.ok || a.on < .05) continue;
            for (let j = i + 1; j < boxes.length; j++) {
              const b = boxes[j]; if (!b.ok || b.on < .05) continue;
              const ox = (a.half + b.half + 8) - Math.abs(a.x - b.x);
              const oy = ((a.th + b.th) / 2 + 4) - Math.abs((a.y + a.th / 2) - (b.y + b.th / 2));
              if (ox > 0 && oy > 0) {
                if (oy <= ox * .85) {
                  const dy = oy / 2, dir = (a.y + a.th / 2) <= (b.y + b.th / 2) ? -1 : 1;
                  a.y += dir * dy; b.y -= dir * dy;
                } else {
                  const dx = ox / 2, dir = a.x <= b.x ? -1 : 1;
                  a.x += dir * dx; b.x -= dir * dx;
                }
              }
            }
          }
          boxes.forEach((b) => {
            if (!b.ok) return;
            b.x = Math.min(w - b.half - 8, Math.max(b.half + 8, b.x));
            b.y = Math.min(maxY - b.th, Math.max(minY, b.y));
          });
        }
      }
      boxes.forEach((b, i) => {
        tags[i].style.opacity = b.ok ? b.on * open : 0;
        tags[i].style.transform = `translate(${b.x.toFixed(1)}px, ${b.y.toFixed(1)}px) translateX(-50%)`;
      });
      // too slow for this machine: draw fewer pixels
      if (shown > 5) { slow += dt; if (++count === 12) { if (slow / 12 > 42 && scene.quality > .15) { scene.quality *= .62; scene.resize(); } slow = count = 0; } }
    };
    const wake = () => { raf ||= requestAnimationFrame(frame); };
    const boot = () => { scene = window.OrbitCosmos?.(canvas) || null; scene?.resize(); };
    const nav = () => header.classList.toggle("is-away", journey.getBoundingClientRect().bottom < innerHeight * .9);
    const off = new AbortController(), on = { signal: off.signal, passive: true };
    addEventListener("scroll", nav, on);
    document.addEventListener("visibilitychange", wake, on);
    canvas.addEventListener("webglcontextlost", (e) => { e.preventDefault(); scene = null; canvas.classList.remove("is-ready"); shown = 0; }, { signal: off.signal });
    canvas.addEventListener("webglcontextrestored", boot, on);
    // keyboard focus brings its stop into view
    journey.addEventListener("focusin", (e) => { const s = stops.find((x) => x.el.contains(e.target)); if (s && !s.el.classList.contains("is-on")) trip.to(s.at); }, on);
    const ro = new ResizeObserver(() => scene?.resize()); ro.observe(canvas);
    const io = new IntersectionObserver(([e]) => { seen = e.isIntersecting; if (seen) wake(); }); io.observe(journey);
    journey.classList.add("is-live"); header.classList.add("is-fixed"); nav(); paint(progress()); wake();
    const later = window.requestIdleCallback || ((f) => setTimeout(f, 60));
    later(() => { if (!off.signal.aborted && !scene) boot(); }, { timeout: 600 });
    return {
      to: (at) => scrollTo({ top: journey.offsetTop + room() * at, behavior: calm.matches ? "auto" : "smooth" }),
      stop: (el) => stops.find((s) => s.el === el),
      end: () => { off.abort(); ro.disconnect(); io.disconnect(); cancelAnimationFrame(raf); raf = 0; seen = false; journey.classList.remove("is-live"); header.classList.remove("is-fixed", "is-away"); },
    };
  };
  const canFly = (() => { try { return !!document.createElement("canvas").getContext("webgl2"); } catch { return false; } })();
  const plan = () => { if (calm.matches) { trip?.end(); trip = null; } else if (canFly && !trip) trip = startTrip(); journey.classList.toggle("is-still", !trip); };
  if (journey) { plan(); calm.addEventListener("change", plan); }

  /* ---------- clipes ----------
     Só baixam perto da tela, só tocam visíveis. Com movimento reduzido fica o
     quadro parado, e o botão toca se a pessoa quiser. */
  const clips = $$("[data-clip]").map((el) => {
    const video = $("video", el), button = $(".clip-toggle", el), name = el.dataset.clip;
    const clip = { el, video, held: calm.matches, seen: false };
    const label = () => {
      const paused = clip.held;
      el.classList.toggle("is-paused", paused);
      button.setAttribute("aria-label", `${paused ? "Play" : "Pause"} video: ${name}`);
    };
    clip.sync = () => {
      if (clip.seen && !clip.held && !document.hidden) {
        if (!video.src) { video.src = video.dataset.src; }
        video.play().catch((e) => { if (e.name === "NotAllowedError") { clip.held = true; label(); } });
      } else video.pause();
      label();
    };
    video.muted = true;
    video.addEventListener("playing", () => el.classList.add("is-live"));
    button.addEventListener("click", () => { clip.held = !clip.held; clip.sync(); });
    new IntersectionObserver(([e]) => { clip.seen = e.intersectionRatio >= .3; clip.sync(); }, { threshold: [0, .3, .6] }).observe($(".clip-frame", el));
    label();
    return clip;
  });
  document.addEventListener("visibilitychange", () => clips.forEach((c) => c.sync()));
  calm.addEventListener("change", () => clips.forEach((c) => { c.held = calm.matches; c.sync(); }));

  /* O amanhecer toca uma vez, quando a seção chega, e para no último quadro. */
  const dawn = $("[data-dawn]");
  if (dawn && !calm.matches) {
    const v = $("video", dawn); v.muted = true;
    v.addEventListener("playing", () => dawn.classList.add("is-live"), { once: true });
    new IntersectionObserver(([e], o) => { if (e.isIntersecting) { v.src = v.dataset.src; v.preload = "auto"; v.load(); o.disconnect(); } }, { rootMargin: "700px" }).observe(dawn);
    new IntersectionObserver(([e], o) => { if (e.intersectionRatio >= .35) { v.play().catch(() => {}); o.disconnect(); } }, { threshold: [.35] }).observe(dawn);
  }

  /* ---------- abas ---------- */
  $$("[data-tabs]").forEach((root) => {
    const tabs = $$("[role=tab]", root), panels = tabs.map((t) => document.getElementById(t.getAttribute("aria-controls")));
    const pick = (i, focus) => {
      tabs.forEach((t, k) => { t.setAttribute("aria-selected", k === i); t.tabIndex = k === i ? 0 : -1; panels[k].hidden = k !== i; });
      if (focus) { tabs[i].focus(); }
      const list = tabs[i].parentElement;
      list.scrollTo?.({ left: tabs[i].offsetLeft - list.offsetWidth / 2 + tabs[i].offsetWidth / 2, behavior: calm.matches ? "auto" : "smooth" });
    };
    tabs.forEach((t, i) => {
      t.addEventListener("click", () => pick(i));
      t.addEventListener("keydown", (e) => {
        const to = { ArrowRight: (i + 1) % tabs.length, ArrowLeft: (i + tabs.length - 1) % tabs.length, Home: 0, End: tabs.length - 1 }[e.key];
        if (to !== undefined) { e.preventDefault(); pick(to, true); }
      });
    });
    tabs.forEach((t, k) => { panels[k].hidden = k !== 0; });
  });

  /* ---------- links internos ----------
     Funcionam também quando a página é servida com <base> (a prévia). */
  const go = (hash) => {
    const el = document.getElementById(hash.slice(1)); if (!el) return;
    const stop = trip?.stop(el);
    if (stop) trip.to(stop.at);
    else if (hash === "#top") scrollTo({ top: 0, behavior: calm.matches ? "auto" : "smooth" });
    else el.scrollIntoView({ behavior: calm.matches ? "auto" : "smooth" });
    if (!el.hasAttribute("tabindex")) el.tabIndex = -1;
    el.focus({ preventScroll: true });
    try { history.replaceState(null, "", location.pathname + location.search + hash); } catch { /* sem histórico */ }
  };
  document.addEventListener("click", (e) => {
    const a = e.target.closest('a[href^="#"]');
    if (a && !e.ctrlKey && !e.metaKey && !e.shiftKey) { e.preventDefault(); go(a.getAttribute("href")); }
  });

  /* ---------- visitor OS detection ---------- */
  const rel = "https://github.com/cpracideli/orbit/releases/latest/download/";
  const ua = navigator.userAgent, phone = /Android|iPhone|iPad|Mobile/i.test(ua);
  const os = phone ? "" : /Windows/i.test(ua) ? "windows" : /Macintosh|Mac OS X/i.test(ua) ? "macos" : /Linux|X11/i.test(ua) ? "linux" : "";
  const osLink = $("[data-os-link]"), osOther = $("[data-os-other]");
  if (os && osLink && osOther) {
    const map = {
      windows: ["Download for Windows", "orbit-windows-x86_64-setup.exe", "Other formats, Linux and macOS"],
      linux: ["Download for Linux", "orbit-linux-x86_64.AppImage", "Other formats, Windows and macOS"],
      macos: ["Download for macOS", "orbit-macos-arm64.tar.gz", "Other formats, Windows and Linux"],
    };
    const [label, file, other] = map[os];
    osLink.textContent = label;
    osLink.href = rel + file;
    osOther.textContent = other;
  }

  $$("[data-copy]").forEach((b) => b.addEventListener("click", async () => {
    const code = $("code", b.parentElement);
    try { await navigator.clipboard.writeText(code.textContent); b.textContent = "Copied"; }
    catch { getSelection().selectAllChildren(code); b.textContent = "Selected"; }
    setTimeout(() => { b.textContent = "Copy"; }, 1800);
  }));

  /* ---------- command palette ---------- */
  const gh = "https://github.com/cpracideli/orbit";
  const onHome = Boolean($("#agents"));
  const home = (hash) => (onHome ? hash : "./" + hash);
  const items = [
    ["Download for Windows", "Installer", rel + "orbit-windows-x86_64-setup.exe", "get install exe setup windows"],
    ["Download for Linux", "AppImage", rel + "orbit-linux-x86_64.AppImage", "get install linux appimage"],
    ["Download for macOS", "Apple Silicon (.tar.gz)", rel + "orbit-macos-arm64.tar.gz", "get install mac macos apple silicon arm64 tar"],
    ["Benchmarks & Rust performance", "Page", "benchmarks.html", "speed performance rust throughput memory latency reflow size"],
    ["Download & verify guide", "Page", "download.html", "deb rpm dnf portable binary gpg sha256 build source"],
    ["Sponsor & funding roadmap", "Page", "sponsor.html", "donate sponsor support relay server ios android native apps"],
    ["Sponsor on GitHub", "Support", "https://github.com/sponsors/cpracideli", "donate sponsor support funding github sponsors"],
    ["Agents and their states", "Section", home("#agents"), "claude codex antigravity github copilot opencode qwen"],
    ["Terminal, Git, editor and themes", "Section", home("#features"), "features blocks palette ssh autonomy voice lsp"],
    ["Orbit on your phone", "Section", home("#phone"), "remote mobile qr relay iphone android"],
    ["Questions", "Section", home("#faq"), "faq price free cost macos"],
    ["Code on GitHub", "Link", gh, "source repository"],
    ["Release notes", "Link", gh + "/releases", "what's new changelog versions"],
    ["Documentation", "Link", gh + "/blob/main/docs/README.md", "docs help"],
    ["Privacy policy", "Link", gh + "/blob/main/PRIVACY.md", "data telemetry"],
  ];
  const box = $("#palette"), input = $("input", box), list = $("ul", box), note = $("p", box);
  const plain = (s) => s.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "");
  let hits = items, at = 0;
  const paint = () => {
    list.replaceChildren(...hits.map(([name, kind], i) => {
      const li = document.createElement("li"), small = document.createElement("small");
      li.role = "option"; li.id = "op-" + i; li.setAttribute("aria-selected", i === at);
      small.textContent = kind; li.append(name, small);
      li.addEventListener("click", () => run(i));
      li.addEventListener("pointermove", () => { if (at !== i) { at = i; mark(); } });
      return li;
    }));
    note.textContent = hits.length ? "" : "Nothing by that name. Try “download” or “phone”.";
    mark();
  };
  const mark = () => {
    [...list.children].forEach((li, i) => li.setAttribute("aria-selected", i === at));
    hits.length ? input.setAttribute("aria-activedescendant", "op-" + at) : input.removeAttribute("aria-activedescendant");
    list.children[at]?.scrollIntoView({ block: "nearest" });
  };
  const run = (i) => {
    const to = hits[i]?.[2]; if (!to) return;
    box.close();
    to[0] === "#" ? setTimeout(() => go(to)) : location.assign(to);
  };
  const open = () => { input.value = ""; hits = items; at = 0; box.showModal(); paint(); input.focus(); };
  $$("[data-palette]").forEach((b) => b.addEventListener("click", open));
  input.addEventListener("input", () => { const q = plain(input.value.trim()); hits = items.filter((x) => plain(x[0] + " " + x[1] + " " + x[3]).includes(q)); at = 0; paint(); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); if (hits.length) { at = (at + (e.key === "ArrowDown" ? 1 : hits.length - 1)) % hits.length; mark(); } }
    else if (e.key === "Enter") { e.preventDefault(); run(at); }
  });
  box.addEventListener("click", (e) => { if (e.target === box) box.close(); });
  addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "k") { e.preventDefault(); box.open ? box.close() : open(); }
  });
})();
