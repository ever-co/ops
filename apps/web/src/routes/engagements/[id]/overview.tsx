// SPDX-License-Identifier: Apache-2.0
// `/engagements/:id/overview` — one engagement at a glance (customer-app-spec §6.2; a stable URL of the
// provider-front contract): its state, the hours bought, used and left with the link to buy more on Ever
// Now, who is on the team, the agents at work with pause / resume, and how many approvals wait for the customer.
// Once the engagement has ended it also shows the offboarding record, step by step (offboarding-spec §4).
// Somebody who is not a member of the engagement's organization gets the "not yours" page, which names nothing
// of it (rule 5).
import type { InstanceView, OffboardingStepView } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  formatMinutes,
  formatStart,
  HoursBalance,
  PageHeader,
  StatTile,
  type StepItem,
  Steps,
  TEAM_ROLE_LABEL,
  type TeamRole,
} from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { For, type JSX, Show } from "solid-js";
import { AppShell, EngagementState, subjectOf, WhenRead } from "~/components/app-shell";
import { type EngagementOverview, getEngagement, pauseInstance, resumeInstance } from "~/server/client";

export const route = { preload: ({ params }) => getEngagement(params.id ?? "") } satisfies RouteDefinition;

type MessageKey = Parameters<typeof t>[0];
const KIND_KEY: Record<string, MessageKey> = {
  agent: "engagement.kind.agent",
  team: "engagement.kind.team",
  human: "engagement.kind.human",
};
/** Instance states a customer can pause from, and the one they can resume from. */
const PAUSABLE = new Set(["ready", "working", "waiting"]);

function Panel(props: { title: string; children: JSX.Element; testid?: string }) {
  return (
    <Card class="flex flex-col gap-3" data-testid={props.testid}>
      <h2 class="m-0 text-lg font-semibold">{props.title}</h2>
      {props.children}
    </Card>
  );
}

function Fact(props: { label: string; children: JSX.Element }) {
  return (
    <div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 border-t border-line py-2 first:border-t-0">
      <dt class="text-sm text-muted">{props.label}</dt>
      <dd class="m-0 text-end">{props.children}</dd>
    </div>
  );
}

function When(props: { at: string | undefined }) {
  return (
    <Show when={props.at} fallback="—">
      {(at) => <time datetime={at()}>{`${formatStart(at())} UTC`}</time>}
    </Show>
  );
}

function Hours(props: { o: EngagementOverview }) {
  const b = () => props.o.balance;
  const counted = () => b()?.purchased_min !== undefined;
  return (
    <Panel title={t("engagement.hours")} testid="hours">
      <Show
        when={counted() ? b() : null}
        fallback={
          <p class="m-0 text-sm text-muted">
            {t("engagement.hours.none", { note: b()?.note ?? props.o.engagement.provider.name })}
          </p>
        }
      >
        {(bal) => (
          <>
            <div class="grid gap-3 sm:grid-cols-2">
              <StatTile
                label={t("engagement.hours.bought")}
                value={formatMinutes(bal().purchased_min ?? 0)}
              />
              <StatTile label={t("engagement.hours.used")} value={formatMinutes(bal().used_min)} />
            </div>
            <HoursBalance
              used={bal().used_min}
              bought={bal().purchased_min ?? 0}
              profileUrl={bal().buy_more_url}
              headingLevel={3}
            />
          </>
        )}
      </Show>
    </Panel>
  );
}

function Team(props: { o: EngagementOverview }) {
  return (
    <Show when={props.o.team}>
      {(team) => (
        <Panel title={t("engagement.team")} testid="team">
          <ul class="m-0 flex list-none flex-col p-0">
            <li class="flex flex-wrap items-center justify-between gap-2 border-t border-line py-2 first:border-t-0">
              <span>{team().lead.display}</span>
              <span class="flex items-center gap-2 text-sm text-muted">
                {t("engagement.team.lead")}
                <Badge variant="human">{t("engagement.team.human")}</Badge>
              </span>
            </li>
            <For each={team().members.filter((m) => m.slug !== team().lead.slug)}>
              {(m) => (
                <li class="flex flex-wrap items-center justify-between gap-2 border-t border-line py-2">
                  <span class="flex flex-col">
                    <span>{m.name}</span>
                    <Show when={m.operator}>
                      {(op) => (
                        <span class="text-sm text-muted">
                          {t("engagement.team.operatedBy", { operator: op().display })}
                        </span>
                      )}
                    </Show>
                  </span>
                  <span class="flex items-center gap-2 text-sm text-muted">
                    {TEAM_ROLE_LABEL[m.role as TeamRole] ?? m.role}
                    <Show
                      when={m.kind === "agent"}
                      fallback={<Badge variant="human">{t("engagement.team.human")}</Badge>}
                    >
                      <Badge variant={m.managed === false ? "automated" : "operated"}>
                        {m.managed === false ? t("engagement.team.automated") : t("engagement.team.operated")}
                      </Badge>
                    </Show>
                  </span>
                </li>
              )}
            </For>
          </ul>
        </Panel>
      )}
    </Show>
  );
}

