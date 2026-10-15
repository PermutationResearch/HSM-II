import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { SqliteStorage } from "@earendil-works/pi-durable/storage/sqlite";
import { registerStorageConformance } from "@earendil-works/pi-durable/testing";
import { DurableObjectSqliteDatabase } from "../src/do-sqlite.ts";

function freshAgent() {
  return env.PI_AGENT.get(env.PI_AGENT.idFromName(`sqlite-${crypto.randomUUID()}`));
}

describe("DurableObjectSqliteDatabase", () => {
  it("commits a transaction atomically and rolls it back on error", async () => {
    await runInDurableObject(freshAgent(), async (_instance, state) => {
      const db = new DurableObjectSqliteDatabase(state.storage);
      await db.exec("CREATE TABLE t (x INTEGER)");
      await expect(
        db.transaction(async (tx) => {
          await tx.run("INSERT INTO t VALUES (?)", 1);
          throw new Error("boom");
        }),
      ).rejects.toThrow("boom");
      expect(await db.all("SELECT x FROM t")).toEqual([]);
      await db.transaction(async (tx) => tx.run("INSERT INTO t VALUES (?)", 2));
      expect(await db.get("SELECT x FROM t")).toEqual({ x: 2 });
    });
  });

  it("rejects a transaction handle used after its transaction", async () => {
    await runInDurableObject(freshAgent(), async (_instance, state) => {
      const db = new DurableObjectSqliteDatabase(state.storage);
      let leaked: Parameters<Parameters<typeof db.transaction>[0]>[0] | undefined;
      await db.transaction(async (tx) => {
        leaked = tx;
      });
      await expect(leaked!.exec("SELECT 1")).rejects.toThrow(/no longer active/);
    });
  });
});

// Pi Durable's own storage contract, run against Durable Object SQLite.
registerStorageConformance({ describe, expect, it } as never, "Pi Durable storage on Durable Object SQLite", async (use) => {
  await runInDurableObject(freshAgent(), async (_instance, state) => {
    await use(await SqliteStorage.open(new DurableObjectSqliteDatabase(state.storage)));
  });
});
