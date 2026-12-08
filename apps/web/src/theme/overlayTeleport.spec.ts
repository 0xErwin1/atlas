import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Files allowed to declare a fixed-position surface without teleporting it to
 * `<body>`. Each entry must say why the surface can never render inside an island.
 */
const ALLOWED: Record<string, string> = {};

const FIXED = /position:\s*'?fixed|fixed inset-0/;
const TELEPORT = /<Teleport\b[^>]*\bto="body"/;

function vueFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return vueFiles(path);
    return entry.name.endsWith('.vue') ? [path] : [];
  });
}

describe('fixed overlays escape the shell islands', () => {
  const src = resolve(__dirname, '..');
  const offenders = [...vueFiles(join(src, 'components')), ...vueFiles(join(src, 'views'))]
    .map((file) => ({ rel: relative(src, file), text: readFileSync(file, 'utf8') }))
    .filter(({ rel, text }) => FIXED.test(text) && !TELEPORT.test(text) && !(rel in ALLOWED))
    .map(({ rel }) => rel);

  it('wraps every fixed-position overlay in <Teleport to="body">', () => {
    expect(
      offenders,
      'These files declare a fixed-position overlay without <Teleport to="body">. ' +
        'Shell islands use clip-path, which clips fixed descendants to the island and stacks them ' +
        'below sibling islands regardless of z-index. Wrap the overlay root in <Teleport to="body">, ' +
        'or add the file to ALLOWED with the reason it can never render inside an island.',
    ).toEqual([]);
  });
});