const STEP_KEY: Record<string, MessageKey> = {
  notice: "engagement.offboarding.step.notice",
  handover: "engagement.offboarding.step.handover",
  final_hours: "engagement.offboarding.step.final_hours",
  export: "engagement.offboarding.step.export",
  access_revoked: "engagement.offboarding.step.access_revoked",
  machine_archived: "engagement.offboarding.step.machine_archived",
  retention_wipe: "engagement.offboarding.step.retention_wipe",
  closed: "engagement.offboarding.step.closed",
};
const WAIT_KEY: Record<string, MessageKey> = {
  operator: "engagement.offboarding.wait.operator",
  staff: "engagement.offboarding.wait.staff",
  system: "engagement.offboarding.wait.system",
};

/** What a step of the record says under its title: what was done and when, or who it waits for. */
function stepText(step: OffboardingStepView, provider: string): JSX.Element {
  if (step.state === "pending") {
    return t(WAIT_KEY[step.marked_by] ?? "engagement.offboarding.wait.system", { provider });
  }
  const outcome = t(
    step.state === "skipped" ? "engagement.offboarding.skipped" : "engagement.offboarding.done",
  );
  return (
    <>
      {step.detail ? `${outcome}: ${step.detail}` : outcome}
      <Show when={step.done_at}>
        {(at) => (
          <>
            {" · "}
            <time datetime={at()}>{`${formatStart(at())} UTC`}</time>
          </>
        )}
      </Show>
    </>
  );
}

/** How an ended engagement is being closed: the record the provider and the worker write, step by step. */
function Offboarding(props: { o: EngagementOverview }) {
  const provider = () => props.o.engagement.provider.name;
  const record = () => {
    const r = props.o.offboarding;
    return r && r.state !== "not_started" && r.steps.length > 0 ? r : null;
  };
  const items = (steps: OffboardingStepView[]): StepItem[] => {
    const next = steps.findIndex((s) => s.state === "pending");
    return steps.map((s, i) => ({
      title: STEP_KEY[s.step] ? t(STEP_KEY[s.step] as MessageKey) : s.step,
      text: stepText(s, provider()),
      state: s.state === "pending" ? (i === next ? "current" : "upcoming") : "done",
    }));
  };
  return (
    <Show when={record()}>
      {(r) => (
        <Panel title={t("engagement.offboarding")} testid="offboarding">
          <p class="m-0 text-sm text-muted" data-state={r().state}>
            {r().state === "closed"
              ? t("engagement.offboarding.closed")
              : t("engagement.offboarding.open", { provider: provider() })}
          </p>
          <Steps label={t("engagement.offboarding")} items={items(r().steps)} />
          {/* only while the kept data still waits for its wipe: afterwards nothing is kept any more */}
          <Show
            when={
              r().steps.some((s) => s.step === "retention_wipe" && s.state === "pending")
                ? r().retention_until
                : undefined
            }
          >
            {(until) => (
              <p class="m-0 text-sm text-muted">
                {t("engagement.offboarding.retention", { date: `${formatStart(until())} UTC` })}
              </p>
            )}
          </Show>
        </Panel>
      )}
    </Show>
  );
}

function InstanceRow(props: { instance: InstanceView }) {
  const pause = useSubmission(pauseInstance);
  const resume = useSubmission(resumeInstance);
  const i = () => props.instance;
  const name = () => i().display_name ?? `${i().agent.name} #${i().ordinal}`;
  const last = () =>
    pause.result && !pause.pending ? pause.result : resume.pending ? undefined : resume.result;
  return (
    <li
      class="flex flex-col gap-2 border-t border-line py-3 first:border-t-0"
      data-testid={`instance-${i().id}`}
    >
      <div class="flex flex-wrap items-center justify-between gap-3">
        <span class="flex flex-col">
          <span>{name()}</span>
          <span class="text-sm text-muted" data-state={i().state}>
            {i().state}
          </span>
        </span>
        <Show when={PAUSABLE.has(i().state)}>
          <form action={pauseInstance} method="post">
            <input type="hidden" name="instance" value={i().id} />
            <Button type="submit" variant="secondary" size="sm" disabled={pause.pending}>
              {t("engagement.instance.pause")}
              <span class="sr-only">{` ${name()}`}</span>
            </Button>
          </form>
        </Show>
        <Show when={i().state === "paused"}>
          <form action={resumeInstance} method="post">
            <input type="hidden" name="instance" value={i().id} />
            <Button type="submit" variant="secondary" size="sm" disabled={resume.pending}>
              {t("engagement.instance.resume")}
              <span class="sr-only">{` ${name()}`}</span>
            </Button>
          </form>
        </Show>
      </div>
      <Show when={last()}>
        {(r) => (
          <Show
            when={r().ok}
            fallback={
              <p class="m-0 rounded-md bg-danger-bg p-2 text-sm text-danger-fg" role="alert">
                {(r() as { ok: false; problem: { detail?: string; title: string } }).problem.detail ??
                  (r() as { ok: false; problem: { title: string } }).problem.title}
              </p>
            }
          >
            <p class="m-0 text-sm text-ok" role="status">
              {(r() as { ok: true; message: string }).message === "paused"
                ? t("engagement.instance.paused")
                : t("engagement.instance.resumed")}
            </p>
          </Show>
        )}
      </Show>
    </li>
  );
}

