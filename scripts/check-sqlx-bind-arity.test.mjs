// node --test scripts/check-sqlx-bind-arity.test.mjs
//
// Proves the bind-arity gate's contract (bead hsm-sqlx-bind-arity-gate-eqti):
// it fails on a deliberately mis-bound statement (either direction), passes
// correct shapes including repeated/cast placeholders and same-file consts,
// reports builder/dynamic sites as unknown rather than deciding them, and does
// not mistake `$N` inside a single-quoted SQL string for a placeholder.

import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'

const script = new URL('./check-sqlx-bind-arity.mjs', import.meta.url).pathname

function runOn(source) {
  const dir = mkdtempSync(join(tmpdir(), 'bind-arity-'))
  try {
    mkdirSync(join(dir, 'fixture'))
    writeFileSync(join(dir, 'fixture', 'case.rs'), source)
    try {
      const stdout = execFileSync('node', [script, join(dir, 'fixture')], {
        encoding: 'utf8',
      })
      return { code: 0, output: stdout }
    } catch (error) {
      return { code: error.status, output: `${error.stdout}${error.stderr}` }
    }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

test('under-bound statement fails the gate', () => {
  const { code, output } = runOn(`
async fn broken(pool: &sqlx::PgPool) {
    sqlx::query("UPDATE t SET a=$1, b=$2, c=$3::boolean WHERE id=$4")
        .bind(1)
        .bind(2)
        .bind(true)
        .execute(pool)
        .await
        .unwrap();
}
`)
  assert.equal(code, 1)
  assert.match(output, /highest placeholder is \$4 but the chain binds 3/)
})

test('over-bound statement fails the gate', () => {
  const { code, output } = runOn(`
async fn broken(pool: &sqlx::PgPool) {
    sqlx::query("INSERT INTO t (a, b, kind) VALUES ($1, $2, 'fork')")
        .bind(1)
        .bind(2)
        .bind("fork")
        .execute(pool)
        .await
        .unwrap();
}
`)
  assert.equal(code, 1)
  assert.match(output, /highest placeholder is \$2 but the chain binds 3/)
})

test('repeated and cast placeholders pass with max-N binds', () => {
  const { code } = runOn(`
async fn fine(pool: &sqlx::PgPool) {
    sqlx::query_scalar::<_, i64>(
        r#"SELECT count(*) FROM t WHERE a=$1 OR b=$1 OR c=$2::timestamptz"#,
    )
    .bind(1)
    .bind(2)
    .fetch_one(pool)
    .await
    .unwrap();
}
`)
  assert.equal(code, 0)
})

test('same-file const SQL is resolved and checked', () => {
  const { code, output } = runOn(`
const TERMINAL_SQL: &str = r#"UPDATE runs SET a=$1, b=$2, c=$3 WHERE id=$4"#;
async fn broken(pool: &sqlx::PgPool) {
    sqlx::query(TERMINAL_SQL)
        .bind(1)
        .bind(2)
        .bind(3)
        .execute(pool)
        .await
        .unwrap();
}
`)
  assert.equal(code, 1)
  assert.match(output, /highest placeholder is \$4 but the chain binds 3/)
})

test('tail expression without a semicolon is bounded at the function end', () => {
  const { code } = runOn(`
async fn tail(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM t WHERE a=$1")
        .bind(1)
        .fetch_one(pool)
        .await
        .expect("count")
}
async fn other(pool: &sqlx::PgPool) {
    sqlx::query("DELETE FROM t WHERE a=$1 AND b=$2")
        .bind(1)
        .bind(2)
        .execute(pool)
        .await
        .unwrap();
}
`)
  assert.equal(code, 0)
})

test('builder pattern and dynamic SQL are unknown, not decided', () => {
  const { code, output } = runOn(`
async fn builder(pool: &sqlx::PgPool, extra: bool) {
    let mut q = sqlx::query("UPDATE t SET a=$1 WHERE id=$2");
    q = q.bind(1);
    if extra {
        q = q.bind(2);
    }
    q.execute(pool).await.unwrap();
    let sql = format!("SELECT * FROM {}", "t");
    sqlx::query(&sql).fetch_all(pool).await.unwrap();
}
`)
  assert.equal(code, 0)
  assert.match(output, /builder pattern: no terminator in statement/)
  assert.match(output, /dynamic or unresolvable SQL argument/)
})

test('placeholders inside single-quoted SQL strings are literal text', () => {
  const { code } = runOn(`
async fn probe(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar(
        r#"SELECT count(*) FROM pg_stat_activity
           WHERE query LIKE '%advisory_lock(hashtext($1),hashtext($2))%'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap()
}
`)
  assert.equal(code, 0)
})

test('a statement ending a match arm is bounded at the arm comma', () => {
  const ok = runOn(`
async fn arms(tx: &mut sqlx::PgConnection, kind: &str) -> bool {
    match kind {
        "a" => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM a WHERE x=$1 AND y=$2 AND z=$3)",
        ).bind(1).bind(2).bind(3).fetch_one(&mut *tx).await.unwrap(),
        "b" => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM b WHERE x=$1)")
            .bind(1)
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        _ => false,
    }
}
`)
  assert.equal(ok.code, 0, ok.output)
  const broken = runOn(`
async fn arms(tx: &mut sqlx::PgConnection, kind: &str) -> bool {
    match kind {
        "a" => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM a WHERE x=$1 AND y=$2)")
            .bind(1).fetch_one(&mut *tx).await.unwrap(),
        "b" => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM b WHERE x=$1)")
            .bind(1).fetch_one(&mut *tx).await.unwrap(),
        _ => false,
    }
}
`)
  assert.equal(broken.code, 1, broken.output)
  assert.match(broken.output, /highest placeholder is \$2 but the chain binds 1/)
})

test('match-arm commas end each fluent query without swallowing sibling arms', () => {
  const { code, output } = runOn(`
async fn select(pool: &sqlx::PgPool, choice: bool) {
    let value = match choice {
        true => sqlx::query_scalar::<_, i64>("SELECT $1")
            .bind(1).fetch_one(pool).await?,
        false => sqlx::query_scalar::<_, i64>("SELECT $1 + $2")
            .bind(1).bind(2).fetch_one(pool).await?,
    };
}
`)
  assert.equal(code, 0, output)
  assert.match(output, /across 2 decidable call sites/)
})

test('under-bound match arm still fails independently of sibling binds', () => {
  const { code, output } = runOn(`
async fn select(pool: &sqlx::PgPool, choice: bool) {
    let value = match choice {
        true => sqlx::query_scalar::<_, i64>("SELECT $1 + $2")
            .bind(1).fetch_one(pool).await?,
        false => sqlx::query_scalar::<_, i64>("SELECT $1")
            .bind(1).fetch_one(pool).await?,
    };
}
`)
  assert.equal(code, 1)
  assert.match(output, /highest placeholder is \$2 but the chain binds 1/)
})
