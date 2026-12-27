// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { en, oidcButtonLabel, signInError, t } from "./index.ts";

describe("messages", () => {
  it("formats placeholders", () => {
    expect(t("hello.title", { name: "Ada" })).toBe("Hello, Ada");
    expect(t("hello.staff", { count: 31 })).toBe("Ever Ops staff scopes: 31");
    expect(t("hello.title")).toBe("Hello, {name}");
  });

  it("maps API problem codes to sign-in errors", () => {
    expect(signInError("rate_limited")).toBe(en["signin.error.rate_limited"]);
    expect(signInError("whatever")).toBe(en["signin.error.unknown"]);
    expect(signInError(null)).toBeNull();
  });

  it("labels the OIDC buttons and maps their refusals", () => {
    expect(oidcButtonLabel("ever_id")).toBe("Sign in with Ever ID");
    expect(oidcButtonLabel("rauthy")).toBe("Sign in with Rauthy");
    expect(oidcButtonLabel("google")).toBeNull();
    for (const code of [
      "oidc_denied",
      "oidc_failed",
      "oidc_state_invalid",
      "oidc_rejected",
      "email_unverified",
      "identity_link_conflict",
      "not_staff",
      "upstream_unavailable",
    ])
      expect(signInError(code)).not.toBe(en["signin.error.unknown"]);
  });

  it("never names the product inside buyers' tools (T15)", () => {
    for (const value of Object.values(en)) expect(value).not.toMatch(/via Ever Ops\b|· Ever Ops\b/);
  });
});
