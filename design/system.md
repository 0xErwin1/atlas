# Atlas design system (Bolt draft)

> **Status: `apps/web/src/theme/tokens.css` is the uncommitted Bolt draft under review (T0 of `odd/tasks/bolt-styles.md`).** These tokens are not yet shipped or approved; nothing here is the current production system until the user approves the artboards in `design/bolt-styles/`. Synced from `apps/web/src/theme/tokens.css` and `apps/web/src/theme/index.css` (Tailwind `@theme` aliases) and `apps/web/src/theme/base.css`. Dark is the default; light applies under `<html data-theme="light">`.

Token counts: Brand 5, Colors 55, Typography 27, Spacing 6, Heights 15, Shell 8, Borders 5, Radius 4, Chamfer cuts 7, Shadows 3, Opacity 1; light overrides 42.

## Brand
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--brand-accent` | `#1F6B74` | Brand fill under white text | `apps/web/src/theme/tokens.css` |
| `--brand-accent-hover` | `#267C86` | Fill hover | `apps/web/src/theme/tokens.css` |
| `--brand-accent-pressed` | `#164F56` | Fill pressed | `apps/web/src/theme/tokens.css` |
| `--brand-accent-tint` | `#7CCFD8` | Accent as text, ring and wash source on dark | `apps/web/src/theme/tokens.css` |
| `--brand-on-accent` | `#FFFFFF` | Text on accent fill | `apps/web/src/theme/tokens.css` |

