// SPDX-License-Identifier: Apache-2.0
import { Button } from "./button.tsx";
import { DropdownMenu } from "./menu.tsx";

export interface ProviderSwitcherProps {
  providers: Array<{ id: string; name: string }>;
  current: string;
  onChange: (id: string) => void;
  class?: string;
}

/** Operators of several agencies switch provider here; the current one is in the button's name. */
export function ProviderSwitcher(props: ProviderSwitcherProps) {
  const currentName = () => props.providers.find((p) => p.id === props.current)?.name ?? "—";
  return (
    <DropdownMenu
      placement="bottom-start"
      trigger={(p) => (
        <Button {...p} variant="ghost" size="sm" class={props.class}>
          <span class="text-muted">Provider:</span> {currentName()}
          <svg
            aria-hidden="true"
            viewBox="0 0 24 24"
            class="size-4 fill-none stroke-current stroke-2 text-muted"
          >
            <path d="m6 9 6 6 6-6" />
          </svg>
        </Button>
      )}
      entries={[
        {
          kind: "radio",
          label: "Switch provider",
          value: props.current,
          onChange: props.onChange,
          options: props.providers.map((p) => ({ value: p.id, label: p.name })),
        },
      ]}
    />
  );
}
