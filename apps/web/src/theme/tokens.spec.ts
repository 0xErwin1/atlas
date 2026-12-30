import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const css = readFileSync(resolve(process.cwd(), 'src/theme/tokens.css'), 'utf8');

/**
 * Reads the custom properties declared inside one top-level rule of
 * `tokens.css`. The file is authored as two flat blocks (`:root` for dark,
 * `:root[data-theme='light']` for light), so a brace-balanced scan from the
 * selector is enough and keeps the test free of a CSS parser dependency.
 */
function declarations(selector: string): Record<string, string> {
  const start = css.indexOf(`${selector} {`);
  expect(start, `missing rule: ${selector}`).toBeGreaterThan(-1);

  const open = css.indexOf('{', start);
  let depth = 0;
  let end = open;
  for (let i = open; i < css.length; i += 1) {
    if (css[i] === '{') depth += 1;
    if (css[i] === '}') {
      depth -= 1;
      if (depth === 0) {
        end = i;
        break;
      }
    }
  }

  const out: Record<string, string> = {};
  for (const match of css.slice(open, end).matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    const [, name, value] = match;
    if (name && value) out[name] = value.trim();
  }
  return out;
}

const darkOwn = declarations(':root');
const lightOwn = declarations(":root[data-theme='light']");
// The light theme overrides colours only; everything else resolves from :root.
const dark = darkOwn;
const light = { ...darkOwn, ...lightOwn };

const baseCss = readFileSync(resolve(process.cwd(), 'src/theme/base.css'), 'utf8');
const indexCss = readFileSync(resolve(process.cwd(), 'src/theme/index.css'), 'utf8');

