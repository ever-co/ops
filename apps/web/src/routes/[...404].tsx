// SPDX-License-Identifier: Apache-2.0
import { t } from "@ever-ops/messages";
import { Logo } from "@ever-ops/ui";
import { Title } from "@solidjs/meta";
import { HttpStatusCode } from "@solidjs/start";

export default function NotFound() {
  return (
    <main class="mx-auto flex max-w-[var(--measure)] flex-col items-start gap-6 px-[var(--frame-gutter)] py-12">
      <Title>{t("notFound.title")}</Title>
      <HttpStatusCode code={404} />
      <a href="/" class="focus-ring inline-flex rounded-sm text-fg" aria-label={t("brand.name")}>
        <Logo label={null} />
      </a>
      <h1 class="m-0 text-2xl font-semibold">{t("notFound.title")}</h1>
    </main>
  );
}
