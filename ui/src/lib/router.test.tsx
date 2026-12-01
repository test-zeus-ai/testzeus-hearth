import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { href, Link, matchRoute, useLocation } from "./router";

describe("matchRoute", () => {
  it.each([
    ["/", { name: "sessions" }],
    ["/sessions/", { name: "sessions" }],
    ["/sessions/s_1%2F2", { name: "session", id: "s_1/2" }],
    ["/pools", { name: "pools" }],
    ["/apps/", { name: "apps" }],
    ["/connect", { name: "connect" }],
    ["/hosts", { name: "hosts" }],
    ["/hosts/mac-mini-3/", { name: "host", host: "mac-mini-3" }],
    ["/nope", { name: "notFound" }],
  ])("%s", (path, want) => expect(matchRoute(path)).toEqual(want));
});

function Where() {
  const loc = useLocation();
  return <p data-testid="where">{loc.path + loc.search}</p>;
}

describe("Link", () => {
  it("navigates without a reload", async () => {
    render(
      <>
        <Link to="/pools?x=1">Pools</Link>
        <Where />
      </>,
    );
    await userEvent.click(screen.getByRole("link", { name: "Pools" }));
    expect(screen.getByTestId("where")).toHaveTextContent("/pools?x=1");
  });
});

describe("mounted under a prefix", () => {
  afterEach(() => document.querySelector("base")?.remove());

  it("routes relative to <base href>", async () => {
    const base = document.createElement("base");
    base.setAttribute("href", "/hearth/");
    document.head.append(base);
    expect(href("/apps")).toBe("/hearth/apps");
    render(
      <>
        <Link to="/apps">Apps</Link>
        <Where />
      </>,
    );
    await userEvent.click(screen.getByRole("link", { name: "Apps" }));
    expect(location.pathname).toBe("/hearth/apps");
    expect(screen.getByTestId("where")).toHaveTextContent("/apps");
  });
});
