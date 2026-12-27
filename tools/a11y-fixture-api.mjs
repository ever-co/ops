// SPDX-License-Identifier: Apache-2.0
// A stand-in for the Ever Ops API, for the a11y gate only (tools/check-a11y.mjs): it answers the reads of the
// customer area and the operator console with fixed data in the API's shapes, so axe sees those screens with
// content — a live engagement, an ended one with its offboarding record, a queue with every kind of row, an
// activation link. It accepts any bearer token, writes nothing and knows no other route (404, a problem body).
// Hours only: like the API, no answer here carries a price.
import { createServer } from "node:http";

/** The session the gate plants as the `ops_web` cookie. */
export const FIXTURE_SESSION = "a11y-fixture-session";
/** An activation link the stand-in knows (the shape the API mints: `ops_act_` + base64url). */
export const FIXTURE_ACTIVATION = "ops_act_a11yFixtureLinkNotARealOne00";
export const LIVE_ENGAGEMENT = "11111111-1111-4111-8111-111111111111";
export const ENDED_ENGAGEMENT = "22222222-2222-4222-8222-222222222222";

const ORG = "33333333-3333-4333-8333-333333333333";
const provider = { slug: "sample-agency", name: "Sample Agency" };
const customer = { slug: "globex-demo", name: "Globex (demo)" };
const team = {
  slug: "jigsaw-squad",
  name: "Jigsaw Squad",
  billing_mode: "team_rate",
  billing_mode_label: "Billed as a team",
};

const instance = (n, state, name) => ({
  id: `44444444-4444-4444-8444-44444444444${n}`,
  engagement_id: LIVE_ENGAGEMENT,
  agent: { slug: "code-reviewer", name: "Code Reviewer", version: "1.4.0" },
  ordinal: n,
  display_name: name,
  state,
  managed: true,
  is_trial: false,
  state_changed_at: "2026-12-07T09:30:00Z",
  created_at: "2026-12-07T09:00:00Z",
});

const engagement = (id, state, extra) => ({
  id,
  code: id === LIVE_ENGAGEMENT ? "ENG-1042" : "ENG-0977",
  kind: "team",
  state,
  channel: "ever_now",
  customer,
  provider,
  team,
  starts_at: "2026-12-07T09:00:00Z",
  started_at: "2026-12-07T09:05:00Z",
  ever_now: {
    handle: "jigsaw-squad",
    profile_url: "https://now.ever.co/@jigsaw-squad",
    kind: "team",
    badges: [],
    sync_state: "listed",
  },
  created_at: "2026-12-06T18:00:00Z",
  rev: "1",
  ...extra,
});

const live = engagement(LIVE_ENGAGEMENT, "active", {
  instances: [instance(1, "working", "Reviewer one"), instance(2, "paused", "Reviewer two")],
});
const ended = engagement(ENDED_ENGAGEMENT, "ended", {
  starts_at: "2026-11-02T09:00:00Z",
  started_at: "2026-11-02T09:05:00Z",
  ended_at: "2026-12-01T17:00:00Z",
  instances: [],
});

const balance = (id) => ({
  engagement_id: id,
  channel: "ever_now",
  purchased_min: 300,
  used_min: 120,
  refunded_min: 0,
  expired_min: 0,
  remaining_min: 180,
  pools: [{ id: "55555555-5555-4555-8555-555555555555", kind: "ever_now_slot", status: "active" }],
  buy_more_url: "https://now.ever.co/@jigsaw-squad",
});

const step = (name, by, state, detail, at) => ({
  step: name,
  state,
  marked_by: by,
  ...(detail ? { detail } : {}),
  ...(at ? { done_at: at } : {}),
});
const offboarding = {
  engagement_id: ENDED_ENGAGEMENT,
  state: "in_progress",
  retention_until: "2026-12-31T17:00:00Z",
  steps: [
    step("notice", "operator", "done", "stop date confirmed by e-mail", "2026-12-01T17:20:00Z"),
    step("handover", "operator", "pending"),
    step(
      "final_hours",
      "system",
      "done",
      "2 h 00 min used of 5 h 00 min bought on Ever Now",
      "2026-12-01T17:01:00Z",
    ),
    step("export", "operator", "skipped", "no export was asked for", "2026-12-01T17:25:00Z"),
    step(
      "access_revoked",
      "system",
      "done",
      "2 route(s) into your tools switched off",
      "2026-12-01T17:01:00Z",
    ),
    step("machine_archived", "system", "pending"),
    step("retention_wipe", "staff", "pending"),
    step("closed", "system", "pending"),
  ],
};

const publicTeam = {
  slug: "jigsaw-squad",
  name: "Jigsaw Squad",
  tagline: "TypeScript products, shipped weekly",
  lead: { slug: "keel-vireo", display: "Keel V." },
  members: [
    { id: "m1", kind: "human", slug: "keel-vireo", name: "Keel V.", role: "lead" },
    { id: "m2", kind: "human", slug: "rhea-s", name: "Rhea S.", role: "engineer" },
    {
      id: "m3",
      kind: "agent",
      slug: "code-reviewer",
      name: "Code Reviewer",
      role: "specialist",
      managed: true,
      operator: { slug: "rhea-s", display: "Rhea S." },
    },
    { id: "m4", kind: "agent", slug: "test-writer", name: "Test Writer", role: "qa", managed: false },
  ],
};

