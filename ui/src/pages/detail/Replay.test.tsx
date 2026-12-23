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

const off = "The client turned the recording of this session off.";

it.each<[string, Partial<Session>, string]>([
  ["a finished session without one", {}, "No recording was kept for this session."],
  ["a session that is uploading", { state: "finishing" }, "The recording is being uploaded. It will appear here in a moment."],
  ["a running session that wants none", { video: "off", state: "running" }, off],
  ["a finishing session that wants none", { video: "off", state: "finishing" }, off],
  ["a finished session that wanted none", { video: "off" }, off],
])("says why there is no recording: %s", (_, more, text) => {
  render(<Replay session={session(more)} />);
  expect(screen.getByText(text)).toBeInTheDocument();
});

it("plays a recording that was kept", () => {
  const { container } = render(<Replay session={session({ artifacts: ["video.mp4"] })} />);
  expect(container.querySelector("video")).toHaveAttribute("src", expect.stringContaining("video.mp4"));
});
