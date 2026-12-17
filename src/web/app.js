"use strict";
const transcript = document.getElementById("transcript");
const composer = document.getElementById("composer");
const field = document.getElementById("message");
const button = composer.querySelector("button");
const typing = document.getElementById("typing");
const status = document.getElementById("status");
const gap = document.getElementById("gap");
const nodes = new Map();
let cursor = 0;
let loading = false;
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
}

async function refresh() {
  if (loading) return;
  loading = true;
  try {
    const response = await fetch("/api/events?after=" + cursor, {cache: "no-store", signal: AbortSignal.timeout(5000)});
    if (!response.ok) throw new Error("unavailable");
    const page = await response.json();
    if (page.gap) {
      gap.hidden = false;
      transcript.replaceChildren();
      nodes.clear();
    }
    for (const row of page.messages) upsert(row);
    while (nodes.size > 64) {
      const first = transcript.firstElementChild;
      nodes.delete(Number(first.dataset.id));
      first.remove();
      gap.hidden = false;
    }
    typing.hidden = !page.typing;
    cursor = page.cursor;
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
  if (button.disabled || !field.value.trim()) return;
  button.disabled = true;
  const entered = field.value;
  delete status.dataset.kind;
  status.textContent = "";
  try {
    const response = await fetch("/api/messages", {
      method: "POST",
      headers: {"Content-Type": "application/json"},
      body: JSON.stringify({text: entered}),
      signal: AbortSignal.timeout(10000),
    });
    if (!response.ok) {
      status.textContent = response.status === 503 ? "Chat is busy. Your message was not queued." : "The message was rejected.";
    } else {
      if (field.value === entered) field.value = "";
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
