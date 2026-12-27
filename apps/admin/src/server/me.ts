// SPDX-License-Identifier: Apache-2.0
import { createClient, type Me } from "@ever-ops/api-client";
import { query, redirect } from "@solidjs/router";
import { getRequestEvent } from "solid-js/web";

/** The session cookie of this origin (`__Host-ops_admin` on https, `ops_admin` on a plain-http self-host). */
function sessionFromCookie(header: string | null | undefined): string | null {
  const match = (header ?? "").match(/(?:^|;\s*)(?:__Host-)?ops_admin=([^;]+)/);
  return match?.[1] ? decodeURIComponent(match[1]) : null;
}

/** The signed-in person, read through the API (RLS-scoped); signed-out visitors go to `/`. */
export const getMe = query(async (): Promise<Me> => {
  "use server";
  const request = getRequestEvent()?.request;
  const session = sessionFromCookie(request?.headers.get("cookie"));
  if (!session) throw redirect("/");
  const client = createClient({
    baseUrl: process.env.EVER_OPS_API_URL ?? "http://127.0.0.1:8080",
    session,
    forwardedFor: request?.headers.get("x-forwarded-for") ?? undefined,
  });
  try {
    return await client.me();
  } catch {
    throw redirect("/");
  }
}, "me");
