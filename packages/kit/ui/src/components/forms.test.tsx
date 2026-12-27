// SPDX-License-Identifier: Apache-2.0
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { problemToFormErrors } from "../lib/form.ts";
import { formatMinorAmount, parseMinorAmount } from "../lib/price.ts";
import { parseMinutes } from "../lib/time.ts";
import { Button } from "./button.tsx";
import { Checkbox, RadioGroup, Switch } from "./choice.tsx";
import { Accordion, Tabs } from "./disclosure.tsx";
import { DropdownMenu } from "./menu.tsx";
import { Dialog } from "./overlay.tsx";
import { Select } from "./select.tsx";
import { HoursInput, MoneyInput, TextField } from "./text-field.tsx";

describe("TextField", () => {
  it("label, description and error are wired to the input", () => {
    render(() => (
      <TextField
        label="Work e-mail"
        name="email"
        description="We send the sign-in link here."
        error="Enter a work e-mail address"
      />
    ));
    const input = screen.getByLabelText("Work e-mail") as HTMLInputElement;
    expect(input.name).toBe("email");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    const described = (input.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent);
    expect(described).toContain("We send the sign-in link here.");
    expect(described).toContain("Enter a work e-mail address");
  });
});

describe("MoneyInput and HoursInput", () => {
  it("money: minor units in and out, the formatted value announced", async () => {
    const onChange = vi.fn();
    render(() => <MoneyInput label="Payout threshold" value={2950} onChange={onChange} />);
    const input = screen.getByLabelText("Payout threshold") as HTMLInputElement;
    expect(input.value).toBe("29.50");
    expect(screen.getByText("$29.50").closest("[aria-live='polite']")).toBeTruthy();
    fireEvent.input(input, { target: { value: "1,234.5" } });
    expect(onChange).toHaveBeenLastCalledWith(123450);
    await waitFor(() => expect(screen.getByText("$1,234.50")).toBeTruthy());
    fireEvent.input(input, { target: { value: "12.345" } });
    expect(onChange).toHaveBeenLastCalledWith(null);
    await waitFor(() => expect(input.getAttribute("aria-invalid")).toBe("true"));
  });

  it("hours: h:mm, decimal hours and minutes", () => {
    const onChange = vi.fn();
    render(() => <HoursInput label="Weekly cap" value={246} onChange={onChange} />);
    const input = screen.getByLabelText("Weekly cap") as HTMLInputElement;
    expect(input.value).toBe("4:06");
    expect(screen.getByText("4 h 06 min")).toBeTruthy();
    fireEvent.input(input, { target: { value: "2.5" } });
    expect(onChange).toHaveBeenLastCalledWith(150);
  });

  it("parsers", () => {
    expect(parseMinorAmount("29")).toBe(2900);
    expect(parseMinorAmount("$29.5")).toBe(2950);
    expect(parseMinorAmount("-1")).toBeNull();
    expect(parseMinorAmount("abc")).toBeNull();
    expect(formatMinorAmount(123450)).toBe("$1,234.50");
    expect(parseMinutes("4:06")).toBe(246);
    expect(parseMinutes("4.1")).toBe(246);
    expect(parseMinutes("246m")).toBe(246);
    expect(parseMinutes("4h 6m")).toBe(246);
    expect(parseMinutes("4:75")).toBeNull();
    expect(parseMinutes("soon")).toBeNull();
  });
});

