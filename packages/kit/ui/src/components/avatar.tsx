// SPDX-License-Identifier: Apache-2.0
import { createSignal, For, Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import type { Kind } from "../lib/copy.ts";
import { initialsOf } from "../lib/time.ts";

export type AvatarSize = 32 | 48 | 64 | 96;

const sizes: Record<AvatarSize, string> = {
  32: "size-8 text-xs",
  48: "size-12 text-sm",
  64: "size-16 text-lg",
  96: "size-24 text-2xl",
};
const rings: Record<Kind, string> = {
  human: "ring-kind-human",
  agent: "ring-kind-agent",
  team: "ring-kind-team",
};

export interface AvatarProps {
  name: string;
  kind: Kind;
  src?: string;
  size?: AvatarSize;
  /** The ring by kind (default on). */
  ring?: boolean;
  /** When the name is already visible beside the avatar, hide it from assistive technology. */
  decorative?: boolean;
  /** Robots for agents and teams, people for humans: avatars round, team avatars rounded squares. */
  class?: string;
}

/**
 * Photo or robot avatar with an initials fallback and a ring by kind (`--kind-*`).
 * A native `<img>` (not Kobalte's Image, which renders the picture only after hydration) so the
 * photo shows on runtime-free pages too; a broken image falls back to the initials.
 */
export function Avatar(props: AvatarProps) {
  const [failed, setFailed] = createSignal(false);
  const size = () => props.size ?? 48;
  return (
    <span
      class={cn(
        "relative inline-grid shrink-0 place-items-center overflow-hidden bg-surface-2 font-semibold text-fg",
        props.kind === "team" ? "rounded-md" : "rounded-full",
        (props.ring ?? true) && cn("ring-2 ring-offset-2 ring-offset-surface", rings[props.kind]),
        sizes[size()],
        props.class,
      )}
      data-kind={props.kind}
    >
      <Show
        when={props.src && !failed()}
        fallback={
          <Show when={!props.decorative} fallback={<span aria-hidden="true">{initialsOf(props.name)}</span>}>
            <span role="img" aria-label={props.name}>
              {initialsOf(props.name)}
            </span>
          </Show>
        }
      >
        <img
          src={props.src}
          alt={props.decorative ? "" : props.name}
          width={size()}
          height={size()}
          loading="lazy"
          decoding="async"
          class="size-full object-cover"
          onError={() => setFailed(true)}
        />
      </Show>
    </span>
  );
}

export interface AvatarStackProps {
  members: Array<{ name: string; kind: Kind; src?: string }>;
  /** How many avatars before "+N" (default 5). */
  max?: number;
  size?: AvatarSize;
  /** The list's accessible name (default "Members"). */
  label?: string;
  class?: string;
}

/** Overlapping avatars of a team's members (a real list), "+N" for the rest. */
export function AvatarStack(props: AvatarStackProps) {
  const max = () => props.max ?? 5;
  const shown = () => props.members.slice(0, max());
  const rest = () => props.members.length - shown().length;
  return (
    <ul
      class={cn("m-0 flex list-none items-center p-0 ps-2", props.class)}
      aria-label={props.label ?? "Members"}
    >
      <For each={shown()}>
        {(m) => (
          <li class="-ms-2">
            <Avatar name={m.name} kind={m.kind} src={m.src} size={props.size ?? 32} />
          </li>
        )}
      </For>
      <Show when={rest() > 0}>
        <li class="-ms-2">
          <span
            class={cn(
              "inline-grid place-items-center rounded-full bg-surface-2 font-semibold text-muted ring-2 ring-offset-2 ring-offset-surface ring-line-strong",
              sizes[props.size ?? 32],
            )}
          >
            <span aria-hidden="true">+{rest()}</span>
            <span class="sr-only">and {rest()} more</span>
          </span>
        </li>
      </Show>
    </ul>
  );
}
