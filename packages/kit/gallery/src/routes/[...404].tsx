// SPDX-License-Identifier: Apache-2.0
import { Container, PageHeader } from "@ever-ops/ui";
import { Title } from "@solidjs/meta";
import { HttpStatusCode } from "@solidjs/start";

export default function NotFound() {
  return (
    <Container width="public" class="py-8">
      <HttpStatusCode code={404} />
      <Title>Not found — Ever Ops UI kit</Title>
      <main>
        <PageHeader title="Not found" description="No such page in the gallery." />
        <a href="/">All components</a>
      </main>
    </Container>
  );
}
