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
| `assets/brand/tippletree-terminal.txt` | Terminal block-art mark in plain (no colour) and ANSI 24-bit colour variants |
| `assets/brand/preview-*.png` | Rasterised previews of the above (`preview-brand-sheet.png` is the overview) |

Every SVG is hand-written. The mark is three flat shapes with no strokes,
gradients, or filters; the wordmark is live text in a system sans stack, so
there are no embedded fonts or rasters.

## Mark construction

- Crown: one deep-green ellipse.
- Trunk: one rounded deep-green bar.
- Tipple: one amber droplet centred in the crown.
- In the monochrome variant the crown and droplet merge into one solid Snow
  shape with the droplet punched out (`fill-rule="evenodd"`).

The mark works on its own at 16 px and needs no tagline or ornament.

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
| Canopy Green | `#1F7A4C` | Crown, trunk, "Tree" in the wordmark |
| Tipple Amber | `#F0A233` | The droplet in the crown |
| Ink | `#0D1F1A` | "Tipple" in the wordmark and text on light surfaces |
| Snow | `#EAF4EE` | Monochrome lockup and text on dark surfaces |

That is the whole palette: two brand colours plus ink and snow. Do not add new
hues for brand assets.

## Clear space and minimum size

- Clear space: keep at least the width of the trunk (20 units in the 128-unit
  icon box, about one sixth of the mark height) free on every side of the
  lockup or icon.
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the icon: 16 px (favicon size; the crown, droplet, and trunk
  still read).
- Minimum size for the terminal mark: 16 columns wide; the art is 16 columns by
  8 rows and the TUI shows the text-only splash on narrower panes.

## Terminal art

`assets/brand/tippletree-terminal.txt` holds two sections separated by a blank
line:

- `plain: blocks and bullet drop, no colour` — the compact mark in `▀ ▄ █` half
  blocks with the amber droplet drawn as `●`. Safe on any terminal.
- `ansi: 24-bit colour` — the same grid in truecolor with Canopy Green and
  Tipple Amber, ending each row with `ESC[0m`.

Print a section straight to a terminal:

```sh
awk 'BEGIN{RS=""} NR==1' assets/brand/tippletree-terminal.txt | tail -n +2   # plain
awk 'BEGIN{RS=""} NR==2' assets/brand/tippletree-terminal.txt | tail -n +2   # ANSI colour
```

The TUI splash in `part/tui/src/ui.rs` embeds the plain section at compile time
with `include_str!` and paints it in the active theme's accent colour, falling
back to the text-only splash when the transcript pane is narrower than the
mark. Edit the art in the text file and rebuild; no code change is needed.
