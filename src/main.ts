import "@fontsource-variable/geist";
import "@fontsource-variable/geist-mono";
import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";

interface PortEntry {
  port: number;
  pid: number;
  name: string;
  kind: "dev" | "app" | "system";
  addresses: string[];
  folder: string | null;
  command: string | null;
  startedAt: number;
  orphaned: boolean;
  children: { pid: number; name: string }[];
}

interface KillOutcome {
  freed: boolean;
  takenBy: string | null;
}

interface Row {
  el: HTMLLIElement;
  signature: string;
}

const REFRESH_MS = 2000;

/** Processes that carry more than the one port, with what stopping them costs. */
const SHARED: Record<string, string> = {
  "com.docker.backend": "Stops Docker Desktop networking for every container, not only this one.",
  wslrelay: "Cuts localhost access to every WSL server, not only this one.",
};

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const list = $<HTMLUListElement>("list");
const empty = $("empty");
const search = $<HTMLInputElement>("search");
const toast = $("toast");
const filterDev = $("filter-dev");
const filterAll = $("filter-all");

let entries: PortEntry[] = [];
let loaded = false;
let scanError: string | null = null;
let showAll = false;
let expanded: string | null = null;
let killing: string | null = null;
/** Off while typing, so results change at once instead of replaying the entrance. */
let animateRows = true;
const rows = new Map<string, Row>();

const keyOf = (e: PortEntry) => `${e.port}:${e.pid}:${e.startedAt}`;
const displayName = (name: string) => name.replace(/\.exe$/i, "");
const errorText = (e: unknown) => (typeof e === "string" ? e : String(e));

/** Text always goes in as text nodes: process names and commands are untrusted. */
function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const el = Object.assign(document.createElement(tag), props);
  el.append(...children);
  return el;
}

