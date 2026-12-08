import { describe, expect, it } from "vitest";

import { toCsv } from "./download";

describe("download CSV serializer", () => {
  it("escapes quotes, commas, newlines, nulls, and JSON objects per RFC 4180", () => {
    const csv = toCsv(
      ["id", "title", "meta"],
      [
        [1, 'Hello, "world"', { ok: true }],
        [2, "line1\nline2", null],
      ],
    );
    expect(csv).toBe(
      'id,title,meta\r\n1,"Hello, ""world""","{""ok"":true}"\r\n2,"line1\nline2",',
    );
  });
});
