// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/agents/new` — a new agent definition (a draft until published). Operated by
// default with a certified default operator; Automated needs the provider's acceptance. No price.
import { t } from "@ever-ops/messages";
import { Button, Checkbox, PageHeader, Select, TextField } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { FormResult, Panel, PortalShell, TIERS, WhenLoaded } from "~/components/portal";
import { createAgent, getOperators, getPortal } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getOperators(params.provider ?? "");
  },
} satisfies RouteDefinition;

const RUNTIMES = ["claude-code", "codex", "openclaw", "openhands", "ever-zero"].map((r) => ({
  value: r,
  label: r,
}));

export default function NewAgent() {
  const params = useParams();
  const page = createAsync(() => getOperators(params.provider ?? ""), { deferStream: true });
  const sub = useSubmission(createAgent);
  return (
    <PortalShell provider={params.provider} title={t("portal.agents.new")}>
      <PageHeader title={t("portal.agents.new")} />
      <WhenLoaded value={page()}>
        {(p) => (
          <Panel title={t("portal.section.profile")}>
            <form action={createAgent} method="post" class="flex flex-col gap-4" data-testid="new-agent-form">
              <input type="hidden" name="provider" value={params.provider ?? ""} />
              <div class="grid gap-4 sm:grid-cols-2">
                <TextField label={t("portal.field.slug")} name="slug" required />
                <TextField label={t("portal.field.name")} name="name" required />
                <TextField label={t("portal.field.title")} name="title" required />
                <Select
                  disallowEmpty
                  label={t("portal.field.tier")}
                  name="tier"
                  options={TIERS}
                  defaultValue="engineer"
                />
                <TextField label={t("portal.field.repo")} name="repo_full_name" required />
                <Select
                  disallowEmpty
                  label={t("portal.field.runtime")}
                  name="runtime_default"
                  options={RUNTIMES}
                  defaultValue="claude-code"
                />
              </div>
              <TextField label={t("portal.field.tech")} name="tech_list" required />
              <Select
                disallowEmpty
                label={t("portal.col.mode")}
                name="mode"
                options={[
                  { value: "operated", label: t("portal.mode.operated") },
                  { value: "automated", label: t("portal.mode.automated") },
                ]}
                defaultValue="operated"
              />
              <Select
                label={t("portal.field.defaultOperator")}
                name="default_operator"
                options={p().operators.map((o) => ({ value: o.slug, label: o.display_name }))}
                placeholder={t("portal.team.none")}
              />
              <p class="m-0 text-sm text-muted">{t("portal.mode.consequences")}</p>
              <Checkbox label={t("portal.mode.accept")} name="accept_responsibility" />
              <Button type="submit" class="self-start" disabled={sub.pending}>
                {t("portal.agents.new")}
              </Button>
              <FormResult result={sub.result} pending={sub.pending} />
            </form>
          </Panel>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
