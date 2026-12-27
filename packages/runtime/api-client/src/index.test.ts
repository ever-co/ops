// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { ApiProblem, createClient } from "./index.ts";

function fakeFetch(status: number, body: unknown, seen: Request[]): typeof fetch {
  return async (input, init) => {
    seen.push(new Request(input as string, init));
    return new Response(body === undefined ? null : JSON.stringify(body), { status });
  };
}

describe("api client", () => {
  it("sends the bearer session, forwarded address and JSON body", async () => {
    const seen: Request[] = [];
    const client = createClient({
      baseUrl: "http://api:8080/",
      session: "ops_sess_x",
      forwardedFor: "203.0.113.7",
      fetch: fakeFetch(202, { status: "accepted" }, seen),
    });
    await client.requestMagicLink("a@example.test");
    const req = seen[0] as Request;
    expect(req.url).toBe("http://api:8080/v1/auth/magic-link");
    expect(req.method).toBe("POST");
    expect(req.headers.get("authorization")).toBe("Bearer ops_sess_x");
    expect(req.headers.get("x-forwarded-for")).toBe("203.0.113.7");
    expect(await req.json()).toEqual({ email: "a@example.test", origin: "web", website: "" });
  });

  it("turns problem+json into ApiProblem", async () => {
    const client = createClient({
      baseUrl: "http://api:8080",
      fetch: fakeFetch(429, { status: 429, code: "rate_limited", title: "Too many" }, []),
    });
    await expect(client.requestMagicLink("a@example.test")).rejects.toMatchObject({
      status: 429,
      code: "rate_limited",
    });
    await expect(client.me()).rejects.toBeInstanceOf(ApiProblem);
  });

  it("treats 204 as empty", async () => {
    const client = createClient({ baseUrl: "http://api:8080", fetch: fakeFetch(204, undefined, []) });
    await expect(client.signOut()).resolves.toBeUndefined();
  });
});