function uptime(startedAt: number): string {
  if (!startedAt) return "";
  const s = Math.max(0, Math.floor(Date.now() / 1000 - startedAt));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

function reach(addresses: string[]): string {
  const local = addresses.every((a) => a === "::1" || a.startsWith("127."));
  return `${addresses.join(", ")} (${local ? "this computer only" : "reachable from your network"})`;
}

/** Digits match from the start of the port, so 300 finds 3000 and not 13001. */
function matches(e: PortEntry, query: string): boolean {
  if (!query) return true;
  if (/^:?\d+$/.test(query)) {
    const digits = query.replace(":", "");
    return String(e.port).startsWith(digits) || String(e.pid) === digits;
  }
  return [e.name, e.folder, e.command].some((t) => t?.toLowerCase().includes(query));
}

function visibleEntries() {
  const query = search.value.trim().toLowerCase();
  const matching = entries.filter((e) => matches(e, query));
  return { query, matching, visible: showAll ? matching : matching.filter((e) => e.kind === "dev") };
}

function detail(label: string, value: string): HTMLElement[] {
  return [h("dt", {}, label), h("dd", {}, value)];
}

function buildPanel(e: PortEntry, key: string): HTMLElement {
  const facts = h("dl");
  if (e.command) facts.append(...detail("Command", e.command));
  if (e.folder) facts.append(...detail("Folder", e.folder));
  facts.append(...detail("Address", reach(e.addresses)));
  if (e.children.length) {
    const names = e.children.map((c) => `${displayName(c.name)} ${c.pid}`).join(", ");
    facts.append(...detail(e.orphaned ? "Held by" : "Also stops", names));
  }

  const body = h("div", { className: "panel-body" }, facts);
  const panel = h("div", { className: "panel", id: `panel-${key}` }, body);
  const shared = SHARED[displayName(e.name).toLowerCase()];
  if (e.kind === "system") {
    body.append(h("p", { className: "note" }, "Windows needs this process, so it can't be stopped here."));
    return panel;
  }
  if (shared) body.append(h("p", { className: "note warn" }, shared));

  const busy = killing === key;
  const kill = h(
    "button",
    { className: "btn danger", disabled: busy, onclick: () => void killEntry(e) },
    busy ? "Stopping…" : `Kill ${e.orphaned ? `port ${e.port}` : displayName(e.name)}`,
  );
  kill.dataset.act = "confirm";
  const cancel = h("button", { className: "btn", onclick: () => collapse(key) }, "Cancel");
  body.append(h("div", { className: "actions" }, kill, cancel));
  return panel;
}

function fillRow(row: Row, e: PortEntry, key: string) {
  const open = expanded === key;
  const subtitle = e.orphaned ? "Left behind by a process that exited" : (e.folder ?? "");
  const toggle = h(
    "button",
    { className: "summary", onclick: () => (expanded === key ? collapse(key) : expand(key, false)) },
    h("span", { className: "port" }, String(e.port)),
    h(
      "span",
      { className: "who" },
      h("span", { className: "name" }, displayName(e.name)),
      h("span", { className: "folder", title: subtitle }, h("bdi", {}, subtitle)),
    ),
    h("span", { className: "pid" }, `PID ${e.pid}`),
    h("span", { className: "uptime" }, uptime(e.startedAt)),
  );
  toggle.dataset.act = "toggle";
  toggle.setAttribute("aria-expanded", String(open));
  if (open) toggle.setAttribute("aria-controls", `panel-${key}`);

  const quick = h("div", { className: "quick" });
  const url = `http://localhost:${e.port}`;
  const openButton = h(
    "button",
    {
      className: "btn ghost",
      onclick: () => void openUrl(url).catch((err) => showToast(errorText(err), true)),
    },
    "Open",
  );
  openButton.dataset.act = "open";
  openButton.setAttribute("aria-label", `Open ${url} in browser`);
  if (e.kind !== "system") {
    const kill = h("button", { className: "btn ghost kill", onclick: () => expand(key, true) }, "Kill");
    kill.dataset.act = "kill";
    kill.setAttribute("aria-label", `Kill ${displayName(e.name)} on port ${e.port}`);
    quick.append(openButton, kill);
  }

  // Keep keyboard focus in place when a live update rebuilds the row.
  const focused = row.el.contains(document.activeElement)
    ? (document.activeElement as HTMLElement).dataset.act
    : undefined;
  const wasOpen = row.el.classList.contains("open");
  const oldPanel = row.el.querySelector<HTMLElement>(".panel:not(.closing)");
  row.el.classList.toggle("open", open);
  row.el.replaceChildren(h("div", { className: "line" }, toggle, quick));
  if (open) {
    const panel = buildPanel(e, key);
    if (!wasOpen) panel.classList.add("opening");
    row.el.append(panel);
  } else if (oldPanel) {
    oldPanel.removeAttribute("id");
    oldPanel.querySelectorAll<HTMLElement>("[data-act]").forEach((b) => delete b.dataset.act);
    row.el.append(oldPanel);
    leave(oldPanel, "closing");
  }
  if (focused) row.el.querySelector<HTMLElement>(`[data-act="${focused}"]`)?.focus();
}

/** Plays an exit animation, then removes the element. It stops taking input at once. */
function leave(el: HTMLElement, className: string) {
  el.inert = true;
  el.classList.add(className);
  const animations = el.getAnimations();
  void Promise.allSettled(animations.map((a) => a.finished)).then(() => el.remove());
}

function moveThumb() {
  const active = showAll ? filterAll : filterDev;
  const thumb = document.querySelector<HTMLElement>(".thumb")!;
  thumb.style.width = `${active.offsetWidth}px`;
  thumb.style.transform = `translateX(${active.offsetLeft}px)`;
}

function render() {
  const { query, matching, visible } = visibleEntries();
  filterDev.querySelector(".count")!.textContent = String(entries.filter((e) => e.kind === "dev").length);
  filterAll.querySelector(".count")!.textContent = String(entries.length);
  filterDev.setAttribute("aria-pressed", String(!showAll));
  filterAll.setAttribute("aria-pressed", String(showAll));
  moveThumb();

  const wanted = new Set(visible.map(keyOf));
  for (const [key, row] of rows) {
    if (!wanted.has(key)) {
      if (animateRows) leave(row.el, "leaving");
      else row.el.remove();
      rows.delete(key);
    }
  }
  if (!animateRows) list.querySelectorAll(".leaving").forEach((el) => el.remove());
  let entering = 0;
  let next = list.firstElementChild;
  const skipLeaving = () => {
    while (next?.classList.contains("leaving")) next = next.nextElementSibling;
  };
  visible.forEach((e) => {
    const key = keyOf(e);
    let row = rows.get(key);
    if (!row) {
      row = { el: h("li"), signature: "" };
      if (animateRows) {
        const el = row.el;
        el.classList.add("entering");
        el.style.animationDelay = `${Math.min(entering++, 10) * 18}ms`;
        el.addEventListener("animationend", (ev) => {
          if (ev.target === el) el.classList.remove("entering");
        });
      }
      rows.set(key, row);
    }
    const signature = JSON.stringify([e, expanded === key, killing === key]);
    if (signature !== row.signature) {
      row.signature = signature;
      fillRow(row, e, key);
    } else {
      row.el.querySelector(".uptime")!.textContent = uptime(e.startedAt);
    }
    skipLeaving();
    if (next === row.el) next = next.nextElementSibling;
    else list.insertBefore(row.el, next);
  });

  renderEmpty(query, matching.length, visible.length);
}

function renderEmpty(query: string, matching: number, visible: number) {
  empty.hidden = !loaded || (visible > 0 && !scanError);
  list.hidden = scanError !== null;
  if (empty.hidden) return;

  const [title, text, button] = [
    empty.querySelector("h2")!,
    empty.querySelector("p")!,
    empty.querySelector("button")!,
  ];
  button.hidden = true;
  if (scanError) {
    title.textContent = "Can't read ports";
    text.textContent = `${scanError} Retrying every 2 seconds.`;
  } else if (matching > 0) {
    title.textContent = query ? "No dev server matches" : "No dev servers running";
    text.textContent = `${matching} other ${matching === 1 ? "port is" : "ports are"} in use by apps and Windows.`;
    button.textContent = "Show all";
    button.onclick = () => setFilter(true);
    button.hidden = false;
  } else if (/^:?\d+$/.test(query)) {
    title.textContent = `Nothing is listening on ${query.replace(":", "")}`;
    text.textContent = "This list updates by itself when something starts.";
  } else {
    title.textContent = query ? "No matches" : "Nothing is listening";
    text.textContent = query
      ? "Try a port number, a process name or a folder."
      : "This list updates by itself when something starts.";
  }
}

function setFilter(all: boolean) {
  showAll = all;
  render();
}

function expand(key: string, focusKill: boolean) {
  expanded = key;
  render();
  const el = rows.get(key)?.el;
  if (focusKill) el?.querySelector<HTMLElement>('[data-act="confirm"]')?.focus();
  el?.scrollIntoView({ block: "nearest" });
}

function collapse(key: string) {
  expanded = null;
  render();
  rows.get(key)?.el.querySelector<HTMLElement>('[data-act="toggle"]')?.focus();
}

let toastTimer = 0;
function showToast(message: string, isError = false) {
  toast.textContent = message;
  toast.className = isError ? "show error" : "show";
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toast.className = ""), isError ? 7000 : 3000);
}