## Colors (dark, default)
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--c-desk` | `#050507` | Window desk behind the islands | `apps/web/src/theme/tokens.css` |
| `--c-background` | `#09090B` | Canvas, inputs, code and editor body | `apps/web/src/theme/tokens.css` |
| `--c-panel` | `#100F13` | Island surface | `apps/web/src/theme/tokens.css` |
| `--c-raised` | `#1A181E` | Surface raised above a panel (cards, tabs, menus) | `apps/web/src/theme/tokens.css` |
| `--c-tiles` | `#100F13` | Tile surface | `apps/web/src/theme/tokens.css` |
| `--c-island-edge` | `rgba(255, 255, 255, 0.05)` | Faint island edge (inset 1px) | `apps/web/src/theme/tokens.css` |
| `--c-strong` | `#F7F4F7` | Titles, selected and active text | `apps/web/src/theme/tokens.css` |
| `--c-foreground` | `#C6C3CC` | Body text | `apps/web/src/theme/tokens.css` |
| `--c-muted` | `#8E8996` | Secondary text, icons, section labels | `apps/web/src/theme/tokens.css` |
| `--c-muted-foreground` | `var(--c-muted)` |  | `apps/web/src/theme/tokens.css` |
| `--c-border` | `#232128` | Quiet structure, hairlines | `apps/web/src/theme/tokens.css` |
| `--c-line-2` | `#37333D` | Edge of a control | `apps/web/src/theme/tokens.css` |
| `--c-row-divider` | `#18161B` | Divider between rows | `apps/web/src/theme/tokens.css` |
| `--c-border-strong` | `#77717F` | Table rules, cell edges (3:1 non-text contrast) | `apps/web/src/theme/tokens.css` |
| `--c-hover` | `rgba(255, 255, 255, 0.04)` | Hover wash | `apps/web/src/theme/tokens.css` |
| `--c-alt-row` | `rgba(255, 255, 255, 0.012)` | Alternate row wash | `apps/web/src/theme/tokens.css` |
| `--c-primary` | `var(--brand-accent-tint)` | Accent as text, ring, wash source | `apps/web/src/theme/tokens.css` |
| `--c-primary-hover` | `#9ADBE2` |  | `apps/web/src/theme/tokens.css` |
| `--c-primary-active` | `#5FBCC6` |  | `apps/web/src/theme/tokens.css` |
| `--c-primary-fill` | `var(--brand-accent)` | Solid accent fill (buttons, checked controls) | `apps/web/src/theme/tokens.css` |
| `--c-primary-fill-hover` | `var(--brand-accent-hover)` |  | `apps/web/src/theme/tokens.css` |
| `--c-primary-fill-active` | `var(--brand-accent-pressed)` |  | `apps/web/src/theme/tokens.css` |
| `--c-primary-fg` | `var(--brand-on-accent)` | Text on the solid fill | `apps/web/src/theme/tokens.css` |
| `--c-wash-row` | `color-mix(in srgb, var(--c-primary) 7%, transparent)` | Selected row wash (7%) | `apps/web/src/theme/tokens.css` |
| `--c-wash-item` | `color-mix(in srgb, var(--c-primary) 12%, transparent)` | Selected item wash (12% dark, 14% light) | `apps/web/src/theme/tokens.css` |
| `--c-wash-drop` | `color-mix(in srgb, var(--c-primary) 10%, transparent)` | Drop target wash (10%) | `apps/web/src/theme/tokens.css` |
| `--c-selection` | `#1D262B` | Selected item flattened on the panel | `apps/web/src/theme/tokens.css` |
| `--c-text-selection` | `color-mix(in srgb, var(--c-primary) 25%, transparent)` | Text selection (25%) | `apps/web/src/theme/tokens.css` |
| `--c-list-active` | `var(--c-wash-item)` | Active list item | `apps/web/src/theme/tokens.css` |
| `--c-danger` | `#FF6B5E` | Danger, destructive | `apps/web/src/theme/tokens.css` |
| `--c-success` | `#7BE0A0` | Success, connected | `apps/web/src/theme/tokens.css` |
| `--c-warning` | `#FFC23D` | Warning, unsaved | `apps/web/src/theme/tokens.css` |
| `--c-info` | `#6EA8FF` | Info and wikilinks | `apps/web/src/theme/tokens.css` |
| `--c-on-semantic` | `#09090B` | Text on a solid semantic fill | `apps/web/src/theme/tokens.css` |
| `--c-secondary` | `#1A181E` | Secondary button fill | `apps/web/src/theme/tokens.css` |
| `--c-secondary-hover` | `#26232B` |  | `apps/web/src/theme/tokens.css` |
| `--c-agent` | `#B79CFF` | Agent identity | `apps/web/src/theme/tokens.css` |
| `--c-agent-bg` | `rgba(183, 156, 255, 0.12)` |  | `apps/web/src/theme/tokens.css` |
| `--c-agent-border` | `rgba(183, 156, 255, 0.45)` |  | `apps/web/src/theme/tokens.css` |
| `--c-cyan` | `var(--c-info)` | Cyan swatch moved off the accent hue | `apps/web/src/theme/tokens.css` |
| `--c-chart-5` | `#B79CFF` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-keyword` | `#C678DD` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-string` | `#98C379` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-comment` | `#8E8996` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-number` | `#D19A66` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-function` | `#61AFEF` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-type` | `#E5C07B` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-operator` | `var(--c-primary)` |  | `apps/web/src/theme/tokens.css` |
| `--c-input` | `var(--c-background)` | Input fill | `apps/web/src/theme/tokens.css` |
| `--c-ring` | `var(--c-primary)` | Focus ring | `apps/web/src/theme/tokens.css` |
| `--c-overlay` | `rgba(5, 5, 7, 0.62)` | Scrim behind overlays | `apps/web/src/theme/tokens.css` |
| `--c-scrollbar` | `rgba(198, 195, 204, 0.15)` |  | `apps/web/src/theme/tokens.css` |
| `--c-scrollbar-hover` | `rgba(198, 195, 204, 0.25)` |  | `apps/web/src/theme/tokens.css` |
| `--c-banner-err-bg` | `color-mix(in srgb, var(--c-danger) 12%, transparent)` |  | `apps/web/src/theme/tokens.css` |
| `--c-banner-err-fg` | `var(--c-danger)` |  | `apps/web/src/theme/tokens.css` |

