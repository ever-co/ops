// SPDX-License-Identifier: Apache-2.0
// The whole kit on one page (the owner's review screenshots: dark first, then light).
import { Container, PageHeader, ThemeToggle } from "@ever-ops/ui";
import { Meta, Title } from "@solidjs/meta";
import { For } from "solid-js";
import { SECTIONS, SectionView } from "~/sections";

export default function Gallery() {
  return (
    <>
      <a
        href="#main"
        class="sr-only focus:not-sr-only focus:absolute focus:start-2 focus:top-2 focus:z-10 focus:rounded-md focus:bg-surface focus:p-2"
      >
        Skip to the components
      </a>
      <Container width="public" class="flex flex-col gap-8 py-8">
        <Title>Ever Ops UI kit — gallery</Title>
        <Meta
          name="description"
          content="Every @ever-ops/ui component and state, dark (default) and light."
        />
        <PageHeader
          title="Ever Ops UI kit"
          eyebrow="@ever-ops/ui + @ever-ops/tokens · gallery (dev only)"
          description="Every component and state of the Ever Now design system as used by Ever Ops. Dark is the default; switch to check light. Prices appear only as mirrored from Ever Now."
          actions={<ThemeToggle />}
        />
        <nav aria-label="Components">
          <ul class="m-0 flex list-none flex-wrap gap-2 p-0">
            <For each={SECTIONS}>
              {(s) => (
                <li>
                  <a href={`/c/${s.slug}`} class="focus-ring rounded-sm text-sm">
                    {s.title}
                  </a>
                </li>
              )}
            </For>
          </ul>
        </nav>
        <main id="main" class="flex flex-col gap-12">
          <For each={SECTIONS}>{(s) => <SectionView section={s} />}</For>
        </main>
      </Container>
    </>
  );
}
