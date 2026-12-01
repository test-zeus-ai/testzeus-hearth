import { useEffect } from "react";
import { Ember } from "./components/Ember";
import { Layout } from "./components/Layout";
import { EmptyState } from "./components/bits";
import { AuthProvider, useAuth } from "./lib/auth";
import { Link, matchRoute, useLocation, type Route } from "./lib/router";
import { AppsPage } from "./pages/AppsPage";
import { ConnectPage } from "./pages/ConnectPage";
import { HostDetailPage } from "./pages/hosts/HostDetailPage";
import { HostsPage } from "./pages/hosts/HostsPage";
import { PoolsPage } from "./pages/PoolsPage";
import { SignIn } from "./pages/SignIn";
import { SessionDetailPage } from "./pages/detail/SessionDetailPage";
import { SessionsPage } from "./pages/sessions/SessionsPage";

const TITLES: Record<Route["name"], string> = {
  sessions: "Sessions",
  session: "Session",
  pools: "Pools",
  apps: "Apps",
  connect: "Connect",
  hosts: "Hosts",
  host: "Host",
  notFound: "Not found",
};

function AdminOnly() {
  return (
    <EmptyState title="Hosts are for admins">
      <p>
        Adding and managing Macs needs an admin team&apos;s key. <Link to="/pools">See pools</Link>
      </p>
    </EmptyState>
  );
}

function Page({ route, admin }: { route: Route; admin: boolean }) {
  switch (route.name) {
    case "sessions":
      return <SessionsPage />;
    case "session":
      return <SessionDetailPage key={route.id} id={route.id} />;
    case "pools":
      return <PoolsPage />;
    case "apps":
      return <AppsPage />;
    case "connect":
      return <ConnectPage />;
    case "hosts":
      return admin ? <HostsPage /> : <AdminOnly />;
    case "host":
      return admin ? <HostDetailPage key={route.host} name={route.host} /> : <AdminOnly />;
    case "notFound":
      return (
        <EmptyState title="This log is not on the pile">
          <p>
            Nothing lives at this address. <Link to="/">Go to sessions</Link>
          </p>
        </EmptyState>
      );
  }
}

function Shell() {
  const { auth } = useAuth();
  const loc = useLocation();
  const route = matchRoute(loc.path);

  useEffect(() => {
    document.title = auth.status === "signedIn" ? `${TITLES[route.name]} · Hearth` : "Hearth";
  }, [auth.status, route.name]);

  if (auth.status === "checking") {
    return (
      <div className="boot" role="status">
        <Ember size={64} alive />
        <span className="visually-hidden">Loading Hearth</span>
      </div>
    );
  }
  if (auth.status === "signedOut") return <SignIn reason={auth.reason} />;
  return (
    <Layout route={route}>
      <Page route={route} admin={auth.admin} />
    </Layout>
  );
}

export function App() {
  return (
    <AuthProvider>
      <Shell />
    </AuthProvider>
  );
}
