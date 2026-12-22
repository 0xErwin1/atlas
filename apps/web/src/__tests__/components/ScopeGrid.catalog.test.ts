import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vitest';
import { ALL_SCOPES } from '@/components/settings/ScopeGrid.vue';

// "Full access" sends ALL_SCOPES, so a scope the server adds must reach the grid too.
it('ALL_SCOPES matches the server ApiKeyScope catalog', () => {
  const src = readFileSync(resolve(process.cwd(), '../../crates/atlas_api/src/dtos/mod.rs'), 'utf8');
  const body = src.split('pub enum ApiKeyScope {')[1]?.split('\n}')[0] ?? '';
  const server = [...body.matchAll(/rename = "([^"]+)"/g)].map((m) => m[1]);

  expect(server.length).toBeGreaterThan(0);
  expect([...ALL_SCOPES].sort()).toEqual([...server].sort());
});