## Colors (light overrides)
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--c-desk` | `#E6E1E9` | Window desk behind the islands | `apps/web/src/theme/tokens.css` |
| `--c-background` | `#F6F4F7` | Canvas, inputs, code and editor body | `apps/web/src/theme/tokens.css` |
| `--c-panel` | `#FFFFFF` | Island surface | `apps/web/src/theme/tokens.css` |
| `--c-raised` | `#EEEAF0` | Surface raised above a panel (cards, tabs, menus) | `apps/web/src/theme/tokens.css` |
| `--c-tiles` | `#FFFFFF` | Tile surface | `apps/web/src/theme/tokens.css` |
| `--c-island-edge` | `rgba(20, 17, 24, 0.06)` | Faint island edge (inset 1px) | `apps/web/src/theme/tokens.css` |
| `--c-strong` | `#141118` | Titles, selected and active text | `apps/web/src/theme/tokens.css` |
| `--c-foreground` | `#3B3740` | Body text | `apps/web/src/theme/tokens.css` |
| `--c-muted` | `#6B6572` | Secondary text, icons, section labels | `apps/web/src/theme/tokens.css` |
| `--c-muted-foreground` | `var(--c-muted)` |  | `apps/web/src/theme/tokens.css` |
| `--c-border` | `#E3DEE6` | Quiet structure, hairlines | `apps/web/src/theme/tokens.css` |
| `--c-line-2` | `#CBC4D1` | Edge of a control | `apps/web/src/theme/tokens.css` |
| `--c-row-divider` | `#F0ECF2` | Divider between rows | `apps/web/src/theme/tokens.css` |
| `--c-border-strong` | `#857F8D` | Table rules, cell edges (3:1 non-text contrast) | `apps/web/src/theme/tokens.css` |
| `--c-hover` | `rgba(20, 17, 24, 0.04)` | Hover wash | `apps/web/src/theme/tokens.css` |
| `--c-alt-row` | `rgba(20, 17, 24, 0.015)` | Alternate row wash | `apps/web/src/theme/tokens.css` |
| `--c-primary` | `var(--brand-accent)` | Accent as text, ring, wash source | `apps/web/src/theme/tokens.css` |
| `--c-primary-hover` | `var(--brand-accent-hover)` |  | `apps/web/src/theme/tokens.css` |
| `--c-primary-active` | `var(--brand-accent-pressed)` |  | `apps/web/src/theme/tokens.css` |
| `--c-wash-item` | `color-mix(in srgb, var(--c-primary) 14%, transparent)` | Selected item wash (12% dark, 14% light) | `apps/web/src/theme/tokens.css` |
| `--c-selection` | `#E0EAEC` | Selected item flattened on the panel | `apps/web/src/theme/tokens.css` |
| `--c-danger` | `#C7362B` | Danger, destructive | `apps/web/src/theme/tokens.css` |
| `--c-success` | `#1C7F45` | Success, connected | `apps/web/src/theme/tokens.css` |
| `--c-warning` | `#B7791F` | Warning, unsaved | `apps/web/src/theme/tokens.css` |
| `--c-info` | `#1F5FD1` | Info and wikilinks | `apps/web/src/theme/tokens.css` |
| `--c-on-semantic` | `#FFFFFF` | Text on a solid semantic fill | `apps/web/src/theme/tokens.css` |
| `--c-secondary` | `#EEEAF0` | Secondary button fill | `apps/web/src/theme/tokens.css` |
| `--c-secondary-hover` | `#E4DFE7` |  | `apps/web/src/theme/tokens.css` |
| `--c-agent` | `#5B4A80` | Agent identity | `apps/web/src/theme/tokens.css` |
| `--c-agent-bg` | `rgba(91, 74, 128, 0.12)` |  | `apps/web/src/theme/tokens.css` |
| `--c-agent-border` | `rgba(91, 74, 128, 0.40)` |  | `apps/web/src/theme/tokens.css` |
| `--c-chart-5` | `#5B4A80` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-keyword` | `#8B2A89` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-string` | `#3F6B24` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-comment` | `#6B6572` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-number` | `#8A5A16` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-function` | `#1F5C8B` |  | `apps/web/src/theme/tokens.css` |
| `--c-syntax-type` | `#7A5210` |  | `apps/web/src/theme/tokens.css` |
| `--c-overlay` | `rgba(30, 20, 35, 0.28)` | Scrim behind overlays | `apps/web/src/theme/tokens.css` |
| `--c-scrollbar` | `rgba(59, 55, 64, 0.22)` |  | `apps/web/src/theme/tokens.css` |
| `--c-scrollbar-hover` | `rgba(59, 55, 64, 0.36)` |  | `apps/web/src/theme/tokens.css` |
| `--c-banner-err-bg` | `color-mix(in srgb, var(--c-danger) 14%, transparent)` |  | `apps/web/src/theme/tokens.css` |

