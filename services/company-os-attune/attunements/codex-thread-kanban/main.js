/* Integrated Codex project view: Beads board + bounded project file browser. */

const STORAGE_KEY = "attune.codex-beads-kanban.columns.v1";
const COLUMNS = [
  { id: "old", label: "Old", glyph: "↶" },
  { id: "in_progress", label: "In Progress", glyph: ">_" },
  { id: "waiting", label: "Waiting", glyph: "•••" },
  { id: "done", label: "Done", glyph: "✓" },
];
const COLUMN_IDS = new Set(COLUMNS.map((column) => column.id));

function create(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function clean(value, limit = 180) {
  return String(value || "").replace(/\s+/g, " ").trim().slice(0, limit);
}

function readColumns() {
  try {
    const parsed = JSON.parse(localStorage.getItem(STORAGE_KEY) || "{}");
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

function writeColumns(value) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    /* Keep session-local interaction when host storage is unavailable. */
  }
}

function findMainSurface() {
  const named = document.querySelector("main[class*='MainContentSurface']");
  if (named instanceof HTMLElement) {
    const namedRect = named.getBoundingClientRect();
    if (namedRect.left > 0 && namedRect.width > innerWidth * 0.45 && namedRect.height > innerHeight * 0.65) {
      return named;
    }
  }
  return [...document.querySelectorAll("main")].find((candidate) => {
    const rect = candidate.getBoundingClientRect();
    return rect.width > innerWidth * 0.45 && rect.height > innerHeight * 0.65 && rect.left > 0;
  });
}

function findNewChatSource() {
  const sidebar = document.querySelector("aside[class*='app-shell-left-panel'], aside");
  if (!sidebar) return null;
  const button = [...sidebar.querySelectorAll("button")].find((candidate) => {
    const rect = candidate.getBoundingClientRect();
    return clean(candidate.textContent).toLowerCase() === "new chat" && rect.top >= 45 && rect.top < 150;
  });
  return button?.closest(".sidebar-item") || button || null;
}

function boardIcon() {
  const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  icon.setAttribute("viewBox", "0 0 20 20");
  icon.setAttribute("width", "20");
  icon.setAttribute("height", "20");
  icon.setAttribute("fill", "none");
  icon.setAttribute("aria-hidden", "true");
  const frame = document.createElementNS("http://www.w3.org/2000/svg", "rect");
  frame.setAttribute("x", "3.25");
  frame.setAttribute("y", "4");
  frame.setAttribute("width", "13.5");
  frame.setAttribute("height", "12");
  frame.setAttribute("rx", "2");
  frame.setAttribute("stroke", "currentColor");
  frame.setAttribute("stroke-width", "1.35");
  for (const x of [7.75, 12.25]) {
    const line = document.createElementNS("http://www.w3.org/2000/svg", "path");
    line.setAttribute("d", `M${x} 4.5v11`);
    line.setAttribute("stroke", "currentColor");
    line.setAttribute("stroke-width", "1.2");
    icon.append(line);
  }
  icon.prepend(frame);
  return icon;
}

function defaultColumn(task) {
  const status = String(task.status || "open").toLowerCase();
  if (["closed", "done", "completed", "cancelled", "tombstone"].includes(status)) return "done";
  if (["in_progress", "active", "claimed"].includes(status)) return "in_progress";
  if (["blocked", "waiting", "waiting_admin", "review", "close_pending"].includes(status)) {
    return "waiting";
  }
  return "old";
}

const root = attune.root();
const board = create("section", "ctk-board");
board.setAttribute("aria-label", "Codex project Tasks Manager");
const viewbar = create("header", "ctk-viewbar");
const projectPicker = create("div", "ctk-project-picker");
const projectSelect = create("button", "ctk-project-name ctk-project-select");
projectSelect.type = "button";
projectSelect.setAttribute("aria-label", "Tasks Manager project");
projectSelect.setAttribute("aria-haspopup", "listbox");
projectSelect.setAttribute("aria-expanded", "false");
const projectSelectLabel = create("span", "ctk-project-label", "Project");
const projectSelectChevron = create("span", "ctk-project-chevron");
projectSelectChevron.setAttribute("aria-hidden", "true");
const projectMenu = create("div", "ctk-project-menu");
projectMenu.hidden = true;
projectMenu.setAttribute("role", "listbox");
projectMenu.setAttribute("aria-label", "Codex projects");
projectSelect.append(projectSelectLabel, projectSelectChevron);
projectPicker.append(projectSelect, projectMenu);
const tabs = create("div", "ctk-tabs");
const boardTab = create("button", "ctk-tab", "Board");
const filesTab = create("button", "ctk-tab", "Files");
boardTab.type = filesTab.type = "button";
tabs.append(boardTab, filesTab);
const summary = create("div", "ctk-summary", "Loading project…");
const refresh = create("button", "ctk-refresh", "↻");
refresh.type = "button";
refresh.title = "Refresh Beads and files";
viewbar.append(projectPicker, tabs, summary, refresh);

const columnsElement = create("div", "ctk-columns");
const filesView = create("div", "ctk-files-view");
const fileList = create("div", "ctk-file-list");
const filePreview = create("section", "ctk-file-preview");
const filePreviewHead = create("div", "ctk-file-preview-head", "Select a file");
const filePreviewCode = create("pre", "ctk-file-preview-code", "Choose a project file to preview it here.");
filePreview.append(filePreviewHead, filePreviewCode);
filesView.append(fileList, filePreview);
const detailPanel = create("aside", "ctk-detail-panel");
detailPanel.hidden = true;
detailPanel.setAttribute("aria-label", "Bead details");
const detailHead = create("header", "ctk-detail-head");
const detailIdentity = create("div", "ctk-detail-identity");
const detailEyebrow = create("div", "ctk-detail-eyebrow", "Bead detail");
const detailTitle = create("h2", "ctk-detail-title", "Loading…");
detailIdentity.append(detailEyebrow, detailTitle);
const detailClose = create("button", "ctk-detail-close", "×");
detailClose.type = "button";
detailClose.setAttribute("aria-label", "Close Bead details");
detailHead.append(detailIdentity, detailClose);
const detailBody = create("div", "ctk-detail-body");
detailPanel.append(detailHead, detailBody);
board.append(viewbar, columnsElement, filesView, detailPanel);
root.append(board);

const overrides = readColumns();
let tasks = [];
let files = [];
let navItem = null;
let boardOpen = true;
let activeView = "board";
let activeProjectId;
let selectedTaskId;
const collapsedPaths = new Set();
let refreshSequence = 0;
let detailSequence = 0;
let layoutTimer;
let pointerHandledControl;
let pointerHandledAt = 0;

function columnFor(task) {
  return COLUMN_IDS.has(overrides[task.id]) ? overrides[task.id] : defaultColumn(task);
}

function setColumn(id, column) {
  if (!COLUMN_IDS.has(column)) return;
  overrides[id] = column;
  writeColumns(overrides);
  renderBoard();
}

function syncBounds() {
  const surface = findMainSurface();
  if (!(surface instanceof HTMLElement)) return;
  const rect = surface.getBoundingClientRect();
  root.style.setProperty("--ctk-left", `${Math.round(rect.left)}px`);
  root.style.setProperty("--ctk-top", `${Math.round(rect.top)}px`);
  root.style.setProperty("--ctk-width", `${Math.round(rect.width)}px`);
  root.style.setProperty("--ctk-height", `${Math.round(rect.height)}px`);
}

function setBoardOpen(open, reason = open ? "open" : "unspecified") {
  boardOpen = open;
  board.hidden = !open;
  board.dataset.visibilityReason = reason;
  if (navItem) navItem.dataset.attuneKanbanActive = String(open);
  if (open) {
    syncBounds();
    void loadProject();
  } else {
    closeProjectMenu();
    closeBeadDetail();
    refreshSequence += 1;
  }
}

function setView(view) {
  closeProjectMenu();
  if (view !== "board") closeBeadDetail();
  activeView = view;
  columnsElement.hidden = view !== "board";
  filesView.hidden = view !== "files";
  boardTab.dataset.active = String(view === "board");
  filesTab.dataset.active = String(view === "files");
}

function formatMoment(value) {
  if (!value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return clean(value, 80);
  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  }).format(date);
}

