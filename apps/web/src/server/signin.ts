// SPDX-License-Identifier: Apache-2.0
import { createClient } from "@ever-ops/api-client";
import { query } from "@solidjs/router";
import { apiBase } from "./session";

/** How long the issuer list is reused, so the public page does not ask the API on every visit. */
const CACHE_MS = 60_000;
let cached: { at: number; ids: string[] } | null = null;

/**
 * The OIDC issuers this origin offers as sign-in buttons, in order (`EVER_OPS_OIDC_ISSUERS`, read from
 * `/v1/meta`). None when the API cannot say within two seconds: the page then shows the magic-link form only.
 */
export const getOidcIssuers = query(async (): Promise<string[]> => {
  "use server";
  if (cached && Date.now() - cached.at < CACHE_MS) return cached.ids;
  try {
    const client = createClient({
      baseUrl: apiBase(),
      fetch: (input: RequestInfo | URL, init?: RequestInit) =>
        fetch(input, { ...init, signal: AbortSignal.timeout(2_000) }),
    });
    const ids = (await client.meta()).auth.oidc ?? [];
    cached = { at: Date.now(), ids };
    return ids;
  } catch {
    return [];
  }
}, "oidc-issuers");
