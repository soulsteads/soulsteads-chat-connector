"use strict";
const transcript = document.getElementById("transcript");
const composer = document.getElementById("composer");
const field = document.getElementById("message");
const button = composer.querySelector('button[type="submit"]');
const file = document.getElementById("file");
const removeFile = document.getElementById("remove-file");
const clear = document.getElementById("clear");
const latest = document.getElementById("latest");
const status = document.getElementById("status");
const maxAttachmentBytes = 2 * 1024 * 1024;

function updateFileControl() {
  removeFile.hidden = !file.files.length;
  if (status.dataset.kind === "file") {
    status.textContent = "";
    delete status.dataset.kind;
  }
}
file.addEventListener("change", updateFileControl);
removeFile.addEventListener("click", () => {
  file.value = "";
  updateFileControl();
  file.focus();
});
const typing = document.getElementById("typing");
const gap = document.getElementById("gap");
const nodes = new Map();
let cursor = 0;
let clearedThrough = 0;
let loading = false;

function followLatest() {
  if (latest.hidden) transcript.scrollTop = transcript.scrollHeight;
}
transcript.addEventListener("scroll", () => {
  latest.hidden = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight <= 8;
});
new ResizeObserver(followLatest).observe(transcript);
latest.addEventListener("click", () => {
  latest.hidden = true;
  followLatest();
  transcript.focus();
});
clear.addEventListener("click", () => {
  clearedThrough = cursor;
  nodes.clear();
  transcript.replaceChildren();
  gap.hidden = latest.hidden = clear.disabled = true;
  field.focus();
});
const safeElements = new Set(["B", "STRONG", "I", "EM", "S", "DEL", "CODE", "PRE", "BR", "A", "BLOCKQUOTE", "P", "UL", "OL", "LI"]);

function copyFormatted(node, parent) {
  if (node.nodeType === Node.TEXT_NODE) {
    parent.append(document.createTextNode(node.textContent));
  } else if (node.nodeType === Node.ELEMENT_NODE && safeElements.has(node.tagName)) {
    const clean = document.createElement(node.tagName.toLowerCase());
    if (node.tagName === "A") {
      try {
        const url = new URL(node.getAttribute("href"));
        if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) {
          clean.href = url.href;
          clean.rel = "noopener noreferrer";
        }
      } catch { /* Keep the link text if the URL is invalid. */ }
    }
    for (const child of node.childNodes) copyFormatted(child, clean);
    parent.append(clean);
  } else if (node.nodeType === Node.ELEMENT_NODE && !["SCRIPT", "STYLE", "IFRAME", "OBJECT", "EMBED"].includes(node.tagName)) {
    for (const child of node.childNodes) copyFormatted(child, parent);
  }
}

function upsert(row) {
  let article = nodes.get(row.id);
  if (!article) {
    article = document.createElement("article");
    article.dataset.role = row.role === "user" ? "user" : "assistant";
    article.dataset.id = String(row.id);
    const next = [...transcript.children].find(child => Number(child.dataset.id) > row.id);
    transcript.insertBefore(article, next || null);
    nodes.set(row.id, article);
  }
  const role = document.createElement("strong");
  role.textContent = row.role === "user" ? "You" : "Agent";
  const body = document.createElement("div");
  body.className = "message-body";
  if (row.role !== "user" && typeof row.formatted_html === "string") {
    // Only copy text and an explicit set of tags from a detached template.
    // Never put the server string or its attributes in the active document.
    const fragment = document.createElement("template");
    fragment.innerHTML = row.formatted_html;
    for (const child of fragment.content.childNodes) copyFormatted(child, body);
  } else {
    body.textContent = row.text;
  }
  article.replaceChildren(role, body);
  if (row.role === "assistant" && row.quote_source && /^\d+$/.test(row.in_reply_to)) {
    const original = nodes.get(Number(row.in_reply_to));
    const source = original?.dataset.role === "user"
      ? original.querySelector(".message-body")?.textContent
      : null;
    const quote = document.createElement("blockquote");
    quote.className = "reply-quote";
    const excerpt = Array.from(source?.replace(/\s+/g, " ").trim() || "");
    quote.textContent = source == null ? "Original message unavailable"
      : excerpt.length ? excerpt.slice(0, 160).join("") + (excerpt.length > 160 ? "…" : "")
      : "Message without text";
    body.before(quote);
  }
  if (row.attachment && Number.isSafeInteger(row.id) && row.id > 0) {
    const link = document.createElement("a");
    link.className = "attachment";
    link.href = "/api/attachments/" + row.id;
    link.download = row.attachment.filename;
    link.textContent = row.attachment.filename + " (" + row.attachment.size + " bytes)";
    article.append(link);
  }
}

