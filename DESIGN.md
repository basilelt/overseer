---
name: Overseer
description: Calm, dense, neutral workspace for supervising AI coding agents. Color is reserved for state.
colors:
  accent: "#2563eb"
  accent-dark: "#3b82f6"
  bg: "#ffffff"
  bg-dark: "#0b0b0c"
  surface-dark: "#141416"
  text: "#18181b"
  text-dark: "#ededef"
  state-input: "#16a34a"
  state-working: "#2563eb"
  state-testing: "#9333ea"
  state-failed: "#dc2626"
  state-paused: "#d97706"
  warn: "#b45309"
  warn-dark: "#f59e0b"
typography:
  body:
    fontFamily: "Inter, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.45
  label:
    fontFamily: "Inter, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 500
  mono:
    fontFamily: "JetBrains Mono, ui-monospace, monospace"
    fontSize: "12px"
rounded:
  xs: "2px"
  sm: "4px"
  base: "6px"
  md: "8px"
  lg: "10px"
  xl: "14px"
  2xl: "18px"
  pill: "999px"
spacing:
  unit: "4px"
components:
  input:
    backgroundColor: "{colors.bg}"
    textColor: "{colors.text}"
    rounded: "{rounded.base}"
    padding: "6px 9px"
---

# Design System: Overseer

## Overview

**Creative North Star: "The Control Room"**

A quiet instrument panel. Surfaces are neutral zinc, type is small and even, and the only saturated colors are the session states (needs input, working, testing, failed, paused) and a single blue accent. Nothing moves or glows unless state changed. The app runs for hours beside a terminal, so it must disappear until something needs a decision.

Both themes are first class. Light is the default; dark uses near-black surfaces with the same hierarchy. User palettes (graphite, solarized, custom) override only the neutral and state tokens, never layout.

**Key Characteristics:**
- Tokens first: every color, size and radius comes from `app/src/app.css`.
- Flat tonal layering; shadows only on floating layers.
- Dense 13px base with an explicit 7-step type scale.
- State color is semantic, never decorative.

## Colors

Neutral zinc ramp plus one blue accent. All values are CSS custom properties on `:root` with dark and palette overrides in `app.css`.

### Neutral
- **bg / bg-subtle / surface / surface-2** (`--bg`, `--bg-subtle`, `--surface`, `--surface-2`): page, panels, raised rows. Hover and active steps are `--surface-hover` and `--surface-active`.
- **border / border-strong**: 1px separators and control outlines.
- **text / text-2 / text-3**: primary, secondary, tertiary text. `--text-3` still meets 4.5:1 in both themes (pinned by `theme.contrast.test.ts`).

### Accent and state
- **accent** (`--accent`, `--accent-soft`, `--accent-fg`, `--focus`): primary action, selection, focus ring.
- **Session states** (`--st-input`, `--st-working`, `--st-testing`, `--st-failed`, `--st-done`, `--st-held`, `--st-paused`): the only places green, purple, red and amber appear on their own.
- **warn** (`--warn`): usage and system warnings; **note-ink/bg/border**: notes and pending review.
- **diff-*, hl-*, heat-*, lane-*, link-***: diff, syntax highlighting, review heat map, git lanes, graph links.

### Named Rules
**The Token Rule.** A raw hex, `rgb()` or `hsl()` in a component is a bug. Add or reuse a token in `app.css`. Physical black or white for media backdrops is the only exception and is baselined.

**The State Color Rule.** Green, red, purple and amber mean a session or check state. Do not use them for branding or decoration.

## Typography

**Inter** for UI, **JetBrains Mono** for code, terminals, ids and measurements, both self-hosted.

### Scale
- `--fs-2xs` 10px: badges, micro counters.
- `--fs-xs` 11px: secondary meta, chips, captions.
- `--fs-sm` 12px: controls, list rows, most UI text.
- `--fs-md` 13px: body (the `body` default).
- `--fs-lg` 14px: dialog and section titles.
- `--fs-xl` 16px: view headings.
- `--fs-2xl` 18px: empty-state and onboarding headlines.

Half-pixel sizes are not part of the scale. Phones raise tap targets, not font tokens.

### Named Rules
**The Scale Rule.** `font-size` is always `var(--fs-*)`.

## Layout

4px base unit; gaps and paddings are multiples of 2 and 4. Desktop is a sidebar, workspace tabs with split panes and a side panel; phone is a single column with a bottom shell and sheets; tablets use the desktop layout. Z-index uses the `--z-*` layers in `app.css`.

## Elevation & Depth

Tonal layering for in-flow surfaces. `--shadow` (soft drop plus 1px ring) only for menus, popovers, dialogs and toasts. Scrims use `--overlay`.

## Shapes

- `--radius-xs` 2px: bars and tiny marks.
- `--radius-sm` 4px: inline code, small chips, task cards.
- `--radius` 6px: inputs, buttons, rows (default).
- `--radius-md` 8px: grouped controls.
- `--radius-lg` 10px: cards, panels, menus.
- `--radius-xl` 14px: sheets, pills in bars.
- `--radius-2xl` 18px: large phone sheets.
- `--radius-pill`: badges, toggles.

## Components

- **Inputs:** 1px `--border`, `--radius`, `6px 9px` padding, border becomes `--accent` on focus. Keyboard focus is a 2px `--focus` outline everywhere.
- **Buttons:** transparent or `--surface-2` with `--surface-hover` on hover; primary uses `--accent` with `--accent-fg`. Transitions use `--ease` (140ms).
- **Chips and pills:** `--fs-sm`, 1px border, `--radius-pill` or `--radius-xl`; warn and crit tones use `--warn` and `--st-failed`.
- **Switch:** `input.switch` global style.
- **Modal / Menu / Toast:** `components/ui/`; floating layers use `--shadow`.

## Do's and Don'ts

### Do:
- **Do** read colors, sizes and radii from the tokens in `app/src/app.css`.
- **Do** check both themes and the phone viewport (`?phone=1`) after any visual change.
- **Do** reuse `components/ui/` primitives before writing a new one.

### Don't:
- **Don't** add raw colors, px font sizes or px radii: `src/lib/design/guard.test.ts` fails and only ever allows fewer.
- **Don't** add decorative gradients, glows, side-stripe borders or perpetual animation.
- **Don't** raise the baseline in `src/lib/design/baseline.json`; fix the code.
