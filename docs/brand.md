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
| `assets/brand/preview-*.png` | Rasterised previews of the above (`preview-brand-sheet.png` is the overview, `preview-candidates.png` the A/B/C selection sheet) |

Every SVG is hand-written. The mark is flat filled shapes in two greens; the
wordmark is live text in a system sans stack, so there are no embedded fonts,
gradients, or rasters.

## Mark construction

- Canopy: six round light bulbs in a 1-2-3 cone (one bulb, two below, three
  below that) in Canopy Green. Each bulb is a circle with a small rounded neck
  at its base, so the cluster reads as bulbs rather than dots.
- Trunk: one short rounded bar in Deep Canopy beneath the cone.
- The silhouette is a tree of bulbs — the "tip tree" / idea tree. Flat, no
  outlines, gradients, or glow; it stays legible at 16 px and collapses to a
  single Snow colour in the monochrome variant.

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
  the mark's height) free on every side of the lockup or icon.
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the icon: 16 px (favicon size; the bulb cone and trunk still
  read as a tree).
- Minimum size for the terminal mark: 14 columns wide; the art is 14 columns by
  7 rows and the TUI shows the text-only splash on narrower panes.

## Terminal art

`assets/brand/tippletree-terminal.txt` holds two sections separated by a blank
line:

- `plain: bulb cone and trunk, no colour` — a seven-line block-art bulb tree,
  safe on any terminal.
- `ansi: 24-bit two greens` — the same seven lines in Canopy Green with the
  trunk in Deep Canopy (`ESC[38;2;31;122;76m` / `ESC[38;2;20;82;59m`), ending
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