function detailText(value, fallback = "No update has been logged yet.") {
  const text = String(value ?? "").trim();
  return text ? text.slice(0, 8_000) : fallback;
}

function appendDetailSection(label, body, className = "") {
  const section = create("section", `ctk-detail-section ${className}`.trim());
  section.append(create("h3", "ctk-detail-section-title", label), body);
  detailBody.append(section);
}

function syncSelectedCard() {
  board.querySelectorAll(".ctk-card[data-task-id]").forEach((card) => {
    card.dataset.selected = String(card.getAttribute("data-task-id") === selectedTaskId);
  });
}

function closeBeadDetail() {
  detailSequence += 1;
  selectedTaskId = undefined;
  detailPanel.hidden = true;
  syncSelectedCard();
}

function renderBeadDetail(detail) {
  detailTitle.textContent = clean(detail?.title || detail?.id || "Bead detail", 140);
  detailBody.replaceChildren();

  const meta = create("div", "ctk-detail-meta");
  meta.append(
    create("span", "ctk-detail-id", clean(detail?.id, 80)),
    create("span", "ctk-detail-status", clean(detail?.status || "open", 32).replaceAll("_", " ")),
  );
  if (Number.isFinite(Number(detail?.priority))) meta.append(create("span", "", `P${detail.priority}`));
  if (detail?.assignee) meta.append(create("span", "", clean(detail.assignee, 60)));
  detailBody.append(meta);

  const next = create("div", "ctk-detail-copy", detailText(detail?.nextAction));
  appendDetailSection("Next before completion", next, "ctk-detail-next");

  const latest = detail?.latestUpdate;
  const latestBlock = create("div", "ctk-detail-update");
  const latestMeta = create("div", "ctk-detail-event-meta");
  latestMeta.append(
    create("span", "", clean(latest?.author || "Bead", 80)),
    create("time", "", formatMoment(latest?.created_at || detail?.updated_at)),
  );
  latestBlock.append(
    latestMeta,
    create("div", "ctk-detail-copy", detailText(latest?.text || detail?.notes)),
  );
  appendDetailSection("Latest update", latestBlock);

  const blockers = Array.isArray(detail?.blockers) ? detail.blockers : [];
  if (blockers.length > 0) {
    const blockerList = create("div", "ctk-detail-blockers");
    for (const blocker of blockers) {
      const blockerRow = create("div", "ctk-detail-blocker");
      blockerRow.append(
        create("span", "ctk-detail-blocker-id", clean(blocker.id, 80)),
        create("span", "ctk-detail-blocker-title", clean(blocker.title || "Dependency", 180)),
        create("span", "ctk-detail-blocker-status", clean(blocker.status || "open", 32)),
      );
      blockerList.append(blockerRow);
    }
    appendDetailSection("Blocking completion", blockerList);
  }

  const history = Array.isArray(detail?.history) ? detail.history : [];
  const historyList = create("div", "ctk-detail-history");
  if (history.length === 0) {
    historyList.append(create("div", "ctk-detail-empty", "No comment history yet."));
  } else {
    for (const entry of history) {
      const event = create("div", "ctk-detail-event");
      const eventMeta = create("div", "ctk-detail-event-meta");
      eventMeta.append(
        create("span", "", clean(entry.author || "unknown", 80)),
        create("time", "", formatMoment(entry.created_at)),
      );
      event.append(eventMeta, create("div", "ctk-detail-copy", detailText(entry.text)));
      historyList.append(event);
    }
  }
  appendDetailSection("Recent history", historyList);

  if (detail?.description) {
    appendDetailSection("Scope and acceptance", create("div", "ctk-detail-copy", detailText(detail.description)));
  }
}

