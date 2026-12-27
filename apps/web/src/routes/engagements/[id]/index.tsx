// SPDX-License-Identifier: Apache-2.0
// `/engagements/:id` answers `303` to the overview (provider-front-handoff contract: one link shape for
// every front and every kind of engagement).
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { toOverview } from "~/server/client";

export const route = { preload: ({ params }) => toOverview(params.id ?? "") } satisfies RouteDefinition;

export default function EngagementRoot() {
  const params = useParams();
  createAsync(() => toOverview(params.id ?? ""), { deferStream: true });
  return null;
}
