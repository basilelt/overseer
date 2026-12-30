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
  text-2: "#52525b"
  text-3: "#62626b"
  text-3-dark: "#8a8a94"
  surface-2: "#f4f4f5"
  border: "#e4e4e7"
  border-dark: "#232327"
  text-dark: "#ededef"
  state-input: "#16a34a"
  state-working: "#2563eb"
  state-testing: "#9333ea"
  state-done: "#71717a"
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
  title:
    fontFamily: "Inter, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 600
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
  button:
    backgroundColor: "{colors.bg}"
    textColor: "{colors.text}"
    rounded: "{rounded.base}"
    height: "28px"
    padding: "0 10px"
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.bg}"
    rounded: "{rounded.base}"
    height: "28px"
  icon-button:
    textColor: "{colors.text-2}"
    rounded: "{rounded.base}"
    size: "28px"
  switch:
    backgroundColor: "{colors.surface-2}"
    rounded: "{rounded.lg}"
    width: "34px"
    height: "20px"
  switch-on:
    backgroundColor: "{colors.accent}"
  modal:
    backgroundColor: "{colors.bg}"
    rounded: "{rounded.lg}"
  chip:
    textColor: "{colors.text-2}"
    rounded: "{rounded.xl}"
    height: "22px"
    padding: "0 8px"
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
- **text / text-2 / text-3**: primary, secondary, tertiary text. `--text-3` is `#62626b` light and `#8a8a94` dark (about 5:1 on the surfaces); the previous dark `#63636b` measured 3.3:1 on `--bg` and was raised. Custom palettes alias `--text-3` to `--text-2`. `theme.contrast.test.ts` pins it.

### Accent and state
- **accent** (`--accent`, `--accent-soft`, `--accent-fg`, `--focus`): primary action, selection, focus ring. `--accent-solid` is the fill behind white text: equal to `--accent` in light, a deepened blue in dark where `#3b82f6` with white measures only 3.7:1.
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

### Hierarchy
The steps are deliberately close (12 / 13 / 14 / 16, largest ratio 1.17): Overseer is an Operate-mode tool where density matters more than drama, so the impeccable flat-type-hierarchy advisory is accepted. Hierarchy comes from weight and tone instead of size: titles are 600, labels 500, body 400, section labels are 11px uppercase 600 in `--text-3`, and secondary text steps down to `--text-2` then `--text-3`. A new surface must use at least two of these cues between a heading and its content, never size alone.

### Named Rules
**The Scale Rule.** `font-size` is always `var(--fs-*)`.

## Layout

4px base unit; gaps and paddings are multiples of 2 and 4. Desktop is a sidebar, workspace tabs with split panes and a side panel; phone is a single column with a bottom shell and sheets; tablets use the desktop layout. Phone layout is switched by the `:root.phone` class (`?phone=1` forces it), not by a media query; the only width query is `max-width: 1100px` for narrow desktop windows. Z-index uses the `--z-*` layers in `app.css` (modal 50, popover 60, tour 80, toast 100).

## Elevation & Depth

Tonal layering for in-flow surfaces. `--shadow` (soft drop plus 1px ring) only for menus, popovers, dialogs and toasts. Scrims use `--overlay`.

**Shadow Vocabulary:** `--shadow` light `0 8px 28px rgba(0,0,0,0.12), 0 0 0 1px var(--border)`; dark `0 12px 36px rgba(0,0,0,0.5), 0 0 0 1px var(--border-strong)`. `--overlay` is `rgba(9,9,11,0.32)` light and `rgba(0,0,0,0.5)` dark.

**The Flat Rule.** In-flow rows, cards and panels never carry a shadow; depth is a surface step.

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
- **Switch:** `input.switch` global style, 34x20px track (`--radius-lg`), 14px knob; on = `--accent` fill, indeterminate = half-travel knob; phone enlarges to 48x28px; disabled is 0.45 opacity.
- **Icon buttons:** 28px square, `--radius`, `--text-2` turning `--text` on hover, `.active` sits on `--surface-active`. Phone minimum is 44px (`--touch`).
- **Buttons sizes:** 28px high on desktop (`.btn`), 44px minimum on phone; disabled is 0.5 opacity; hover steps are suppressed under `(hover: none)`.
- **Dashed chip:** workspace-space chips use a 22px height, 1px dashed `--ws-frame-border` and `--radius-xl`, filling on hover.
- **Modal / Menu / Toast:** `components/ui/`; floating layers use `--shadow`.

### Motion

One easing token, `--ease` (140ms `cubic-bezier(0.2, 0, 0, 1)`), for hover, border and background transitions. Menus rise in 160ms (`menu-up`), sheets in 180ms (`sheet-up`); other keyframes are `spin`, `pulse`, `slide-in`, `rise`, `flash`. `prefers-reduced-motion` removes all transitions and animations; a hidden window pauses every animation and an inactive one pauses spinners and pulses.

**The Idle Rule.** Nothing animates unless a state is changing; hidden and inactive windows pause every animation.

## Do's and Don'ts

### Do:
- **Do** read colors, sizes and radii from the tokens in `app/src/app.css`.
- **Do** check both themes and the phone viewport (`?phone=1`) after any visual change.
- **Do** reuse `components/ui/` primitives before writing a new one.
- **Do** pair white text only with `--accent-solid`, never `--accent`, in dark.
- **Do** keep a 44px (`--touch`) target on phone for every control.

### Don't:
- **Don't** add raw colors, px font sizes or px radii: `src/lib/design/guard.test.ts` fails and only ever allows fewer.
- **Don't** add decorative gradients, glows, side-stripe borders or perpetual animation.
- **Don't** raise the baseline in `src/lib/design/baseline.json`; fix the code.
