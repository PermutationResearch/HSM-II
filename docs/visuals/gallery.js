const $ = (selector) => document.querySelector(selector);
const all = (selector) => [...document.querySelectorAll(selector)];
const query = $("#query");
const results = $("#results");
const detail = $("#detail");
const sections = all("main > section");
const byId = (id) => collection.find((item) => item.id === id);
const label = (item) => item.name + " · " + item.title;
const imagePath = (item, phone = false) =>
  "images/" + item.id + (item.mobile ? (phone ? "-390" : "-1360") : "") + ".webp";
const arrow =
  '<svg class="arrow" aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M3 17 16 4M4 4h12v12"/></svg>';
const group = $("#filters");
let category = "All";
let matches = collection;
let current,
  sequence,
  phone = false;
function press(buttons, active) {
  for (const button of buttons) button.setAttribute("aria-pressed", String(button === active));
}
function card(item) {
  return `<a href="#gallery/${item.id}" class="card"><span class="shot"><img loading="lazy" alt="" src="${imagePath(item)}"></span><span class="caption"><strong>${item.name}</strong><small>${item.title}</small>${arrow}</span></a>`;
}
function filter() {
  const words = query.value.toLowerCase().trim().split(/\s+/);
  const candidates = collection.filter((item) => {
    const text = [label(item), item.type, item.source, item.note, item.mobile, ...item.pins.flat()]
      .join(" ")
      .toLowerCase();
    return words.every((word) => text.includes(word));
  });
  matches = candidates.filter((item) => category === "All" || item.type === category);
  for (const b of group.children) {
    b.querySelector(".count").textContent = candidates.filter(
      (item) => b.dataset.type === "All" || item.type === b.dataset.type,
    ).length;
  }
  $("#total").textContent = matches.length + " examples";
  results.innerHTML =
    matches.map(card).join("") ||
    '<div class="empty"><p>No matching examples. Try a project name or a task like “approval”.</p><button class="primary">Clear filters</button></div>';
  if (!matches.length)
    results.querySelector("button").onclick = () => {
      query.value = "";
      group.firstChild.click();
      query.focus();
    };
}
for (const type of ["All", ...new Set(collection.map((item) => item.type))]) {
  const b = document.createElement("button");
  b.dataset.type = type;
  b.innerHTML = type + ' <span class="count"></span>';
  b.onclick = () => {
    category = type;
    press(group.children, b);
    filter();
  };
  group.append(b);
}
group.firstChild.click();
query.oninput = filter;
for (const b of all(".view button"))
  b.onclick = () => {
    press(all(".view button"), b);
    results.classList.toggle("rows", b.id === "list");
  };

function highlight(index) {
  all(".pin, .annotation").forEach((el) => {
    const selected = Number(el.dataset.index) === index;
    el.setAttribute("aria-pressed", String(selected));
    el.classList.toggle("selected", selected);
  });
}
function showFrame() {
  const frame = $("#frame"),
    notes = $("#annotations");
  const img = document.createElement("img");
  img.src = imagePath(current, phone);
  img.alt =
    label(current) +
    (phone ? ", mobile" : "") +
    ". " +
    (phone ? current.mobile : current.pins.map((p) => p[2]).join(". "));
  frame.replaceChildren(img);
  const original = document.createElement("a");
  original.href = img.src;
  original.target = "_blank";
  original.rel = "noopener";
  original.textContent = "Open full-size image ↗";
  $(".source a")?.remove();
  $(".source").append(original);
  notes.replaceChildren();
  if (phone) {
    notes.textContent = current.mobile;
    return;
  }
  current.pins.forEach(([x, y, title, copy], i) => {
    const pin = document.createElement("button");
    pin.style.left = x + "%";
    pin.style.top = y + "%";
    pin.className = "pin";
    pin.textContent = i + 1;
    pin.setAttribute("aria-label", title);
    const note = document.createElement("button");
    note.className = "annotation";
    note.innerHTML = `<span class="number">${i + 1}</span><span><b>${title}</b><span>${copy}</span></span>`;
    for (const el of [pin, note]) {
      el.dataset.index = i;
      el.onclick = () => {
        highlight(i);
        if (el === pin) note.scrollIntoView({ block: "nearest" });
      };
    }
    notes.append(note);
    frame.append(pin);
  });
  highlight(0);
}
function inspect(item) {
  current = item;
  phone = false;
  $("#caption").textContent = label(item);
  const widths = $("#widths");
  widths.replaceChildren();
  if (item.mobile) {
    for (const [i, mode] of ["Desktop · 1360", "Mobile · 390"].entries()) {
      const b = document.createElement("button");
      b.textContent = mode;
      b.setAttribute("aria-pressed", String(i === 0));
      b.onclick = () => {
        phone = Boolean(i);
        press(widths.children, b);
        showFrame();
      };
      widths.append(b);
    }
  }
  const source = item.source
    ? "Local capture · " + item.source
    : "Portfolio preview · " + item.id + ".webp";
  $(".source").innerHTML = source + (item.note ? "<p>" + item.note + "</p>" : "");
  showFrame();
  const pos = sequence.indexOf(item);
  $("#position").textContent = pos + 1 + " / " + sequence.length;
  $("#prev").disabled = $("#next").disabled = sequence.length < 2;
  if (!detail.open) detail.showModal();
  detail.scrollTop = 0;
}
function move(delta) {
  const item = sequence[(sequence.indexOf(current) + delta + sequence.length) % sequence.length];
  history.replaceState(history.state, "", "#gallery/" + item.id);
  inspect(item);
}
$("#prev").onclick = () => move(-1);
$("#next").onclick = () => move(1);
function closeViewer() {
  if (history.state?.viewer) history.back();
  else {
    history.replaceState(null, "", "#gallery");
    detail.close();
  }
}
detail.oncancel = (e) => {
  e.preventDefault();
  closeViewer();
};
$("#close").onclick = closeViewer;
detail.onclick = (e) => {
  if (e.target === detail) closeViewer();
};
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (detail.open) {
    if (e.key === "ArrowRight") move(1);
    if (e.key === "ArrowLeft") move(-1);
  } else if (e.key === "/" && !$("#gallery").hidden && document.activeElement !== query) {
    e.preventDefault();
    query.focus();
  }
});
function activate(page) {
  for (const section of sections) section.hidden = section.id !== page;
  for (const a of all("nav a")) {
    if (a.hash === "#" + page) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
}
function navigate() {
  const [key, id] = location.hash.slice(1).split("/");
  const page = sections.some((section) => section.id === key) ? key : "gallery";
  const item = page === "gallery" && byId(id);
  if (item) {
    if (!history.state?.viewer) activate("gallery");
    sequence = matches.includes(item) && !$("#gallery").hidden ? matches : collection;
    inspect(item);
  } else {
    const wasOpen = detail.open;
    if (wasOpen) detail.close();
    activate(page);
    if (!wasOpen && location.hash !== "#main") window.scrollTo(0, 0);
  }
}
document.addEventListener("click", (e) => {
  const link = e.target.closest('a[href^="#gallery/"]');
  if (!link || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  e.preventDefault();
  if (!location.hash) history.replaceState(null, "", "#gallery");
  history.pushState({ viewer: true }, "", link.hash);
  navigate();
});
window.addEventListener("hashchange", navigate);
navigate();