async function openBeadDetail(issueId) {
  if (!issueId) return;
  const sequence = ++detailSequence;
  selectedTaskId = issueId;
  detailPanel.hidden = false;
  detailTitle.textContent = clean(issueId, 100);
  detailBody.replaceChildren(create("div", "ctk-detail-loading", "Loading Bead history…"));
  syncSelectedCard();
  try {
    const detail = await attune.read("bead_detail", {
      projectId: activeProjectId,
      issueId,
    });
    if (sequence !== detailSequence || selectedTaskId !== issueId) return;
    renderBeadDetail(detail);
  } catch (error) {
    if (sequence !== detailSequence || selectedTaskId !== issueId) return;
    detailBody.replaceChildren(
      create("div", "ctk-detail-error", `Bead detail failed: ${error?.message || String(error)}`),
    );
  }
}

function renderTaskCard(task) {
  const card = create("article", "ctk-card");
  card.draggable = true;
  card.dataset.taskId = task.id;
  card.dataset.selected = String(task.id === selectedTaskId);
  card.tabIndex = 0;
  card.setAttribute("role", "button");
  card.setAttribute("aria-label", `Open details for ${clean(task.title) || task.id}`);
  const title = create("div", "ctk-card-title", clean(task.title) || "Untitled Bead");
  const meta = create("div", "ctk-card-meta");
  meta.append(create("span", "ctk-task-id", clean(task.id, 72)));
  if (task.assignee) meta.append(create("span", "ctk-assignee", clean(task.assignee, 48)));
  const facts = create("div", "ctk-card-facts");
  facts.append(create("span", "", clean(task.issue_type || "task", 24)));
  if (Number.isFinite(Number(task.priority))) facts.append(create("span", "", `P${task.priority}`));
  if (task.dependency_count) facts.append(create("span", "", `${task.dependency_count} deps`));
  const select = create("select", "ctk-status-select");
  select.setAttribute("aria-label", `Board column for ${task.title}`);
  for (const column of COLUMNS) {
    const option = create("option", "", column.label);
    option.value = column.id;
    option.selected = columnFor(task) === column.id;
    select.append(option);
  }
  select.addEventListener("change", () => setColumn(task.id, select.value), { signal: attune.signal });
  facts.append(select);
  card.append(title, meta, facts);
  card.addEventListener(
    "dragstart",
    (event) => {
      event.dataTransfer?.setData("text/plain", task.id);
      if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
      card.dataset.dragging = "true";
    },
    { signal: attune.signal },
  );
  card.addEventListener("dragend", () => delete card.dataset.dragging, { signal: attune.signal });
  if (task.external_ref) {
    card.title = clean(task.external_ref, 240);
    card.addEventListener(
      "dblclick",
      () => {
        const candidate = String(task.external_ref).split("#")[0];
        if (files.some((entry) => entry.path === candidate && entry.type === "file")) {
          setView("files");
          void openFile(candidate);
        }
      },
      { signal: attune.signal },
    );
  }
  return card;
}

