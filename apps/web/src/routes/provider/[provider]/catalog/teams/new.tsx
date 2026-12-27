// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/teams/new` — a new team (a draft until published): a name and an accountable
// lead; members are added on the team's page. The billing mode is set in Ever Now.
import { t } from "@ever-ops/messages";
import { Button, PageHeader, Select, TextField } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { FormResult, Panel, PortalShell, WhenLoaded } from "~/components/portal";
import { createTeam, getHumans, getPortal } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getHumans(params.provider ?? "");
  },
} satisfies RouteDefinition;

export default function NewTeam() {
  const params = useParams();
  const humans = createAsync(() => getHumans(params.provider ?? ""), { deferStream: true });
  const sub = useSubmission(createTeam);
  return (
    <PortalShell provider={params.provider} title={t("portal.teams.new")}>
      <PageHeader title={t("portal.teams.new")} />
      <WhenLoaded value={humans()}>
        {(list) => (
          <Panel title={t("portal.section.profile")}>
            <form action={createTeam} method="post" class="flex flex-col gap-4" data-testid="new-team-form">
              <input type="hidden" name="provider" value={params.provider ?? ""} />
              <div class="grid gap-4 sm:grid-cols-2">
                <TextField label={t("portal.field.slug")} name="slug" required />
                <TextField label={t("portal.field.name")} name="name" required />
                <Select
                  disallowEmpty
                  label={t("portal.field.lead")}
                  name="lead"
                  options={list().map((h) => ({ value: h.slug, label: h.display_name }))}
                  defaultValue={list()[0]?.slug}
                />
                <TextField label={t("portal.field.tagline")} name="tagline" />
              </div>
              <p class="m-0 text-sm text-muted">{t("portal.team.billingLead")}</p>
              <Button type="submit" class="self-start" disabled={sub.pending}>
                {t("portal.teams.new")}
              </Button>
              <FormResult result={sub.result} pending={sub.pending} />
            </form>
          </Panel>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
