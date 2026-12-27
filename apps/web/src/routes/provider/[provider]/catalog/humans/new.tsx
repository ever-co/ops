// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/humans/new` — a new person of the provider (a draft until published). The
// Ever Now human profile link is optional; no rate exists here.
import { t } from "@ever-ops/messages";
import { Button, PageHeader, Select, TextField } from "@ever-ops/ui";
import { type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { FormResult, Panel, PortalShell } from "~/components/portal";
import { createHuman, getPortal } from "~/server/portal";

export const route = { preload: ({ params }) => getPortal(params.provider) } satisfies RouteDefinition;

const KINDS = ["employee", "contractor", "alumni"].map((k) => ({ value: k, label: k }));

export default function NewHuman() {
  const params = useParams();
  const sub = useSubmission(createHuman);
  return (
    <PortalShell provider={params.provider} title={t("portal.humans.new")}>
      <PageHeader title={t("portal.humans.new")} />
      <Panel title={t("portal.section.profile")}>
        <form action={createHuman} method="post" class="flex flex-col gap-4" data-testid="new-human-form">
          <input type="hidden" name="provider" value={params.provider ?? ""} />
          <div class="grid gap-4 sm:grid-cols-2">
            <TextField label={t("portal.field.slug")} name="slug" required />
            <Select
              disallowEmpty
              label={t("portal.field.kind")}
              name="kind"
              options={KINDS}
              defaultValue="employee"
            />
            <TextField label={t("portal.field.firstName")} name="first_name" required />
            <TextField label={t("portal.field.lastName")} name="last_name" required />
            <TextField label={t("portal.field.displayName")} name="display_name" required />
            <TextField label={t("portal.field.title")} name="title" required />
          </div>
          <TextField label={t("portal.field.everNowUrl")} name="ever_now_url" type="url" />
          <Button type="submit" class="self-start" disabled={sub.pending}>
            {t("portal.humans.new")}
          </Button>
          <FormResult result={sub.result} pending={sub.pending} />
        </form>
      </Panel>
    </PortalShell>
  );
}
