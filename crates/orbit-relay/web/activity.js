// Activity Insights screen (`activity_metrics` capability): 52-week heatmap, daily bars (14d/30d),
// monthly bars (12m), metric switcher and project filter. Pull-only, drops stale replies by matching
// echoed `project` and `metric`, and uses the host's `today` date (never the browser's clock).

import { t, language } from "./i18n.js";

export const ACTIVITY_METRICS = ["contributions", "lines", "tokens", "cost"];
export const ACTIVITY_DAYS = [14, 30];

const MONTHS_EN = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_PT = ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"];
const DOW_EN = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DOW_PT = ["dom", "seg", "ter", "qua", "qui", "sex", "sáb"];

/** Parses a `YYYY-MM-DD` (or `YYYY-MM`) string as a calendar date without local timezone shifts. */
export function parseIsoDate(iso) {
  const match = /^(\d{4})-(\d{2})(?:-(\d{2}))?$/.exec(String(iso ?? "").trim());
  if (!match) return null;
  const y = Number(match[1]);
  const m = Number(match[2]);
  const d = match[3] ? Number(match[3]) : 1;
  if (m < 1 || m > 12 || d < 1 || d > 31) return null;
  return { y, m, d };
}

function toIsoDate(date) {
  const y = String(date.getUTCFullYear()).padStart(4, "0");
  const m = String(date.getUTCMonth() + 1).padStart(2, "0");
  const d = String(date.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

/** Adds `offset` calendar days to a `YYYY-MM-DD` string in UTC (immune to DST). */
export function addIsoDays(iso, offset) {
  const p = parseIsoDate(iso);
  if (!p) return "";
  return toIsoDate(new Date(Date.UTC(p.y, p.m - 1, p.d + offset)));
}

/** Adds `offset` calendar months to a `YYYY-MM-DD` or `YYYY-MM` string in UTC. */
export function addIsoMonths(iso, offset) {
  const p = parseIsoDate(iso);
  if (!p) return "";
  return toIsoDate(new Date(Date.UTC(p.y, p.m - 1 + offset, 1)));
}

/** Day of week (0 = Sunday .. 6 = Saturday) for a `YYYY-MM-DD` string. */
export function isoWeekday(iso) {
  const p = parseIsoDate(iso);
  if (!p) return 0;
  return new Date(Date.UTC(p.y, p.m - 1, p.d)).getUTCDay();
}

export function formatDayShort(iso, lang = language) {
  const p = parseIsoDate(iso);
  if (!p) return String(iso ?? "");
  const months = lang === "pt" ? MONTHS_PT : MONTHS_EN;
  return lang === "pt" ? `${p.d} ${months[p.m - 1]}` : `${months[p.m - 1]} ${p.d}`;
}

export function formatDayLong(iso, lang = language) {
  const p = parseIsoDate(iso);
  if (!p) return String(iso ?? "");
  const months = lang === "pt" ? MONTHS_PT : MONTHS_EN;
  const dows = lang === "pt" ? DOW_PT : DOW_EN;
  const dow = dows[isoWeekday(iso)];
  return lang === "pt"
    ? `${dow}, ${p.d} ${months[p.m - 1]} ${p.y}`
    : `${dow}, ${months[p.m - 1]} ${p.d}, ${p.y}`;
}

export function formatMonthShort(iso, lang = language) {
  const p = parseIsoDate(iso);
  if (!p) return String(iso ?? "");
  const months = lang === "pt" ? MONTHS_PT : MONTHS_EN;
  return months[p.m - 1];
}

export function formatMonthYear(iso, lang = language) {
  const p = parseIsoDate(iso);
  if (!p) return String(iso ?? "");
  const months = lang === "pt" ? MONTHS_PT : MONTHS_EN;
  return `${months[p.m - 1]} ${p.y}`;
}

export function formatCompactNumber(value) {
  const n = Number(value) || 0;
  const abs = Math.abs(n);
  if (abs >= 1e9) return `${Number((n / 1e9).toFixed(1))}B`;
  if (abs >= 1e6) return `${Number((n / 1e6).toFixed(1))}M`;
  if (abs >= 1e4) return `${Number((n / 1e3).toFixed(1))}k`;
  return Math.round(n).toLocaleString("en-US");
}

export function formatFullNumber(value) {
  return Math.round(Number(value) || 0).toLocaleString("en-US");
}

/** Formats integer micro-dollars as USD (`$0.00`, `<$0.01`, `$12.35`, `$1.2k`). */
export function formatCostMicros(micros, { compact = false } = {}) {
  const n = Number(micros) || 0;
  if (n <= 0) return "$0.00";
  const usd = n / 1_000_000;
  if (usd < 0.01) return "<$0.01";
  if (compact && usd >= 10_000) return `$${Number((usd / 1000).toFixed(1))}k`;
  if (compact && usd >= 1_000) return `$${Math.round(usd).toLocaleString("en-US")}`;
  return `$${usd.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

export function formatMetricValue(metric, value, { compact = true } = {}) {
  if (metric === "cost") return formatCostMicros(value, { compact });
  return compact ? formatCompactNumber(value) : formatFullNumber(value);
}

export function metricLabel(metric) {
  switch (metric) {
    case "lines": return t("Linhas");
    case "tokens": return "Tokens";
    case "cost": return t("Custo");
    default: return t("Contribuições");
  }
}

export function metricUnit(metric, count) {
  const one = Number(count) === 1;
  switch (metric) {
    case "lines": return one ? t("linha") : t("linhas");
    case "tokens": return one ? "token" : "tokens";
    case "cost": return "";
    default: return one ? t("contribuição") : t("contribuições");
  }
}

export function normalizeMetric(metric) {
  return ACTIVITY_METRICS.includes(metric) ? metric : "contributions";
}

export function normalizeDays(days) {
  return Number(days) === 14 ? 14 : 30;
}

/** Extracts the active metric series from a `RemoteActivitySeries`. */
export function seriesMetricValues(series, metric) {
  if (!series) return [];
  const len = Math.max(
    series.commits?.length ?? 0,
    series.turns?.length ?? 0,
    series.added?.length ?? 0,
    series.removed?.length ?? 0,
    series.tokens?.length ?? 0,
    series.cost_micros?.length ?? 0,
  );
  const out = new Array(len);
  for (let i = 0; i < len; i += 1) {
    if (metric === "lines") {
      out[i] = (Number(series.added?.[i]) || 0) + (Number(series.removed?.[i]) || 0);
    } else if (metric === "tokens") {
      out[i] = Number(series.tokens?.[i]) || 0;
    } else if (metric === "cost") {
      out[i] = Number(series.cost_micros?.[i]) || 0;
    } else {
      out[i] = (Number(series.commits?.[i]) || 0) + (Number(series.turns?.[i]) || 0);
    }
  }
  return out;
}

function seriesRow(series, index) {
  if (!series || index < 0) return null;
  const commits = Number(series.commits?.[index]) || 0;
  const turns = Number(series.turns?.[index]) || 0;
  const files = Number(series.files?.[index]) || 0;
  const added = Number(series.added?.[index]) || 0;
  const removed = Number(series.removed?.[index]) || 0;
  const tokens = Number(series.tokens?.[index]) || 0;
  const costMicros = Number(series.cost_micros?.[index]) || 0;
  return {
    commits,
    turns,
    contributions: commits + turns,
    files,
    added,
    removed,
    lines: added + removed,
    tokens,
    costMicros,
  };
}

/** Clean Y-axis upper bound matching the prototype. */
export function niceCeiling(max) {
  if (!Number.isFinite(max) || max <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(max / 2 || 1));
  for (const m of [1, 2, 2.5, 5, 10]) {
    if (m * p * 2 >= max) return m * p * 2;
  }
  return max;
}

function sumValues(arr) {
  let total = 0;
  for (let i = 0; i < arr.length; i += 1) total += Number(arr[i]) || 0;
  return total;
}

/** Computes the 4 KPI tiles from the host's `activity_metrics_result`. */
export function computeActivityKpis(data, metric) {
  const values = data?.heatmap?.values ?? [];
  const n = values.length;
  const todayVal = n > 0 ? (Number(values[n - 1]) || 0) : 0;
  const last30 = values.slice(Math.max(0, n - 30));
  const prev30 = values.slice(Math.max(0, n - 60), Math.max(0, n - 30));
  const total30 = sumValues(last30);
  const prevTotal30 = sumValues(prev30);
  const dailyAvg = last30.length ? total30 / last30.length : 0;
  const pctVsPrior30 = prevTotal30 > 0 ? Math.round(((total30 - prevTotal30) / prevTotal30) * 100) : null;

  let bestValue = 0;
  let bestIndex = -1;
  for (let i = 0; i < n; i += 1) {
    const v = Number(values[i]) || 0;
    if (v > bestValue) {
      bestValue = v;
      bestIndex = i;
    }
  }
  const bestDate = bestIndex >= 0 && data?.heatmap?.start
    ? addIsoDays(data.heatmap.start, bestIndex)
    : "";

  return {
    metric,
    todayVal,
    dailyAvg,
    total30,
    pctVsPrior30,
    currentStreak: Number(data?.heatmap?.current_streak) || 0,
    longestStreak: Number(data?.heatmap?.longest_streak) || 0,
    bestValue,
    bestDate,
  };
}

/** Holds Activity screen state, request/reply correlation, and selections. */
export class ActivityController {
  constructor() {
    this.project = null;
    this.metric = "contributions";
    this.days = 30;
    this.data = null;
    this.projects = [];
    this.loading = false;
    this.error = "";
    this.selectedDay = null;
    this.selectedDaily = null;
    this.selectedMonth = null;
    this.menuOpen = false;
  }

  reset() {
    this.project = null;
    this.data = null;
    this.projects = [];
    this.loading = false;
    this.error = "";
    this.selectedDay = null;
    this.selectedDaily = null;
    this.selectedMonth = null;
    this.menuOpen = false;
  }

  /** True only when `this.data` matches the currently selected project, metric, and daily range. */
  hasMatchingData() {
    if (!this.data) return false;
    const dataProject = this.data.project ?? null;
    const dataMetric = normalizeMetric(this.data.metric);
    if (dataProject !== this.project || dataMetric !== this.metric) return false;
    const dailyLen = this.data.daily?.commits?.length ?? 0;
    if (dailyLen > 0 && dailyLen !== this.days) return false;
    return true;
  }

  /** Pulls `get_activity_metrics` when connected and the host advertises `activity_metrics`. */
  request({ connected, capable, send }) {
    if (!connected || !capable) {
      this.loading = false;
      return false;
    }
    this.loading = true;
    this.error = "";
    send({
      type: "get_activity_metrics",
      project: this.project,
      metric: this.metric,
      days: this.days,
    });
    return true;
  }

  setMetric(metric, opts) {
    const next = normalizeMetric(metric);
    if (next === this.metric && this.hasMatchingData() && !this.error) return false;
    this.metric = next;
    this.error = "";
    return this.request(opts);
  }

  setDays(days, opts) {
    const next = normalizeDays(days);
    if (next === this.days && this.hasMatchingData() && !this.error) return false;
    this.days = next;
    this.selectedDaily = null;
    this.error = "";
    return this.request(opts);
  }

  setProject(projectId, opts) {
    const next = projectId ? String(projectId) : null;
    this.menuOpen = false;
    if (next === this.project && this.hasMatchingData() && !this.error) return false;
    this.project = next;
    this.selectedDaily = null;
    this.selectedMonth = null;
    this.error = "";
    return this.request(opts);
  }

  /** Accepts a reply only if echoed `project`, `metric`, and daily window match current state. */
  onResult(message) {
    if (!message || message.type !== "activity_metrics_result") return false;
    const msgProject = message.project ?? null;
    const msgMetric = normalizeMetric(message.metric);
    if (msgProject !== this.project || msgMetric !== this.metric) return false;
    const dailyLen = message.daily?.commits?.length ?? 0;
    if (dailyLen > 0 && dailyLen !== this.days) return false;

    this.data = message;
    if (Array.isArray(message.projects)) this.projects = message.projects;
    this.loading = false;
    this.error = "";
    const n = message.heatmap?.values?.length ?? 0;
    if (n === 0) {
      this.selectedDay = null;
    } else if (this.selectedDay === null || this.selectedDay < 0 || this.selectedDay >= n) {
      this.selectedDay = n - 1;
    }
    if (this.selectedDaily !== null && (this.selectedDaily < 0 || this.selectedDaily >= dailyLen)) {
      this.selectedDaily = null;
    }
    const monthlyLen = message.monthly?.commits?.length ?? 0;
    if (this.selectedMonth !== null && (this.selectedMonth < 0 || this.selectedMonth >= monthlyLen)) {
      this.selectedMonth = null;
    }
    return true;
  }

  /** Clears loading state when an in-flight request fails (e.g. `invalid_payload`). */
  onError(message) {
    if (!this.loading) return false;
    this.loading = false;
    this.error = message?.message || t("Não foi possível carregar a atividade.");
    return true;
  }

  isEmpty() {
    if (!this.hasMatchingData()) return false;
    const values = this.data.heatmap?.values ?? [];
    const active = Number(this.data.heatmap?.active_days) || 0;
    return active === 0 && sumValues(values) === 0;
  }
}

function renderBreakdown(title, row, metric, { escapeHtml }) {
  const hl = (m) => (m === metric ? " hl" : "");
  return `<div class="act-detail" role="region" aria-label="${escapeHtml(title)}">
    <div class="act-detail-head"><strong>${escapeHtml(title)}</strong></div>
    <dl class="act-detail-grid">
      <div class="act-detail-item${hl("contributions")}"><dt>${t("Contribuições")}</dt><dd class="mono">${escapeHtml(formatFullNumber(row.contributions))} <small>(${row.commits}c · ${row.turns}t)</small></dd></div>
      <div class="act-detail-item${hl("lines")}"><dt>${t("Linhas")}</dt><dd class="mono"><span class="act-plus">+${escapeHtml(formatCompactNumber(row.added))}</span> <span class="act-minus">−${escapeHtml(formatCompactNumber(row.removed))}</span></dd></div>
      <div class="act-detail-item"><dt>${t("Edições diárias de arquivos")}</dt><dd class="mono">${escapeHtml(formatFullNumber(row.files))}</dd></div>
      <div class="act-detail-item${hl("tokens")}"><dt>Tokens</dt><dd class="mono">${escapeHtml(formatCompactNumber(row.tokens))}</dd></div>
      <div class="act-detail-item${hl("cost")}"><dt>${t("Custo")}</dt><dd class="mono">${escapeHtml(formatCostMicros(row.costMicros))}</dd></div>
    </dl>
  </div>`;
}

function renderHeatmap(ctrl, { escapeHtml, lang }) {
  const data = ctrl.data;
  const metric = normalizeMetric(data.metric);
  const hm = data.heatmap ?? {};
  const values = hm.values ?? [];
  const levelsStr = String(hm.levels ?? "");
  const start = hm.start || data.today || "";
  const n = values.length;
  const weeks = Math.max(1, Math.ceil(n / 7));
  const dows = lang === "pt" ? DOW_PT : DOW_EN;
  const sel = ctrl.selectedDay ?? (n > 0 ? n - 1 : -1);

  let cells = `<span class="act-dl"></span>${dows.map((d, i) => `<span class="act-dl">${i % 2 === 1 ? escapeHtml(d) : ""}</span>`).join("")}`;
  let lastMonthLabel = -9;

  for (let w = 0; w < weeks; w += 1) {
    const i0 = w * 7;
    const endIdx = Math.min(n - 1, i0 + 6);
    const weekEndIso = addIsoDays(start, endIdx);
    const prevEndIso = w > 0 ? addIsoDays(start, i0 - 1) : "";
    const curParsed = parseIsoDate(weekEndIso);
    const prevParsed = parseIsoDate(prevEndIso);
    const monthChanged = w === 0 || (curParsed && prevParsed && curParsed.m !== prevParsed.m);
    let label = "";
    if (monthChanged && w - lastMonthLabel >= 3 && w <= weeks - 2) {
      label = formatMonthShort(weekEndIso, lang);
      lastMonthLabel = w;
    }
    cells += `<span class="act-ml">${escapeHtml(label)}</span>`;
    for (let d = 0; d < 7; d += 1) {
      const idx = i0 + d;
      if (idx >= n) {
        cells += '<span class="act-cell-pad" aria-hidden="true"></span>';
        continue;
      }
      const val = Number(values[idx]) || 0;
      const lvl = Math.min(4, Math.max(0, Number(levelsStr[idx]) || 0));
      const iso = addIsoDays(start, idx);
      const isSel = idx === sel;
      const isToday = idx === n - 1;
      const valText = formatMetricValue(metric, val, { compact: false });
      const unit = metricUnit(metric, val);
      const aria = `${formatDayLong(iso, lang)}: ${valText}${unit ? ` ${unit}` : ""}`;
      cells += `<button type="button" class="act-cell l${lvl}${isSel ? " sel" : ""}${isToday ? " today" : ""}" data-act-day="${idx}" tabindex="${isSel ? 0 : -1}" aria-pressed="${isSel}" aria-label="${escapeHtml(aria)}"></button>`;
    }
  }

  const total = sumValues(values);
  const activeDays = Number(hm.active_days) || 0;
  const totalText = formatMetricValue(metric, total, { compact: true });
  const unitAll = metricUnit(metric, total);
  const sub = unitAll
    ? t("{0} {1} em {2} dias ativos · {3} semanas", totalText, unitAll, activeDays, weeks)
    : t("{0} em {1} dias ativos · {2} semanas", totalText, activeDays, weeks);

  let inspector = "";
  if (sel >= 0 && sel < n) {
    const selIso = addIsoDays(start, sel);
    const selVal = Number(values[sel]) || 0;
    const selValText = formatMetricValue(metric, selVal, { compact: false });
    const selUnit = metricUnit(metric, selVal);
    // If the selected heatmap day falls inside the daily series, show its full breakdown too.
    const dailyStart = data.daily?.start;
    const dailyLen = data.daily?.commits?.length ?? 0;
    let dailyRow = null;
    if (dailyStart && dailyLen > 0) {
      for (let k = 0; k < dailyLen; k += 1) {
        if (addIsoDays(dailyStart, k) === selIso) {
          dailyRow = seriesRow(data.daily, k);
          break;
        }
      }
    }
    inspector = `<p class="act-hfoot">${t("Selecionado:")} <strong>${escapeHtml(formatDayLong(selIso, lang))}</strong> · <span class="mono">${escapeHtml(selValText)}</span>${selUnit ? ` ${escapeHtml(selUnit)}` : ""}</p>${dailyRow ? renderBreakdown(formatDayLong(selIso, lang), dailyRow, metric, { escapeHtml }) : ""}`;
  }

  return `<section class="act-block">
    <div class="act-bh">
      <div class="act-bh-copy">
        <h2>${escapeHtml(metricLabel(metric))}</h2>
        <p>${escapeHtml(sub)}</p>
      </div>
      <div class="act-legend" aria-label="${t("Escala de intensidade")}">
        <span>${t("Menos")}</span>
        ${[0, 1, 2, 3, 4].map((l) => `<i class="l${l}"></i>`).join("")}
        <span>${t("Mais")}</span>
      </div>
    </div>
    <div class="act-heatwrap" id="activity-heatwrap">
      <div class="act-heat" style="grid-template-columns:28px repeat(${weeks},12px)">${cells}</div>
    </div>
    ${inspector}
  </section>`;
}

function renderXAxis(items, escapeHtml) {
  return items.map((x, i) => {
    if (!x.label) return "";
    const pct = ((i + 0.5) / items.length) * 100;
    let style;
    if (pct < 12) {
      style = "left:0;transform:none";
    } else if (pct > 88) {
      style = "right:0;transform:none";
    } else {
      style = `left:${pct}%`;
    }
    return `<span style="${style}">${escapeHtml(x.label)}</span>`;
  }).join("");
}

function renderBarPlot(items, metric, { avg = null, splitLines = false, dataAttr, selectedIndex, escapeHtml }) {
  if (splitLines) {
    const maxPos = Math.max(...items.map((x) => x.added), 1);
    const maxNeg = Math.max(...items.map((x) => x.removed), 1);
    const topPos = niceCeiling(maxPos);
    const topNeg = niceCeiling(maxNeg);
    const bars = items.map((item, idx) => {
      const addH = (item.added / topPos) * 100;
      const remH = (item.removed / topNeg) * 100;
      const isSel = idx === selectedIndex;
      const aria = `${item.title}: +${formatFullNumber(item.added)} -${formatFullNumber(item.removed)}`;
      return `<button type="button" class="act-bar act-bar-split${item.partial ? " partial" : ""}${isSel ? " on" : ""}" ${dataAttr}="${idx}" aria-pressed="${isSel}" aria-label="${escapeHtml(aria)}">
        <span class="act-split-pos"><i style="height:${addH}%;${item.added ? "min-height:2px" : ""}"></i></span>
        <span class="act-split-neg"><i style="height:${remH}%;${item.removed ? "min-height:2px" : ""}"></i></span>
      </button>`;
    }).join("");
    const xaxis = renderXAxis(items, escapeHtml);
    return `<div class="act-plot act-plot-split">
      <div class="act-grid" style="bottom:100%"><span>+${escapeHtml(formatCompactNumber(topPos))}</span></div>
      <div class="act-grid act-grid-zero" style="bottom:50%"><span>0</span></div>
      <div class="act-grid" style="bottom:0%"><span>−${escapeHtml(formatCompactNumber(topNeg))}</span></div>
      <div class="act-bars">${bars}</div>
    </div>
    <div class="act-xaxis">${xaxis}</div>`;
  }

  const maxVal = Math.max(...items.map((x) => x.v), 1);
  const top = niceCeiling(maxVal);
  const grid = [0, 0.5, 1].map((f) => `<div class="act-grid" style="bottom:${f * 100}%"><span>${escapeHtml(formatMetricValue(metric, top * f, { compact: true }))}</span></div>`).join("");
  const bars = items.map((item, idx) => {
    const h = (item.v / top) * 100;
    const isSel = idx === selectedIndex;
    const valText = formatMetricValue(metric, item.v, { compact: false });
    const unit = metricUnit(metric, item.v);
    const aria = `${item.title}: ${valText}${unit ? ` ${unit}` : ""}`;
    return `<button type="button" class="act-bar${item.partial ? " partial" : ""}${isSel ? " on" : ""}" ${dataAttr}="${idx}" aria-pressed="${isSel}" aria-label="${escapeHtml(aria)}"><i style="height:${h}%;${item.v ? "min-height:2px" : ""}"></i></button>`;
  }).join("");
  const avgLine = avg !== null && avg > 0
    ? `<div class="act-avg" style="bottom:${Math.min(100, (avg / top) * 100)}%"></div>`
    : "";
  const xaxis = renderXAxis(items, escapeHtml);
  return `<div class="act-plot">${grid}<div class="act-bars">${bars}</div>${avgLine}</div><div class="act-xaxis">${xaxis}</div>`;
}

function renderDailyChart(ctrl, { escapeHtml, lang }) {
  const metric = normalizeMetric(ctrl.data.metric);
  const daily = ctrl.data.daily;
  const values = seriesMetricValues(daily, metric);
  const len = values.length;
  const start = daily?.start || ctrl.data.today || "";
  const avg = len ? sumValues(values) / len : 0;
  const step = len <= 14 ? 3 : 7;

  const items = values.map((v, idx) => {
    const iso = addIsoDays(start, idx);
    const showLab = (len - 1 - idx) % step === 0;
    return {
      v,
      added: Number(daily?.added?.[idx]) || 0,
      removed: Number(daily?.removed?.[idx]) || 0,
      title: formatDayLong(iso, lang),
      label: showLab ? formatDayShort(iso, lang) : "",
    };
  });

  const avgText = formatMetricValue(metric, avg, { compact: true });
  const detail = ctrl.selectedDaily !== null && ctrl.selectedDaily < len
    ? renderBreakdown(
      formatDayLong(addIsoDays(start, ctrl.selectedDaily), lang),
      seriesRow(daily, ctrl.selectedDaily),
      metric,
      { escapeHtml },
    )
    : "";

  const splitLines = metric === "lines";
  const subtitle = splitLines
    ? `<span class="act-plus">+${t("adicionadas")}</span> · <span class="act-minus">−${t("removidas")}</span> · ${t("Média de {0}/dia", escapeHtml(avgText))}`
    : `<span class="act-avgkey"></span>${t("Média de {0}/dia", escapeHtml(avgText))}`;

  return `<section class="act-block">
    <div class="act-bh">
      <div class="act-bh-copy">
        <h2>${t("{0} por dia", escapeHtml(metricLabel(metric)))}</h2>
        <p>${subtitle}</p>
      </div>
      <div class="seg act-range-seg" role="group" aria-label="${t("Período diário")}">
        ${ACTIVITY_DAYS.map((d) => `<button type="button" class="seg-option${ctrl.days === d ? " active" : ""}" data-act-days="${d}" aria-pressed="${ctrl.days === d}">${d}d</button>`).join("")}
      </div>
    </div>
    ${renderBarPlot(items, metric, {
      avg: splitLines ? null : avg,
      splitLines,
      dataAttr: "data-act-daily",
      selectedIndex: ctrl.selectedDaily,
      escapeHtml,
    })}
    ${detail}
  </section>`;
}

function renderMonthlyChart(ctrl, { escapeHtml, lang }) {
  const metric = normalizeMetric(ctrl.data.metric);
  const monthly = ctrl.data.monthly;
  const values = seriesMetricValues(monthly, metric);
  const len = values.length;
  const start = monthly?.start || ctrl.data.today || "";

  const items = values.map((v, idx) => {
    const iso = addIsoMonths(start, idx);
    const partial = idx === len - 1;
    const fullTitle = formatMonthYear(iso, lang) + (partial ? ` (${t("até hoje")})` : "");
    return {
      v,
      added: Number(monthly?.added?.[idx]) || 0,
      removed: Number(monthly?.removed?.[idx]) || 0,
      partial,
      title: fullTitle,
      label: formatMonthShort(iso, lang),
    };
  });

  const firstMonth = len ? formatMonthYear(start, lang) : "";
  const lastMonth = len ? formatMonthYear(addIsoMonths(start, len - 1), lang) : "";
  const sub = len
    ? t("{0} – {1} · mês atual em andamento", firstMonth, lastMonth)
    : t("Últimos 12 meses");

  const detail = ctrl.selectedMonth !== null && ctrl.selectedMonth < len
    ? renderBreakdown(
      items[ctrl.selectedMonth].title,
      seriesRow(monthly, ctrl.selectedMonth),
      metric,
      { escapeHtml },
    )
    : "";

  return `<section class="act-block">
    <div class="act-bh">
      <div class="act-bh-copy">
        <h2>${t("{0} por mês", escapeHtml(metricLabel(metric)))}</h2>
        <p>${escapeHtml(sub)}</p>
      </div>
    </div>
    ${renderBarPlot(items, metric, {
      splitLines: metric === "lines",
      dataAttr: "data-act-month",
      selectedIndex: ctrl.selectedMonth,
      escapeHtml,
    })}
    ${detail}
  </section>`;
}

function renderProjectPicker(ctrl, { escapeHtml, icon }) {
  const projects = ctrl.projects?.length ? ctrl.projects : (ctrl.data?.projects ?? []);
  if (!projects.length) return "";
  const active = projects.find((p) => p.id === ctrl.project);
  const label = active ? active.name : t("Todos os projetos");
  const menu = ctrl.menuOpen
    ? `<div class="act-menu" role="menu">
      <button type="button" role="menuitemradio" aria-checked="${ctrl.project === null}" data-act-project="">
        <span class="act-menu-name">${t("Todos os projetos")}</span>${ctrl.project === null ? icon("check", "icon-xs") : ""}
      </button>
      ${projects.map((p) => `<button type="button" role="menuitemradio" aria-checked="${ctrl.project === p.id}" data-act-project="${escapeHtml(p.id)}">
        <span class="act-menu-name">${escapeHtml(p.name)}</span>${ctrl.project === p.id ? icon("check", "icon-xs") : ""}
      </button>`).join("")}
    </div>`
    : "";
  return `<div class="act-picker">
    <button type="button" class="act-wsbtn" data-action="activity-project-toggle" aria-haspopup="menu" aria-expanded="${ctrl.menuOpen}">
      <span class="act-wsbtn-name">${escapeHtml(label)}</span>${icon("chev-down", "icon-xs")}
    </button>
    ${menu}
  </div>`;
}

/** Renders the complete Activity Insights body (inside `<main class="page activity-page">`). */
export function renderActivityView(ctrl, { capable, readOnly, connected, escapeHtml, icon, lang = language }) {
  const header = `<header class="page-head act-head">
    <h1>${t("Atividade")}</h1>
    <div class="head-actions">
      ${capable && !readOnly ? renderProjectPicker(ctrl, { escapeHtml, icon }) : ""}
      ${capable && !readOnly ? `<button type="button" class="circle-btn${ctrl.loading ? " spinning" : ""}" data-action="activity-refresh" aria-label="${t("Atualizar atividade")}" ${!connected ? "disabled" : ""}>${icon("refresh", "icon-sm")}</button>` : ""}
    </div>
  </header>`;

  if (readOnly) {
    return `${header}<div class="list-group"><div class="act-state">
      <strong>${t("Atividade disponível apenas para o dono")}</strong>
      <p>${t("Sessões compartilhadas não têm acesso ao histórico de atividade do computador.")}</p>
    </div></div>`;
  }

  if (!capable) {
    return `${header}<div class="list-group"><div class="act-state">
      <strong>${t("Atividade indisponível neste host")}</strong>
      <p>${t("Este computador ou servidor ainda não oferece métricas de atividade. Atualize o Orbit no host para acompanhar commits, turnos e linhas.")}</p>
    </div></div>`;
  }

  const errorBanner = ctrl.error
    ? `<div class="notice act-error" role="alert"><span>${escapeHtml(ctrl.error)}</span><button type="button" class="button compact subtle" data-action="activity-refresh" ${!connected ? "disabled" : ""}>${t("Tentar de novo")}</button></div>`
    : "";

  const pills = `<div class="act-toolbar" role="group" aria-label="${t("Métrica")}">
    ${ACTIVITY_METRICS.map((m) => `<button type="button" class="act-pill" data-act-metric="${m}" aria-pressed="${ctrl.metric === m}">${escapeHtml(metricLabel(m))}</button>`).join("")}
  </div>`;

  const matches = ctrl.hasMatchingData();

  if (!matches) {
    if (ctrl.loading) {
      return `${header}${errorBanner}${ctrl.data ? pills : ""}<div class="list-group"><div class="act-state">
        <p>${t("Carregando atividade…")}</p>
      </div></div>`;
    }
    if (ctrl.error) {
      return `${header}${errorBanner}${ctrl.data ? pills : ""}<div class="list-group"><div class="act-state">
        <strong>${t("Sem dados de atividade")}</strong>
        <p>${t("Toque em atualizar para buscar as métricas do computador.")}</p>
      </div></div>`;
    }
    if (!connected && ctrl.data) {
      return `${header}${pills}<div class="list-group"><div class="act-state">
        <strong>${t("Sem conexão para esta seleção")}</strong>
        <p>${t("Reconecte para carregar esta métrica ou projeto, ou volte para a seleção já carregada.")}</p>
      </div></div>`;
    }
    return `${header}${errorBanner}<div class="list-group"><div class="act-state">
      <strong>${t("Sem dados de atividade")}</strong>
      <p>${t("Toque em atualizar para buscar as métricas do computador.")}</p>
    </div></div>`;
  }

  const dataMetric = normalizeMetric(ctrl.data.metric);

  const footerBits = [];
  if (ctrl.data.tracked_since) {
    footerBits.push(t("Registrando desde {0}", formatDayShort(ctrl.data.tracked_since, lang) + ", " + (parseIsoDate(ctrl.data.tracked_since)?.y ?? "")));
  }
  if (ctrl.data.today) {
    footerBits.push(t("Data do host: {0}", formatDayLong(ctrl.data.today, lang)));
  }
  const footer = `<p class="act-footer">${escapeHtml(footerBits.join(" · ") || t("Registrado pelo Orbit neste computador"))}</p>`;

  if (ctrl.isEmpty()) {
    return `${header}${errorBanner}${pills}<div class="act-card"><div class="act-state">
      <strong>${t("Nenhuma atividade registrada ainda")}</strong>
      <p>${t("Commits, turnos de agentes e edições no Orbit aparecem aqui automaticamente.")}</p>
    </div></div>${footer}`;
  }

  const k = computeActivityKpis(ctrl.data, dataMetric);
  const unitToday = metricUnit(dataMetric, k.todayVal);
  const unitTotal = metricUnit(dataMetric, k.total30);
  const unitBest = metricUnit(dataMetric, k.bestValue);
  const pctSub = k.pctVsPrior30 === null
    ? t("Últimos 30 dias")
    : `${k.pctVsPrior30 >= 0 ? "+" : "−"}${Math.abs(k.pctVsPrior30)}% ${t("vs 30 dias anteriores")}`;
  const bestSub = k.bestDate
    ? `${formatDayShort(k.bestDate, lang)}, ${parseIsoDate(k.bestDate)?.y ?? ""}`
    : t("Sem pico ainda");

  const kpis = `<dl class="act-kpis">
    <div class="act-kpi">
      <dt>${t("Hoje")}</dt>
      <dd class="mono">${escapeHtml(formatMetricValue(dataMetric, k.todayVal))}${unitToday ? `<small>${escapeHtml(unitToday)}</small>` : ""}</dd>
      <p>${t("Média 30d:")} <strong>${escapeHtml(formatMetricValue(dataMetric, k.dailyAvg))}</strong></p>
    </div>
    <div class="act-kpi">
      <dt>${t("Total 30 dias")}</dt>
      <dd class="mono">${escapeHtml(formatMetricValue(dataMetric, k.total30))}${unitTotal ? `<small>${escapeHtml(unitTotal)}</small>` : ""}</dd>
      <p>${escapeHtml(pctSub)}</p>
    </div>
    <div class="act-kpi">
      <dt>${t("Sequência atual")}</dt>
      <dd class="mono">${k.currentStreak}<small>${k.currentStreak === 1 ? t("dia") : t("dias")}</small></dd>
      <p>${t("Maior:")} <strong>${k.longestStreak === 1 ? t("1 dia") : t("{0} dias", k.longestStreak)}</strong></p>
    </div>
    <div class="act-kpi">
      <dt>${t("Melhor dia")}</dt>
      <dd class="mono">${escapeHtml(formatMetricValue(dataMetric, k.bestValue))}${unitBest ? `<small>${escapeHtml(unitBest)}</small>` : ""}</dd>
      <p><strong>${escapeHtml(bestSub)}</strong></p>
    </div>
  </dl>`;

  return `${header}${errorBanner}${pills}
  <div class="act-card">
    ${kpis}
    ${renderHeatmap(ctrl, { escapeHtml, lang })}
    <div class="act-charts">
      ${renderDailyChart(ctrl, { escapeHtml, lang })}
      ${renderMonthlyChart(ctrl, { escapeHtml, lang })}
    </div>
  </div>
  ${footer}`;
}