async function refresh() {
  if (loading) return;
  loading = true;
  try {
    const response = await fetch("/api/events?after=" + cursor, {cache: "no-store", signal: AbortSignal.timeout(5000)});
    if (!response.ok) throw new Error("unavailable");
    const page = await response.json();
    if (page.cursor < cursor) clearedThrough = 0;
    if (page.gap) {
      gap.hidden = clearedThrough > 0 && page.messages.some(row => row.id <= clearedThrough);
      transcript.replaceChildren();
      nodes.clear();
    }
    for (const row of page.messages) {
      if (row.id > clearedThrough) upsert(row);
    }
    while (nodes.size > 64) {
      const first = transcript.firstElementChild;
      nodes.delete(Number(first.dataset.id));
      first.remove();
      gap.hidden = false;
    }
    typing.hidden = !page.typing;
    cursor = page.cursor;
    clear.disabled = nodes.size === 0;
    if (page.messages.length) followLatest();
    if (status.dataset.kind === "poll") {
      status.textContent = "";
      delete status.dataset.kind;
    }
  } catch {
    if (!status.textContent) {
      status.dataset.kind = "poll";
      status.textContent = "Could not refresh the conversation.";
    }
  } finally {
    loading = false;
  }
}

composer.addEventListener("submit", async event => {
  event.preventDefault();
  if (button.disabled) return;
  const selected = file.files[0];
  const entered = field.value;
  delete status.dataset.kind;
  status.textContent = "";
  if (!entered.trim() && !selected) {
    status.textContent = "Enter a message or attach a file.";
    return;
  }
  if (selected && selected.size > maxAttachmentBytes) {
    status.dataset.kind = "file";
    status.textContent = "Choose a file up to 2 MiB.";
    return;
  }
  let url = "/api/messages";
  let headers = {"Content-Type": "application/json"};
  let body = JSON.stringify({text: entered});
  if (selected) {
    url = "/api/uploads";
    headers = {};
    body = new FormData();
    body.append("text", entered);
    body.append("file", selected);
  }
  button.disabled = true;
  try {
    const response = await fetch(url, {
      method: "POST",
      headers,
      body,
      signal: AbortSignal.timeout(10000),
    });
    if (!response.ok) {
      if (response.status === 503) {
        status.textContent = "Chat is busy. Your message was not queued.";
      } else if (response.status === 413) {
        status.dataset.kind = "file";
        status.textContent = "Choose a file up to 2 MiB.";
      } else {
        status.textContent = "The message was rejected.";
      }
    } else {
      if (field.value === entered) field.value = "";
      if (selected && file.files[0] === selected) {
        file.value = "";
        updateFileControl();
      }
      await refresh();
    }
  } catch {
    status.textContent = "Delivery is uncertain. Check the conversation before sending again.";
  } finally {
    button.disabled = false;
  }
});
refresh();
setInterval(refresh, 400);

const scenarioForm = document.getElementById("scenario-form");
const scenarioPicker = document.getElementById("scenario");
const scenarioButton = scenarioForm.querySelector("button");
const scenarioStatus = document.getElementById("scenario-status");
const scenarioChecks = document.getElementById("scenario-checks");
const scenarioError = document.getElementById("scenario-error");
let scenarioLoading = false;
let scenarioPosting = false;
let lastReport = "";
let submission = 0;

async function refreshScenario() {
  if (scenarioLoading || scenarioPosting) return;
  scenarioLoading = true;
  const startedAt = submission;
  try {
    const response = await fetch("/api/scenario", {
      cache: "no-store", signal: AbortSignal.timeout(5000),
    });
    if (!response.ok) return;
    const report = await response.json();
    // Ignore polls started before our POST. The endpoint holds only the
    // latest run, so another tab can replace an unseen result.
    if (startedAt !== submission) return;
    const key = JSON.stringify(report);
    if (key === lastReport) return;
    lastReport = key;
    if (!report) {
      scenarioButton.disabled = false;
      scenarioStatus.textContent = "No scenario run yet.";
      scenarioChecks.replaceChildren();
      scenarioChecks.hidden = true;
      return;
    }
    const names = {queued: "Queued", running: "Running", passed: "Passed", failed: "Failed"};
    const busy = report.status === "queued" || report.status === "running";
    scenarioButton.disabled = busy;
    scenarioStatus.textContent = names[report.status] + " · " + report.label;
    scenarioChecks.replaceChildren();
    for (const check of report.checks) {
      const item = document.createElement("li");
      item.textContent = (check.passed ? "Passed: " : "Failed: ") + check.label;
      scenarioChecks.append(item);
    }
    scenarioChecks.hidden = !report.checks.length;
  } catch {
    // A subsequent poll can reconcile transient transport errors.
  } finally {
    scenarioLoading = false;
  }
}

scenarioForm.addEventListener("submit", async event => {
  event.preventDefault();
  if (scenarioButton.disabled) return;
  scenarioButton.disabled = true;
  scenarioPosting = true;
  submission++;
  lastReport = "";
  scenarioError.hidden = true;
  try {
    const response = await fetch("/api/scenario", {
      method: "POST",
      headers: {"Content-Type": "application/json"},
      body: JSON.stringify({scenario: scenarioPicker.value}),
      signal: AbortSignal.timeout(5000),
    });
    if (!response.ok) {
      scenarioError.textContent = "Could not queue the scenario.";
      scenarioError.hidden = false;
      scenarioButton.disabled = false;
      return;
    }
    scenarioStatus.textContent = "Queued…";
    scenarioChecks.replaceChildren();
    scenarioChecks.hidden = true;
  } catch {
    scenarioError.textContent = "Submission is uncertain. Check the run status before trying again.";
    scenarioError.hidden = false;
    scenarioButton.disabled = false;
  } finally {
    scenarioPosting = false;
    refreshScenario();
  }
});
refreshScenario();
setInterval(refreshScenario, 400);
