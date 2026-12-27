// SPDX-License-Identifier: Apache-2.0
/**
 * @ever-ops/ui — the Ever Ops component kit (ui-kit-spec §3): Kobalte primitives + Tailwind v4 utilities that
 * resolve to @ever-ops/tokens. Dark by default, system font stack, logical properties only,
 * no raw colours past tokens.css, no commerce: prices only as mirrored from Ever Now (RateChip,
 * ListedPrice) and "Buy more hours on Ever Now" as a plain link (HoursBalance).
 */
export {
  AgentIdentityPreview,
  type AgentIdentityPreviewProps,
  type BuyerTool,
} from "./components/agent-identity-preview.tsx";
export {
  Avatar,
  type AvatarProps,
  type AvatarSize,
  AvatarStack,
  type AvatarStackProps,
} from "./components/avatar.tsx";
export {
  AgentBadge,
  AgentModeBadge,
  type AgentModeBadgeProps,
  AutomatedBadge,
  Badge,
  type BadgeProps,
  type BadgeSize,
  type BadgeVariant,
  BillingModeBadge,
  type BillingModeBadgeProps,
  badgeVariants,
  Chip,
  HumanBadge,
  KindBadge,
  OperatedBadge,
  type OperatedBadgeProps,
  ProviderBadge,
  type ProviderBadgeProps,
  ProviderChip,
  StartsBadge,
  type StartsBadgeProps,
  TeamBadge,
  type TeamBadgeProps,
} from "./components/badge.tsx";
export {
  Button,
  ButtonLink,
  type ButtonLinkProps,
  type ButtonProps,
  type ButtonSize,
  type ButtonVariant,
  buttonVariants,
  IconButton,
  type IconButtonProps,
} from "./components/button.tsx";
export { Card, type CardProps, cardVariants } from "./components/card.tsx";
export {
  AgentCard,
  type AgentCardProps,
  type CardAction,
  HumanCard,
  PersonCard,
  type PersonCardProps,
  ProviderCard,
  type ProviderCardProps,
  type ProviderRef,
  TeamCard,
  type TeamCardProps,
  type TeamMember,
  TeamMemberRow,
  type TeamMemberRowProps,
} from "./components/cards.tsx";
export {
  Checkbox,
  type CheckboxProps,
  RadioGroup,
  type RadioGroupProps,
  type RadioOption,
  Switch,
  type SwitchProps,
} from "./components/choice.tsx";
export { Command, type CommandItem, type CommandProps } from "./components/command.tsx";
export {
  type Column,
  CompareTable,
  type CompareTableProps,
  DataTable,
  type DataTableProps,
  EmptyState,
  ErrorState,
  Pagination,
  type PaginationProps,
  Skeleton,
  type SortState,
  type StateProps,
  StatTile,
  type StatTileProps,
  type StepItem,
  Steps,
  Table,
  type TimeLogRow,
  type TimeLogStatus,
  TimeLogTable,
  type TimeLogTableProps,
  Timeline,
  type TimelineItem,
} from "./components/data.tsx";
export {
  Accordion,
  type AccordionItem,
  type AccordionProps,
  showToast,
  type TabItem,
  Tabs,
  type TabsProps,
  Toaster,
  type ToastOptions,
  type ToastVariant,
} from "./components/disclosure.tsx";
export { Field, type FieldProps } from "./components/field.tsx";
export {
  type DeployEnvironment,
  DeployPermission,
  type DeployPermissionProps,
  GATE_MODE_COPY,
  GateModePicker,
  type GateModePickerProps,
  OPERATOR_GATE_NOTE,
  type Waiver,
} from "./components/gate.tsx";
export {
  HoursBalance,
  type HoursBalanceProps,
  HoursMeter,
  type HoursMeterProps,
} from "./components/hours.tsx";
export {
  Container,
  Grid,
  Heading,
  type HeadingLevel,
  PageHeader,
  Prose,
  Section,
  VisuallyHidden,
} from "./components/layout.tsx";
export { Logo, type LogoProps } from "./components/logo.tsx";
export {
  ContextMenu,
  type ContextMenuProps,
  DropdownMenu,
  type DropdownMenuProps,
  type MenuEntry,
} from "./components/menu.tsx";
export {
  Dialog,
  type DialogProps,
  Drawer,
  HoverCard,
  type HoverCardProps,
  Popover,
  type PopoverProps,
  Sheet,
  Tooltip,
  type TooltipProps,
} from "./components/overlay.tsx";
export { ListedPrice, type ListedPriceProps, RateChip, type RateChipProps } from "./components/price.tsx";
export { ProviderSwitcher, type ProviderSwitcherProps } from "./components/provider-switcher.tsx";
export {
  Combobox,
  type ComboboxProps,
  Select,
  type SelectOption,
  type SelectProps,
} from "./components/select.tsx";
export { Spinner, type SpinnerProps } from "./components/spinner.tsx";
export { InstanceState, StateDot, type StateDotProps } from "./components/state.tsx";
export {
  type FieldSize,
  HoursInput,
  type HoursInputProps,
  Input,
  MoneyInput,
  type MoneyInputProps,
  Textarea,
  TextField,
  type TextFieldProps,
} from "./components/text-field.tsx";
export { ThemeToggle, type ThemeToggleProps } from "./components/theme-toggle.tsx";
export { cn } from "./lib/cn.ts";
export {
  type AgentMode,
  AUTOMATED,
  type BadgeSurface,
  BILLING_MODE,
  type BillingMode,
  BUY_MORE_HOURS,
  INSTANCE_STATE_LABEL,
  type InstanceStateName,
  KIND_LABEL,
  type Kind,
  OPERATED,
  PRICE_SOURCE_LABEL,
  PRICE_UNIT,
  type PriceUnit,
  TEAM_ROLE_LABEL,
  type TeamRole,
} from "./lib/copy.ts";
export {
  appIdentityName,
  DISCLOSURE_TEMPLATES,
  type DisclosureInput,
  disclosureText,
  type GateMode,
} from "./lib/disclosure.ts";
export { type FormErrors, type Problem, problemToFormErrors } from "./lib/form.ts";
export {
  type BlockDiscount,
  formatAmount,
  formatMinorAmount,
  formatReadAt,
  isMirroredPrice,
  type MirroredPrice,
  parseMinorAmount,
} from "./lib/price.ts";
export { formatMinutes, formatStart, initialsOf, parseMinutes } from "./lib/time.ts";