## Typography
Faces: Archivo (UI; one variable file, weight 100-900, width 62-125%), Archivo at `font-stretch: 125%` for display (section labels, expanded caps), JetBrains Mono for data. Self-hosted latin subset in `apps/web/src/assets/fonts/` (OFL texts beside them).
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--font-ui` | `'Archivo', system-ui, sans-serif` | UI text | `apps/web/src/theme/tokens.css` |
| `--font-sans` | `'Archivo', system-ui, sans-serif` |  | `apps/web/src/theme/tokens.css` |
| `--font-display` | `'Archivo', system-ui, sans-serif` | Display type at --stretch-display | `apps/web/src/theme/tokens.css` |
| `--font-mono` | `'JetBrains Mono', ui-monospace, monospace` | Data, ids, counts, key hints | `apps/web/src/theme/tokens.css` |
| `--font-code` | `'JetBrains Mono', ui-monospace, monospace` | Editor code | `apps/web/src/theme/tokens.css` |
| `--stretch-display` | `125%` | font-stretch for section labels and display | `apps/web/src/theme/tokens.css` |
| `--fs-keycap` | `10.5px` | Keycap | `apps/web/src/theme/tokens.css` |
| `--fs-label` | `11px` | Section label | `apps/web/src/theme/tokens.css` |
| `--fs-meta` | `11.5px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-xs` | `12px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-field` | `12.5px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-sm` | `13px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-base` | `13px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-lg` | `15px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-xl` | `18px` |  | `apps/web/src/theme/tokens.css` |
| `--fs-title` | `20px` | Page title | `apps/web/src/theme/tokens.css` |
| `--fw-normal` | `500` |  | `apps/web/src/theme/tokens.css` |
| `--fw-medium` | `600` |  | `apps/web/src/theme/tokens.css` |
| `--fw-semibold` | `700` |  | `apps/web/src/theme/tokens.css` |
| `--fw-bold` | `700` |  | `apps/web/src/theme/tokens.css` |
| `--fw-label` | `800` |  | `apps/web/src/theme/tokens.css` |
| `--lh-tight` | `1.2` |  | `apps/web/src/theme/tokens.css` |
| `--lh-normal` | `1.45` |  | `apps/web/src/theme/tokens.css` |
| `--lh-relaxed` | `1.6` |  | `apps/web/src/theme/tokens.css` |
| `--font-feature-ui` | `normal` |  | `apps/web/src/theme/tokens.css` |
| `--ls-label` | `0.14em` | Uppercase section label tracking | `apps/web/src/theme/tokens.css` |
| `--ls-button` | `0.06em` |  | `apps/web/src/theme/tokens.css` |

## Spacing
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--sp-xs` | `4px` |  | `apps/web/src/theme/tokens.css` |
| `--sp-half` | `6px` |  | `apps/web/src/theme/tokens.css` |
| `--sp-sm` | `8px` |  | `apps/web/src/theme/tokens.css` |
| `--sp-md` | `12px` |  | `apps/web/src/theme/tokens.css` |
| `--sp-lg` | `16px` |  | `apps/web/src/theme/tokens.css` |
| `--sp-xl` | `24px` |  | `apps/web/src/theme/tokens.css` |

