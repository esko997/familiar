"use strict";

const $ = (id) => document.getElementById(id);
const paths = {
  picture: "M3 3h18v18H3z M3 17l5-5 3 3 4-5 6 7 M10 8a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0",
  close: "M6 6l12 12 M6 18L18 6",
  download: "M12 3v12 M7 10l5 5 5-5 M4 15v6h16v-6",
  grid: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
  chat: "M7 17l-4 4V6q0-3 3-3h12q3 0 3 3v8q0 3-3 3H7z M8 8h8m-8 4h5",
  pulse: "M2 12h5l3-9 4 18 3-9h5",
  network: "M9 3h6v5H9z M2 16h6v5H2z M16 16h6v5h-6z M12 8v4m-7 4v-4h14v4",
  server: "M3 3h18v7H3z M3 14h18v7H3z M7 7h1m-1 10h1",
  refresh: "M20 10a8 8 0 1 0-1 7M20 4v6h-6",
  logout: "M10 3H4v18h6m-1-9h12m-5-5 5 5-5 5",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  back: "M20 12H4m6-6-6 6 6 6",
  lock: "M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 14v3",
  eye: "M2 12q10-16 20 0-10 16-20 0z M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  hidden: "M2 2l20 20M6 6l-4 6q6 10 14 6m-6-14q7-2 12 8l-2 3",
  monitor: "M3 4h18v13H3zM12 17v3m-4 0h8",
  wave: "M3 10v4m4-8v12m5-15v18m5-15v12m4-8v4",
  globe: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M2 12h20M12 2q-9 10 0 20 9-10 0-20",
  mic: "M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0z M5 11a7 7 0 0 0 14 0M12 18v4",
  star: "M11 3l2 7 7 2-7 2-2 7-2-7-7-2 7-2zM19 2v5m-2.5-2.5h5",
  database: "M3 6a9 4 0 1 1 18 0A9 4 0 0 1 3 6v12a9 4 0 0 0 18 0V6M3 12a9 4 0 0 0 18 0",
};
function el(tag, cls, ...children) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...children);
  return node;
}
function svg(tag, attrs) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  return node;
}
function icon(name) {
  const node = svg("svg", {
    width: 18,
    height: 18,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": 1.75,
    "stroke-linejoin": "round",
    "stroke-linecap": "round",
    "aria-hidden": true,
  });
  node.append(svg("path", { d: paths[name] }));
  return node;
}
document.querySelectorAll("[data-icon]").forEach((n) => n.append(icon(n.dataset.icon)));
const empty = (title, detail = "", symbol = "") =>
  el("div", "empty", symbol ? icon(symbol) : "", title, el("p", "", detail));
const badge = (text, cls = "") => el("span", "badge " + cls, text);
const metric = (name, value, mark = false) =>
  el("div", "metric", el("span", "", mark ? el("i") : "", name), value);
