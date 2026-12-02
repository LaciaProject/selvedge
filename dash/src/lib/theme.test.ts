import { describe, expect, it } from "vitest";

import { resolveTheme } from "./theme";

describe("theme helpers", () => {
  it("resolves explicit light and dark modes", () => {
    expect(resolveTheme("light")).toBe("light");
    expect(resolveTheme("dark")).toBe("dark");
    expect(["light", "dark"]).toContain(resolveTheme("system"));
  });
});
