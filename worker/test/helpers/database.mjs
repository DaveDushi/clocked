import { DatabaseSync } from "node:sqlite";
import { readFileSync, readdirSync } from "node:fs";

// Run the real migrations and SQL while exposing D1's statement interface.
export function testDatabase({ beforeMigration } = {}) {
  const sqlite = new DatabaseSync(":memory:");
  sqlite.exec("PRAGMA foreign_keys = ON");
  const migrations = new URL("../../migrations/", import.meta.url);
  for (const name of readdirSync(migrations).filter((name) => name.endsWith(".sql")).sort()) {
    beforeMigration?.(name, sqlite);
    sqlite.exec(readFileSync(new URL(name, migrations), "utf8"));
  }
  const DB = {
    async exec(sql) { sqlite.exec(sql); },
    async batch(statements) {
      sqlite.exec("BEGIN");
      try {
        const results = [];
        for (const statement of statements) results.push(await statement.run());
        sqlite.exec("COMMIT");
        return results;
      } catch (error) {
        sqlite.exec("ROLLBACK");
        throw error;
      }
    },
    prepare(sql) {
      const statement = sqlite.prepare(sql);
      let values = [];
      return {
        bind(...args) { values = args; return this; },
        async first() { return statement.get(...values) ?? null; },
        async all() {
          const results = statement.all(...values);
          const meta = sqlite.prepare("SELECT changes() AS changes, last_insert_rowid() AS last_row_id").get();
          return { results, meta };
        },
        // D1 returns rows from run() and batch() too, but node:sqlite drops them.
        async run() { return /\bRETURNING\b/.test(sql) || /^\s*(SELECT|WITH)\b/i.test(sql) ? this.all() : { meta: statement.run(...values) }; },
      };
    },
  };
  return { DB, sqlite };
}

/** Records the SQL prepared from now on, so a test can count statements or explain them. */
export function recordQueries(t, DB) {
  const queries = [];
  const prepare = DB.prepare;
  t.mock.method(DB, "prepare", (sql) => { queries.push(sql); return prepare(sql); });
  return queries;
}

/** Counts D1 round trips, one for each batch and each statement run alone, and the most that were open at once. */
export function countTrips(t, DB) {
  const counts = { trips: 0, together: 0 };
  let inBatch = false, open = 0;
  const { prepare, batch } = DB;
  const enter = async (work) => {
    counts.trips++;
    counts.together = Math.max(counts.together, ++open);
    // A short wait stands in for the network, so statements issued together overlap.
    await new Promise((done) => setTimeout(done, 5));
    try { return await work(); } finally { open--; }
  };
  t.mock.method(DB, "batch", (statements) => enter(async () => {
    inBatch = true;
    try { return await batch(statements); } finally { inBatch = false; }
  }));
  t.mock.method(DB, "prepare", (sql) => {
    const statement = prepare(sql);
    for (const method of ["first", "all", "run"]) {
      const call = statement[method].bind(statement);
      statement[method] = () => inBatch ? call() : enter(call);
    }
    return statement;
  });
  return counts;
}

/** The query plan, one step per line. */
export function queryPlan(sqlite, sql) {
  return sqlite.prepare("EXPLAIN QUERY PLAN " + sql).all().map((step) => step.detail).join("\n");
}
