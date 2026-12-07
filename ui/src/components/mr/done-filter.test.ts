import { describe, expect, it } from "vitest";

import { doneSince, passesDone } from "./done-filter";

const now = new Date(2026, 11, 7, 15, 0, 0).getTime(); // 7 Dec, 15:00 local
const at = (d: number, h = 12) => new Date(2026, 11, d, h, 0, 0).toISOString();

describe("passesDone", () => {
  const open = { state: "opened", merged_at: null, closed_at: null };
  const mergedToday = { state: "merged", merged_at: at(7, 9), closed_at: null };
  const mergedYesterday = { state: "merged", merged_at: at(6, 1), closed_at: null };
  const closedThreeDaysAgo = { state: "closed", merged_at: null, closed_at: at(4) };
  const mergedLastMonth = { state: "merged", merged_at: new Date(2026, 10, 1, 12).toISOString(), closed_at: null };

  it("shows only open MRs by default", () => {
    expect(passesDone(open, "open", now)).toBe(true);
    expect(passesDone(mergedToday, "open", now)).toBe(false);
  });

  it("since yesterday covers today and all of yesterday, nothing older", () => {
    expect(passesDone(mergedToday, "1", now)).toBe(true);
    expect(passesDone(mergedYesterday, "1", now)).toBe(true);
    expect(passesDone(closedThreeDaysAgo, "1", now)).toBe(false);
  });

  it("day windows count back from now", () => {
    expect(passesDone(closedThreeDaysAgo, "7", now)).toBe(true);
    expect(passesDone(mergedLastMonth, "7", now)).toBe(false);
  });

  it("reads timeline rows by ended_at", () => {
    expect(passesDone({ state: "merged", ended_at: at(7, 10) }, "1", now)).toBe(true);
    expect(passesDone({ state: "merged", ended_at: at(7, 10) }, "open", now)).toBe(false);
    expect(passesDone({ state: "opened", ended_at: null }, "open", now)).toBe(true);
  });

  it("yesterday starts at local midnight", () => {
    expect(doneSince("1", now)).toBe(new Date(2026, 11, 6, 0, 0, 0).getTime());
    expect(doneSince("open", now)).toBeNull();
  });
});
