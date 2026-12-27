// SPDX-License-Identifier: Apache-2.0
import { createClient, type Me } from "@ever-ops/api-client";
import { query, redirect } from "@solidjs/router";
import { getRequestEvent } from "solid-js/web";
import { apiBase, sessionFromCookie } from "./session";

/** The signed-in person, read through the API (RLS-scoped); signed-out visitors go to `/`. */
export const getMe = query(async (): Promise<Me> => {
  "use server";
  const request = getRequestEvent()?.request;
  const session = sessionFromCookie(request?.headers.get("cookie"));
  if (!session) throw redirect("/");
  const client = createClient({
    baseUrl: apiBase(),
    session,
    forwardedFor: request?.headers.get("x-forwarded-for") ?? undefined,
  });
  try {
    return await client.me();
  } catch {
    throw redirect("/");
  }
}, "me");