## Heights
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--h-row` | `28px` |  | `apps/web/src/theme/tokens.css` |
| `--h-tree-row` | `26px` |  | `apps/web/src/theme/tokens.css` |
| `--h-compact` | `24px` |  | `apps/web/src/theme/tokens.css` |
| `--h-segment` | `26px` |  | `apps/web/src/theme/tokens.css` |
| `--h-header` | `40px` |  | `apps/web/src/theme/tokens.css` |
| `--h-toolbar` | `32px` |  | `apps/web/src/theme/tokens.css` |
| `--h-tab` | `36px` |  | `apps/web/src/theme/tokens.css` |
| `--h-menu-row` | `30px` |  | `apps/web/src/theme/tokens.css` |
| `--h-input` | `30px` |  | `apps/web/src/theme/tokens.css` |
| `--h-button` | `30px` |  | `apps/web/src/theme/tokens.css` |
| `--h-button-lg` | `44px` |  | `apps/web/src/theme/tokens.css` |
| `--h-checkbox` | `16px` |  | `apps/web/src/theme/tokens.css` |
| `--h-icon-sm` | `12px` |  | `apps/web/src/theme/tokens.css` |
| `--h-icon-md` | `15px` |  | `apps/web/src/theme/tokens.css` |
| `--h-icon-lg` | `20px` |  | `apps/web/src/theme/tokens.css` |

## Shell
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--shell-titlebar` | `44px` | Title bar height | `apps/web/src/theme/tokens.css` |
| `--shell-rail` | `46px` | Rail width | `apps/web/src/theme/tokens.css` |
| `--shell-rail-button` | `38px` | Rail button | `apps/web/src/theme/tokens.css` |
| `--shell-sidebar` | `290px` | Sidebar island width | `apps/web/src/theme/tokens.css` |
| `--shell-sidebar-bar` | `46px` | Sidebar header/footer | `apps/web/src/theme/tokens.css` |
| `--shell-statusbar` | `38px` | Status bar height | `apps/web/src/theme/tokens.css` |
| `--shell-status-chip` | `26px` | Status chip height | `apps/web/src/theme/tokens.css` |
| `--shell-gap` | `8px` | Gap between islands | `apps/web/src/theme/tokens.css` |

## Borders
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--bw-thin` | `1px` |  | `apps/web/src/theme/tokens.css` |
| `--bw-emphasis` | `2px` |  | `apps/web/src/theme/tokens.css` |
| `--bw-focus` | `1.5px` |  | `apps/web/src/theme/tokens.css` |
| `--bw-rule` | `2px` |  | `apps/web/src/theme/tokens.css` |
| `--bw-head` | `2px` |  | `apps/web/src/theme/tokens.css` |

## Radius
Bolt draws square corners and cuts them instead; `--r-full` survives for dots, rings and avatars.
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--r-sm` | `0` |  | `apps/web/src/theme/tokens.css` |
| `--r-md` | `0` |  | `apps/web/src/theme/tokens.css` |
| `--r-lg` | `0` |  | `apps/web/src/theme/tokens.css` |
| `--r-full` | `9999px` |  | `apps/web/src/theme/tokens.css` |

