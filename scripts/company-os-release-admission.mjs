#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const REQUIRED_FIELDS = [
  "release",
  "quarter",
  "announced-at",
  "release-at",
  "named-human",
  "telephone",
  "business-hours",
  "timezone",
];
const NOTICE_MS = 14 * 24 * 60 * 60 * 1000;

export function parsePlainTextNotice(text) {
  if (text.trimStart().startsWith("{")) {
    throw new Error("release notice must be plain text, not JSON");
  }
  const fields = {};
  for (const [index, raw] of text.split(/\r?\n/).entries()) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const separator = line.indexOf(":");
    if (separator <= 0) throw new Error(`line ${index + 1} must be key: value plain text`);
    const key = line.slice(0, separator).trim().toLowerCase();
    const value = line.slice(separator + 1).trim();
    if (Object.hasOwn(fields, key)) throw new Error(`duplicate release notice field: ${key}`);
    fields[key] = value;
  }
  return fields;
}

export function calendarQuarter(instant, timezone) {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone: timezone,
    year: "numeric",
    month: "numeric",
  }).formatToParts(instant);
  const year = Number(parts.find((part) => part.type === "year")?.value);
  const month = Number(parts.find((part) => part.type === "month")?.value);
  return `${year}-Q${Math.floor((month - 1) / 3) + 1}`;
}

export function validateReleaseAdmission({
  text,
  expectedRelease,
  now,
  noticeCommittedAt,
  releaseHistory = [],
}) {
  const errors = [];
  let fields;
  try {
    fields = parsePlainTextNotice(text);
  } catch (error) {
    return { ok: false, errors: [error.message], fields: {} };
  }
  for (const field of REQUIRED_FIELDS) {
    if (!fields[field]) errors.push(`missing release notice field: ${field}`);
  }
  if (errors.length) return { ok: false, errors, fields };
  if (fields.release !== expectedRelease) {
    errors.push(`notice release ${fields.release} does not match ${expectedRelease}`);
  }
  if (!/^\+[1-9][0-9 ()-]{7,}$/.test(fields.telephone)) {
    errors.push("telephone must be a reachable international-format number beginning with +");
  }
  if (fields["named-human"].length < 3 || /^(tbd|unknown|n\/a)$/i.test(fields["named-human"])) {
    errors.push("named-human must identify an accountable person");
  }
  if (!/\b(?:[01]\d|2[0-3]):[0-5]\d\s*-\s*(?:[01]\d|2[0-3]):[0-5]\d\b/.test(fields["business-hours"])) {
    errors.push("business-hours must state a 24-hour availability window, for example 09:00-17:00 weekdays");
  }

  const announcedAt = new Date(fields["announced-at"]);
  const releaseAt = new Date(fields["release-at"]);
  const current = new Date(now);
  const committedAt = new Date(noticeCommittedAt);
  for (const [label, instant] of [
    ["announced-at", announcedAt],
    ["release-at", releaseAt],
    ["current time", current],
    ["notice commit time", committedAt],
  ]) {
    if (Number.isNaN(instant.getTime())) errors.push(`${label} is not a valid timestamp`);
  }
  if (errors.length) return { ok: false, errors, fields };

  let plannedQuarter;
  let actualQuarter;
  try {
    plannedQuarter = calendarQuarter(releaseAt, fields.timezone);
    actualQuarter = calendarQuarter(current, fields.timezone);
  } catch {
    errors.push(`timezone is not an IANA timezone: ${fields.timezone}`);
    return { ok: false, errors, fields };
  }
  if (fields.quarter !== plannedQuarter) {
    errors.push(`quarter ${fields.quarter} does not match release-at quarter ${plannedQuarter}`);
  }
  if (actualQuarter !== plannedQuarter) {
    errors.push(`actual release quarter ${actualQuarter} does not match announced quarter ${plannedQuarter}`);
  }
  if (current < releaseAt) errors.push("release-at has not arrived");
  if (releaseAt.getTime() - announcedAt.getTime() < NOTICE_MS) {
    errors.push("announcement is less than 14 days before release-at");
  }
  if (releaseAt.getTime() - committedAt.getTime() < NOTICE_MS) {
    errors.push("plain-text notice was not committed at least 14 days before release-at");
  }
  if (announcedAt > committedAt) {
    errors.push("announced-at is later than the verifiable notice commit time");
  }
  const sameQuarter = releaseHistory.filter((entry) => {
    if (entry.release === expectedRelease) return false;
    try {
      return calendarQuarter(new Date(entry.releasedAt), fields.timezone) === plannedQuarter;
    } catch {
      return false;
    }
  });
  if (sameQuarter.length) {
    errors.push(`calendar quarter ${plannedQuarter} already contains release ${sameQuarter[0].release}`);
  }
  return { ok: errors.length === 0, errors, fields };
}

function argument(name) {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function gitOutput(args) {
  return execFileSync("git", args, { cwd: root }).toString("utf8").trim();
}

function releaseHistory() {
  const tags = gitOutput([
    "for-each-ref",
    "--format=%(refname:short)%09%(creatordate:iso-strict)",
    "refs/tags/v*",
  ])
    .split(/\r?\n/)
    .filter(Boolean);
  return tags.map((entry) => {
    const separator = entry.indexOf("\t");
    return {
      release: entry.slice(0, separator),
      releasedAt: entry.slice(separator + 1),
    };
  });
}

function main() {
  const expectedRelease = argument("--release");
  const notice = argument("--notice");
  if (!expectedRelease || !notice) {
    throw new Error("usage: company-os-release-admission.mjs --release <tag> --notice <plain-text-file>");
  }
  if (path.extname(notice) !== ".txt") throw new Error("release notice must use a .txt file");
  const noticePath = path.resolve(root, notice);
  const text = fs.readFileSync(noticePath, "utf8");
  const noticeCommittedAt = argument("--notice-committed-at")
    || gitOutput(["log", "-1", "--format=%cI", "--", path.relative(root, noticePath)]);
  if (!noticeCommittedAt) throw new Error("release notice has no committed history");
  const result = validateReleaseAdmission({
    text,
    expectedRelease,
    now: argument("--now") || new Date().toISOString(),
    noticeCommittedAt,
    releaseHistory: releaseHistory(),
  });
  process.stdout.write(`${JSON.stringify({ schema: "company-os.release-admission.v1", ...result }, null, 2)}\n`);
  if (!result.ok) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`company-os release admission: ${error.message}\n`);
    process.exitCode = 1;
  }
}
