// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/humans/:person` — a person's profile (admin-spec §4A.2): Profile, Links (the
// Upwork link kept and the Ever Now human profile), Rates (read-only Ever Now mirror) and Publication.
import type { PersonDef } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { Button, Checkbox, HumanBadge, PageHeader, TextField } from "@ever-ops/ui";
import {
  createAsync,
  type RouteDefinition,
  useParams,
  useSearchParams,
  useSubmission,
} from "@solidjs/router";
import { Show } from "solid-js";
import {
  CreatedNotice,
  can,
  FormResult,
  MirrorPanel,
  Panel,
  PortalShell,
  PublicationPanel,
  StateChips,
  WhenLoaded,
} from "~/components/portal";
import { getHuman, getPortal, saveHuman } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getHuman(params.provider ?? "", params.person ?? "");
  },
} satisfies RouteDefinition;

function ProfileForm(props: { provider: string; person: PersonDef; disabled: boolean }) {
  const sub = useSubmission(saveHuman);
  const h = () => props.person;
  return (
    <form action={saveHuman} method="post" class="flex flex-col gap-4" data-testid="human-profile-form">
      <input type="hidden" name="provider" value={props.provider} />
      <input type="hidden" name="slug" value={h().slug} />
      <input type="hidden" name="rev" value={h().rev} />
      <div class="grid gap-4 sm:grid-cols-3">
        <TextField
          label={t("portal.field.firstName")}
          name="first_name"
          defaultValue={h().first_name}
          required
        />
        <TextField
          label={t("portal.field.lastName")}
          name="last_name"
          defaultValue={h().last_name}
          required
        />
        <TextField
          label={t("portal.field.displayName")}
          name="display_name"
          defaultValue={h().display_name}
          required
        />
      </div>
      <TextField label={t("portal.field.title")} name="title" defaultValue={h().title} required />
      <TextField label={t("portal.field.bio")} name="bio" defaultValue={h().bio} multiline rows={3} />
      <TextField label={t("portal.field.country")} name="country" defaultValue={h().country ?? ""} />
      <h3 class="m-0 text-base font-semibold">{t("portal.section.links")}</h3>
      <TextField
        label={t("portal.field.upwork")}
        name="upwork_url"
        type="url"
        defaultValue={h().upwork_url ?? ""}
      />
      <TextField
        label={t("portal.field.everNowUrl")}
        name="ever_now_url"
        type="url"
        defaultValue={h().ever_now_url ?? ""}
      />
      <Checkbox
        label={t("portal.field.soldAlone")}
        name="sold_alone_in_ops"
        defaultChecked={h().sold_alone_in_ops}
      />
      <div class="flex items-center gap-3">
        <Button type="submit" disabled={props.disabled || sub.pending}>
          {t("portal.save")}
        </Button>
        <Show when={props.disabled}>
          <span class="text-sm text-muted">
            {t("portal.reasonScope", { scope: "provider.catalog.write" })}
          </span>
        </Show>
      </div>
      <FormResult result={sub.result} pending={sub.pending} />
    </form>
  );
}

export default function HumanEditor() {
  const params = useParams();
  const [search] = useSearchParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const page = createAsync(() => getHuman(params.provider ?? "", params.person ?? ""), { deferStream: true });
  const provider = () => params.provider ?? "";
  return (
    <PortalShell provider={params.provider} title={t("portal.humans.title")}>
      <a
        class="focus-ring self-start rounded-sm text-sm text-link"
        href={`/provider/${provider()}/catalog/humans`}
      >
        {t("portal.backTo", { page: t("portal.humans.title") })}
      </a>
      <WhenLoaded value={page()}>
        {(p) => (
          <>
            <PageHeader
              title={p().person.display_name}
              description={p().person.title}
              eyebrow={
                <span class="flex flex-wrap gap-2">
                  <HumanBadge />
                  <StateChips
                    publication={p().person.publication}
                    moderation={p().person.moderation}
                    sync={p().person.ever_now?.sync_state}
                  />
                </span>
              }
            />
            <CreatedNotice show={search.created === "1"} />
            <div class="grid gap-6 lg:grid-cols-[2fr_1fr]">
              <Panel title={t("portal.section.profile")}>
                <ProfileForm
                  provider={provider()}
                  person={p().person}
                  disabled={!can(ctx()?.membership, "provider.catalog.write")}
                />
              </Panel>
              <div class="flex flex-col gap-6">
                <Panel title={t("portal.section.pricing")} testid="pricing">
                  <MirrorPanel
                    provider={provider()}
                    kind="humans"
                    slug={p().person.slug}
                    mirror={p().mirror}
                    listing={p().listing}
                    canPull={can(ctx()?.membership, "provider.catalog.write")}
                  />
                </Panel>
                <Panel title={t("portal.section.publication")}>
                  <PublicationPanel
                    provider={provider()}
                    kind="humans"
                    slug={p().person.slug}
                    publication={p().person.publication}
                    moderation={p().person.moderation}
                    listing={p().listing}
                    everNowEnabled={ctx()?.flags["ever_now.seller_workspace"] === true}
                    canPublish={can(ctx()?.membership, "provider.catalog.publish")}
                  />
                </Panel>
              </div>
            </div>
          </>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
