# Study: AA contrast in every theme

Status: applied with option C (recommended). Orbit Dark uses muted `#808389` and secondary `#aeb0b5`; Orbit Light uses muted `#6a6d73` and secondary `#47494e`. Seeded themes the user has not edited are migrated when the app opens.

The test `every_builtin_theme_meets_wcag_aa_for_text_on_all_text_backgrounds` (`crates/orbit-core/src/theme.rs`) requires 4.5:1 for primary, secondary and muted over root, chrome, sidebar, surface and input in every built-in theme. The measurements below are from the original study.

## Summary

- The four third-party themes (Nordic Frost, Midnight Plum, Solar Dusk, Warm Gruv) already pass AA (4.5:1) for muted text on every surface where it appears.
- Orbit Dark and Orbit Light are below AA on purpose: the `text_muted` token (fg-3 of the minimalist layout) measures 3.4 to 3.9 in dark and 2.8 to 3.2 in light.
- I propose three values. Option A is the smallest adjustment that passes on every surface. Option B leaves some margin for small text. Option C passes like A and also adjusts `text_secondary` to keep the visual distance between the three text levels.
- My recommendation is C, because in A and B the light theme's muted ends up almost equal to secondary and the hierarchy disappears.

## How I measured

WCAG 2.x contrast (sRGB relative luminance), with the values resolved by `orbit-core` for each built-in theme. Muted text appears on:

- `bg_root` (content panel, palette, group labels);
- `bg_chrome` (top bar and status bar, through `status_bar_container`);
- `bg_surface` (cards, palette);
- `bg_input` (placeholder and icon of text fields).

`bg_surface_alt` only appears as a button hover background (the text turns `text_primary`), inline code and slider track, so it is not part of the requirement for muted.

## Current measurement

| Theme | muted | root | chrome | surface | input |
|---|---|---|---|---|---|
| Orbit Dark | #6c6f76 | 3.72 | 3.91 | 3.49 | 3.42 |
| Orbit Light | #8d9096 | 3.20 | 2.78 | 3.20 | 2.83 |
| Nordic Frost | #9aa5ba | 5.88 | 5.50 | 4.67 | 6.20 |
| Midnight Plum | #9aa3c4 | 6.32 | 5.92 | 4.93 | 6.71 |
| Solar Dusk | #8ba1a3 | 6.05 | 5.72 | 4.78 | 6.43 |
| Warm Gruv | #a89984 | 5.90 | 5.52 | 4.72 | 6.28 |

The test `all_six_builtin_themes_round_trip_toml_and_meet_contrast_targets` in `crates/orbit-core/src/theme.rs` already requires 4.5 in the four third-party themes and accepts 3.0 only in Orbit Dark and Orbit Light.

## Options

All options move muted toward secondary, without changing hue. The numbers are the worst case among root, chrome, surface and input.

| Option | Orbit Dark | Orbit Light | Worst case, dark | Worst case, light |
|---|---|---|---|---|
| Current | muted #6c6f76 | muted #8d9096 | 3.42 | 2.78 |
| A, minimal | muted #808389 | muted #6a6d73 | 4.53 | 4.51 |
| B, with margin | muted #85878e | muted #65686e | 4.80 | 4.85 |
| C, minimal with hierarchy | muted #808389, secondary #aeb0b5 | muted #6a6d73, secondary #47494e | 4.53 | 4.51 |

Distance between secondary and muted (contrast between the two), which shows how much of the hierarchy survives:

| | Current | A | B | C |
|---|---|---|---|---|
| Orbit Dark | 2.00 | 1.51 | 1.42 | 1.75 |
| Orbit Light | 1.97 | 1.22 | 1.13 | 1.74 |

In option C the light secondary reaches 9.0 over the panel (6.3 before) and the dark one 8.6 (7.4 before). Primary does not change.

### What each option costs

- A: the most discreet change in dark. In light, shortcuts and labels become almost as dark as descriptions.
- B: the same direction as A with about 0.3 of margin, useful because muted is used at 11.5 px (META) and antialiasing lowers perceived contrast. The hierarchy in light gets even flatter.
- C: passes AA like A and keeps three readable levels. It touches two tokens instead of one, so it changes a bit more of the whole screen (descriptions and inactive tabs get lighter in dark and darker in light).

## Previews

The same scene in all of them: the Ctrl+K palette open over the terminal, with shortcuts, group labels, hint footer and status bar in muted. The status bar looks darkened by the palette's modal backdrop.

### Orbit Dark

Current

![Orbit Dark, current](images/contrast-aa/orbit-dark-atual.png)

![Current, detail](images/contrast-aa/orbit-dark-atual-detalhe.png)

Option A

![Orbit Dark, option A](images/contrast-aa/orbit-dark-a.png)

![Option A, detail](images/contrast-aa/orbit-dark-a-detalhe.png)

Option B

![Orbit Dark, option B](images/contrast-aa/orbit-dark-b.png)

![Option B, detail](images/contrast-aa/orbit-dark-b-detalhe.png)

Option C

![Orbit Dark, option C](images/contrast-aa/orbit-dark-c.png)

![Option C, detail](images/contrast-aa/orbit-dark-c-detalhe.png)

### Orbit Light

Current

![Orbit Light, current](images/contrast-aa/orbit-light-atual.png)

![Current, detail](images/contrast-aa/orbit-light-atual-detalhe.png)

Option A

![Orbit Light, option A](images/contrast-aa/orbit-light-a.png)

![Option A, detail](images/contrast-aa/orbit-light-a-detalhe.png)

Option B

![Orbit Light, option B](images/contrast-aa/orbit-light-b.png)

![Option B, detail](images/contrast-aa/orbit-light-b-detalhe.png)

Option C

![Orbit Light, option C](images/contrast-aa/orbit-light-c.png)

![Option C, detail](images/contrast-aa/orbit-light-c-detalhe.png)

## Other findings

- `fg-4` (line numbers and breadcrumb separators) measures 1.8 to 2.1. Separators are decorative and fall outside the text rule. Line numbers carry information; if the goal is strict AA, the way out is to use muted for them and keep fg-4 only for separators. That is a separate decision.
- The Orbit Light accent over chrome measures 4.48, just below 4.5. It only matters where the accent becomes text on the top bar; it can be fixed at the same time by darkening the light accent one step (#4560e6 to #405be0 passes with 4.8).
- Solar Dusk: the accent as text over `bg_surface` measures 4.12. The other third-party themes pass.

## After the choice

1. Change the values in `builtin_orbit_dark` and `builtin_orbit_light` (`crates/orbit-core/src/theme.rs`) and in the `DARK` and `LIGHT` constants of `apps/orbit/src/theme.rs`.
2. Raise the contrast test minimum to 4.5 in every theme and include chrome and input in the check.
3. Migrate already seeded theme files the user has not edited, the same way `legacy_orbit_dark_v1` does today.
4. Full keyboard navigation goes in a separate PR, as requested.
