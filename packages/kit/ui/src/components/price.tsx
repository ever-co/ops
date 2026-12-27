// SPDX-License-Identifier: Apache-2.0
import { For, Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import { type BillingMode, OPENS_EVER_NOW, PRICE_SOURCE_LABEL } from "../lib/copy.ts";
import {
  type BlockDiscount,
  formatAmount,
  formatBlockDiscount,
  formatReadAt,
  isMirroredPrice,
  type MirroredPrice,
  unitLabel,
} from "../lib/price.ts";
import { isoOf } from "../lib/time.ts";
import { BillingModeBadge } from "./badge.tsx";

export interface RateChipProps {
  /** A price mirrored from Ever Now (`source: "ever_now"` + `readAt`); anything else renders nothing. */
  price: MirroredPrice | null | undefined;
  class?: string;
}

/**
 * A rate read from Ever Now: "$29 per operated agent-hour". The read time is the tooltip and is read
 * by assistive technology. Without `source = ever_now` and `readAt` it renders nothing — Ever Ops
 * never shows a price it did not get from Ever Now (Now-vs-Ops boundary).
 */
export function RateChip(props: RateChipProps) {
  return (
    <Show when={isMirroredPrice(props.price) ? props.price : null}>
      {(price) => (
        <span
          class={cn("inline-flex items-baseline gap-1 text-sm", props.class)}
          title={`Price ${PRICE_SOURCE_LABEL}, read ${formatReadAt(price().readAt)}`}
          data-price-source={price().source}
        >
          <span class="nums font-semibold text-fg">{formatAmount(price())}</span>{" "}
          <span class="text-muted">{unitLabel(price())}</span>
          <span class="sr-only">
            , {PRICE_SOURCE_LABEL}, read {formatReadAt(price().readAt)}
          </span>
        </span>
      )}
    </Show>
  );
}

export interface ListedPriceProps {
  price: MirroredPrice | null | undefined;
  blockDiscounts?: BlockDiscount[];
  billingMode?: BillingMode;
  /** The Ever Now profile the price belongs to (where buying happens). */
  profileUrl: string;
  class?: string;
}

/**
 * The read-only mirror of an Ever Now listing, labelled "on Ever Now" with a link to the profile and
 * the time it was read. No subtotal, fee, tax or total lines: those exist only in Ever Now's checkout.
 */
export function ListedPrice(props: ListedPriceProps) {
  return (
    <Show when={isMirroredPrice(props.price) ? props.price : null}>
      {(price) => (
        <div class={cn("flex flex-col gap-3 text-sm", props.class)} data-price-source={price().source}>
          <dl class="m-0 grid gap-3">
            <div class="flex flex-col gap-1">
              <dt class="text-muted">Price {PRICE_SOURCE_LABEL}</dt>
              <dd class="m-0 flex items-baseline gap-1">
                <span class="nums text-xl font-semibold text-fg">{formatAmount(price())}</span>{" "}
                <span class="text-muted">{unitLabel(price())}</span>
              </dd>
            </div>
            <Show when={props.billingMode}>
              {(mode) => (
                <div class="flex flex-col gap-1">
                  <dt class="text-muted">Billing</dt>
                  <dd class="m-0">
                    <BillingModeBadge mode={mode()} />
                  </dd>
                </div>
              )}
            </Show>
            <Show when={(props.blockDiscounts?.length ?? 0) > 0}>
              <div class="flex flex-col gap-1">
                <dt class="text-muted">Block discounts</dt>
                <dd class="m-0">
                  <ul class="m-0 flex list-none flex-col gap-0.5 p-0">
                    <For each={props.blockDiscounts}>
                      {(d) => <li class="nums">{formatBlockDiscount(d)}</li>}
                    </For>
                  </ul>
                </dd>
              </div>
            </Show>
          </dl>
          <p class="m-0 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
            <span>
              Read from Ever Now{" "}
              <time class="nums" datetime={isoOf(price().readAt)}>
                {formatReadAt(price().readAt)}
              </time>
            </span>{" "}
            <a class="focus-ring rounded-sm text-link" href={props.profileUrl} rel="noopener noreferrer">
              View on Ever Now<span class="sr-only"> {OPENS_EVER_NOW}</span>
            </a>
          </p>
        </div>
      )}
    </Show>
  );
}