function renderBoard() {
  columnsElement.replaceChildren();
  for (const column of COLUMNS) {
    const columnElement = create("section", "ctk-column");
    const matches = tasks.filter((task) => columnFor(task) === column.id);
    const header = create("header", "ctk-column-header");
    const identity = create("div", "ctk-column-identity");
    identity.append(
      create("span", `ctk-column-glyph ctk-glyph-${column.id}`, column.glyph),
      create("h2", "", column.label),
      create("span", "ctk-column-count", String(matches.length)),
    );
    header.append(identity);
    const list = create("div", "ctk-card-list");
    if (matches.length === 0) list.append(create("div", "ctk-empty", "Drop Bead"));
    for (const task of matches) list.append(renderTaskCard(task));
    columnElement.append(header, list);
    columnElement.addEventListener(
      "dragover",
      (event) => {
        event.preventDefault();
        columnElement.dataset.dragover = "true";
      },
      { signal: attune.signal },
    );
    columnElement.addEventListener("dragleave", () => delete columnElement.dataset.dragover, {
      signal: attune.signal,
    });
    columnElement.addEventListener(
      "drop",
      (event) => {
        event.preventDefault();
        delete columnElement.dataset.dragover;
        const id = event.dataTransfer?.getData("text/plain");
        if (id) setColumn(id, column.id);
      },
      { signal: attune.signal },
    );
    columnsElement.append(columnElement);
  }
}

