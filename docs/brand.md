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
| `assets/brand/preview-*.png` | Rasterised previews of the above (`preview-brand-sheet.png` is the overview) |

Every SVG is hand-written. The mark is one solid colour made from rounded
strokes and a circle; the wordmark is live text in a system sans stack, so there
are no embedded fonts, gradients, or rasters.

## Mark construction

- Hub: one small terracotta circle at the centre.
- Rays: twelve evenly spaced rounded spokes (30° apart) radiating from the hub
  in one flat terracotta colour.
- Trunk: the downward spoke is longer than the others, so the crown reads as a
  sunburst canopy over a short trunk — a TippleTree.

The mark is legible at 16 px, needs no outline or ornament, and collapses to a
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
| Tipple Terracotta | `#D97757` | Starburst mark |
| Canopy Green | `#1F7A4C` | "Tree" in the light-surface wordmark |
| Ink | `#0D1F1A` | "Tipple" in the light-surface wordmark and body text on light surfaces |
| Snow | `#EAF4EE` | Monochrome lockup and text on dark surfaces |

The warm terracotta is the mark; green appears only in the wordmark. Do not add
new hues for brand assets.

## Clear space and minimum size

- Clear space: keep at least the length of a short ray (37 units in the
  128-unit icon box, about a quarter of the mark's width) free on every side of
  the lockup or icon.
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the icon: 16 px (favicon size; the starburst and trunk still
  read).
- Minimum size for the terminal mark: 7 columns wide; the art is 7 columns by
  4 rows and the TUI shows the text-only splash on narrower panes.

## Terminal art

`assets/brand/tippletree-terminal.txt` holds two sections separated by a blank
line:

- `plain: starburst sun and trunk, no colour` — a four-line mark using box
  drawing characters and `✳` for the hub. Safe on any terminal.
- `ansi: 24-bit terracotta` — the same four lines in Tipple Terracotta
  (`ESC[38;2;217;119;87m`), ending each row with `ESC[0m`.

Print a section straight to a terminal:

```sh
awk 'BEGIN{RS=""} NR==1' assets/brand/tippletree-terminal.txt | tail -n +2   # plain
awk 'BEGIN{RS=""} NR==2' assets/brand/tippletree-terminal.txt | tail -n +2   # ANSI colour
```

The TUI splash in `part/tui/src/ui.rs` embeds the plain section at compile time
with `include_str!` and paints it in the active theme's accent colour, falling
back to the text-only splash when the transcript pane is narrower than the
mark. Edit the art in the text file and rebuild; no code change is needed.
