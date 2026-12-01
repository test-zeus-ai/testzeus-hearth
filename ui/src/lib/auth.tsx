import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { api, ApiError } from "./api";

export type AuthState =
  | { status: "checking" }
  | { status: "signedOut"; reason?: string }
  | { status: "signedIn"; team: string; /** May manage hosts. */ admin: boolean };

interface AuthContextValue {
  auth: AuthState;
  /** The key typed at sign-in. Held in memory only: a reload forgets it. */
  key: string | null;
  login: (key: string) => Promise<void>;
  logout: () => Promise<void>;
  /** Call when the gateway answers 401: the cookie expired or was revoked. */
  expired: () => void;
}

const AuthContext = createContext<AuthContextValue | null>(null);

export function AuthProvider({ children }: { children: ReactNode }) {
  const [auth, setAuth] = useState<AuthState>({ status: "checking" });
  const [key, setKey] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    api
      .me()
      .then((me) => alive && setAuth({ status: "signedIn", team: me.team, admin: me.admin === true }))
      .catch(() => alive && setAuth({ status: "signedOut" }));
    return () => {
      alive = false;
    };
  }, []);

  const login = useCallback(async (k: string) => {
    const { team } = await api.login(k);
    // Whether the team may manage hosts; a failure here only hides the admin pages.
    const admin = await api
      .me()
      .then((me) => me.admin === true)
      .catch(() => false);
    setKey(k);
    setAuth({ status: "signedIn", team, admin });
  }, []);

  const logout = useCallback(async () => {
    try {
      await api.logout();
    } catch (e) {
      if (!(e instanceof ApiError)) throw e;
    }
    setKey(null);
    setAuth({ status: "signedOut" });
  }, []);

  const expired = useCallback(() => {
    setKey(null);
    setAuth({ status: "signedOut", reason: "Your sign-in expired. Paste your key again." });
  }, []);

  const value = useMemo(() => ({ auth, key, login, logout, expired }), [auth, key, login, logout, expired]);
  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth(): AuthContextValue {
  const v = useContext(AuthContext);
  if (!v) throw new Error("useAuth must be used inside <AuthProvider>");
  return v;
}
