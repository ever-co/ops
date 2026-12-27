// SPDX-License-Identifier: Apache-2.0
import { fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatMinutes, initialsOf } from "../lib/time.ts";
import { Avatar, AvatarStack } from "./avatar.tsx";
import { Button, ButtonLink, IconButton } from "./button.tsx";
import { Card } from "./card.tsx";
import { Grid, PageHeader, Section } from "./layout.tsx";
import { Logo } from "./logo.tsx";
import { ThemeToggle } from "./theme-toggle.tsx";

describe("Button", () => {
  it("primary is monochrome ink, never the signal colour (money actions)", () => {
    const { getByRole } = render(() => <Button>Approve</Button>);
    const b = getByRole("button");
    expect(b.className).toContain("bg-accent");
    expect(b.className).not.toContain("signal");
  });

  it("loading sets aria-busy and blocks presses", () => {
    const onClick = vi.fn();
    const { getByRole } = render(() => (
      <Button loading onClick={onClick}>
        Save
      </Button>
    ));
    const b = getByRole("button");
    expect(b.getAttribute("aria-busy")).toBe("true");
    expect((b as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(b);
    expect(onClick).not.toHaveBeenCalled();
  });

  it("icon-only buttons take their accessible name from the required label", () => {
    const { getByRole } = render(() => <IconButton label="Close" icon={<svg aria-hidden="true" />} />);
    expect(getByRole("button", { name: "Close" })).toBeTruthy();
  });

  it("ButtonLink keeps link semantics; external links get rel and a spoken hint", () => {
    const { getByRole } = render(() => (
      <ButtonLink href="https://now.ever.co/@x" external>
        Hire on Ever Now
      </ButtonLink>
    ));
    const a = getByRole("link");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    expect(a.textContent).toBe("Hire on Ever Now (opens another site)");
  });
});

describe("Avatar", () => {
  it("initials fallback with the name as its label; decorative avatars are hidden", () => {
    const { container } = render(() => (
      <>
        <Avatar name="Rhea S." kind="human" />
        <Avatar name="Eider Dune" kind="agent" decorative />
      </>
    ));
    const [a, b] = [...container.children] as HTMLElement[];
    expect(a?.querySelector("[role='img']")?.getAttribute("aria-label")).toBe("Rhea S.");
    expect(a?.textContent).toBe("RS");
    expect(b?.querySelector("[aria-hidden='true']")?.textContent).toBe("ED");
    expect(a?.className).toContain("ring-kind-human");
    expect(b?.className).toContain("ring-kind-agent");
  });

  it("a photo is a native img (renders without JavaScript); a broken one falls back", async () => {
    const { container } = render(() => <Avatar name="Rhea S." kind="human" src="/x.png" />);
    const img = container.querySelector("img") as HTMLImageElement;
    expect(img.alt).toBe("Rhea S.");
    fireEvent.error(img);
    await waitFor(() => expect(container.querySelector("img")).toBeNull());
    expect(container.textContent).toBe("RS");
  });

  it("stack: a list with '+N' spoken as 'and N more'", () => {
    const members = ["A B", "C D", "E F", "G H"].map((name) => ({ name, kind: "agent" as const }));
    const { container } = render(() => <AvatarStack members={members} max={2} />);
    const items = container.querySelectorAll("li");
    expect(items).toHaveLength(3);
    expect(items[2]?.textContent).toBe("+2and 2 more");
  });

  it("initials and hours text", () => {
    expect(initialsOf("Rhea S.")).toBe("RS");
    expect(initialsOf("Jigsaw Squad")).toBe("JS");
    expect(initialsOf("Ops")).toBe("OP");
    expect(formatMinutes(246)).toBe("4 h 06 min");
    expect(formatMinutes(45)).toBe("45 min");
    expect(formatMinutes(-5)).toBe("0 min");
  });
});

describe("layout", () => {
  it("Section is labelled by its heading; PageHeader owns the H1", () => {
    const { getByRole } = render(() => (
      <>
        <PageHeader title="Engagements" description="All of them" />
        <Section id="teams" title="Teams">
          <Grid list>
            <li>x</li>
          </Grid>
        </Section>
      </>
    ));
    expect(getByRole("heading", { level: 1 }).textContent).toBe("Engagements");
    expect(getByRole("region", { name: "Teams" })).toBeTruthy();
    expect(getByRole("list").tagName).toBe("UL");
  });

  it("Card renders the element asked for, with header and footer slots", () => {
    const { container } = render(() => (
      <Card as="article" header={<h2>Head</h2>} footer={<span>Foot</span>}>
        Body
      </Card>
    ));
    expect(container.firstElementChild?.tagName).toBe("ARTICLE");
    expect(container.textContent).toBe("HeadBodyFoot");
  });
});

describe("ThemeToggle", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("data-theme");
    localStorage.clear();
    vi.unstubAllGlobals();
  });

  it("without JavaScript it is a form POST to /theme offering the other theme", () => {
    document.documentElement.setAttribute("data-theme", "dark");
    const { container, getByRole } = render(() => <ThemeToggle back="/hello" />);
    const form = container.querySelector("form") as HTMLFormElement;
    expect(form.getAttribute("method")).toBe("post");
    expect(form.getAttribute("action")).toBe("/theme");
    expect((container.querySelector("input[name='back']") as HTMLInputElement).value).toBe("/hello");
    const button = getByRole("button", { name: "Light theme" });
    expect(button.getAttribute("name")).toBe("theme");
    expect(button.getAttribute("value")).toBe("light");
  });

  it("an absent choice is dark: with no data-theme the toggle offers light", () => {
    const { getByRole } = render(() => <ThemeToggle />);
    expect(getByRole("button").textContent).toContain("Light theme");
  });

  it("with JavaScript: flips <html data-theme> at once, mirrors to localStorage, saves in the background", async () => {
    const fetchMock = vi.fn(async () => new Response(null, { status: 303 }));
    vi.stubGlobal("fetch", fetchMock);
    document.documentElement.setAttribute("data-theme", "dark");
    const { getByRole } = render(() => <ThemeToggle back="/hello" />);
    fireEvent.submit(getByRole("button").closest("form") as HTMLFormElement);
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(localStorage.getItem("ops_theme")).toBe("light");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/theme");
    expect(String(init.body)).toBe("theme=light&back=%2Fhello");
    await waitFor(() => expect(getByRole("button").textContent).toContain("Dark theme"));
    fireEvent.submit(getByRole("button").closest("form") as HTMLFormElement);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
  });
});

