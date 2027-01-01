# TippleTree brand

## Naming

- The brand name is always written `TippleTree` — capital T, capital T, no
  space. Never "Tippletree" and never "Tipple" on its own as the product name.
- Lowercase `tippletree` is only for prose and code identifiers: config paths
  (`~/.config/tippletree/`), state directories, crate and repo names, and
  environment variables (`TIPPLETREE_DEMO`, `TIPPLETREE_API_KEY`).
- The command and binary are `tipple`, with `tt` as a short alias. Use code
  formatting (`tipple run "…"`) when referring to the command.

| Context | Write | Example |
| --- | --- | --- |
| Prose, headings, UI labels | `TippleTree` | "TippleTree streams the reply" |
| Files, paths, identifiers | `tippletree` | `docs/brand.md`, `.tippletree/commands` |
| Command and binary | `tipple` / `tt` | `tipple models` |
| Environment variables | `TIPPLETREE_*` | `TIPPLETREE_DEMO=1` |

## Files

| File | Use |
| --- | --- |
| `assets/brand/tippletree-logo.svg` | Primary horizontal lockup (mark + wordmark) for light surfaces: README, docs, web |
| `assets/brand/tippletree-icon.svg` | Square icon-only mark: app icon, favicon, avatars, widgets |
| `assets/brand/tippletree-mono.svg` | Monochrome horizontal lockup in Snow on transparent: dark terminals, dark UI |
| `assets/brand/tippletree-terminal.txt` | Terminal mark in plain (no colour) and ANSI 24-bit colour variants |

Every SVG is hand-written. The mark is flat filled shapes in two greens; the
wordmark is live text in a system sans stack, so there are no embedded fonts,
gradients, or rasters. Preview renders are kept with the crew's review renders,
not in this folder.

## Mark construction

- Canopy: six plain circles (light bulbs) in a 1-2-3 cone — one top, two
  middle, three bottom — in Canopy Green. No necks, bases, rays, or outlines.
- Trunk (bark): one short rounded bar in Deep Canopy, held clear of the canopy
  by a visible 14-unit gap so bark and leaves read as separate elements.
- The silhouette is a tree of bulbs — the "tip tree". It stays legible at
  16 px and flattens to a single Snow colour in the monochrome variant.

### How this mark was designed

Built with the logo-design discipline skill (brief → concepts → audit → tests):

- **Brief assumptions**: 256×256 symbol canvas, developer audience, adjectives
  grounded / clever / warm / dependable / botanical; owner constraints (cone
  of plain-circle bulbs on a trunk, green-only palette).
- **Geometry**: 4-unit grid. Bulbs are r = 28 (diameter 56) at centres
  (128,48), (94,103), (162,103), (60,158), (128,158), (196,158): 68-unit
  horizontal pitch (12-unit gaps) and 55-unit row pitch, leaving an 8.7-unit
  diagonal gap between tiers. The trunk is a 20×32 rounded bar (r = 10) at
  y = 200, ending at y = 232; the canopy's lowest edge is y = 186, so a
  14-unit gap separates bark from leaves.
- **Optical corrections**: the mark is lifted 2 units above geometric centre
  (top margin 20, bottom margin 24) so it sits evenly on a baseline; the row
  pitch was opened from 52 to 55 units so adjacent tiers keep a clear gap at
  16 px instead of merging; the bark gap was tuned to 14 units (about 0.9 px
  at 16 px) — the smallest gap that still reads as separation without leaving
  the mark feeling like two unrelated parts.
- **One idea, two greys of green**: the canopy carries the colour; the bark in
  Deep Canopy recedes so the bulbs stay the focus, and everything flattens to
  one colour for reversed/mono use.
- **Tests**: skill `svg_audit.py` reported no issues (100/100, 1 colour, 0
  gradients); 16 px pixel test checked on light and dark; the concept overview
  sheet (kept with the crew's review renders) shows the three built directions
  (A six-bulb cone, B graded cone, C ten-bulb tipi) with A recommended.
- **Deliberate deviation**: the wordmark stays live `<text>` in a system sans
  stack because the owner asked for a system font stack and zero embedded
  fonts, rather than outlined letterforms.

## Wordmark

The lockup sets "TippleTree" in a geometric sans at weight 700 with tight
negative tracking (-0.024em), using the stack:

```
Inter, ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto,
"Helvetica Neue", Arial, sans-serif
```

"Tipple" is Ink and "Tree" is Canopy Green; the monochrome lockup sets the whole
word in Snow. Keep the word on one line and never draw custom letterforms.

## Palette

| Name | Hex | Where |
| --- | --- | --- |
| Canopy Green | `#1F7A4C` | Bulbs of the canopy, "Tree" in the light-surface wordmark |
| Deep Canopy | `#14523B` | Trunk |
| Ink | `#0D1F1A` | "Tipple" in the light-surface wordmark and body text on light surfaces |
| Snow | `#EAF4EE` | Monochrome lockup and text on dark surfaces |

The identity is green-led. There is no orange or terracotta in the brand; do
not add new hues for brand assets.

## Clear space and minimum size

- Clear space: keep at least 24 units (about one bulb diameter, one fifth of
  the mark's height at 256) free on every side of the lockup or icon.
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the icon: 16 px (favicon size; the bulb cone and trunk still
  read as a tree).
- Minimum size for the terminal mark: 17 columns wide; the art is 17 columns by
  8 rows and the TUI shows the text-only splash on narrower panes.

## Terminal art

`assets/brand/tippletree-terminal.txt` holds two sections separated by a blank
line:

- `plain: bulb canopy and bark, no colour` — an eight-line block-art bulb tree
  with a blank row separating canopy from bark, safe on any terminal.
- `ansi: 24-bit two greens` — the same eight lines in Canopy Green with the
  bark in Deep Canopy (`ESC[38;2;31;122;76m` / `ESC[38;2;20;82;59m`), ending
  each row with `ESC[0m`.

Print a section straight to a terminal:

```sh
awk 'BEGIN{RS=""} NR==1' assets/brand/tippletree-terminal.txt | tail -n +2   # plain
awk 'BEGIN{RS=""} NR==2' assets/brand/tippletree-terminal.txt | tail -n +2   # ANSI colour
```

The TUI splash in `part/tui/src/ui.rs` embeds the plain section at compile time
with `include_str!` and paints it in the active theme's accent colour, falling
back to the text-only splash when the transcript pane is narrower than the
mark. Edit the art in the text file and rebuild; no code change is needed.


## TUI palette

The default TUI theme is `tippletree` (Tipple Canopy): Canopy Green
`#1F7A4C` as accent, Deep Canopy `#14523B` for structural chrome and dim
text, Ink `#0D1F1A` background, and Snow `#EAF4EE` foreground. Success,
warning, error, code, selection, diff, focused borders, and status-bar
tokens derive from the same green-family palette. Alternate built-in and
custom themes remain available through `--theme` and `/theme`.
