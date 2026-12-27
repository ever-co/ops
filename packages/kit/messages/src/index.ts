// SPDX-License-Identifier: Apache-2.0
/**
 * @ever-ops/messages — every user-facing string goes through this catalogue (architecture §12 P4). English
 * only; logical CSS properties keep right-to-left scripts possible. Strings shown inside a buyer's
 * tools name the platform "via Ever" only — this catalogue holds Ever Ops's own surfaces.
 */
import { client } from "./client.ts";
import { portal } from "./portal.ts";

export const en = {
  "brand.name": "Ever Ops",
  "brand.tagline": "Mission control for operated AI agents, teams and humans",
  "landing.lead":
    "Agencies run their human-operated agents, automated agents and teams here: provisioning, connections, approvals, work diaries and hours. Buying happens on Ever Now.",
  "signin.title": "Sign in",
  "signin.email": "Work e-mail",
  "signin.submit": "Send me a sign-in link",
  "signin.sent":
    "Check your inbox: we sent a sign-in link to that address. It works once and expires in 15 minutes.",
  "signin.error.invalid_email": "That e-mail address does not look right.",
  "signin.error.rate_limited": "Too many sign-in links were requested. Try again in a few minutes.",
  "signin.error.invalid_link": "That sign-in link is invalid or has expired. Request a new one.",
  "signin.error.mail_unavailable": "The sign-in e-mail could not be sent. Try again shortly.",
  "signin.error.unknown": "Something went wrong. Try again.",
  "signin.error.oidc_denied": "Sign-in was cancelled at the identity provider.",
  "signin.error.oidc_failed": "The identity provider could not sign you in. Try again.",
  "signin.error.oidc_state_invalid": "This sign-in attempt has expired. Start again.",
  "signin.error.oidc_rejected": "The identity provider's answer could not be verified. Try again.",
  "signin.error.email_unverified":
    "Your identity provider has not verified your e-mail address. Verify it there, then try again.",
  "signin.error.identity_link_conflict":
    "This e-mail address belongs to an account this sign-in method cannot open. Get a sign-in link by e-mail instead.",
  "signin.error.not_staff": "This account has no staff access.",
  "signin.error.upstream_unavailable":
    "The identity provider is unavailable. Try again shortly, or get a sign-in link by e-mail.",
  "signin.oidc.ever_id": "Sign in with Ever ID",
  "signin.oidc.rauthy": "Sign in with Rauthy",
  "signin.or": "or",
  "hello.title": "Hello, {name}",
  "hello.signedInAs": "Signed in as {email}",
  "hello.providers": "Providers you belong to",
  "hello.orgs": "Organizations you belong to",
  "hello.none": "None yet",
  "hello.staff": "Ever Ops staff scopes: {count}",
  "hello.signOut": "Sign out",
  "theme.toLight": "Light theme",
  "theme.toDark": "Dark theme",
  "admin.title": "Ever Ops staff",
  "admin.lead": "Staff sign-in for platform operations. Provider portals live on the customer app.",
  "notFound.title": "Not found",
  "hello.portal": "Open the provider portal",
  ...portal,
  ...client,
} as const;

export type MessageKey = keyof typeof en;

/** Formats a message, replacing `{name}` placeholders. Unknown placeholders stay visible. */
export function t(key: MessageKey, vars: Record<string, string | number> = {}): string {
  return en[key].replace(/\{(\w+)\}/g, (whole, name: string) => (name in vars ? String(vars[name]) : whole));
}

/** The button label of an OIDC issuer id (`ever_id`, `rauthy`); null for an id this catalogue does not know. */
export function oidcButtonLabel(id: string): string | null {
  const key = `signin.oidc.${id}`;
  return key in en ? en[key as MessageKey] : null;
}

/** The sign-in error message for an API problem code. */
export function signInError(code: string | null | undefined): string | null {
  if (!code) return null;
  const key = `signin.error.${code}`;
  return key in en ? en[key as MessageKey] : en["signin.error.unknown"];
}
