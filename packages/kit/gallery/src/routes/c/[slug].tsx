// SPDX-License-Identifier: Apache-2.0
// One gallery route per component family (ui-kit-spec §1 `@ever-ops/ui-gallery`).
import { Container, PageHeader, ThemeToggle } from "@ever-ops/ui";
import { Title } from "@solidjs/meta";
import { useParams } from "@solidjs/router";
import { HttpStatusCode } from "@solidjs/start";
import { Show } from "solid-js";
import { SectionView, sectionBySlug } from "~/sections";

export default function ComponentPage() {
  const params = useParams();
  const section = () => sectionBySlug(params.slug ?? "");
  return (
    <Container width="public" class="flex flex-col gap-6 py-8">
      <Show
        when={section()}
        fallback={
          <>
            <HttpStatusCode code={404} />
            <Title>Not found — Ever Ops UI kit</Title>
            <PageHeader title="Not found" description="No such component in the gallery." />
            <a href="/">All components</a>
          </>
        }
      >
        {(s) => (
          <>
            <Title>{`${s().title} — Ever Ops UI kit`}</Title>
            <PageHeader
              title={s().title}
              eyebrow={<a href="/">Ever Ops UI kit</a>}
              actions={<ThemeToggle />}
            />
            <main>
              <SectionView section={s()} level={2} />
            </main>
          </>
        )}
      </Show>
    </Container>
  );
}