describe("choices", () => {
  it("Checkbox toggles and keeps a native input for plain forms", () => {
    const onChange = vi.fn();
    render(() => <Checkbox label="I accept the terms" name="terms" onChange={onChange} />);
    const box = screen.getByRole("checkbox", { name: "I accept the terms" }) as HTMLInputElement;
    expect(box.name).toBe("terms");
    fireEvent.click(box);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("Switch has role switch with its label", () => {
    const onChange = vi.fn();
    render(() => <Switch label="Agent may merge" description="Each merge still asks." onChange={onChange} />);
    const sw = screen.getByRole("switch", { name: "Agent may merge" });
    fireEvent.click(sw);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("RadioGroup: a labelled group of radios, one checked", () => {
    render(() => (
      <RadioGroup
        label="Retention"
        defaultValue="30"
        options={[
          { value: "7", label: "7 days" },
          { value: "30", label: "30 days" },
        ]}
      />
    ));
    expect(screen.getByRole("radiogroup", { name: "Retention" })).toBeTruthy();
    expect((screen.getByRole("radio", { name: "30 days" }) as HTMLInputElement).checked).toBe(true);
  });
});

describe("Select", () => {
  it("a labelled trigger and a hidden input (never focusable) for plain forms", () => {
    const { container } = render(() => (
      <Select
        label="Organization"
        name="org"
        options={[
          { value: "acme", label: "Acme" },
          { value: "globex", label: "Globex" },
        ]}
        defaultValue="globex"
      />
    ));
    const trigger = screen.getByRole("button", { name: /Organization/ });
    expect(trigger.textContent).toContain("Globex");
    const hidden = container.querySelector("input[type='hidden'][name='org']") as HTMLInputElement;
    expect(hidden.value).toBe("globex");
    expect(container.querySelector("select")).toBeNull();
  });
});

describe("overlays", () => {
  it("Dialog: named by its title, Escape closes", async () => {
    render(() => (
      <Dialog
        title="Pause Eider Dune"
        description="The agent stops after its current step."
        trigger={(p) => <Button {...p}>Pause</Button>}
      >
        <p>Body</p>
      </Dialog>
    ));
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    const dialog = await screen.findByRole("dialog", { name: "Pause Eider Dune" });
    expect(dialog.getAttribute("aria-describedby")).toBeTruthy();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("a non-dismissible dialog ignores Escape and has no close button", async () => {
    render(() => (
      <Dialog title="Finish this step" open dismissible={false}>
        <p>Body</p>
      </Dialog>
    ));
    const dialog = await screen.findByRole("dialog");
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await Promise.resolve();
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("DropdownMenu opens a menu of items from its trigger", async () => {
    const onSelect = vi.fn();
    render(() => (
      <DropdownMenu
        trigger={(p) => <Button {...p}>More</Button>}
        entries={[
          { kind: "item", label: "Pause", onSelect },
          { kind: "separator" },
          { kind: "item", label: "Archive", danger: true },
        ]}
      />
    ));
    const trigger = screen.getByRole("button", { name: "More" });
    fireEvent.pointerDown(trigger, { button: 0, pointerType: "mouse" });
    fireEvent.click(trigger);
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["Pause", "Archive"]);
  });
});

describe("Tabs and Accordion", () => {
  it("Tabs: a labelled tablist, one selected tab and its panel", () => {
    render(() => (
      <Tabs
        label="Engagement"
        items={[
          { value: "overview", label: "Overview", content: <p>Overview body</p> },
          { value: "team", label: "Team", content: <p>Team body</p> },
        ]}
      />
    ));
    expect(screen.getByRole("tablist", { name: "Engagement" })).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Overview" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").textContent).toBe("Overview body");
  });

  it("Accordion: each header is a heading of the asked level containing the toggle", () => {
    render(() => (
      <Accordion
        headingLevel={4}
        items={[{ value: "a", title: "When can my trial start?", content: <p>At the next free slot.</p> }]}
      />
    ));
    const heading = screen.getByRole("heading", { level: 4 });
    const button = heading.querySelector("button") as HTMLButtonElement;
    expect(button.textContent).toContain("When can my trial start?");
    expect(button.getAttribute("aria-expanded")).toBe("false");
  });
});

describe("problem+json → field errors", () => {
  it("maps field errors and keeps the rest for the form", () => {
    expect(
      problemToFormErrors({
        code: "validation",
        errors: [
          { field: "work_email", message: "Enter a work e-mail address" },
          { field: "work_email", message: "second" },
          { message: "Try again later" },
        ],
      }),
    ).toEqual({ fields: { work_email: "Enter a work e-mail address" }, form: ["Try again later"] });
    expect(problemToFormErrors({ title: "Conflict", detail: "The engagement changed." })).toEqual({
      fields: {},
      form: ["The engagement changed."],
    });
  });
});
