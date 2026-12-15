import { describe, expect, it } from "vitest";
import { addDays, isDay, utcDay } from "../src/days";

describe("days", () => {
  it("accepts only real calendar dates", () => {
    expect(isDay("2026-12-14")).toBe(true);
    expect(isDay("2028-02-29")).toBe(true);
    for (const bad of ["2026-02-30", "2027-02-29", "2026-13-01", "2026-1-1", "26-12-14", "2026-12-14T00:00:00Z", " 2026-12-14", "", "SET_START_DAY"]) {
      expect(isDay(bad)).toBe(false);
    }
    expect(isDay(20261214)).toBe(false);
    expect(isDay(undefined)).toBe(false);
  });

  it("formats and shifts UTC days across month and year ends", () => {
    expect(utcDay(new Date("2026-12-14T23:59:59Z"))).toBe("2026-12-14");
    expect(utcDay(new Date("2026-12-15T00:00:00Z"))).toBe("2026-12-15");
    expect(addDays("2026-12-14", 1)).toBe("2026-12-15");
    expect(addDays("2026-12-31", 1)).toBe("2027-01-01");
    expect(addDays("2026-03-01", -1)).toBe("2026-02-28");
    expect(addDays("2026-12-14", -30)).toBe("2026-11-14");
    expect(addDays("2026-12-14", 0)).toBe("2026-12-14");
  });
});