const ms = (n) => (n == null ? "—" : n < 1000 ? n + " ms" : (n / 1000).toFixed(2) + " s");
const clock = (t) =>
  new Date(t * 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
const when = (t) =>
  new Date(t * 1000).toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
function duration(s) {
  if (s < 60) return Math.max(0, s) + "s";
  if (s < 3600) return Math.floor(s / 60) + "m";
  if (s < 86400) return Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m";
  return Math.floor(s / 86400) + "d " + Math.floor((s % 86400) / 3600) + "h";
}
function item(symbol, title, detail, end, tag = "div") {
  return el(
    tag,
    "item",
    el("span", "glyph", icon(symbol)),
    el("div", "", el("strong", "", title), el("p", "", detail)),
    end,
  );
}
const labels = {
  voice: "Voice turn",
  listen: "Live transcript",
  spoken: "Spoken turn",
  chat: "Text turn",
  speak: "Speech",
  transcribe: "Transcription",
};
const views = ["overview", "conversations", "agents", "activity", "gallery"];
let session,
  data,
  threads = [],
  selected,
  detailVersion = 0,
  failedHistory = false;
const message = (id, text) => {
  $(id).hidden = !text;
  $(id).textContent = text;
};
function showToken(visible) {
  $("token").type = visible ? "text" : "password";
  $("reveal").setAttribute("aria-label", visible ? "Hide token" : "Show token");
  $("reveal").replaceChildren(icon(visible ? "hidden" : "eye"));
}
function signOut(reason = "") {
  session?.abort.abort();
  clearGallery();
  session = null;
  data = selected = null;
  threads = [];
  failedHistory = false;
  detailVersion++;
  $("app").hidden = true;
  $("gate").hidden = false;
  $("enter").disabled = false;
  $("login").reset();
  showToken(false);
  for (const id of [
    "threads",
    "messages",
    "recent",
    "roster",
    "agentStatus",
    "sideSummary",
    "clients",
    "log",
    "performance",
    "services",
    "owner",
    "health",
    "version",
    "updated",
  ])
    $(id).replaceChildren();
  for (const id of ["search", "agentSearch", "agentState", "kind"]) $(id).value = "";
  $("issues").checked = false;
  $("conversations").classList.remove("reading");
  document.title = "Familiar";
  message("warning", "");
  message("error", reason);
}
async function api(path, s) {
  return (await authorized("/v1/dashboard" + path, s)).json();
}
async function authorized(url, s) {
  const response = await fetch(url, {
    headers: { Authorization: "Bearer " + s.token },
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    mode: "same-origin",
    signal: AbortSignal.any([s.abort.signal, AbortSignal.timeout(9000)]),
  });
  if (response.status === 401 || response.status === 403) {
    if (session === s) signOut("Access denied. Use a valid dashboard token.");
    throw Error("denied");
  }
  if (!response.ok) throw Error("unavailable");
  return response;
}
async function refresh() {
  const s = session;
  if (!s || s.pending) return;
  s.pending = true;
  $("refresh").disabled = true;
  try {
    const snapshot = await api("", s);
    if (session !== s) return;
    const canRead = snapshot.history_for.length > 0;
    let updated = [];
    if (canRead) {
      try {
        updated = (await api("/conversations", s)).conversations;
      } catch {
        updated = null;
      }
    }
    if (session !== s) return;
    if (data?.images_for.join() !== snapshot.images_for.join()) clearGallery();
    $("galleryNav").hidden = !snapshot.images_for.length;
    data = snapshot;
    failedHistory = updated === null;
    threads = updated || [];
    if (selected) {
      const newest = threads.find((t) => same(t, selected));
      if (!newest) clearReader();
      else if (newest.turns !== selected.turns) readThread(newest);
    }
    $("gate").hidden = true;
    $("app").hidden = false;
    $("historyNav").hidden = $("latest").hidden = !canRead;
    $("side").classList.toggle("wide", !canRead);
    $("sync").textContent = "Live";
    $("sync").className = "";
    $("updated").textContent = "Updated " + clock(data.now);
    message(
      "warning",
      failedHistory ? "Conversation history unavailable. Retrying automatically." : "",
    );
    render();
  } catch {
    if (session !== s) return;
    if (!data) return signOut("Could not reach Familiar. Check the connection and try again.");
    $("sync").textContent = "Offline";
    $("sync").className = "warn";
    $("health").textContent = "Connection lost";
    $("health").className = "eyebrow warn";
    message("warning", "Connection lost. Showing the last snapshot. Retrying automatically.");
  } finally {
    if (session === s) {
      s.pending = false;
      $("refresh").disabled = false;
    }
  }
}

function navigate() {
  if (!data) return;
  let view = location.hash.slice(1);
  if (
    !views.includes(view) ||
    (view === "gallery" && !data.images_for.length) ||
    (view === "conversations" && !data.history_for.length)
  )
    view = "overview";
  for (const name of views) $(name).hidden = name !== view;
  for (const link of document.querySelectorAll("nav a")) {
    if (link.hash === "#" + view) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  if (view === "gallery") loadGallery();
  else clearGallery();
  document.title = view[0].toUpperCase() + view.slice(1) + " · Familiar";
}
function render() {
  $("health").textContent = data.database_ready ? "Service online" : "Storage unavailable";
  $("health").className = "eyebrow" + (data.database_ready ? "" : " warn");
  $("version").textContent = "Familiar v" + data.version + "   ·   Up " + duration(data.uptime);
  const services = $("services");
  function service(icon, title, sub, enabled) {
    return item(icon, title, sub, enabled ? badge("Configured") : badge("Off"));
  }
  services.replaceChildren(
    service("star", "Language model", data.model, !!data.model),
    service(
      "mic",
      "Transcription",
      data.local_decoder ? "Local decoder + fallback" : "Provider",
      data.transcription,
    ),
    service(
      "wave",
      "Speech",
      data.fast_voices?.length
        ? "Character + " + data.fast_voices.length + " Fast voices"
        : "Character voices",
      data.speech,
    ),
    service("picture", "Image generation", "Stable Diffusion API", data.image_generation),
    service("globe", "Web search", "SearXNG", data.search),
    item(
      "database",
      "Conversation store",
      "SQLite",
      data.database_ready ? badge("Ready", "good") : badge("Unavailable", "warn"),
    ),
  );
  const clients = Object.entries(data.clients).sort((a, b) => b[1] - a[1]);
  $("clients").replaceChildren(
    ...clients.map(([name, seen]) =>
      item(
        "monitor",
        name,
        "Last request " + when(seen),
        el("small", "", duration(data.now - seen) + " ago"),
      ),
    ),
  );
  if (!clients.length) $("clients").append(empty("No client requests yet"));
  renderVoice();
  renderLog();
  renderAgents();
  renderConversations();
  navigate();
}
function renderVoice() {
  const panel = $("performance");
  const turns = data.events
    .filter((e) => e.kind === "voice" && e.first_audio_ms != null)
    .map((e) => ({ ...e, answer_audio_ms: "answer_audio_ms" in e ? e.answer_audio_ms : e.first_audio_ms }))
    .filter((e) => e.answer_audio_ms != null)
    .slice(0, 20)
    .reverse();
  if (!turns.length) {
    panel.replaceChildren(
      empty(
        "Waiting for a voice reply",
        "Ask your Familiar a question to see transcription and answer times here.",
        "wave",
      ),
    );
    return;
  }
  const last = turns.at(-1);
  const graph = svg("svg", {
    viewBox: "0 0 530 157",
    class: "chart",
    role: "img",
    "aria-label": "Time in milliseconds for recent voice replies, oldest first",
  });
  const top = Math.max(500, Math.ceil(Math.max(...turns.map((t) => t.answer_audio_ms)) / 500) * 500);
  const x = (i) => (turns.length === 1 ? 275 : 62 + (442 * i) / (turns.length - 1));
  const y = (v) => 130 - (112 * v) / top;
  for (const v of [0, top / 2, top]) {
    const text = svg("text", { x: 51, y: y(v) + 4, "text-anchor": "end" });
    text.textContent = v / 1000 + "s";
    graph.append(text, svg("line", { x1: 62, x2: 504, y1: y(v), y2: y(v) }));
  }
  for (const [key, color] of [
    ["answer_audio_ms", "#a3b5ff"],
    ["transcription_ms", "#6eead3"],
  ]) {
    const points = turns.map((e, i) => x(i) + "," + y(e[key])).join(" ");
    graph.append(
      svg("polyline", {
        points,
        fill: "none",
        stroke: color,
        "stroke-width": 2.5,
        "stroke-linejoin": "round",
      }),
    );
    turns.forEach((e, i) => {
      const dot = svg("circle", { cx: x(i), cy: y(e[key]), r: 5, fill: color });
      const title = svg("title", {});
      title.textContent = clock(e.at) + " · " + ms(e[key]);
      dot.append(title);
      graph.append(dot);
    });
  }
  if (turns.length > 1) {
    for (const i of [0, turns.length - 1]) {
      const time = svg("text", { x: x(i), y: 154, "text-anchor": i === 0 ? "start" : "end" });
      time.textContent = clock(turns[i].at);
      graph.append(time);
    }
  }
  panel.replaceChildren(
    el(
      "div",
      "metrics",
      metric("Transcription", ms(last.transcription_ms), true),
      metric("Answer audio", ms(last.answer_audio_ms), true),
    ),
    graph,
    el(
      "p",
      "caption",
      "Latest " +
        turns.length +
        " voice " +
        (turns.length === 1 ? "reply" : "replies") +
        " · Last reply " +
        when(last.at) +
        (last.ack_ms != null ? " · Acknowledged at " + ms(last.ack_ms) : ""),
    ),
  );
}

function table(headings, rows) {
  const head = el("tr", "", ...headings.map((title) => el("th", "", title)));
  const body = rows.map((row) =>
    el(
      "tr",
      "",
      ...row.map((child, i) => {
        const cell = el("td", "", child);
        cell.dataset.label = headings[i];
        return cell;
      }),
    ),
  );
  return el("table", "", el("thead", "", head), el("tbody", "", ...body));
}
function renderLog() {
  const kind = $("kind").value;
  const entries = data.events.filter(
    (e) => (!kind || e.kind === kind) && (!$("issues").checked || e.outcome !== "ok"),
  );
  const rows = entries.map((e) => [
    el("div", "", clock(e.at), el("small", "", e.client)),
    el("div", "", labels[e.kind], e.voice ? el("small", "", e.voice) : ""),
    ms(e.transcription_ms),
    ms(e.ack_ms),
    ms("answer_audio_ms" in e ? e.answer_audio_ms : e.first_audio_ms),
    ms(e.synthesis_ms),
    ms(e.duration_ms),
    badge(
      e.outcome + (e.http_status ? " · " + e.http_status : ""),
      e.outcome === "ok" ? "good" : "warn",
    ),
  ]);
  $("log").replaceChildren(
    rows.length
      ? table(
          ["Time", "Request", "Transcript", "Ack", "Answer", "Synthesis", "Total", "Result"],
          rows,
        )
      : empty("No matching requests", "Completed voice and text requests will appear here."),
  );
}
function renderAgents() {
  const feed = data.agents;
  if (!feed.fresh) {
    $("agentStatus").textContent = "No current snapshot";
    for (const id of ["roster", "sideSummary"])
      $(id).replaceChildren(
        empty(
          "Waiting for Side2",
          "Status expires after 30 seconds without a fresh snapshot.",
          "network",
        ),
      );
    return;
  }
  const rank = (a) =>
    a.needs_input ? 0 : a.state === "blocked" ? 1 : a.state === "working" ? 2 : 3;
  const sorted = feed.agents
    .slice()
    .sort((a, b) => rank(a) - rank(b) || a.project.localeCompare(b.project));
  const state = (a) =>
    badge(
      a.needs_input ? "Needs input" : a.state,
      rank(a) < 2 ? "warn" : rank(a) === 2 ? "good" : "",
    );
  const count = sorted.length;
  $("agentStatus").textContent =
    count +
    (count === 1 ? " agent · " : " agents · ") +
    feed.hosts.length +
    (feed.hosts.length === 1 ? " host connected · " : " hosts connected · ") +
    feed.offline +
    " offline · Snapshot " +
    feed.age_seconds +
    "s old";
  $("sideSummary").replaceChildren(
    el(
      "div",
      "metrics",
      metric("Working", sorted.filter((a) => a.state === "working").length),
      metric("Need input", sorted.filter((a) => a.needs_input).length),
      metric("Total", count),
    ),
    ...sorted.slice(0, 3).map((a) => item("network", a.task, a.project + " · " + a.host, state(a))),
  );
  const filter = $("agentState").value,
    q = $("agentSearch").value.toLowerCase().trim();
  const rows = sorted
    .filter(
      (a) =>
        [a.host, a.task, a.project].join(" ").toLowerCase().includes(q) &&
        (!filter || (filter === "attention" ? a.needs_input : a.state === filter)),
    )
    .map((a) => {
      const recent = feed.recent.agents.find(
        (r) => r.host === a.host && r.project === a.project && r.task === a.task,
      );
      return [
        el("div", "", a.task, el("small", "", a.project)),
        a.host,
        state(a),
        a.state === "working"
          ? "Now"
          : recent
            ? duration(recent.last_working_seconds_ago) + " ago"
            : "—",
      ];
    });
  $("roster").replaceChildren(
    rows.length
      ? table(["Task / project", "Host", "Status", "Last working"], rows)
      : empty("No matching agents"),
  );
}

const same = (a, b) => a.owner === b.owner && a.conversation_id === b.conversation_id;
const summary = (t) => t.owner + " · " + t.turns + (t.turns === 1 ? " turn" : " turns");
function clearReader() {
  selected = null;
  detailVersion++;
  $("conversations").classList.remove("reading");
  $("messages").replaceChildren(
    empty("Select a conversation", "Choose a thread to read up to 50 recent exchanges.", "chat"),
  );
}
function renderConversations() {
  const error = () => empty(failedHistory ? "History unavailable" : "No conversations yet");
  $("recent").replaceChildren(
    ...threads.slice(0, 4).map((t) => {
      const link = item("chat", t.preview, summary(t), el("small", "", when(t.updated_at)), "a");
      link.href = "#conversations";
      link.onclick = () => {
        $("search").value = $("owner").value = "";
        readThread(t);
      };
      return link;
    }),
  );
  if (!threads.length) $("recent").append(error());
  const filter = $("owner").value;
  $("owner").replaceChildren(
    new Option("All clients", ""),
    ...data.history_for.map((id) => new Option(id, id)),
  );
  if (data.history_for.includes(filter)) $("owner").value = filter;
  const q = $("search").value.trim().toLowerCase();
  const list = threads.filter(
    (t) => (!filter || filter === t.owner) && t.preview.toLowerCase().includes(q),
  );
  if (selected && !list.some((t) => same(t, selected))) clearReader();
  if (!selected) clearReader();
  const buttons = list.map((t) => {
    const button = el(
      "button",
      "",
      t.preview,
      el("small", "", summary(t) + " · " + when(t.updated_at)),
    );
    if (selected && same(selected, t)) button.setAttribute("aria-current", "true");
    button.onclick = () => readThread(t);
    return button;
  });
  const focus = $("threads").contains(document.activeElement) ? document.activeElement : null;
  const focusIndex = Array.from($("threads").children).indexOf(focus);
  $("threads").replaceChildren(...buttons);
  if (!buttons.length)
    $("threads").append(threads.length ? empty("No matching questions") : error());
  if (focus) buttons[focusIndex]?.focus({ preventScroll: true });
}
async function readThread(t) {
  const s = session,
    revision = ++detailVersion;
  selected = t;
  $("conversations").classList.add("reading");
  renderConversations();
  const panel = $("messages");
  panel.replaceChildren(empty("Loading conversation…"));
  try {
    const result = await api(
      "/conversations/" + encodeURIComponent(t.owner) + "/" + encodeURIComponent(t.conversation_id),
      s,
    );
    if (s !== session || revision !== detailVersion) return;
    panel.replaceChildren(el("h2", "", summary(t)));
    if (t.turns > result.turns.length)
      panel.append(el("p", "", "Showing the last " + result.turns.length + " exchanges."));
    for (const turn of result.turns) {
      const exchange = el(
        "section",
        "",
        el("small", "who", when(turn.created_at) + " · You"),
        el("div", "bubble user", turn.user),
        el("small", "", turn.agent_status ? "Familiar · Side2" : "Familiar"),
        el("div", "bubble", turn.assistant),
      );
      for (const source of turn.sources || []) {
        let url;
        try {
          url = new URL(source.url);
        } catch {
          continue;
        }
        if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) continue;
        const link = el("a", "", source.title + " · " + url.hostname + " ↗");
        link.href = url.href;
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        exchange.append(link);
      }
      panel.append(exchange);
    }
    $("reader").scrollTop = $("reader").scrollHeight;
  } catch {
    if (s === session && revision === detailVersion)
      panel.replaceChildren(empty("Conversation unavailable", "Select the thread to try again."));
  }
}

$("login").onsubmit = async (e) => {
  e.preventDefault();
  const token = $("token").value.trim();
  if (!token || session) return;
  $("token").value = "";
  showToken(false);
  message("error", "");
  $("enter").disabled = true;
  session = { token, abort: new AbortController() };
  await refresh();
};
$("reveal").onclick = () => showToken($("token").type === "password");
$("logout").onclick = () => signOut();
$("refresh").onclick = refresh;
$("search").oninput = $("owner").onchange = renderConversations;
$("agentSearch").oninput = $("agentState").onchange = renderAgents;
$("kind").onchange = $("issues").onchange = renderLog;
$("back").onclick = () => {
  clearReader();
  renderConversations();
};
window.addEventListener("hashchange", () => {
  navigate();
  window.scrollTo(0, 0);
});
window.addEventListener("pagehide", () => signOut());
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) refresh();
});
setInterval(() => {
  if (!document.hidden) refresh();
}, 10000);
if (
  location.protocol !== "https:" &&
  !["localhost", "127.0.0.1", "[::1]"].includes(location.hostname)
) {
  $("token").disabled = $("enter").disabled = true;
  message("error", "Open the HTTPS address to sign in over the network.");
}