function renderFiles() {
  fileList.replaceChildren();
  for (const entry of files) {
    const ancestors = String(entry.path).split("/").slice(0, -1);
    let ancestorPath = "";
    if (ancestors.some((part) => {
      ancestorPath = ancestorPath ? `${ancestorPath}/${part}` : part;
      return collapsedPaths.has(ancestorPath);
    })) continue;
    const row = create("button", `ctk-file-row ctk-file-${entry.type}`);
    row.type = "button";
    row.dataset.filePath = entry.path;
    row.dataset.fileType = entry.type;
    row.style.setProperty("--ctk-depth", String(Math.min(Number(entry.depth) || 0, 4)));
    row.append(
      create(
        "span",
        "ctk-file-glyph",
        entry.type === "directory" ? (collapsedPaths.has(entry.path) ? "▸" : "▾") : "·",
      ),
      create("span", "ctk-file-name", clean(entry.name, 100)),
    );
    row.title = entry.path;
    row.disabled = entry.type === "symlink";
    if (entry.type === "file") {
      row.addEventListener("click", () => void openFile(entry.path), { signal: attune.signal });
    } else if (entry.type === "directory") {
      row.setAttribute("aria-expanded", String(!collapsedPaths.has(entry.path)));
      row.addEventListener("click", () => toggleDirectory(entry.path), { signal: attune.signal });
    }
    fileList.append(row);
  }
}

function toggleDirectory(path) {
  if (collapsedPaths.has(path)) collapsedPaths.delete(path);
  else collapsedPaths.add(path);
  renderFiles();
}

async function openFile(relativePath) {
  filePreviewHead.textContent = relativePath;
  filePreviewCode.textContent = "Loading…";
  try {
    const response = await attune.read("project_file", {
      projectId: activeProjectId,
      path: relativePath,
    });
    filePreviewCode.textContent = String(response?.content ?? "");
  } catch (error) {
    filePreviewCode.textContent = error?.message || String(error);
  }
}

async function loadProject() {
  const sequence = ++refreshSequence;
  summary.textContent = "Refreshing…";
  try {
    const project = await attune.read("project", { projectId: activeProjectId });
    if (sequence !== refreshSequence) return;
    activeProjectId = project?.projectId;
    syncProjectOptions();
    const projectParams = { projectId: activeProjectId };
    const [beads, projectFiles] = await Promise.all([
      attune.read("beads_tasks", projectParams),
      attune.read("project_files", projectParams),
    ]);
    if (sequence !== refreshSequence) return;
    tasks = Array.isArray(beads?.tasks) ? beads.tasks : [];
    files = Array.isArray(projectFiles?.files) ? projectFiles.files : [];
    projectSelectLabel.textContent = clean(project?.name || "Project", 80);
    projectSelect.dataset.projectId = activeProjectId || "";
    syncProjectOptionState();
    summary.textContent = beads?.ledgerPresent === false
      ? `No Beads ledger · ${files.length} files`
      : `${tasks.length} Beads · ${files.length} files`;
    renderBoard();
    renderFiles();
  } catch (error) {
    if (sequence !== refreshSequence) return;
    summary.textContent = `Project read failed: ${error?.message || String(error)}`;
  }
}

function closeProjectMenu() {
  projectMenu.hidden = true;
  projectSelect.setAttribute("aria-expanded", "false");
}

function syncProjectOptionState() {
  projectMenu.querySelectorAll("[data-project-id]").forEach((option) => {
    const selected = option.getAttribute("data-project-id") === activeProjectId;
    option.dataset.active = String(selected);
    option.setAttribute("aria-selected", String(selected));
    if (selected) projectSelectLabel.textContent = clean(option.textContent, 80);
  });
}

function chooseProject(projectId) {
  closeBeadDetail();
  activeProjectId = projectId || undefined;
  collapsedPaths.clear();
  filePreviewHead.textContent = "Select a file";
  filePreviewCode.textContent = "Choose a project file to preview it here.";
  closeProjectMenu();
  syncProjectOptionState();
  void loadProject();
}

