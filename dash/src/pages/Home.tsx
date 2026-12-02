import { Navigate, useRouteContext } from "@tanstack/react-router";

import { Accounts } from "./Accounts";

/**
 * Single account: go straight to it (like Cloudflare for single-account users).
 * Multiple accounts: land on Account Home. Admin with none: go to Administration.
 */
export function Home() {
  const { me } = useRouteContext({ from: "/app" });
  if (me.accounts.length === 1) {
    return <Navigate to="/accounts/$account" params={{ account: me.accounts[0].id }} replace />;
  }
  if (me.accounts.length > 1) {
    return <Navigate to="/accounts" replace />;
  }
  if (me.admin) return <Navigate to="/admin" search={{ tab: undefined }} replace />;
  return <Accounts />;
}
