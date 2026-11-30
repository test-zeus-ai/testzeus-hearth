import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { SessionFilters } from "./SessionFilters";

const counts = { queued: 1, running: 2, finishing: 0, done: 3, failed: 1 };

describe("SessionFilters", () => {
  it("shows counts and reports a state change", async () => {
    const onChange = vi.fn();
    render(<SessionFilters filter={{ state: "all", engine: "all" }} counts={counts} total={7} engines={["chromium", "ios"]} onChange={onChange} />);
    expect(screen.getByRole("radio", { name: /All 7/ })).toBeChecked();
    await userEvent.click(screen.getByRole("radio", { name: /Live 2/ }));
    expect(onChange).toHaveBeenCalledWith({ state: "running", engine: "all" });
  });

  it("reports an engine change and keeps an engine from the URL selectable", async () => {
    const onChange = vi.fn();
    render(<SessionFilters filter={{ state: "done", engine: "webkit" }} counts={counts} total={7} engines={["chromium"]} onChange={onChange} />);
    const select = screen.getByLabelText("Engine / platform");
    expect(select).toHaveValue("webkit");
    await userEvent.selectOptions(select, "chromium");
    expect(onChange).toHaveBeenCalledWith({ state: "done", engine: "chromium" });
  });
});