function syncProjectOptions() {
  const rows = [...document.querySelectorAll("[data-app-action-sidebar-project-row]")];
  const projects = rows
    .map((row) => ({
      id: row.getAttribute("data-app-action-sidebar-project-id"),
      label: row.getAttribute("data-app-action-sidebar-project-label") || clean(row.textContent, 80),
    }))
    .filter((project) => project.id && project.label);
  if (projects.length === 0) return;
  const signature = projects.map((project) => `${project.id}:${project.label}`).join("|");
  if (projectMenu.dataset.signature !== signature) {
    projectMenu.replaceChildren();
    for (const project of projects) {
      const option = create("button", "ctk-project-option", project.label);
      option.type = "button";
      option.setAttribute("role", "option");
      option.setAttribute("data-project-id", project.id);
      option.addEventListener("click", () => chooseProject(project.id), { signal: attune.signal });
      projectMenu.append(option);
    }
    projectMenu.dataset.signature = signature;
  }
  syncProjectOptionState();
}

function handleTasksManagerClick(event) {
  if (!(event.target instanceof Element)) return;
  const target = event.target;
  const nav = target.closest("[data-attune-kanban-nav]");
  const insideManager = root.contains(target);
  if (!nav && !insideManager) return;

  const pointerControl = target.closest(
    ".ctk-project-option[data-project-id], .ctk-project-select, .ctk-refresh, .ctk-tab",
  );
  if (
    !nav &&
    pointerControl &&
    pointerControl === pointerHandledControl &&
    performance.now() - pointerHandledAt < 1_500
  ) {
    pointerHandledControl = undefined;
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }

  let handled = true;
  if (nav) {
    setBoardOpen(true, "tasks-manager-nav");
  } else {
    const projectOption = target.closest(".ctk-project-option[data-project-id]");
    const fileRow = target.closest(".ctk-file-row[data-file-path]");
    const taskCard = target.closest(".ctk-card[data-task-id]");
    if (target.closest(".ctk-detail-close")) {
      closeBeadDetail();
    } else if (taskCard && !target.closest(".ctk-status-select")) {
      void openBeadDetail(taskCard.getAttribute("data-task-id"));
    } else if (projectOption) {
      chooseProject(projectOption.getAttribute("data-project-id"));
    } else if (target.closest(".ctk-project-select")) {
      const open = projectMenu.hidden;
      projectMenu.hidden = !open;
      projectSelect.setAttribute("aria-expanded", String(open));
    } else if (target.closest(".ctk-refresh")) {
      void loadProject();
    } else if (target.closest(".ctk-tab") === boardTab) {
      setView("board");
    } else if (target.closest(".ctk-tab") === filesTab) {
      setView("files");
    } else if (fileRow?.dataset.fileType === "directory") {
      toggleDirectory(fileRow.dataset.filePath);
    } else if (fileRow?.dataset.fileType === "file") {
      void openFile(fileRow.dataset.filePath);
    } else {
      handled = false;
    }
  }

  if (handled) {
    event.preventDefault();
    event.stopImmediatePropagation();
  }
}

function handleTasksManagerPointerDown(event) {
  if (event.button !== 0 || !(event.target instanceof Element)) return;
  const target = event.target;
  if (!root.contains(target)) return;
  const control = target.closest(
    ".ctk-project-option[data-project-id], .ctk-project-select, .ctk-refresh, .ctk-tab",
  );
  if (!(control instanceof Element)) return;

  const projectOption = control.closest(".ctk-project-option[data-project-id]");
  if (projectOption) {
    chooseProject(projectOption.getAttribute("data-project-id"));
  } else if (control.matches(".ctk-project-select")) {
    const open = projectMenu.hidden;
    projectMenu.hidden = !open;
    projectSelect.setAttribute("aria-expanded", String(open));
  } else if (control === boardTab) {
    setView("board");
  } else if (control === filesTab) {
    setView("files");
  } else if (control.matches(".ctk-refresh")) {
    void loadProject();
  } else {
    return;
  }

  pointerHandledControl = control;
  pointerHandledAt = performance.now();
  event.preventDefault();
  event.stopImmediatePropagation();
}

