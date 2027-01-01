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

Every SVG is hand-written, uses only paths, circles, and rounded rectangles, and
has no external fonts or embedded rasters. The wordmark is drawn as monoline
letter paths, so it renders identically everywhere.

## Mark construction

- Crown: three overlapping discs drawn as one deep-green path.
- Tipple: a warm amber droplet held in the crown, plus two smaller teal drips
  falling either side of the trunk.
- Trunk: a rounded teal bar whose roots are the code brackets `<` and `>`.
- In the monochrome variant the droplet is punched out of the crown with
  `fill-rule="evenodd"` so the mark stays readable with a single ink.

## Palette

| Name | Hex | Where |
| --- | --- | --- |
| Canopy | `#1F7A4C` | Crown of the mark |
| Tipple Teal | `#0FA3A3` | Trunk, roots, falling drips |
| Amber | `#F2A63B` | The droplet in the crown |
| Ink | `#0D1F1A` | Wordmark and text on light surfaces |
| Snow | `#EAF4EE` | Monochrome lockup and text on dark surfaces |

The logo uses the first three; Ink and Snow are ink colours for light and dark
surfaces. Keep to these five for brand assets rather than introducing new
shades.

## Clear space and minimum size

- Clear space: keep at least the height of the amber droplet's bulb (about one
  quarter of the mark height, 40 units in the 160-unit icon box) free on every
  side of the lockup or icon.
- Minimum size for the horizontal lockup: 160 px wide on screen, 32 mm in
  print. Below that, switch to the icon-only mark.
- Minimum size for the icon: 24 px (16 px for a favicon, where the crown and
  droplet still read as a tree).
- Minimum size for the terminal mark: 28 columns wide; the art is 28 columns by
  14 rows and the TUI hides it on narrower panes.

## Terminal art

`assets/brand/tippletree-terminal.txt` holds two sections separated by a blank
line:

- `plain: block characters only, no colour` — the compact mark in `▀ ▄ █`
  half blocks with the amber droplet as negative space. Safe on any terminal.
- `ansi: 24-bit colour half blocks` — the same grid in truecolor with Canopy,
  Tipple Teal, and Amber, ending each row with `ESC[0m`.

Print a section straight to a terminal:

```sh
awk 'BEGIN{RS=""} NR==1' assets/brand/tippletree-terminal.txt | tail -n +2   # plain
awk 'BEGIN{RS=""} NR==2' assets/brand/tippletree-terminal.txt | tail -n +2   # ANSI colour
```

The TUI splash in `part/tui/src/ui.rs` embeds the plain section at compile time
with `include_str!` and paints it in the active theme's accent colour, falling
back to the text-only splash when the transcript pane is narrower than the
mark. Edit the art in the text file and rebuild; no code change is needed.