const pictures = new Map();
let loadingGallery;
function closePicture() {
  $("viewer").close();
  $("full").removeAttribute("src");
  $("download").removeAttribute("href");
  $("download").removeAttribute("download");
  $("pictureTitle").textContent = "";
}
$("closePicture").onclick = closePicture;
$("viewer").oncancel = closePicture;
function clearGallery() {
  loadingGallery = null;
  closePicture();
  for (const url of pictures.values()) URL.revokeObjectURL(url);
  pictures.clear();
  $("pictures").replaceChildren();
}
function card(job) {
  const label = job.owner + " · " + when(job.created_at);
  const url = pictures.get(job.image_id);
  const button = el("button", "picture panel");
  if (url) {
    const img = el("img");
    img.src = url;
    img.alt = "Open picture";
    button.append(img);
    button.onclick = () => {
      $("pictureTitle").textContent = label;
      $("full").src = $("download").href = url;
      $("download").download = "familiar-" + job.image_id + ".png";
      $("viewer").showModal();
    };
  } else {
    button.disabled = true;
    const failed = job.state === "failed";
    const status = {
      queued: "Queued",
      rendering: "Drawing…",
      failed: "Couldn’t draw this picture",
      ready: "Loading…",
    };
    button.append(
      el(
        "span",
        failed ? "placeholder warn" : "placeholder",
        icon(failed ? "picture" : "star"),
        status[job.state],
      ),
    );
  }
  button.append(el("small", "", label));
  return button;
}
async function loadGallery() {
  if (loadingGallery) return;
  const run = (loadingGallery = {}),
    s = session,
    grid = $("pictures");
  if (!grid.children.length) grid.append(empty("Loading pictures…"));
  try {
    const { images } = await (await authorized("/v1/images", s)).json();
    if (run !== loadingGallery) return;
    const active = new Set(images.map((j) => j.image_id));
    for (const [id, url] of pictures) {
      if (active.has(id)) continue;
      if ($("full").src === url) closePicture();
      URL.revokeObjectURL(url);
      pictures.delete(id);
    }
    const buttons = images.map(card);
    const focusIndex = Array.from(grid.children).indexOf(document.activeElement);
    grid.replaceChildren(...buttons);
    if (focusIndex >= 0) buttons[focusIndex]?.focus({ preventScroll: true });
    if (!images.length)
      grid.append(
        empty("Your first picture goes here", "Try “Draw me a fox reading a book.”", "picture"),
      );
    // Bound concurrent downloads. Finished jobs are immutable until expiry.
    const todo = images.entries();
    async function worker() {
      for (const [i, job] of todo) {
        if (run !== loadingGallery) return;
        if (job.state !== "ready" || pictures.has(job.image_id)) continue;
        try {
          const response = await authorized(
            "/v1/images/" + encodeURIComponent(job.image_id) + "/png",
            s,
          );
          const blob = await response.blob();
          if (run !== loadingGallery) return;
          if (blob.type !== "image/png") throw Error("invalid image");
          pictures.set(job.image_id, URL.createObjectURL(blob));
          buttons[i].replaceWith(card(job));
        } catch {
          if (run === loadingGallery) buttons[i].firstChild.textContent = "Unavailable · retrying";
        }
      }
    }
    await Promise.all([worker(), worker(), worker()]);
  } catch {
    if (run === loadingGallery) {
      clearGallery();
      grid.append(empty("Gallery unavailable", "Retrying automatically."));
    }
  } finally {
    if (run === loadingGallery) loadingGallery = null;
  }
}