## Chamfer
Top-left and bottom-right corners cut at 45 degrees (`clip-path: polygon(c 0, 100% 0, 100% calc(100% - c), calc(100% - c) 100%, 0 100%, 0 c)`). A 1px border on a chamfered box is an inset box-shadow, so the diagonal carries no border; focus rings are drawn inside the shape. Floating overlays take their drop shadow from a wrapper (`filter: drop-shadow`), because a clip-path would clip the box-shadow.
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--cut-keycap` | `4px` | Chamfer: keycap | `apps/web/src/theme/tokens.css` |
| `--cut-control` | `6px` | Chamfer: control, small button | `apps/web/src/theme/tokens.css` |
| `--cut-input` | `8px` | Chamfer: input, card on a board | `apps/web/src/theme/tokens.css` |
| `--cut-button-lg` | `10px` | Chamfer: large button | `apps/web/src/theme/tokens.css` |
| `--cut-overlay` | `12px` | Chamfer: menu, palette | `apps/web/src/theme/tokens.css` |
| `--cut-card` | `14px` | Chamfer: island, card | `apps/web/src/theme/tokens.css` |
| `--cut-modal` | `18px` | Chamfer: modal frame | `apps/web/src/theme/tokens.css` |

## Shadows
Islands separate by layer, not by light; floating overlays get one soft shadow.
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--shadow-md` | `0 4px 8px rgba(0, 0, 0, 0.24)` | Soft menu shadow | `apps/web/src/theme/tokens.css` |
| `--shadow-lg` | `0 18px 40px rgba(0, 0, 0, 0.5)` | Floating overlay shadow | `apps/web/src/theme/tokens.css` |
| `--shadow-ring` | `inset 0 0 0 var(--bw-focus) var(--c-ring)` | Focus ring drawn inside the shape | `apps/web/src/theme/tokens.css` |

## Motion
Source `apps/web/src/theme/base.css`. No motion tokens exist in `tokens.css`.
- Hover transitions: `background 0.12s` (`.atl-dd`), `border-color 0.12s` (`.atl-card`).
- Menu entrance: `atl-menu-in 0.08s ease-out` (opacity 0 to 1, translateY(-3px) scale(0.985) to none).
- Live indicator: `atl-pulse 1.8s ease-in-out infinite` (opacity 1 to 0.4).
- Reduced motion: no `prefers-reduced-motion` rule exists in the theme sources; the artboards add one that disables transitions and animations.

## Opacity
| Token | Value | Usage | Source |
| --- | --- | --- | --- |
| `--opacity-disabled` | `0.45` | Disabled controls | `apps/web/src/theme/tokens.css` |

## Component rules
Rules below come from the token comments, `index.css`/`base.css` and the approved reference values in `odd/tasks/bolt-styles.md`.
- **Layers**: desk behind everything; islands (`--c-panel`) float on it separated by `--shell-gap`; `--c-raised` sits on an island. Islands are chamfered with `--cut-card` and edged with `--c-island-edge`.
- **Shell**: title bar `--shell-titlebar`, rail `--shell-rail` (buttons `--shell-rail-button`), sidebar island `--shell-sidebar`, status bar `--shell-statusbar` with chips `--shell-status-chip` sitting on the desk.
- **Selection**: a selected row or item gets `--c-wash-item` and a `--bw-emphasis` accent bar on its left edge; hover is `--c-hover`; focus is `--shadow-ring` and never reuses the selection wash.
- **Buttons**: height `--h-button` (small `--h-compact`, large `--h-button-lg`); primary is `--c-primary-fill` under `--c-primary-fg`; secondary `--c-secondary`; danger `--c-danger` under `--c-on-semantic`; chamfer `--cut-control` (large `--cut-button-lg`).
- **Inputs**: `--c-input` fill, `--c-line-2` inset edge, height `--h-input`, chamfer `--cut-input`.
- **Keycap**: `--fs-keycap` mono, chamfer `--cut-keycap`.
- **Section label**: `--font-display` at `--stretch-display`, `--fw-label`, `--fs-label`, `--ls-label`, uppercase, `--c-muted` (accent variant uses `--c-primary`).
- **Rows**: row `--h-row`, tree row `--h-tree-row`, menu row `--h-menu-row`, tab `--h-tab`, segment `--h-segment`.
- **Status**: diamond dots in the semantic colours; never colour alone, always a label.
