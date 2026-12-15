import { describe, expect, it } from "vitest";
import type { Figures } from "../src/figures";
import { escapeHtml, formatCount, renderBadge, renderJson, renderPage } from "../src/render";

const fresh = { startDay: "2026-12-14", githubAt: "2026-12-15T06:00:00.000Z", repoThroughDay: "2026-12-14" };
const figures: Figures = {
  last30: 1234,
  estimated: false,
  versions: [
    { version: "1.2.0", total: 40, last30: 30, lines: [
      { format: "deb", arch: "x86_64", total: 25, last30: 20 },
      { format: "rpm", arch: "aarch64", total: 15, last30: 10 },
    ] },
    { version: "1.1.0", total: 1000, last30: 4, lines: [{ format: "flatpak", arch: "x86_64", total: 1000, last30: 4 }] },
  ],
};

describe("formatCount", () => {
  it.each([[0, "0"], [7, "7"], [999, "999"], [1000, "1,000"], [1234, "1,234"], [1234567, "1,234,567"], [100000, "100,000"]])("%i -> %s", (n, text) => {
    expect(formatCount(n)).toBe(text);
  });
});

describe("renderBadge", () => {
  it("is the exact Shields endpoint JSON, in this key order", () => {
    expect(renderBadge(figures)).toBe('{"schemaVersion":1,"label":"/month","message":"1,234","style":"flat-square","labelColor":"282E37","color":"b4e1fd","logoSvg":"<svg xmlns=\\"http://www.w3.org/2000/svg\\" viewBox=\\"0 0 24 24\\" fill=\\"none\\" stroke=\\"#F0F9FF\\" stroke-width=\\"2\\" stroke-linecap=\\"round\\" stroke-linejoin=\\"round\\"><path d=\\"M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2\\"/><path d=\\"M7 11l5 5l5 -5\\"/><path d=\\"M12 4l0 12\\"/></svg>"}');
  });

  it("says 0 with no data", () => {
    expect(JSON.parse(renderBadge({ last30: 0, estimated: false, versions: [] })).message).toBe("0");
  });

  it("does not change when the counts are estimates", () => {
    expect(renderBadge({ ...figures, estimated: true })).toBe(renderBadge(figures));
  });
});

describe("renderPage", () => {
  const page = renderPage(figures, fresh);

  it("leads with the 30-day total, then versions newest first, then the footer", () => {
    expect(page.indexOf("1,234")).toBeLessThan(page.indexOf("<h2>1.2.0</h2>"));
    expect(page.indexOf("<h2>1.2.0</h2>")).toBeLessThan(page.indexOf("<h2>1.1.0</h2>"));
    expect(page.indexOf("<h2>1.1.0</h2>")).toBeLessThan(page.indexOf("<footer>"));
    expect(page).toContain("<td>deb</td><td>x86_64</td><td>25</td><td>20</td>");
    expect(page).toContain("<td>1,000</td>");
  });

  it("states the data freshness exactly", () => {
    expect(page).toContain("Repository counts since 2026-12-14. GitHub counts updated 2026-12-15T06:00:00.000Z; repository counts through 2026-12-14.");
    expect(page).not.toContain("estimates");
  });

  it("adds the sampling note only when counts are estimates", () => {
    expect(renderPage({ ...figures, estimated: true }, fresh)).toContain("Repository counts are estimates");
  });

  it("renders an empty database without breaking", () => {
    const empty = renderPage({ last30: 0, estimated: false, versions: [] }, { startDay: "2026-12-14", githubAt: null, repoThroughDay: null });
    expect(empty).toContain("<strong>0</strong>");
    expect(empty).toContain("GitHub counts updated never; repository counts through no day yet.");
  });

  it("loads nothing and runs nothing", () => {
    expect(page).not.toMatch(/<script|<link|<img|<iframe|src=|href=|@import|url\(/i);
  });

  it("escapes every interpolated string, hostile or not", () => {
    const hostile = `<script>alert("x")</script>'&`;
    const out = renderPage(
      { last30: 1, estimated: false, versions: [{ version: hostile, total: 1, last30: 1, lines: [{ format: hostile as never, arch: hostile as never, total: 1, last30: 1 }] }] },
      { startDay: hostile, githubAt: hostile, repoThroughDay: hostile },
    );
    expect(out).not.toContain("<script>");
    expect(out).not.toContain('"x"');
    expect(out).toContain("&#60;script&#62;alert(&#34;x&#34;)&#60;/script&#62;&#39;&#38;");
  });
});

describe("escapeHtml", () => {
  it("covers the five special characters and leaves the rest alone", () => {
    expect(escapeHtml(`<>&"'`)).toBe("&#60;&#62;&#38;&#34;&#39;");
    expect(escapeHtml("1.2.0 x86_64")).toBe("1.2.0 x86_64");
  });
});

describe("renderJson", () => {
  it("carries the same figures and freshness", () => {
    const parsed = JSON.parse(renderJson(figures, fresh));
    expect(parsed).toEqual({
      last30: 1234,
      estimated: false,
      repositoryCountsSince: "2026-12-14",
      githubUpdatedAt: "2026-12-15T06:00:00.000Z",
      repositoryCountsThrough: "2026-12-14",
      versions: figures.versions,
    });
  });
});
