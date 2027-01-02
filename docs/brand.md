# Tipple brand

## Naming

- The brand name is always written `Tipple` — capital T, no space. Never
  `TippleTree` or `Tippletree`.
- Lowercase `tippletree` remains for config paths (`~/.config/tippletree/`),
  state directories, and environment variables (`TIPPLETREE_DEMO`,
  `TIPPLETREE_API_KEY`) that have not been renamed yet. Crates are `tipple-*`
  and the repository is `tipplelabs/tippleagent`.
- The command and binary are `tipple`, with `tt` as a short alias. Use code
  formatting (`tipple run "…"`) when referring to the command.

| Context | Write | Example |
| --- | --- | --- |
| Prose, headings, UI labels | `Tipple` | "Tipple streams the reply" |
| Files, paths, identifiers | `tippletree` | `docs/brand.md`, `.tippletree/commands` |
| Command and binary | `tipple` / `tt` | `tipple models` |
| Environment variables | `TIPPLETREE_*` | `TIPPLETREE_DEMO=1` |

## Files

| File | Use |
| --- | --- |
| `assets/brand/tipple-logo.svg` | Primary horizontal lockup (mark + wordmark) for light surfaces: README, docs, web |
| `assets/brand/tipple-mark.svg` | Standalone mark on transparent, Canopy Green drop over Deep Canopy ripples: avatars, loading art, light surfaces |
| `assets/brand/tipple-wordmark.svg` | Standalone wordmark in Ink on transparent: when the mark sits elsewhere on the page |
| `assets/brand/tipple-icon.svg` | App icon and favicon: Snow mark on a rounded Deep Canopy tile |
| `assets/brand/tipple-mono.svg` | One-colour horizontal lockup in Snow on transparent: dark terminals, dark UI |
| `assets/brand/tipple-terminal.txt` | Terminal mark in plain (no colour) and ANSI 24-bit colour variants |

Every SVG is hand-written from geometric paths. The wordmark is drawn as
outlined strokes, not live text, so there are no embedded fonts, gradients, or
rasters. Preview renders are kept with the crew's review renders, not in this
folder.

## Mark construction

- The mark is a single drop falling onto still water — the "tip" and the
  "ripple" of the name. The drop is Canopy Green; the two ripple rings beneath
  it are Deep Canopy, so the drop carries the focus and the whole mark flattens
  to one colour for the monochrome and icon variants.
- **Drop**: 256×256 canvas. Apex at (128, 34); bulb circle centred (128, 104)
  with radius 36 (x 92–164, y 68–140); two cubic shoulders run tangent from the
  apex into the bulb, giving the familiar teardrop taper.
- **Ripples**: two lower-half elliptical arcs sharing the centre (128, 160)
  directly below the drop: inner ring 54×22, outer ring 96×50 (centreline
  radii), both with a 14-unit stroke and round caps. The rings open upward
  toward the drop and step out symmetrically, 206 units across at the widest.
- **Optical corrections**: the drop's visual mass sits above the wider ripple
  base, so the ring pair is pulled tight to the drop (inner ring ends clear the
  bulb by about 13 units) and the mark keeps 34 units above and 39 below on the
  256 canvas, so it sits evenly on a baseline instead of floating low.
- **Legibility**: the drop, the gap, and both rings stay distinct down to
  16 px; the icon variant swaps to a solid tile so it reads on light and dark
  browser chrome alike.

### Icon and lockups

- **Icon / favicon** (`tipple-icon.svg`): a 256×256 rounded square (rx 58) in
  Deep Canopy with the mark in Snow. The corners stay clear of the widget safe
  area and the ring ends never touch the tile edge.
- **Horizontal lockup** (`tipple-logo.svg`, `tipple-mono.svg`): 616×176 canvas.
  The mark is scaled to 0.78 and lifted 14 units, and the wordmark starts at
  x = 196, so the drop's apex lines up with the top of the "t" and the ripples
  hang just below the baseline.

## Wordmark

"tipple" is a custom geometric lowercase drawn as paths: 20-unit strokes with
round caps and joins on a x-height of 56–108, ascender top at 20 and descender
bottom at 140, on a 420×176 canvas. The "i" is a stem and dot, both "p"s are a
stem plus an r-26 circle. The "e" is an r-28 bowl with a 16-unit crossbar; the
bowl arc is open, running from the right end of the bar around to 70° below
the bar, so a wide aperture at the lower right leaves the top and bottom
counters visibly open at 16–24 px. The wordmark is Ink
on light surfaces and Snow on dark surfaces; keep it on one line and never
re-typeset, stretch, or add a drop shadow.

## Palette

| Name | Hex | Where |
| --- | --- | --- |
| Canopy Green | `#1F7A4C` | Drop of the mark, primary accent |
| Deep Canopy | `#14523B` | Ripple rings, icon tile, structural chrome and dim text |
| Ink | `#0D1F1A` | Wordmark and body text on light surfaces; TUI background |
| Snow | `#EAF4EE` | Monochrome lockup, icon mark, text on dark surfaces |

The identity is green-led. There is no orange or terracotta in the brand; do
not add new hues for brand assets.

## Clear space and minimum size

- Clear space: keep at least 24 units free on every side of the lockup, mark,
  or icon (about one third of the drop's width at 256).
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the mark: 32 px on screen. Minimum size for the icon:
  16 px (favicon size; the tile, drop, and rings still read at tab size).
- Minimum size for the terminal mark: 28 columns wide; the art is 28 columns
  by 13 rows and the TUI shows the text-only splash on narrower panes.

## Terminal art

`assets/brand/tipple-terminal.txt` holds two sections separated by a blank
line:

- `plain: block characters only, no colour` — the same drop and ripples as a
  13-line block-art mark, safe on any terminal.
- `ansi: 24-bit colour half blocks` — the same lines in Canopy Green for the
  drop and Deep Canopy for the rings (`ESC[38;2;31;122;76m` /
  `ESC[38;2;20;82;59m`), ending each row with `ESC[0m`.

Print a section straight to a terminal:

```sh
awk 'BEGIN{RS=""} NR==1' assets/brand/tipple-terminal.txt | tail -n +2   # plain
awk 'BEGIN{RS=""} NR==2' assets/brand/tipple-terminal.txt | tail -n +2   # ANSI colour
```

The TUI splash in `part/tui/src/ui.rs` embeds the plain section at compile time
with `include_str!` and paints it in the active theme's accent colour, falling
back to the text-only splash when the transcript pane is narrower than the
mark. Edit the art in the text file and rebuild; no code change is needed.

## TUI palette

The default TUI theme (Tipple Canopy) is led by Canopy Green `#1F7A4C` as
accent, Deep Canopy `#14523B` for structural chrome and dim text, Ink `#0D1F1A`
background, and Snow `#EAF4EE` foreground. Success, warning, error, code,
selection, diff, focused borders, and status-bar tokens derive from the same
green-family palette. Alternate built-in and custom themes remain available
through `--theme` and `/theme`.