function handleNativeSidebarClick(event) {
  if (!event.isTrusted || !(event.target instanceof Element)) return;
  if (event.target.closest("[data-attune-kanban-nav]")) return;

  const projectRow = event.target.closest("[data-app-action-sidebar-project-row]");
  if (projectRow) {
    activeProjectId = projectRow.getAttribute("data-app-action-sidebar-project-id") || undefined;
    setBoardOpen(false, "native-project");
    return;
  }

  const threadRow = event.target.closest("[data-app-action-sidebar-thread-row]");
  if (threadRow) {
    activeProjectId = undefined;
    setBoardOpen(false, "native-thread");
    return;
  }

  const sidebar = event.target.closest("aside.app-shell-left-panel, aside[class*='app-shell-left-panel']");
  const nativeControl = event.target.closest("button, a, [role='button']");
  if (sidebar && nativeControl) {
    activeProjectId = undefined;
    setBoardOpen(false, "native-sidebar-control");
  }
}

function installNavItem() {
  if (navItem?.isConnected) return;
  const source = findNewChatSource();
  if (!(source instanceof HTMLElement)) return;
  navItem = source.cloneNode(true);
  navItem.removeAttribute("id");
  navItem.dataset.attuneKanbanNav = "true";
  navItem.dataset.attuneKanbanActive = String(boardOpen);
  navItem.querySelectorAll("[id]").forEach((node) => node.removeAttribute("id"));
  navItem.querySelectorAll("span").forEach((span) => {
    if (clean(span.textContent).toLowerCase() === "new chat") span.textContent = "Tasks Manager";
  });
  const icon = navItem.querySelector("svg");
  if (icon) icon.replaceWith(boardIcon());
  const control = navItem.querySelector("button, [role='button']") || navItem;
  control.setAttribute("aria-label", "Tasks Manager");
  navItem.addEventListener(
    "click",
    (event) => {
      event.preventDefault();
      event.stopImmediatePropagation();
      setBoardOpen(true, "tasks-manager-nav");
    },
    { capture: true, signal: attune.signal },
  );
  source.insertAdjacentElement("afterend", navItem);
}

document.addEventListener("pointerdown", handleTasksManagerPointerDown, {
  capture: true,
  signal: attune.signal,
});
document.addEventListener("click", handleTasksManagerClick, {
  capture: true,
  signal: attune.signal,
});
boardTab.addEventListener("click", () => setView("board"), { signal: attune.signal });
filesTab.addEventListener("click", () => setView("files"), { signal: attune.signal });
refresh.addEventListener("click", () => void loadProject(), { signal: attune.signal });
projectSelect.addEventListener(
  "click",
  () => {
    const open = projectMenu.hidden;
    projectMenu.hidden = !open;
    projectSelect.setAttribute("aria-expanded", String(open));
  },
  { signal: attune.signal },
);
document.addEventListener("click", handleNativeSidebarClick, {
  capture: true,
  signal: attune.signal,
});
document.addEventListener(
  "click",
  (event) => {
    if (event.target instanceof Element && !event.target.closest(".ctk-project-picker")) {
      closeProjectMenu();
    }
  },
  { signal: attune.signal },
);
window.addEventListener("resize", syncBounds, { signal: attune.signal });
window.addEventListener(
  "keydown",
  (event) => {
    if (event.key === "Escape") {
      if (!detailPanel.hidden) closeBeadDetail();
      else closeProjectMenu();
    }
    const taskCard = event.target instanceof Element
      ? event.target.closest(".ctk-card[data-task-id]")
      : null;
    if (taskCard && (event.key === "Enter" || event.key === " ")) {
      event.preventDefault();
      void openBeadDetail(taskCard.getAttribute("data-task-id"));
    }
    if (event.key.toLowerCase() === "k" && event.shiftKey && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      setBoardOpen(!boardOpen);
    }
  },
  { signal: attune.signal },
);

const observer = new MutationObserver((mutations) => {
  if (mutations.every((mutation) => root.contains(mutation.target))) return;
  clearTimeout(layoutTimer);
  layoutTimer = setTimeout(() => {
    installNavItem();
    syncProjectOptions();
    syncBounds();
  }, 160);
});
observer.observe(document.body, { childList: true, subtree: true });

attune.onCleanup(() => {
  clearTimeout(layoutTimer);
  observer.disconnect();
  navItem?.remove();
});

installNavItem();
syncProjectOptions();
syncBounds();
setView("board");
setBoardOpen(true);
