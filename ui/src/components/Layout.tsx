import type { ReactNode } from "react";
import { useAuth } from "../lib/auth";
import { Link, type Route } from "../lib/router";
import { useTheme } from "../lib/theme";
import { Ember } from "./Ember";
import { Wordmark } from "./Wordmark";

const NAV: { to: string; label: string; match: Route["name"][]; admin?: boolean }[] = [
  { to: "/", label: "Sessions", match: ["sessions", "session"] },
  { to: "/pools", label: "Pools", match: ["pools"] },
  { to: "/apps", label: "Apps", match: ["apps"] },
  { to: "/connect", label: "Connect", match: ["connect"] },
  { to: "/hosts", label: "Hosts", match: ["hosts", "host"], admin: true },
];

export function ThemeToggle() {
  const { dark, toggle } = useTheme();
  return (
    <button
      type="button"
      className="icon-button"
      onClick={toggle}
      aria-label={dark ? "Switch to light theme" : "Switch to dark theme"}
      title={dark ? "Light theme" : "Dark theme"}
    >
      {dark ? (
        <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="4.5" fill="currentColor" />
          <g stroke="currentColor" strokeWidth="2" strokeLinecap="round">
            <path d="M12 2v2.5M12 19.5V22M2 12h2.5M19.5 12H22M4.9 4.9l1.8 1.8M17.3 17.3l1.8 1.8M4.9 19.1l1.8-1.8M17.3 6.7l1.8-1.8" />
          </g>
        </svg>
      ) : (
        <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z" fill="currentColor" />
        </svg>
      )}
    </button>
  );
}

export function Layout({ route, children }: { route: Route; children: ReactNode }) {
  const { auth, logout } = useAuth();
  const team = auth.status === "signedIn" ? auth.team : "";
  const admin = auth.status === "signedIn" && auth.admin;
  return (
    <>
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <header className="topbar">
        <div className="topbar__inner">
          <Link to="/" className="brand" aria-label="Hearth by TestZeus, home">
            <Ember size={34} alive />
            <span className="brand__lockup" aria-hidden="true">
              <span className="brand__name">Hearth</span>
              <span className="brand__maker">
                by <Wordmark className="brand__wordmark" aria-hidden="true" />
              </span>
            </span>
          </Link>
          <nav className="nav" aria-label="Main">
            {NAV.filter((n) => !n.admin || admin).map((n) => {
              const current = n.match.includes(route.name);
              return (
                <Link key={n.to} to={n.to} className="nav__link" aria-current={current ? "page" : undefined}>
                  {n.label}
                </Link>
              );
            })}
          </nav>
          <div className="topbar__tools">
            <span className="team-chip" title="Signed in team">
              <span className="visually-hidden">Team </span>
              {team}
            </span>
            <ThemeToggle />
            <button type="button" className="button button--quiet" onClick={() => void logout()}>
              Sign out
            </button>
          </div>
        </div>
      </header>
      <main id="main" className="page" tabIndex={-1}>
        {children}
      </main>
    </>
  );
}
