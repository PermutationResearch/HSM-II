// Contract test for the Company OS task-template library and the marketing
// pages generated from it.
//   node --test scripts/company-os-task-templates.test.mjs
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import test from "node:test";

const root = path.resolve(import.meta.dirname, "..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const library = JSON.parse(read("config/company-os-task-templates.v1.json"));
const packs = JSON.parse(read("config/company-passport-industry-packs.v1.json"));
const pages = JSON.parse(read("web_interface/company-os-site/pages.json"));
const manifest = JSON.parse(read("web_interface/downloads/manifest.json"));

const PACK_ROSTERS = Object.fromEntries(
  packs.packs.map((p) => [p.id, new Set(p.starter_roster.map((r) => r.template_id))]),
);
const ID_PREFIX = {
  property_management: "pm.",
  gestion_velora: "gv.",
  professional_services: "ps.",
  retail_ecommerce: "re.",
  general_business: "gb.",
};
const EFFECTS = new Set(Object.keys(library.effect_classes));
const WORKS_WITH = new Set([
  ...library.works_with_vocabulary.connectors,
  ...library.works_with_vocabulary.surfaces,
]);
const CATEGORIES = new Set(library.categories.map((c) => c.id));
const APPROVALS = new Set([
  "external_communication",
  "vendor_commitment",
  "invoice_send",
  "board_document_distribution",
  "payment",
]);
const esc = (s) =>
  s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");

test("library schema, size, and identity", () => {
  assert.equal(library.schema, "hsm.company_os.task_template_library.v1");
  assert.equal(library.templates.length, 40, "the first library ships exactly 40 templates");
  const ids = library.templates.map((t) => t.id);
  assert.equal(new Set(ids).size, ids.length, "template ids are unique");
  for (const t of library.templates) {
    assert.match(t.id, /^[a-z]{2}\.[a-z0-9-]+$/, `${t.id}: id shape`);
    assert.ok(t.title.length >= 12 && t.title.length <= 90, `${t.id}: title length`);
    assert.ok(t.tagline.length >= 30, `${t.id}: tagline present`);
    assert.ok(t.prompt.length >= 200, `${t.id}: prompt is a real instruction, not a stub`);
    assert.equal(typeof t.first_task_eligible, "boolean", `${t.id}: first_task_eligible`);
    assert.equal(t.output.receipt, true, `${t.id}: every template leaves a receipt`);
    assert.ok(t.output.artifact, `${t.id}: names its artifact`);
  }
});

test("every industry pack gets eight templates and every category is covered", () => {
  const perPack = {};
  const perCategory = {};
  for (const t of library.templates) {
    assert.ok(CATEGORIES.has(t.category), `${t.id}: unknown category ${t.category}`);
    perCategory[t.category] = (perCategory[t.category] ?? 0) + 1;
    assert.ok(t.pack_ids.length >= 1, `${t.id}: bound to at least one pack`);
    for (const pack of t.pack_ids) {
      assert.ok(PACK_ROSTERS[pack], `${t.id}: unknown pack ${pack}`);
      assert.ok(t.id.startsWith(ID_PREFIX[pack]), `${t.id}: id prefix must match pack ${pack}`);
      assert.ok(
        PACK_ROSTERS[pack].has(t.roster_default),
        `${t.id}: agent ${t.roster_default} is not in the ${pack} roster`,
      );
      perPack[pack] = (perPack[pack] ?? 0) + 1;
    }
  }
  for (const pack of Object.keys(PACK_ROSTERS)) {
    assert.equal(perPack[pack], 8, `pack ${pack} must carry eight templates`);
  }
  for (const category of CATEGORIES) {
    assert.ok(
      (perCategory[category] ?? 0) >= 3,
      `category ${category} needs at least three templates`,
    );
  }
  assert.ok(
    perCategory.personal >= 3 && perCategory.marketing >= 3,
    "personal and marketing are not skipped",
  );
});

test("inputs, placeholders, and works-with vocabulary line up", () => {
  for (const t of library.templates) {
    const declared = new Set(t.inputs.map((i) => i.key));
    assert.equal(declared.size, t.inputs.length, `${t.id}: duplicate input keys`);
    const used = new Set([...t.prompt.matchAll(/\{\{([a-z0-9_]+)\}\}/g)].map((m) => m[1]));
    for (const key of used)
      assert.ok(declared.has(key), `${t.id}: placeholder {{${key}}} is not a declared input`);
    for (const key of declared)
      assert.ok(used.has(key), `${t.id}: input ${key} is never used in the prompt`);
    for (const input of t.inputs) {
      assert.ok(
        ["string", "url", "integer", "enum", "date"].includes(input.type),
        `${t.id}: input type ${input.type}`,
      );
      if (input.type === "enum") {
        assert.ok(
          Array.isArray(input.values) && input.values.length >= 2,
          `${t.id}: enum ${input.key} needs values`,
        );
        if (input.default !== undefined)
          assert.ok(input.values.includes(input.default), `${t.id}: enum default in values`);
      }
    }
    assert.ok(t.works_with.length >= 1, `${t.id}: works_with`);
    for (const w of t.works_with)
      assert.ok(WORKS_WITH.has(w), `${t.id}: works_with ${w} is not in the vocabulary`);
  }
});

test("effect class drives approvals, and prompts never claim to execute", () => {
  for (const t of library.templates) {
    assert.ok(EFFECTS.has(t.effect_class), `${t.id}: effect class`);
    for (const a of t.required_approvals) assert.ok(APPROVALS.has(a), `${t.id}: approval ${a}`);
    if (t.effect_class === "read_only" || t.effect_class === "network_request") {
      assert.equal(
        t.required_approvals.length,
        0,
        `${t.id}: ${t.effect_class} carries no approval class`,
      );
    }
    if (t.effect_class === "external_mutation") {
      assert.ok(
        t.required_approvals.length >= 1,
        `${t.id}: external mutation needs an approval class`,
      );
      assert.match(t.prompt, /approval/i, `${t.id}: external mutation prompt stages for approval`);
    }
    if (t.effect_class === "financial") {
      assert.ok(
        t.required_approvals.includes("payment"),
        `${t.id}: financial needs the payment class`,
      );
      assert.match(
        t.prompt,
        /execute no|never .*(buy|pay)|do not .*pay/i,
        `${t.id}: financial prompt forbids execution`,
      );
    }
  }
});

test("schedules are five-field cron with a human label, and on-demand templates have neither", () => {
  let scheduled = 0;
  for (const t of library.templates) {
    if (t.schedule === null) {
      assert.equal(t.schedule_label, null, `${t.id}: on-demand template has no schedule label`);
      continue;
    }
    scheduled += 1;
    assert.equal(t.schedule.trim().split(/\s+/).length, 5, `${t.id}: cron has five fields`);
    assert.ok(
      typeof t.schedule_label === "string" && t.schedule_label.length > 4,
      `${t.id}: schedule label`,
    );
  }
  assert.ok(scheduled >= 15, "a meaningful share of the library is schedulable");
});

test("generated marketing pages are current and carry every template", () => {
  execFileSync(
    "node",
    [path.join(root, "web_interface/company-os-site/render-pages.mjs"), "--check"],
    { stdio: "pipe" },
  );
  const templatesHtml = read("web_interface/templates.html");
  const pricingHtml = read("web_interface/pricing.html");
  const downloadHtml = read("web_interface/download.html");
  for (const t of library.templates) {
    assert.ok(
      templatesHtml.includes(`href="templates/${t.id}.html"`),
      `templates.html links to ${t.id}`,
    );
    assert.ok(templatesHtml.includes(esc(t.title)), `templates.html shows ${t.id} title`);
    const detail = read(`web_interface/templates/${t.id}.html`);
    assert.ok(detail.includes(`>${esc(t.title)}</h1>`), `${t.id} detail page has its title`);
    assert.ok(
      detail.includes(`download.html#template=${t.id}`),
      `${t.id} detail page routes Use to download`,
    );
    assert.ok(!/\{\{[a-z0-9_]+\}\}/.test(detail), `${t.id} detail page renders every placeholder`);
    for (const input of t.inputs)
      assert.ok(
        detail.includes(`[${esc(input.label)}]`),
        `${t.id} shows placeholder for ${input.key}`,
      );
  }
  for (const c of library.categories) {
    assert.ok(templatesHtml.includes(`data-cat="${c.id}"`), `category chip ${c.id}`);
    assert.ok(templatesHtml.includes(`data-section="${c.id}"`), `category section ${c.id}`);
  }
  for (const tier of pages.pricing.tiers) {
    assert.ok(pricingHtml.includes(`id="plan-${tier.id}"`), `pricing shows ${tier.id}`);
    assert.ok(
      pricingHtml.includes(`$${tier.variants[0].monthly}`),
      `pricing shows ${tier.name} price`,
    );
  }
  assert.ok(downloadHtml.includes('id="dl-button"'), "download page has the button");
  if (manifest.published) {
    assert.ok(
      downloadHtml.includes(`href="downloads/${manifest.file}"`),
      "published button points at the dmg",
    );
    assert.ok(
      fs.existsSync(path.join(root, "web_interface/downloads", manifest.file)),
      "published dmg exists on disk",
    );
    assert.match(manifest.sha256, /^[0-9a-f]{64}$/);
  } else {
    assert.ok(
      downloadHtml.includes('data-state="unpublished"'),
      "unpublished manifest renders a fail-closed button",
    );
    assert.ok(
      !downloadHtml.includes('href="downloads/company-os-desktop'),
      "no dead download link when nothing is published",
    );
  }
  for (const forbidden of ["127.0.0.1", "localhost", "AgentChat", "HSM-II"]) {
    for (const [name, html] of [
      ["templates", templatesHtml],
      ["pricing", pricingHtml],
      ["download", downloadHtml],
    ]) {
      assert.ok(!html.includes(forbidden), `${name}.html contains forbidden text ${forbidden}`);
    }
  }
});

test("every marketing entry page leads to templates, pricing, and download", () => {
  const home = read("web_interface/index.html");
  for (const target of ["templates.html", "download.html", "#pricing"]) {
    assert.ok(home.includes(`href="${target}"`), `the homepage links to ${target}`);
  }
  assert.ok(home.includes('id="pricing"'), "the homepage carries its own pricing section");
  for (const page of ["templates.html", "download.html"]) {
    assert.ok(
      read(`web_interface/${page}`).includes('href="pricing.html"'),
      `${page} links to pricing.html`,
    );
  }
  assert.match(
    read("web_interface/website-ii.html"),
    /http-equiv="refresh" content="0; url=\.\/"/,
    "the old entry page redirects to the homepage",
  );
});
