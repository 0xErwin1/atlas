import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const srcRoot = resolve(process.cwd(), 'src');

function sourceFiles(dir: string): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...sourceFiles(path));
    } else if (entry.isFile() && (entry.name.endsWith('.vue') || entry.name.endsWith('.css'))) {
      files.push(path);
    }
  }
  return files;
}

function isDiamond(coords: string): boolean {
  const points = coords
    .split(',')
    .map((point) => point.trim().replace(/\s+/g, ' '))
    .filter((point) => point !== '');
  const expected = ['50% 0', '100% 50%', '50% 100%', '0 50%'];
  return points.length === 4 && expected.every((point, index) => points[index] === point);
}

function styleBlocks(file: string, source: string): string {
  if (!file.endsWith('.vue')) return source;
  return [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((match) => match[1] ?? '').join('\n');
}

function templateSource(file: string, source: string): string {
  if (!file.endsWith('.vue')) return '';
  return [...source.matchAll(/<template>([\s\S]*?)<\/template>/g)].map((match) => match[1] ?? '').join('\n');
}

function classTokens(tag: string): string[] {
  const tokens: string[] = [];
  for (const match of tag.matchAll(/\bclass\s*=\s*["']([^"']*)["']/g)) {
    tokens.push(...(match[1] ?? '').split(/\s+/).filter((token) => token !== ''));
  }
  for (const match of tag.matchAll(/:class\s*=\s*["']([^"']*)["']/g)) {
    for (const literal of (match[1] ?? '').matchAll(/['"]([^'"]+)['"]/g)) {
      tokens.push(...(literal[1] ?? '').split(/\s+/).filter((token) => token !== ''));
    }
  }
  return tokens;
}

function hasCutClass(text: string): boolean {
  return /atl-cut(?:-|\b)|atl-card\b|atl-gbtn\b|atl-seg\b|atl-comment-btn\b|atl-comment-submit\b|atl-comment-composer\b/.test(
    text,
  );
}

describe('chamfered edges stay joined', () => {
  it('keeps one shared chamfer polygon outside hand-written component copies', () => {
    const violations: string[] = [];
    let sharedPolygons = 0;
    const polygonPattern = /(?:clip-path|clipPath)\s*:\s*(['"]?)polygon\(([^)]*)\)\1/gi;

    for (const path of sourceFiles(srcRoot)) {
      const file = relative(srcRoot, path).replaceAll('\\', '/');
      const source = readFileSync(path, 'utf8');
      for (const match of source.matchAll(polygonPattern)) {
        const coords = match[2] ?? '';
        if (isDiamond(coords)) continue;
        if (file === 'theme/base.css') {
          sharedPolygons += 1;
          continue;
        }
        violations.push(file);
      }
    }

    expect(
      violations,
      'Hand-written chamfer polygon found. Use the shared .atl-cut-* class (atl-cut-keycap/control/input/button-lg/overlay/card/modal) and .atl-edge* classes instead of clip-path: polygon(...).',
    ).toEqual([]);
    expect(
      sharedPolygons,
      'Keep the single shared chamfer polygon inside the .atl-cut-* rule in theme/base.css.',
    ).toBe(1);
  });

  it('keeps rectangular inset edges off chamfered elements', () => {
    const violations: string[] = [];
    const edgePattern = /(?:inset 0 0 0|var\(--shadow-ring\))/;
    const boxShadowPattern = /box-shadow\s*:\s*([^;}]+)/g;

    for (const path of sourceFiles(srcRoot)) {
      const file = relative(srcRoot, path).replaceAll('\\', '/');
      const source = readFileSync(path, 'utf8');
      const template = templateSource(file, source);
      const css = styleBlocks(file, source);
      const cutClasses = new Set<string>();
      const clipClasses = new Set<string>();

      for (const tag of template.matchAll(/<[a-zA-Z][^>]*>/g)) {
        const tagText = tag[0];
        if (!hasCutClass(tagText)) continue;
        if (/(?:box-shadow|boxShadow)\s*:\s*[^;"'\n]*(?:inset 0 0 0|--shadow-ring)/.test(tagText)) {
          violations.push(`${file}: inline inset edge on a chamfered element`);
        }
        for (const token of classTokens(tagText)) {
          cutClasses.add(token);
        }
      }

      for (const rule of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        const selector = rule[1] ?? '';
        const body = rule[2] ?? '';
        if (selector.includes('clip-path') || /(?:clip-path|clipPath)\s*:\s*.*polygon\(/.test(body)) {
          for (const cls of selector.matchAll(/\.([A-Za-z0-9_-]+)/g)) {
            clipClasses.add(cls[1] ?? '');
          }
        }
      }

      for (const rule of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        const selector = rule[1] ?? '';
        const body = rule[2] ?? '';
        if (selector.trimStart().startsWith('@')) continue;
        const shadows = [...body.matchAll(boxShadowPattern)].map((match) => match[1] ?? '');
        if (!shadows.some((value) => edgePattern.test(value))) continue;

        if (file === 'theme/base.css') {
          const usesSharedVars = shadows.some(
            (value) => value.includes('var(--atl-edge-width)') && value.includes('var(--atl-edge-color)'),
          );
          const isGlobalFocus = selector.includes(':focus-visible') && !/\.atl-[A-Za-z0-9_-]+/.test(selector);
          if (usesSharedVars || isGlobalFocus) continue;
          violations.push(`${file}: rectangular inset edge in "${selector.trim()}"`);
          continue;
        }

        const selectorClasses = [...selector.matchAll(/\.([A-Za-z0-9_-]+)/g)].map((match) => match[1] ?? '');
        const targetsCut =
          hasCutClass(selector) ||
          selectorClasses.some((cls) => cutClasses.has(cls) || clipClasses.has(cls)) ||
          body.includes('clip-path');
        if (targetsCut) {
          violations.push(`${file}: rectangular inset edge in "${selector.trim()}"`);
        }
      }
    }

    expect(
      violations,
      'Rectangular inset edge on a chamfered element. Use the shared .atl-edge* classes and set --atl-edge-color / --atl-edge-width instead of box-shadow or var(--shadow-ring).',
    ).toEqual([]);
  });
});