const queueItem = (n, kind, priority, severity, title, extra) => ({
  id: `66666666-6666-4666-8666-66666666666${n}`,
  kind,
  priority,
  severity,
  title,
  state: "open",
  claimed_by_me: false,
  claimed: false,
  raised_at: `2026-12-08T0${n}:15:00Z`,
  ...extra,
});
const queue = [
  queueItem(1, "approval", "P1", "warn", "ENG-1042: deploy to production waits for an operator", {
    detail: "Code Reviewer asks to merge release 4.2 and deploy it.",
    engagement: { id: LIVE_ENGAGEMENT, code: "ENG-1042" },
    approval_id: "77777777-7777-4777-8777-777777777777",
    sla_due_at: "2026-12-08T03:15:00Z",
  }),
  queueItem(2, "ever-now-not-activated", "P2", "info", "ENG-1042: the buyer has not activated yet", {
    detail: "Bought on Ever Now on 2026-12-06 18:00 UTC. The activation link is valid for 14 days.",
    engagement: { id: LIVE_ENGAGEMENT, code: "ENG-1042" },
    claimed: true,
    claimed_by_me: true,
  }),
  queueItem(3, "engagement-offboarding", "P2", "info", "ENG-0977: offboarding waits for you", {
    detail:
      "Steps to mark: handover. Notice = the stop date confirmed in writing; handover = open work finished or handed over; export = the client's export delivered, or skipped when none was asked.",
    engagement: { id: ENDED_ENGAGEMENT, code: "ENG-0977" },
    claimed: true,
  }),
  queueItem(4, "ever-now-sale-unmatched", "P3", "info", "A sale on Ever Now matches no profile here", {
    detail: "Handle mystery-team. Link the profile or tell the buyer who delivers.",
  }),
];

const activation = {
  state: "ready",
  provider,
  kind: "team",
  profile: "Jigsaw Squad",
  starts_at: "2026-12-09T09:00:00Z",
  minutes: 300,
  email_hint: "b***@globex.example",
  expires_at: "2026-12-20T18:00:00Z",
};

const me = {
  user: {
    id: "88888888-8888-4888-8888-888888888888",
    email: "buyer@globex.example",
    display_name: "Bea Buyer",
  },
  orgs: [{ id: ORG, slug: customer.slug, name: customer.name }],
  providers: [
    {
      id: "99999999-9999-4999-8999-999999999999",
      slug: "sample-agency",
      display_name: "Sample Agency",
      status: "active",
    },
  ],
  staff_scopes: [],
};
const providerMe = {
  providers: [
    {
      slug: "sample-agency",
      name: "Sample Agency",
      status: "active",
      roles: ["operator"],
      scopes: ["provider.console.read", "provider.console.operate"],
    },
  ],
  factor: { enrolled: true, presented_at: "2026-12-08T04:00:00Z" },
};

/** The answer to one GET, or `null` for a route the stand-in does not know. */
function answer(path) {
  const byEngagement = { [LIVE_ENGAGEMENT]: live, [ENDED_ENGAGEMENT]: ended };
  if (path === "/v1/me") return me;
  if (path === "/v1/provider/me") return providerMe;
  if (path === "/v1/provider/sample-agency/console/queue") return { items: queue };
  if (path === `/v1/client/orgs/${ORG}/engagements`) return { items: [live, ended] };
  if (path === `/v1/client/orgs/${ORG}/approvals`) return { items: [{}] };
  if (path === "/v1/public/teams/jigsaw-squad") return publicTeam;
  if (path === `/v1/activate/${FIXTURE_ACTIVATION}`) return activation;
  const m = /^\/v1\/client\/engagements\/([0-9a-f-]{36})(\/balance|\/offboarding)?$/.exec(path);
  const found = m ? byEngagement[m[1]] : undefined;
  if (!m || !found) return null;
  if (m[2] === "/balance") return balance(found.id);
  if (m[2] === "/offboarding") {
    return found === ended ? offboarding : { engagement_id: found.id, state: "not_started", steps: [] };
  }
  return found;
}

/** Starts the stand-in on `127.0.0.1:<port>`; resolves with the server (close it when done). */
export function startFixtureApi(port) {
  const server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const open = url.pathname.startsWith("/v1/public/") || url.pathname.startsWith("/v1/activate/");
    const send = (status, body, type = "application/json") => {
      res.writeHead(status, { "content-type": type, "cache-control": "no-store" });
      res.end(JSON.stringify(body));
    };
    const problem = (status, code, title) =>
      send(status, { status, code, title }, "application/problem+json");
    if (req.method !== "GET") return problem(405, "method_not_allowed", "The a11y stand-in only reads");
    if (!open && !(req.headers.authorization ?? "").startsWith("Bearer ")) {
      return problem(401, "unauthenticated", "Sign in");
    }
    const body = answer(url.pathname);
    return body ? send(200, body) : problem(404, "not_found", "Not found");
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", () => resolve(server));
  });
}
