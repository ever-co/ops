// SPDX-License-Identifier: Apache-2.0
import { Button as KButton } from "@kobalte/core/button";
import { cva, type VariantProps } from "class-variance-authority";
import type { JSX } from "solid-js";
import { Show, splitProps } from "solid-js";
import { cn } from "../lib/cn.ts";
import { Spinner } from "./spinner.tsx";

/**
 * Button variants (ui-kit-spec §3). `primary` is monochrome ink (`--accent`): money actions never
 * use the signal colour, and `--signal` stays the one "live" colour of the system.
 */
export const buttonVariants = cva(
  "focus-ring inline-flex items-center justify-center gap-2 rounded-md font-medium whitespace-nowrap no-underline motion-safe:transition-colors disabled:pointer-events-none disabled:opacity-50 aria-disabled:pointer-events-none aria-disabled:opacity-50",
  {
    variants: {
      variant: {
        primary: "bg-accent text-accent-ink hover:opacity-90",
        secondary:
          "border border-line-control bg-surface text-fg hover:border-line-control-hover hover:bg-surface-2",
        ghost: "bg-transparent text-fg hover:bg-surface-2",
        danger: "bg-danger-bg text-danger-fg border border-danger-fg hover:opacity-90",
        link: "bg-transparent text-link underline underline-offset-4 hover:no-underline",
      },
      size: {
        sm: "h-8 px-3 text-sm",
        md: "h-10 px-4 text-sm",
        lg: "h-12 px-5 text-base",
        icon: "size-10 p-0",
      },
    },
    compoundVariants: [{ variant: "link", class: "h-auto px-0" }],
    defaultVariants: { variant: "primary", size: "md" },
  },
);

export type ButtonVariant = NonNullable<VariantProps<typeof buttonVariants>["variant"]>;
export type ButtonSize = NonNullable<VariantProps<typeof buttonVariants>["size"]>;

export interface ButtonProps extends JSX.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  /** Shows a spinner, sets `aria-busy` and blocks presses. */
  loading?: boolean;
  leadingIcon?: JSX.Element;
  trailingIcon?: JSX.Element;
}

/** A button on Kobalte's `Button` (keyboard and disabled semantics from the primitive). */
export function Button(props: ButtonProps) {
  const [local, rest] = splitProps(props, [
    "variant",
    "size",
    "loading",
    "leadingIcon",
    "trailingIcon",
    "class",
    "children",
    "disabled",
  ]);
  return (
    <KButton
      class={cn(buttonVariants({ variant: local.variant, size: local.size }), local.class)}
      aria-busy={local.loading ? "true" : undefined}
      disabled={local.disabled || local.loading}
      {...rest}
    >
      <Show when={local.loading} fallback={local.leadingIcon}>
        <Spinner size="sm" label={null} />
      </Show>
      {local.children}
      {local.trailingIcon}
    </KButton>
  );
}

export interface IconButtonProps extends Omit<ButtonProps, "children" | "aria-label"> {
  /** Required: the accessible name of an icon-only button. */
  label: string;
  icon: JSX.Element;
}

/** An icon-only button; the label is required (it is the accessible name and the tooltip). */
export function IconButton(props: IconButtonProps) {
  const [local, rest] = splitProps(props, ["label", "icon", "size"]);
  return (
    <Button size={local.size ?? "icon"} aria-label={local.label} title={local.label} {...rest}>
      {local.icon}
    </Button>
  );
}

export interface ButtonLinkProps extends JSX.AnchorHTMLAttributes<HTMLAnchorElement> {
  href: string;
  variant?: ButtonVariant;
  size?: ButtonSize;
  leadingIcon?: JSX.Element;
  trailingIcon?: JSX.Element;
  /** Marks a link to another site: `rel="noopener noreferrer"` and a spoken hint. */
  external?: boolean;
  /** What the spoken hint says for an external link (default "(opens another site)"). */
  externalHint?: string;
}

/** A link that looks like a button (navigation keeps link semantics; `as="a"` would not). */
export function ButtonLink(props: ButtonLinkProps) {
  const [local, rest] = splitProps(props, [
    "variant",
    "size",
    "leadingIcon",
    "trailingIcon",
    "external",
    "externalHint",
    "class",
    "children",
  ]);
  return (
    <a
      class={cn(buttonVariants({ variant: local.variant ?? "secondary", size: local.size }), local.class)}
      rel={local.external ? "noopener noreferrer" : undefined}
      {...rest}
    >
      {local.leadingIcon}
      {local.children}
      {local.trailingIcon}
      <Show when={local.external}>
        <span class="sr-only"> {local.externalHint ?? "(opens another site)"}</span>
      </Show>
    </a>
  );
}