async function killEntry(e: PortEntry) {
  if (killing) return;
  const key = keyOf(e);
  killing = key;
  render();
  try {
    const result = await invoke<KillOutcome>("kill_port", {
      port: e.port,
      pid: e.pid,
      startedAt: e.startedAt,
    });
    if (result.freed) {
      showToast(`Port ${e.port} is free`);
    } else if (result.takenBy) {
      const message =
        result.takenBy === e.name
          ? `${displayName(e.name)} restarted on port ${e.port}. Stop the tool that relaunches it.`
          : `${displayName(e.name)} stopped, but ${displayName(result.takenBy)} is now on port ${e.port}`;
      showToast(message, true);
    } else {
      showToast(`Port ${e.port} is still in use`, true);
    }
    if (expanded === key) expanded = null;
    search.focus();
    search.select();
  } catch (err) {
    showToast(errorText(err), true);
  } finally {
    killing = null;
    await refresh();
  }
}

let latestScan = 0;
async function refresh() {
  // A slow scan that started before a kill must not bring the dead row back.
  const scan = ++latestScan;
  try {
    const result = await invoke<PortEntry[]>("list_ports");
    if (scan !== latestScan) return;
    entries = result;
    scanError = null;
  } catch (err) {
    if (scan !== latestScan) return;
    scanError = errorText(err);
  }
  loaded = true;
  render();
}

async function poll() {
  if (!document.hidden && !killing) await refresh();
  window.setTimeout(poll, REFRESH_MS);
}

search.addEventListener("input", () => {
  expanded = null;
  animateRows = false;
  render();
  animateRows = true;
});
search.addEventListener("keydown", (ev) => {
  if (ev.key !== "Enter") return;
  ev.preventDefault();
  const first = visibleEntries().visible[0];
  if (first) expand(keyOf(first), true);
});
filterDev.addEventListener("click", () => setFilter(false));
filterAll.addEventListener("click", () => setFilter(true));

document.addEventListener("keydown", (ev) => {
  const inSearch = document.activeElement === search;
  if ((ev.key === "/" && !inSearch) || (ev.key.toLowerCase() === "f" && ev.ctrlKey)) {
    ev.preventDefault();
    search.focus();
    search.select();
  } else if (ev.key === "Escape") {
    if (expanded) {
      expanded = null;
      render();
      search.focus();
    } else if (search.value) {
      search.value = "";
      render();
    }
  }
});
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) void refresh();
});
if (import.meta.env.PROD) document.addEventListener("contextmenu", (ev) => ev.preventDefault());

const appWindow = getCurrentWindow();
async function syncMaximized() {
  const maximized = await appWindow.isMaximized();
  document.body.classList.toggle("maximized", maximized);
  $("win-max").setAttribute("aria-label", maximized ? "Restore" : "Maximize");
}
void appWindow.onResized(() => void syncMaximized());
window.addEventListener("resize", moveThumb);
void document.fonts.ready.then(moveThumb);
$("win-min").addEventListener("click", () => void appWindow.minimize());
$("win-max").addEventListener("click", () => void appWindow.toggleMaximize());
$("win-close").addEventListener("click", () => void appWindow.close());

async function start() {
  await Promise.all([refresh(), document.fonts.ready]);
  await appWindow.show();
  document.body.classList.add("ready");
  search.focus();
  window.setTimeout(poll, REFRESH_MS);
}
void start();
