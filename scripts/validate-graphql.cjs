#!/usr/bin/env node
"use strict";

const fs = require("node:fs");
const {
  buildASTSchema,
  parse,
  validate,
  validateSchema,
} = require("graphql");

function fail(message) {
  process.stderr.write(`GraphQL validation failed: ${message}\n`);
  process.exit(1);
}

function read(path) {
  try {
    return fs.readFileSync(path, "utf8");
  } catch (error) {
    fail(`${path}: ${error.message}`);
  }
}

function schemaFrom(path) {
  let schema;
  try {
    schema = buildASTSchema(parse(read(path)));
  } catch (error) {
    fail(`${path}: ${error.message}`);
  }
  const errors = validateSchema(schema);
  if (errors.length > 0) fail(`${path}: ${errors.map((error) => error.message).join("; ")}`);
  return schema;
}

const [mode, ...paths] = process.argv.slice(2);
if (mode === "schema" && paths.length === 1) {
  schemaFrom(paths[0]);
  process.stdout.write(`GraphQL schema valid: ${paths[0]}\n`);
} else if (mode === "document" && paths.length === 2) {
  const schema = schemaFrom(paths[0]);
  let document;
  try {
    document = parse(read(paths[1]));
  } catch (error) {
    fail(`${paths[1]}: ${error.message}`);
  }
  const errors = validate(schema, document);
  if (errors.length > 0) fail(`${paths[1]}: ${errors.map((error) => error.message).join("; ")}`);
  process.stdout.write(`GraphQL document valid: ${paths[1]}\n`);
} else {
  fail("usage: validate-graphql.cjs schema SCHEMA | document SCHEMA DOCUMENT");
}
