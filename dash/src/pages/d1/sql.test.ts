import { describe, expect, it } from "vitest";

import {
  buildAddColumnSql,
  buildCreateIndexSql,
  buildCreateTableSql,
  buildWhereClause,
  parseCellInput,
  quoteIdent,
} from "./sql";

describe("d1 sql helpers", () => {
  it("quotes SQLite identifiers with embedded double quotes", () => {
    expect(quoteIdent("users")).toBe('"users"');
    expect(quoteIdent('my"table')).toBe('"my""table"');
  });

  it("builds CREATE TABLE with single PK autoincrement and defaults", () => {
    const sql = buildCreateTableSql("notes", [
      { name: "id", type: "INTEGER", primaryKey: true, autoIncrement: true, notNull: true, unique: false, defaultValue: "" },
      { name: "title", type: "TEXT", primaryKey: false, autoIncrement: false, notNull: true, unique: true, defaultValue: "untitled" },
      { name: "created_at", type: "TEXT", primaryKey: false, autoIncrement: false, notNull: false, unique: false, defaultValue: "CURRENT_TIMESTAMP" },
    ]);
    expect(sql).toContain('CREATE TABLE "notes"');
    expect(sql).toContain('"id" INTEGER PRIMARY KEY AUTOINCREMENT');
    expect(sql).toContain(`"title" TEXT NOT NULL UNIQUE DEFAULT 'untitled'`);
    expect(sql).toContain('"created_at" TEXT DEFAULT CURRENT_TIMESTAMP');
  });

  it("builds composite PRIMARY KEY when multiple columns are marked PK", () => {
    const sql = buildCreateTableSql("memberships", [
      { name: "org_id", type: "TEXT", primaryKey: true, autoIncrement: false, notNull: true, unique: false, defaultValue: "" },
      { name: "user_id", type: "TEXT", primaryKey: true, autoIncrement: false, notNull: true, unique: false, defaultValue: "" },
    ]);
    expect(sql).toContain('PRIMARY KEY ("org_id", "user_id")');
  });

  it("builds ALTER TABLE ADD COLUMN and CREATE UNIQUE INDEX", () => {
    const addSql = buildAddColumnSql("notes", {
      name: "views",
      type: "INTEGER",
      primaryKey: false,
      autoIncrement: false,
      notNull: true,
      unique: false,
      defaultValue: "0",
    });
    expect(addSql).toBe('ALTER TABLE "notes" ADD COLUMN "views" INTEGER NOT NULL DEFAULT 0;');
    expect(buildCreateIndexSql("notes", "idx_notes_title", ["title", "created_at"], true)).toBe(
      'CREATE UNIQUE INDEX "idx_notes_title" ON "notes" ("title", "created_at");',
    );
  });

  it("coerces typed cell inputs and NULL values", () => {
    expect(parseCellInput("42", "INTEGER", false)).toBe(42);
    expect(parseCellInput("3.14", "REAL", false)).toBe(3.14);
    expect(parseCellInput("hello", "TEXT", false)).toBe("hello");
    expect(parseCellInput("42", "INTEGER", true)).toBeNull();
  });

  it("builds parameterized WHERE clauses safely", () => {
    expect(buildWhereClause("title", "like", "abc")).toEqual({
      clause: ' WHERE CAST("title" AS TEXT) LIKE ?',
      params: ["%abc%"],
    });
    expect(buildWhereClause("deleted_at", "is_null", "")).toEqual({
      clause: ' WHERE "deleted_at" IS NULL',
      params: [],
    });
    expect(buildWhereClause("score", "gt", "10")).toEqual({
      clause: ' WHERE "score" > ?',
      params: [10],
    });
  });
});
