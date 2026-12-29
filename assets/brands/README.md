# Third-party brands

The files in this folder are trademarks of their owners. They are **not** part of Orbit's MIT
license: they appear only to say which agent is in each tab. Orbit is not made, sponsored or
endorsed by these companies.

| File | What it is | Source | Rules |
| --- | --- | --- | --- |
| `claude-spark.svg` | Claude spark, in clay `#D97757` | Official file `Claude Spark - Clay.svg`, from Anthropic's press kit (`anthropic.com/press-kit`, which downloads from `www-cdn.anthropic.com`), downloaded on December 23, 2026 and used unchanged | <https://www.anthropic.com/legal/trademark-guidelines> |
| `antigravity-arch.svg` | Official Antigravity icon | Official file `favicon.svg` from the product site, <https://antigravity.google/favicon.svg>, downloaded on December 23, 2026 and used unchanged | <https://partnermarketinghub.withgoogle.com/brands/google/branding-guidelines/how-to-show-googles-brand/> |
| `openai-blossom.svg` | OpenAI Blossom, used for Codex | `OpenaiLogoRegularBoundingBox`, from the official package `@openai/apps-sdk-ui` 0.2.2 (MIT, © 2025 OpenAI) | <https://openai.com/brand/> |
| `github-copilot.svg` | Official GitHub Copilot icon | `icons/copilot-24.svg` from the official repository `@primer/octicons` (`github.com/primer/octicons`, MIT, © GitHub), downloaded on December 26, 2026 and used unchanged | <https://github.com/logos> |
| `opencode-mark.svg` | OpenCode geometric "O" mark | Derived from the official mark `packages/identity/mark.svg` and `mark-light.svg` of the official repository `anomalyco/opencode` (MIT), without the background square so it fits the light and dark themes, downloaded on December 26, 2026 | <https://opencode.ai/brand> |
| `qwen-code.png` | Official Qwen Code icon | `packages/chrome-extension/public/icons/icon-128.png` from the official repository `QwenLM/qwen-code` (Apache-2.0, © Qwen Team), resized to 96 px with a transparent background on December 26, 2026 | <https://github.com/QwenLM/qwen-code> |

Checked on December 26, 2026.

## When using them

- **OpenAI:** only to refer to an OpenAI product, in black or white, with clear space around it. No
  tinting with the color of the agent state, cropping or combining with another drawing. Using the
  logo means accepting the rules on the page above.
- **Claude:** Anthropic requires prior permission to use its trademarks and does not allow changing
  color, font or proportions, or suggesting endorsement. The file here is the official one, whole,
  only to identify Claude Code.
- **Antigravity:** Google requires permission to use product icons. Desktop and phone show the
  official logo `antigravity-logo.png` from the same site
  (<https://antigravity.google/assets/image/antigravity-logo.png>, transparent background), resized
  to 96 px and embedded as base64 in `apps/orbit/src/icons.rs` and
  `crates/orbit-relay/web/ui.js`; the `antigravity-arch.svg` in this folder is the official
  `favicon.svg`, kept as the vector source of the same mark.
- No tinting with the color of the agent state, cropping or combining with another drawing. The
  state (waiting, finished) shows as a dot beside it, or as a ring around it on the Orbit map, never
  in the brand color.
- A picture the user picks for an agent (Settings > Appearance) replaces the mark as a whole; the
  files here are never changed or mixed with it.
- When replacing a file, update all three places: this folder, `Brand` (`apps/orbit/src/icons.rs`)
  and `AGENT_MARKS` (`crates/orbit-relay/web/ui.js`), and record the source in the table.
