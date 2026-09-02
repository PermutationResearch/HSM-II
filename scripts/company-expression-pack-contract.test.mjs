import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";

const root = path.resolve(import.meta.dirname, "..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

test("Company Expression Pack exposes one governed task and company projection seam", () => {
  const skills = read("src/company_os/company_skills.rs");
  const expression = read("src/company_os/company_skills/expression_pack.rs");

  assert.match(skills, /mod expression_pack;/);
  assert.match(skills, /\.merge\(expression_pack::router\(\)\)/);

  assert.match(expression, /hsm\.company_expression_pack\.v1/);
  assert.match(expression, /\/api\/company\/companies\/:company_id\/expression-packs\/:skill_slug/);
  assert.match(expression, /\/api\/company\/tasks\/:task_id\/expression-pack/);
  assert.match(expression, /design\.md/);
  assert.match(expression, /expression:/);
  assert.match(expression, /require_company_read_principal/);
  assert.match(expression, /canonical_input_digest/);
  assert.match(expression, /CONTENT_TYPE/);
  assert.match(expression, /ETAG/);
  assert.match(expression, /CACHE_CONTROL/);
  assert.match(
    expression,
    /\/api\/company\/tasks\/:task_id\/expression-pack\/design\.md"[\s\S]{0,120}get\(task_design\)/,
  );
  assert.doesNotMatch(
    expression,
    /\/api\/company\/tasks\/:task_id\/expression-pack\/design\.md"[\s\S]{0,120}get\(task_pack\)/,
  );
  assert.doesNotMatch(expression, /\b(?:INSERT|UPDATE|DELETE)\b/);
});

test("portable seed and operator contract keep publication private by default", () => {
  const skill = read("templates/hsmii/skills/company-artifact-design/SKILL.md");
  const foundation = read("templates/hsmii/skills/company-artifact-design/assets/company-brand.css");
  const docs = read("docs/company-os/COMPANY_EXPRESSION_PACK.md");

  assert.match(skill, /schema:\s*hsm\.company_expression_pack\.v1/);
  assert.match(skill, /name:\s*company-artifact-design/);
  assert.match(skill, /description:\s*\S/);
  assert.match(skill, /publication:\s*private/);
  assert.match(skill, /version:\s*1\.0\.0/);
  assert.match(skill, /rights:\s*internal_approved/);
  assert.match(skill, /company-brand\.css/);
  assert.match(foundation, /--company-/);
  assert.match(docs, /"kind":\s*"pack"/);
  assert.match(docs, /expression:company-artifact-design/);
  assert.match(docs, /public\s+delivery is not implemented/i);
});