function Overview(props: { o: EngagementOverview }) {
  const e = () => props.o.engagement;
  return (
    <>
      <PageHeader
        eyebrow={
          <a class="focus-ring rounded-sm text-sm text-link" href="/engagements">
            {t("engagement.back")}
          </a>
        }
        title={subjectOf(e())}
        description={`${e().code} · ${t("engagement.operatedBy", { provider: e().provider.name })}`}
        actions={<EngagementState state={e().state} />}
      />
      <div class="grid gap-6 lg:grid-cols-3">
        <div class="flex flex-col gap-6 lg:col-span-2">
          <Offboarding o={props.o} />
          <Hours o={props.o} />
          <Team o={props.o} />
          {/* an ended engagement with no agent left has nothing to say here ("not running yet" would be wrong) */}
          <Show when={!e().ended_at || (e().instances ?? []).length > 0}>
            <Panel title={t("engagement.instances")} testid="instances">
              <Show
                when={(e().instances ?? []).length > 0}
                fallback={
                  <p class="m-0 text-sm text-muted">
                    {t("engagement.instances.none", { provider: e().provider.name })}
                  </p>
                }
              >
                <ul class="m-0 flex list-none flex-col p-0">
                  <For each={e().instances}>{(i) => <InstanceRow instance={i} />}</For>
                </ul>
              </Show>
            </Panel>
          </Show>
        </div>
        <div class="flex flex-col gap-6">
          <Panel title={t("engagement.facts")} testid="facts">
            <dl class="m-0">
              <Fact label={t("engagement.facts.kind")}>
                {KIND_KEY[e().kind] ? t(KIND_KEY[e().kind] as MessageKey) : e().kind}
              </Fact>
              <Fact label={t("engagement.facts.org")}>{e().customer.name}</Fact>
              <Fact label={t("engagement.facts.starts")}>
                <When at={e().starts_at} />
              </Fact>
              <Show when={e().started_at}>
                <Fact label={t("engagement.facts.started")}>
                  <When at={e().started_at} />
                </Fact>
              </Show>
              <Show when={e().ended_at}>
                <Fact label={t("engagement.facts.ended")}>
                  <When at={e().ended_at} />
                </Fact>
              </Show>
            </dl>
          </Panel>
          <Panel title={t("engagement.approvals")} testid="approvals">
            <p class="m-0 text-sm" data-count={props.o.approvalsWaiting ?? ""}>
              {(props.o.approvalsWaiting ?? 0) > 0
                ? t("engagement.approvals.waiting", { count: props.o.approvalsWaiting ?? 0 })
                : t("engagement.approvals.none")}
            </p>
          </Panel>
        </div>
      </div>
    </>
  );
}

export default function EngagementOverviewPage() {
  const params = useParams();
  const read = createAsync(() => getEngagement(params.id ?? ""), { deferStream: true });
  return (
    <AppShell title={t("engagements.title")} area={t("engagements.title")}>
      <WhenRead
        value={read()}
        refused={(problem) =>
          problem.status === 404 ? (
            <div data-testid="not-member">
              <EmptyState
                title={t("engagement.notMember.title")}
                text={t("engagement.notMember.text", { email: read()?.email ?? "" })}
                action={
                  <form method="post" action="/sign-out">
                    <Button type="submit" variant="secondary">
                      {t("engagement.notMember.switch")}
                    </Button>
                  </form>
                }
              />
            </div>
          ) : (
            <EmptyState title={t("app.error.title")} text={`${problem.title} (${problem.code})`} />
          )
        }
      >
        {(o) => <Overview o={o()} />}
      </WhenRead>
    </AppShell>
  );
}