/** Follows `var(--other)` chains so aliases like `--c-primary` resolve to a hex. */
function token(tokens: Record<string, string>, name: string): string {
  const value = tokens[name];
  if (value === undefined) throw new Error(`missing token: ${name}`);
  const alias = value.match(/^var\((--[\w-]+)\)$/);
  return alias?.[1] ? token(tokens, alias[1]) : value;
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = [1, 3, 5]
    .map((i) => Number.parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [la, lb] = [relativeLuminance(a), relativeLuminance(b)];
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

describe('Bolt palette', () => {
  // [dark, light]
  const expected: Record<string, [string, string]> = {
    '--c-desk': ['#050507', '#E6E1E9'],
    '--c-background': ['#09090B', '#F6F4F7'],
    '--c-panel': ['#100F13', '#FFFFFF'],
    '--c-raised': ['#1A181E', '#EEEAF0'],
    '--c-border': ['#232128', '#E3DEE6'],
    '--c-line-2': ['#37333D', '#CBC4D1'],
    '--c-row-divider': ['#18161B', '#F0ECF2'],
    '--c-strong': ['#F7F4F7', '#141118'],
    '--c-foreground': ['#C6C3CC', '#3B3740'],
    '--c-muted': ['#8E8996', '#6B6572'],
    '--c-success': ['#7BE0A0', '#1C7F45'],
    '--c-info': ['#6EA8FF', '#1F5FD1'],
    '--c-warning': ['#FFC23D', '#B7791F'],
    '--c-danger': ['#FF6B5E', '#C7362B'],
  };

  it.each(Object.entries(expected))('%s', (name, [inDark, inLight]) => {
    expect(token(dark, name)).toBe(inDark);
    expect(token(light, name)).toBe(inLight);
  });

  it('draws the hover wash, island edge and scrim as Bolt specifies', () => {
    expect(dark['--c-hover']).toBe('rgba(255, 255, 255, 0.04)');
    expect(dark['--c-island-edge']).toBe('rgba(255, 255, 255, 0.05)');
    expect(light['--c-island-edge']).toBe('rgba(20, 17, 24, 0.06)');
    expect(dark['--c-overlay']).toBe('rgba(5, 5, 7, 0.62)');
    expect(light['--c-overlay']).toBe('rgba(30, 20, 35, 0.28)');
    expect(dark['--opacity-disabled']).toBe('0.45');
  });

  it('derives the accent washes from the accent text colour', () => {
    expect(dark['--c-wash-row']).toBe('color-mix(in srgb, var(--c-primary) 7%, transparent)');
    expect(dark['--c-wash-item']).toBe('color-mix(in srgb, var(--c-primary) 12%, transparent)');
    expect(light['--c-wash-item']).toBe('color-mix(in srgb, var(--c-primary) 14%, transparent)');
    expect(dark['--c-wash-drop']).toBe('color-mix(in srgb, var(--c-primary) 10%, transparent)');
    expect(dark['--c-text-selection']).toBe('color-mix(in srgb, var(--c-primary) 25%, transparent)');
  });

  it('keeps every semantic colour readable on its own surface', () => {
    for (const [theme, tokens] of [
      ['dark', dark],
      ['light', light],
    ] as const) {
      const background = token(tokens, '--c-background');
      expect(
        contrast(token(tokens, '--c-foreground'), background),
        `${theme} foreground`,
      ).toBeGreaterThanOrEqual(7);
      expect(contrast(token(tokens, '--c-muted'), background), `${theme} muted`).toBeGreaterThanOrEqual(4.5);
      expect(
        contrast(token(tokens, '--c-primary'), background),
        `${theme} primary text`,
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        contrast(token(tokens, '--c-primary-fg'), token(tokens, '--c-primary-fill')),
        `${theme} primary-fg on primary-fill`,
      ).toBeGreaterThanOrEqual(4.5);
      for (const name of ['--c-success', '--c-info', '--c-warning', '--c-danger']) {
        // Bolt's light warning (#B7791F) is a status hue, not body text: it
        // only has to clear the 3:1 non-text threshold.
        expect(contrast(token(tokens, name), background), `${theme} ${name}`).toBeGreaterThanOrEqual(3);
      }
      expect(
        contrast(token(tokens, '--c-on-semantic'), token(tokens, '--c-danger')),
        `${theme} on-semantic on danger`,
      ).toBeGreaterThanOrEqual(4.5);
    }
  });
});

describe('Atlas brand accent', () => {
  it('declares the approved teal accent set', () => {
    expect(dark['--brand-accent']).toBe('#1F6B74');
    expect(dark['--brand-accent-hover']).toBe('#267C86');
    expect(dark['--brand-accent-pressed']).toBe('#164F56');
    expect(dark['--brand-accent-tint']).toBe('#7CCFD8');
    expect(dark['--brand-on-accent']).toBe('#FFFFFF');
  });

  it('uses the tint as accent text on dark and the accent itself on light', () => {
    expect(token(dark, '--c-primary')).toBe('#7CCFD8');
    expect(token(light, '--c-primary')).toBe('#1F6B74');
  });

  it('fills with the accent under on-accent text in both themes', () => {
    for (const tokens of [dark, light]) {
      expect(token(tokens, '--c-primary-fill')).toBe('#1F6B74');
      expect(token(tokens, '--c-primary-fill-hover')).toBe('#267C86');
      expect(token(tokens, '--c-primary-fill-active')).toBe('#164F56');
      expect(token(tokens, '--c-primary-fg')).toBe('#FFFFFF');
    }
  });

  it('moves cyan off the teal hue onto the link blue', () => {
    expect(token(dark, '--c-cyan')).toBe(token(dark, '--c-info'));
    expect(token(light, '--c-cyan')).toBe(token(light, '--c-info'));
  });
});

describe('informative boundaries', () => {
  // `--c-border` and `--c-line-2` draw structure and control edges and stay
  // quiet on purpose. Borders that carry meaning on their own (table rules,
  // cell edges) use `--c-border-strong`, which has to clear the 3:1 WCAG
  // threshold for non-text contrast against every surface it can be drawn on.
  const surfaces = ['--c-background', '--c-panel', '--c-raised', '--c-selection'];

  it.each([
    ['dark', dark],
    ['light', light],
  ])('%s border-strong clears 3:1 on every surface', (_theme, tokens) => {
    const strong = token(tokens, '--c-border-strong');
    for (const surface of surfaces) {
      expect(contrast(strong, token(tokens, surface)), surface).toBeGreaterThanOrEqual(3);
    }
  });
});

describe('Bolt geometry', () => {
  it('removes every radius except the round dots and avatars', () => {
    expect(dark['--r-sm']).toBe('0');
    expect(dark['--r-md']).toBe('0');
    expect(dark['--r-lg']).toBe('0');
    expect(dark['--r-full']).toBe('9999px');
  });

  it('cuts corners with the Bolt chamfer scale', () => {
    expect(dark['--cut-keycap']).toBe('4px');
    expect(dark['--cut-control']).toBe('6px');
    expect(dark['--cut-input']).toBe('8px');
    expect(dark['--cut-button-lg']).toBe('10px');
    expect(dark['--cut-overlay']).toBe('12px');
    expect(dark['--cut-card']).toBe('14px');
    expect(dark['--cut-modal']).toBe('18px');
  });

  it('draws the focus ring inside the box so a chamfer cannot clip it', () => {
    expect(dark['--shadow-ring']).toBe('inset 0 0 0 var(--bw-focus) var(--c-ring)');
    expect(light['--shadow-ring']).toBe(dark['--shadow-ring']);
    expect(dark['--bw-focus']).toBe('1.5px');
  });

  it("keeps floating overlays on Bolt's one soft shadow", () => {
    expect(dark['--shadow-md']).toBe('0 4px 8px rgba(0, 0, 0, 0.24)');
    expect(dark['--shadow-lg']).toBe('0 18px 40px rgba(0, 0, 0, 0.5)');
  });

  it('sizes controls and rows with the Bolt heights', () => {
    const heights: Record<string, string> = {
      '--h-input': '30px',
      '--h-button': '30px',
      '--h-compact': '24px',
      '--h-button-lg': '44px',
      '--h-row': '28px',
      '--h-tree-row': '26px',
      '--h-header': '40px',
      '--h-toolbar': '32px',
      '--h-tab': '36px',
      '--h-menu-row': '30px',
      '--h-segment': '26px',
      '--h-checkbox': '16px',
    };
    for (const [name, value] of Object.entries(heights)) {
      expect(dark[name], name).toBe(value);
    }
  });

  it('sizes the shell as in the Bolt screens', () => {
    expect(dark['--shell-titlebar']).toBe('44px');
    expect(dark['--shell-rail']).toBe('46px');
    expect(dark['--shell-rail-button']).toBe('38px');
    expect(dark['--shell-sidebar']).toBe('290px');
    expect(dark['--shell-sidebar-bar']).toBe('46px');
    expect(dark['--shell-statusbar']).toBe('38px');
    expect(dark['--shell-status-chip']).toBe('26px');
  });
});

describe('Bolt type scale', () => {
  const sizes: [string, string][] = [
    ['--fs-label', '11px'],
    ['--fs-xs', '12px'],
    ['--fs-sm', '13px'],
    ['--fs-base', '13px'],
    ['--fs-lg', '15px'],
    ['--fs-xl', '18px'],
    ['--fs-title', '20px'],
    ['--fs-keycap', '10.5px'],
  ];

  it.each(sizes)('%s', (name, expected) => {
    expect(dark[name]).toBe(expected);
  });

  it('keeps the scale non-decreasing from label to title', () => {
    const px = sizes.slice(0, 7).map(([name]) => Number.parseFloat(token(dark, name)));
    for (let i = 1; i < px.length; i += 1) {
      expect(px[i]).toBeGreaterThanOrEqual(px[i - 1] ?? 0);
    }
  });

  it('tracks expanded uppercase labels at 0.14em in the display width', () => {
    expect(dark['--ls-label']).toBe('0.14em');
    expect(dark['--stretch-display']).toBe('125%');
    expect(dark['--fw-label']).toBe('800');
  });
});

describe('scoped component typography', () => {
  // The type scale lives in the tokens; these seven components used to
  // override it with hardcoded tiny sizes (9–10.5px). Each file is asserted by
  // name so the regression stays targeted instead of a fragile repo-wide regex.
  // The 10.5px keycap size is the `--fs-keycap` token, not a literal.
  const scopedComponents = [
    'components/settings/GroupsPanel.vue',
    'components/share/ShareDialog.vue',
    'components/tareas/SubtaskList.vue',
    'components/tareas/TaskTimelineView.vue',
    'components/notas/BacklinksPanel.vue',
    'components/notas/HistoryPanel.vue',
    'components/notas/WikiLinkSuggest.vue',
  ];

  it.each(scopedComponents)('%s carries no hardcoded tiny font-size literal', (rel) => {
    const source = readFileSync(resolve(process.cwd(), 'src', rel), 'utf8');
    const literals = [...source.matchAll(/font-size:\s*(?:9|10|10\.5)px/g)].map((m) => m[0]);
    expect(literals, `${rel} hardcodes ${literals.join(', ')}`).toEqual([]);
  });
});

describe('typography', () => {
  it("sets body copy at Bolt's medium weight in both themes", () => {
    expect(dark['--fw-normal']).toBe('500');
    expect(dark['--fw-medium']).toBe('600');
    expect(light['--fw-normal']).toBe('500');
  });

  it('reads prose and display in Archivo and data in JetBrains Mono', () => {
    expect(dark['--font-ui']).toContain('Archivo');
    expect(dark['--font-sans']).toContain('Archivo');
    expect(dark['--font-display']).toContain('Archivo');
    expect(dark['--font-mono']).toContain('JetBrains Mono');
    expect(dark['--font-code']).toContain('JetBrains Mono');
  });

  it('reads note bodies in IBM Plex Sans, heavier on dark than on light', () => {
    expect(dark['--font-prose']).toContain('IBM Plex Sans');
    expect(dark['--fw-prose']).toBe('450');
    expect(light['--fw-prose']).toBe('400');
  });

  it('declares IBM Plex Sans as one variable face per subset', () => {
    const faces = [...css.matchAll(/@font-face\s*{[^}]*}/g)].map((m) => m[0]);
    const plex = faces.filter((face) => face.includes("'IBM Plex Sans'"));
    expect(plex).toHaveLength(2);
    for (const face of plex) {
      expect(face).toContain('font-weight: 100 700');
    }
  });

  it('self-hosts every face', () => {
    const faces = [...css.matchAll(/@font-face\s*{[^}]*}/g)].map((m) => m[0]);
    expect(faces.length).toBeGreaterThan(0);
    for (const face of faces) {
      expect(face).toMatch(/src:\s*url\('\.\.\/assets\/fonts\//);
    }
    expect(css).not.toMatch(/https?:\/\//);
  });

  it('declares Archivo with weight and width axes and JetBrains Mono with a weight axis', () => {
    const faces = [...css.matchAll(/@font-face\s*{[^}]*}/g)].map((m) => m[0]);
    const archivo = faces.filter((face) => face.includes("'Archivo'"));
    const mono = faces.filter((face) => face.includes("'JetBrains Mono'"));
    expect(archivo).toHaveLength(1);
    expect(archivo[0]).toContain('font-weight: 100 900');
    expect(archivo[0]).toContain('font-stretch: 62% 125%');
    expect(mono).toHaveLength(1);
    expect(mono[0]).toContain('font-weight: 100 800');
    // Archivo, JetBrains Mono and the two IBM Plex Sans subsets for note bodies.
    expect(faces).toHaveLength(4);
  });

  it('ships a licence beside every font file and no retired face', () => {
    const dir = resolve(process.cwd(), 'src/assets/fonts');
    const files = readdirSync(dir);
    expect(files).toContain('Archivo-OFL.txt');
    expect(files).toContain('JetBrainsMono-OFL.txt');
    expect(files).toContain('IBMPlex-OFL.txt');
    expect(files.filter((f) => /plexmono/i.test(f))).toEqual([]);
    expect(css).not.toMatch(/IBM Plex Mono/);
  });
});

describe('Tailwind theme', () => {
  it.each([
    '--color-desk',
    '--color-strong',
    '--color-line-2',
    '--color-hover',
    '--color-row-divider',
    '--color-island-edge',
    '--color-primary-fill',
    '--color-primary-fill-hover',
    '--color-primary-fill-active',
    '--color-wash-row',
    '--color-wash-item',
    '--color-wash-drop',
    '--color-on-semantic',
    '--font-display',
    '--text-keycap',
    '--text-label',
  ])('exposes %s', (name) => {
    expect(indexCss).toContain(`${name}:`);
  });
});

describe('Bolt utilities', () => {
  it.each([
    'atl-cut-keycap',
    'atl-cut-control',
    'atl-cut-input',
    'atl-cut-button-lg',
    'atl-cut-overlay',
    'atl-cut-card',
    'atl-cut-modal',
  ])('.%s cuts top-left and bottom-right from its token', (cls) => {
    const token = cls.replace('atl-cut-', '--cut-');
    expect(baseCss).toContain(`.${cls} {\n  --atl-cut: var(${token});`);
  });

  it('clips with a 45 degree top-left and bottom-right polygon', () => {
    expect(baseCss).toMatch(
      /clip-path: polygon\(\s*var\(--atl-cut\) 0,\s*100% 0,\s*100% calc\(100% - var\(--atl-cut\)\),\s*calc\(100% - var\(--atl-cut\)\) 100%,\s*0 100%,\s*0 var\(--atl-cut\)\s*\)/,
    );
  });

  it('draws straight edges and diagonals from the shared edge variables', () => {
    expect(baseCss).toMatch(/\.atl-edge \{\s*--atl-edge-color: var\(--c-line-2\);/);
    expect(baseCss).toMatch(/box-shadow: inset 0 0 0 var\(--atl-edge-width\) var\(--atl-edge-color\)/);
    expect(baseCss).toMatch(/--atl-edge-diagonal-tl: linear-gradient\(/);
    expect(baseCss).toMatch(/--atl-edge-diagonal-br: linear-gradient\(/);
    expect(baseCss).toMatch(
      /\.atl-edge:focus-visible[^{]*\{[^}]*--atl-edge-color: var\(--c-ring\);[^}]*--atl-edge-width: var\(--bw-focus\);/,
    );
  });

  it('sets the keycap in mono at the keycap token size', () => {
    expect(baseCss).toMatch(
      /\.atl-kbd \{[^}]*font-family: var\(--font-mono\)[^}]*font-size: var\(--fs-keycap\)/,
    );
  });

  it('sets section labels expanded, uppercase and tracked', () => {
    expect(baseCss).toMatch(
      /\.atl-label \{[^}]*font-stretch: var\(--stretch-display\)[^}]*letter-spacing: var\(--ls-label\)[^}]*text-transform: uppercase/,
    );
    expect(baseCss).toMatch(/\.atl-display \{\s*font-stretch: var\(--stretch-display\)/);
  });

  it('colours scrollbars and text selection from the Bolt tokens', () => {
    expect(baseCss).toContain('scrollbar-color: var(--c-scrollbar) transparent');
    expect(baseCss).toContain('background: var(--c-scrollbar-hover)');
    expect(baseCss).toMatch(/::selection \{\s*background: var\(--c-text-selection\)/);
  });

  it('fills the comment submit button with the accent fill under on-accent text', () => {
    expect(baseCss).toMatch(
      /\.atl-comment-submit \{[^}]*background-color: var\(--c-primary-fill\)[^}]*color: var\(--c-primary-fg\)/,
    );
  });
});
