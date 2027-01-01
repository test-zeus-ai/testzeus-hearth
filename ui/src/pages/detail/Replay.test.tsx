import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import type { Session } from "../../lib/types";
import { Artifacts, Replay } from "./Replay";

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

const lost = "The recording was lost; the session itself is not affected.";

it.each<[string, Partial<Session>, string]>([
  ["a finished session without one", {}, "No recording was kept for this session."],
  ["a session that is uploading", { state: "finishing" }, "The recording is being uploaded. It will appear here in a moment."],
  ["a running session that wants none", { video: "off", state: "running" }, off],
  ["a finishing session that wants none", { video: "off", state: "finishing" }, off],
  ["a finished session that wanted none", { video: "off" }, off],
  ["a session that lost only its log", { artifactError: "device.log was not saved: no video" }, "No recording was kept for this session."],
  ["a failed session that lost it", { state: "failed", artifactError: "video.mp4 was not saved: x" }, "The recording was lost."],
  ["a session that lost its log and video", { artifactError: "a.log was not saved: x; video.mp4 was not saved: x" }, lost],
  ["a phone session whose recording failed", { artifactError: "the video was not saved: the recording failed" }, lost],
  ["a session whose files could not be read", { artifactError: "the session's files could not be read" }, lost],
])("says why there is no recording: %s", (_, more, text) => {
  render(<Replay session={session(more)} />);
  expect(screen.getByText(text)).toBeInTheDocument();
});

it("plays a recording that was kept", () => {
  const { container } = render(<Replay session={session({ artifacts: ["video.mp4"] })} />);
  expect(container.querySelector("video")).toHaveAttribute("src", expect.stringContaining("video.mp4"));
});

it("says which files were lost, next to those that were kept", () => {
  const artifactError = "video.mp4 was not saved: the farm answered 500";
  const shown = session({ artifactError, artifacts: ["device.log"] });
  render(
    <>
      <Replay session={shown} />
      <Artifacts session={shown} />
    </>,
  );
  expect(screen.getByText(lost)).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent(artifactError);
  expect(screen.getByText("device.log")).toBeInTheDocument();
});

it("says nothing about lost files when there are none", () => {
  render(<Artifacts session={session({ artifactError: null })} />);
  expect(screen.getByText("Nothing stored yet.")).toBeInTheDocument();
  expect(screen.queryByRole("status")).toBeNull();
});
