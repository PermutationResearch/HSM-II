// Demonstrations run in memory. They never invoke the product or a provider.
const palettes = [
  [
    "App Intel",
    ["Paper", "#ffffff"],
    ["Inset", "#f3f2ed"],
    ["Ink", "#1d1d1f"],
    ["Focus", "#2d6ae3"],
  ],
  [
    "Company Console · light",
    ["Surface", "#ffffff"],
    ["Sunken", "#f4f4f5"],
    ["Intent", "#066a4b"],
    ["Rank", "#8a5c00"],
  ],
  [
    "Harness Atlas",
    ["Ink", "#0b0d0b"],
    ["Raised", "#111411"],
    ["Paper", "#eef0e7"],
    ["Signal", "#e06749"],
  ],
  [
    "Dwelling",
    ["Tracing paper", "#f1efe8"],
    ["Raised", "#f7f5ef"],
    ["Graphite", "#242520"],
    ["Pencil", "#5f6257"],
  ],
];
let toastTimer;
async function copyColor(value) {
  let message;
  try {
    await navigator.clipboard.writeText(value);
    message = "Copied " + value;
  } catch {
    message = "Copy manually · " + value;
  }
  $("#toast").textContent = message;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("#toast").textContent = ""), 2800);
}
for (const [name, ...swatches] of palettes) {
  const h = document.createElement("h3");
  h.textContent = name;
  const row = document.createElement("div");
  row.className = "swatches";
  for (const [role, color] of swatches) {
    const b = document.createElement("button");
    b.innerHTML = `<span class="chip" style="background:${color}"></span>${role}<span class="mono">${color}</span>`;
    b.onclick = () => copyColor(color);
    row.append(b);
  }
  $("#colors").append(h, row);
}
$("#size").oninput = (e) => {
  $("#value").value = e.target.value + " px";
  $("#specimen").style.fontSize = $("#value").value.replace(" ", "");
};
for (const [px, usage] of [
  [4, "Icon and badge"],
  [8, "Label and value"],
  [12, "Adjacent controls"],
  [16, "Row padding"],
  [24, "Related fields"],
  [40, "Independent decisions"],
  [64, "Editorial sections"],
]) {
  $("#scale").insertAdjacentHTML(
    "beforeend",
    `<div><span class="mono">${px} px</span><i style="width:${px}px"></i>${usage}</div>`,
  );
}
const reduced = matchMedia("(prefers-reduced-motion: reduce)");
function timing() {
  $("#timing").textContent = reduced.matches ? "Reduced motion · instant" : "180 ms · ease-out";
}
reduced.onchange = timing;
timing();
$("#replay").onclick = () => {
  const box = $("#motion");
  box.querySelector("strong").textContent =
    box.querySelector("strong").textContent === "Evidence attached"
      ? "Report updated"
      : "Evidence attached";
  if (!reduced.matches)
    box.animate(
      [
        { opacity: 0, transform: "translateY(8px)" },
        { opacity: 1, transform: "translateY(0)" },
      ],
      { duration: 180, easing: "ease-out" },
    );
};
const events = [
  [
    "Awaiting approval",
    "Dispatch to North Workshop, Tuesday at 10 am. The contractor has received nothing.",
    "Review recipient, scope and time",
  ],
  [
    "Approved",
    "The owner authorized this exact request. No dispatch receipt is attached.",
    "Check dispatch status",
  ],
  [
    "Outcome unknown",
    "The request timed out. A second submission could create a duplicate order.",
    "Check the contractor’s order list",
  ],
  [
    "Order accepted",
    "North Workshop acknowledged order 148. The repair is still unverified.",
    "Collect the completion report",
  ],
  [
    "Repair verified",
    "The operator checked the completion report against order 148.",
    "Inspect the retained check",
  ],
  [
    "Needs a new check",
    "The task was reopened. The earlier confirmation belongs to the previous version.",
    "Review what changed",
  ],
];
function decision() {
  const [state, description, next] = events[$("#event").selectedIndex];
  $("#decision").innerHTML =
    `<span class="mono">WORK ORDER / 0148</span><strong>${state}</strong><p>${description}</p><b>Next step · ${next}</b>`;
}
$("#event").onchange = decision;
decision();
const apps = [
  ["Dawn", 1, 7, "$12–16k", "200–380"],
  ["Inkpad", 2, 19, "$11–15k", "120–180"],
  ["Arcade", 3, 4, "$10–14k", "400–560"],
];
const metrics = all("#metrics button");
metrics.forEach(
  (b, i) =>
    (b.onclick = () => {
      press(metrics, b);
      const unit = i ? "installs" : "USD";
      const rows = [...apps].sort((a, b) => a[i + 1] - b[i + 1]);
      $("#chart").innerHTML =
        `<p>Sample ${b.textContent.toLowerCase()} ranks · Estimated ${unit} per day</p>` +
        rows
          .map(
            (a) =>
              `<div class="dataRow"><span>#${a[i + 1]}</span><b>${a[0]}</b><span>${a[i + 3]} <small>est.</small></span></div>`,
          )
          .join("");
    }),
);
metrics[0].click();
const left = $("#left"),
  right = $("#right");
function compare() {
  $("#compare").innerHTML = card(byId(left.value)) + card(byId(right.value));
}
for (const select of [left, right]) {
  for (const item of collection) select.add(new Option(label(item), item.id));
  select.onchange = compare;
}
right.value = "app-intel-trends";
compare();
const tests = [
  "The first screen names the job and shows a reachable next action.",
  "Scope, role, unit, freshness and missing data survive a screenshot.",
  "The layout works at 390 px, 1360 px and 200% zoom with long labels.",
  "Focus stays visible. Every disclosure opens and closes by keyboard and returns focus.",
  "Contrast holds on the brightest frame. Meaning survives without color or motion.",
  "Loading, empty, partial, denied and failed states each offer an appropriate next step.",
  "The review shows the exact recipient, consequence and authority before a write.",
  "The receipt and the verified outcome are distinct. An uncertain result has a reconciliation path.",
  "Screenshots contain only authorized content and identify fixtures. Record what was actually tested.",
];
const checks = $("#checks");
function progress() {
  $("#progress").textContent =
    checks.querySelectorAll(":checked").length + " of " + tests.length + " checked";
}
checks.innerHTML = tests
  .map((text) => '<label class="check"><input type="checkbox">' + text + "</label>")
  .join("");
checks.onchange = progress;
$("#reset").onclick = () => {
  for (const c of checks.querySelectorAll("input")) c.checked = false;
  progress();
};
progress();
const paired = collection.filter((x) => x.mobile).length;
$("#coverage").textContent =
  paired +
  " examples include paired local desktop and mobile captures. The other " +
  (collection.length - paired) +
  " use existing portfolio previews at their original aspect ratios.";
