# Orbit Custom Themes (TOML)

Orbit supports fully customizable UI and terminal themes stored as `.toml` files inside the `themes/` folder of the application configuration directory:

- **Linux / macOS**: `~/.config/orbit/themes/` (or `$XDG_CONFIG_HOME/orbit/themes/`)
- **Windows**: `%APPDATA%\Orbit\themes\`
- **Custom override**: `$ORBIT_CONFIG_DIR/themes/`

On first launch, if `themes/` does not exist or contains no `.toml` files, Orbit automatically writes all 7 built-in themes into `themes/` so you can inspect, tweak, or duplicate any of them.

## Built-in Themes

| File | Name | Tone | Inspiration |
| --- | --- | --- | --- |
| `orbit-dark.toml` | Orbit Obsidian | Dark | Near-black neutrals + periwinkle accent (default) |
| `orbit-aurora.toml` | Orbit Aurora | Dark | Indigo night surfaces + violet accent |
| `orbit-light.toml` | Orbit Paper | Light | Warm paper surfaces + deep indigo accent |
| `nordic-frost.toml` | Nordic Frost | Dark | Arctic slate & glacier cyan palette |
| `midnight-plum.toml` | Midnight Plum | Dark | Nocturnal plum & pastel violet palette |
| `solar-dusk.toml` | Solar Dusk | Dark | Deep petrol-blue & warm parchment palette |
| `warm-gruv.toml` | Warm Gruv | Dark | Warm charcoal & ochre retro palette |

## Selecting & Hot-Reloading Themes

- **Settings (`Ctrl+,`)**: hover over any theme card for **instant live preview** across the UI and terminal; click to save the selection to `config.toml`.
- **Compare without saving**: hold `Alt` while hovering a theme card to apply it temporarily, even while the theme editor has unsaved changes (the draft is kept). Hold the **Comparar** button to see the previously active theme (works for imported themes picked under *Outros temas*). Releasing restores the active theme; nothing is written to `config.toml`.
- **Command Palette (`Ctrl+K`)**: search for `Tema: <name>` (navigating with arrow keys or hovering also previews live; press `Enter` or click to apply).
- **Hot-Reload**: saving, adding, or removing any `.toml` file inside `themes/` is detected automatically (~1s polling on mtime/size) and applied live without restarting Orbit.
- **Backward Compatibility**: legacy `theme = "dark"` and `theme = "light"` entries in `config.toml` automatically map to `orbit-dark` and `orbit-light`. The IDs did not change when Orbit Dark and Orbit Light were renamed Orbit Obsidian and Orbit Paper: untouched seeded files are upgraded in place and edited files are kept.
- **Orbit Aurora** is offered from memory when `themes/orbit-aurora.toml` is absent; a file with that name overrides it.

## TOML Schema Reference

All color values accept `#rrggbb` or `#rrggbbaa` hex strings (case-insensitive).

```toml
# Required display name shown in Settings and Command Palette (Ctrl+K)
name = "My Custom Theme"

# Optional: "dark" or "light" (inferred from colors.bg luminance when omitted)
appearance = "dark"

[ui]
font = "Inter"      # Optional UI font family (default: "Inter")
radius = 6.0        # Optional base corner radius in px (default: 6.0, range 0.0..=16.0)

[colors]
bg = "#0d0e13"          # Root canvas / window background
sidebar = "#12131a"     # Sidebar, top status bar, modal surfaces
surface = "#191b24"     # Buttons, cards, elevated surfaces
surface_alt = "#222533" # Hovered / alternate surfaces
input = "#0f1017"       # Text inputs and command palette field
# Optional overrides (derived automatically when omitted):
# surface_pressed = "#1d202c"
# divider = "#1e212e"
# border_subtle = "#262938"
# border_strong = "#383d54"
# border_active = "#7c6df2"
# backdrop = "#06070ab8"
# shadow = "#0000009e"

[text]
primary = "#eceef4"
secondary = "#b4b8c8"
muted = "#82889e"

[accent]
base = "#7c6df2"
hover = "#8e81f7"
pressed = "#6858e0"
# Optional overrides (derived for contrast when omitted):
# soft = "#a79bfc"
# on_accent = "#ffffff"

# Optional semantic colors (default to ANSI green / red / yellow when omitted)
[semantic]
success = "#34d399"
danger = "#f87171"
warning = "#f59e0b"
# warning_hover = "#fbbf24"
# warning_pressed = "#d97706"
# on_warning = "#0d0e13"

# Optional terminal overrides (default to colors.bg, text.primary, accent.hover, and tinted bg)
[terminal]
bg = "#0d0e13"
fg = "#eceef4"
cursor = "#8e81f7"
selection_bg = "#2f2a57"

# Required 16-color ANSI terminal palette
[ansi]
black = "#21262d"
red = "#ff7b72"
green = "#3fb950"
yellow = "#d29922"
blue = "#58a6ff"
magenta = "#bc8cff"
cyan = "#39c5cf"
white = "#b1bac4"
bright_black = "#6e7681"
bright_red = "#ffa198"
bright_green = "#56d364"
bright_yellow = "#e3b341"
bright_blue = "#79c0ff"
bright_magenta = "#d2a8ff"
bright_cyan = "#56d4dd"
bright_white = "#f0f6fc"
```
