import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import type { Session } from "../../lib/types";
import { Replay } from "./Replay";

const session = (more: Partial<Session>): Session => ({
  id: "s1",
  team: "t",
  pool: "chromium",
  engine: "chromium",
  protocol: "playwright",
  state: "done",
  createdMs: 1,
  artifacts: [],
  ...more,
});

it.each([
  [{}, "No recording was kept for this session."],
  [{ video: "off" as const }, "The client turned the recording of this session off."],
  [{ video: "off" as const, state: "finishing" as const }, "The client turned the recording of this session off."],
])("says why there is no recording: %o", (more, text) => {
  render(<Replay session={session(more)} />);
  expect(screen.getByText(text)).toBeInTheDocument();
});
