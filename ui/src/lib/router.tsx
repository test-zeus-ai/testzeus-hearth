import { useSyncExternalStore, type AnchorHTMLAttributes, type MouseEvent } from "react";

// A tiny history router. The app may be mounted under a prefix: index.html carries
// <base href="/">, which the server can rewrite, and every route is relative to it.

const NAV_EVENT = "hearth:navigate";

function basePath(): string {
  const base = document.querySelector("base[href]");
  if (!base) return "";
  try {
    const p = new URL(base.getAttribute("href") ?? "/", location.origin).pathname;
    return p.endsWith("/") ? p.slice(0, -1) : p;
  } catch {
    return "";
  }
}

export interface Loc {
  /** Route path inside the app, always starting with "/". */
  path: string;
  search: string;
}

let cached: Loc = { path: "/", search: "" };

function read(): Loc {
  const base = basePath();
  const raw = location.pathname.startsWith(base) ? location.pathname.slice(base.length) : location.pathname;
  const path = raw.startsWith("/") ? raw : `/${raw}`;
  if (path !== cached.path || location.search !== cached.search) {
    cached = { path, search: location.search };
  }
  return cached;
}

function subscribe(cb: () => void): () => void {
  window.addEventListener("popstate", cb);
  window.addEventListener(NAV_EVENT, cb);
  return () => {
    window.removeEventListener("popstate", cb);
    window.removeEventListener(NAV_EVENT, cb);
  };
}

export function useLocation(): Loc {
  return useSyncExternalStore(subscribe, read, read);
}

export function href(to: string): string {
  return `${basePath()}${to}`;
}

export function navigate(to: string, opts: { replace?: boolean } = {}): void {
  const url = href(to);
  if (opts.replace) history.replaceState(null, "", url);
  else history.pushState(null, "", url);
  window.dispatchEvent(new Event(NAV_EVENT));
}

export type Route =
  | { name: "sessions" }
  | { name: "session"; id: string }
  | { name: "pools" }
  | { name: "apps" }
  | { name: "connect" }
  | { name: "hosts" }
  | { name: "host"; host: string }
  | { name: "notFound" };

export function matchRoute(path: string): Route {
  const clean = path.replace(/\/+$/, "") || "/";
  if (clean === "/" || clean === "/sessions") return { name: "sessions" };
  const m = /^\/sessions\/([^/]+)$/.exec(clean);
  if (m?.[1]) return { name: "session", id: decodeURIComponent(m[1]) };
  if (clean === "/pools") return { name: "pools" };
  if (clean === "/apps") return { name: "apps" };
  if (clean === "/connect") return { name: "connect" };
  if (clean === "/hosts") return { name: "hosts" };
  const h = /^\/hosts\/([^/]+)$/.exec(clean);
  if (h?.[1]) return { name: "host", host: decodeURIComponent(h[1]) };
  return { name: "notFound" };
}

type LinkProps = Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href"> & { to: string };

export function Link({ to, onClick, ...rest }: LinkProps) {
  const handle = (e: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(e);
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigate(to);
  };
  return <a href={href(to)} onClick={handle} {...rest} />;
}