// The Ever lockup (docs/brand/ever-logo-lockup.md): the numbers every Ever product shares.
describe("Logo", () => {
  it("is the Ever lockup, named Ever Ops by default: the figure, 8 px, the wordmark", () => {
    const { container } = render(() => <Logo />);
    const logo = container.querySelector("[data-logo='ever-ops']");
    expect(logo?.getAttribute("class")).toContain("inline-flex");
    expect(logo?.getAttribute("class")).toContain("items-center");
    expect(logo?.getAttribute("class")).toContain("gap-2");
    const [figure, wordmark] = [...(logo?.children ?? [])];
    expect(figure?.getAttribute("data-logo-part")).toBe("figure");
    expect(wordmark?.getAttribute("data-logo-part")).toBe("wordmark");
    expect(logo?.children).toHaveLength(2);
    // The wordmark carries the name; the figure is decoration.
    expect(figure?.getAttribute("aria-hidden")).toBe("true");
    expect(wordmark?.getAttribute("role")).toBe("img");
    expect(wordmark?.getAttribute("aria-label")).toBe("Ever Ops");
    expect(container.querySelectorAll("[role='img']")).toHaveLength(1);
  });

  it("draws the figure in a 32 px box: white, then the gradient, turning unless motion is reduced", () => {
    const { container } = render(() => <Logo />);
    const figure = container.querySelector("[data-logo-part='figure']");
    expect(figure?.getAttribute("viewBox")).toBe("0 0 40 42");
    expect(figure?.getAttribute("class")).toContain("size-8");
    expect(figure?.getAttribute("class")).toContain("ever-turn");
    const star = figure?.querySelector("defs path");
    expect(star?.getAttribute("d")?.startsWith("M0.301305 30.0417")).toBe(true);
    expect(star?.getAttribute("fill-rule")).toBe("evenodd");
    const layers = [...(figure?.querySelectorAll("use") ?? [])];
    expect(layers.map((layer) => layer.getAttribute("href"))).toEqual([`#${star?.id}`, `#${star?.id}`]);
    const gradient = figure?.querySelector("linearGradient");
    expect(layers.map((layer) => layer.getAttribute("fill"))).toEqual(["white", `url(#${gradient?.id})`]);
    expect(gradient?.getAttribute("gradientUnits")).toBe("userSpaceOnUse");
    expect(["x1", "y1", "x2", "y2"].map((name) => gradient?.getAttribute(name))).toEqual([
      "0.807175",
      "7.04867",
      "40.6148",
      "7.78312",
    ]);
    const stops = [...(gradient?.querySelectorAll("stop") ?? [])].map((stop) => stop.getAttribute("class"));
    expect(stops).toEqual(["[stop-color:var(--logo-from)]", "[stop-color:var(--logo-to)]"]);
  });

  it("draws the wordmark at one unit = one pixel, in the text colour, the letters in the box's middle", () => {
    const { container } = render(() => <Logo />);
    const wordmark = container.querySelector("[data-logo-part='wordmark']");
    const [left = Number.NaN, top = Number.NaN, width = Number.NaN, height = Number.NaN] = (
      wordmark?.getAttribute("viewBox") ?? ""
    )
      .split(" ")
      .map(Number);
    expect(left).toBe(0);
    expect(wordmark?.getAttribute("width")).toBe(String(width));
    expect(wordmark?.getAttribute("height")).toBe(String(height));
    // The "ever" letters run from 0 to 15.723: their middle is the box's middle, so a row centres them.
    expect(top + height / 2).toBeCloseTo(15.723 / 2, 1);
    // The foot of the "p" (18.606) stays inside the box.
    expect(top + height).toBeGreaterThan(18.606);
    expect(wordmark?.querySelectorAll("path")).toHaveLength(1);
    expect(wordmark?.querySelector("path")?.getAttribute("fill")).toBe("currentColor");
  });

  it("gives two logos on one page their own gradient and star", () => {
    const { container } = render(() => (
      <>
        <Logo />
        <Logo />
      </>
    ));
    const ids = [...container.querySelectorAll("linearGradient, defs path")].map((node) => node.id);
    expect(new Set(ids).size).toBe(4);
  });

  it("is decorative when its link names it, and a class only places it", () => {
    const { container } = render(() => <Logo label={null} class="self-start" />);
    const logo = container.querySelector("[data-logo='ever-ops']");
    for (const part of logo?.children ?? []) expect(part.getAttribute("aria-hidden")).toBe("true");
    expect(container.querySelector("[role='img']")).toBeNull();
    expect(container.querySelector("[aria-label]")).toBeNull();
    expect(logo?.getAttribute("class")).toContain("self-start");
    expect(logo?.getAttribute("class")).toContain("gap-2");
  });
});
