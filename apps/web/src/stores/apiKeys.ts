import { defineStore } from 'pinia';
import { ref } from 'vue';
import { custos } from '@/api';
import type { components } from '@/api/generated/custos.d.ts';
import { errorHint } from '@/lib/apiError';
import { collectPaged } from '@/lib/pagination';

export type ApiKeyDto = components['schemas']['ApiKeyDto'];
export type ApiKeyScope = components['schemas']['ApiKeyScope'];
export type ApiKeyCreated = components['schemas']['ApiKeyCreated'];
export type ApiKeyGrantDto = components['schemas']['ApiKeyGrantDto'];
export type CreatePersonalApiKeyRequest = components['schemas']['CreatePersonalApiKeyRequest'];
export type InitialGrantRequest = components['schemas']['InitialGrantRequest'];

/**
 * The two key families replaced `/api-keys` (v2-e4-s3b): personal keys live
 * under `/personal-api-keys`, agent keys under `/agent-api-keys`. The family
 * for a key-addressed operation comes from the key's own `key_kind` — the
 * same field that tells the two kinds apart on read. The per-family path
 * sets are spelled out in full so every literal is a real document key.
 */
const PERSONAL_PATHS = {
  key: '/api/v2/custos/personal-api-keys/{key_id}',
  grants: '/api/v2/custos/personal-api-keys/{key_id}/grants',
  grant: '/api/v2/custos/personal-api-keys/{key_id}/grants/{grant_id}',
} as const;

const AGENT_PATHS = {
  key: '/api/v2/custos/agent-api-keys/{key_id}',
  grants: '/api/v2/custos/agent-api-keys/{key_id}/grants',
  grant: '/api/v2/custos/agent-api-keys/{key_id}/grants/{grant_id}',
} as const;

type FamilyPaths = {
  key: '/api/v2/custos/personal-api-keys/{key_id}' | '/api/v2/custos/agent-api-keys/{key_id}';
  grants:
    | '/api/v2/custos/personal-api-keys/{key_id}/grants'
    | '/api/v2/custos/agent-api-keys/{key_id}/grants';
  grant:
    | '/api/v2/custos/personal-api-keys/{key_id}/grants/{grant_id}'
    | '/api/v2/custos/agent-api-keys/{key_id}/grants/{grant_id}';
};

function pathsFor(key: ApiKeyDto | undefined): FamilyPaths {
  return key?.key_kind === 'agent' ? AGENT_PATHS : PERSONAL_PATHS;
}

export const useApiKeysStore = defineStore('apiKeys', () => {
  const keys = ref<ApiKeyDto[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);

  async function loadKeys(): Promise<void> {
    loading.value = true;
    error.value = null;

    try {
      const personal = await collectPaged<ApiKeyDto>((cursor) =>
        custos.GET('/api/v2/custos/personal-api-keys', {
          params: { query: { limit: 200, ...(cursor !== undefined ? { cursor } : {}) } },
        }),
      );
      const agent = await collectPaged<ApiKeyDto>((cursor) =>
        custos.GET('/api/v2/custos/agent-api-keys', {
          params: { query: { limit: 200, ...(cursor !== undefined ? { cursor } : {}) } },
        }),
      );

      if (personal.error !== undefined || agent.error !== undefined) {
        error.value =
          personal.error !== undefined
            ? errorHint(personal.error, 'Failed to load API keys')
            : errorHint(agent.error, 'Failed to load API keys');
        keys.value = [];
        return;
      }

      keys.value = [...personal.items, ...agent.items].filter((k) => k.revoked_at == null);
    } catch {
      error.value = "Can't reach the server";
      keys.value = [];
    } finally {
      loading.value = false;
    }
  }

  async function createKey(req: CreatePersonalApiKeyRequest): Promise<ApiKeyCreated | null> {
    error.value = null;

    try {
      const { data, error: e } = await custos.POST('/api/v2/custos/personal-api-keys', {
        body: req,
      });

      if (e || !data) {
        error.value = errorHint(e, 'Failed to create API key');
        return null;
      }

      return data;
    } catch {
      error.value = "Can't reach the server";
      return null;
    }
  }

  async function setKeyGlobal(keyId: string, isGlobal: boolean): Promise<boolean> {
    error.value = null;

    try {
      const { data, error: e } = await custos.PATCH(pathsFor(keys.value.find((k) => k.id === keyId)).key, {
        params: { path: { key_id: keyId } },
        body: { is_global: isGlobal },
      });

      if (e || !data) {
        error.value = errorHint(e, 'Failed to update API key');
        return false;
      }

      const existing = keys.value.find((k) => k.id === keyId);
      if (existing !== undefined) {
        existing.is_global = data.is_global;
      }

      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  /**
   * Replaces the key's full capability scope set. The PATCH sends the entire
   * selection (not a delta); on success the server-canonical scope list is
   * reflected onto the local key. Mirrors `setKeyGlobal`: sets `error` and
   * returns false on failure, leaving local state unchanged.
   */
  async function setKeyScopes(keyId: string, scopes: ApiKeyScope[]): Promise<boolean> {
    error.value = null;

    try {
      const { data, error: e } = await custos.PATCH(pathsFor(keys.value.find((k) => k.id === keyId)).key, {
        params: { path: { key_id: keyId } },
        body: { scopes },
      });

      if (e || !data) {
        error.value = errorHint(e, 'Failed to update API key');
        return false;
      }

      const existing = keys.value.find((k) => k.id === keyId);
      if (existing !== undefined) {
        existing.scopes = data.scopes;
      }

      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  /** Sets global reach and the given scopes in a single PATCH. */
  async function setKeyFullAccess(keyId: string, scopes: ApiKeyScope[]): Promise<boolean> {
    error.value = null;

    try {
      const { data, error: e } = await custos.PATCH(pathsFor(keys.value.find((k) => k.id === keyId)).key, {
        params: { path: { key_id: keyId } },
        body: { is_global: true, scopes },
      });

      if (e || !data) {
        error.value = errorHint(e, 'Failed to update API key');
        return false;
      }

      const existing = keys.value.find((k) => k.id === keyId);
      if (existing !== undefined) {
        existing.is_global = data.is_global;
        existing.scopes = data.scopes;
      }

      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  async function revokeKey(id: string): Promise<boolean> {
    error.value = null;

    try {
      const { error: e } = await custos.DELETE(pathsFor(keys.value.find((k) => k.id === id)).key, {
        params: { path: { key_id: id } },
      });

      if (e) {
        error.value = errorHint(e, 'Failed to revoke API key');
        return false;
      }

      keys.value = keys.value.filter((k) => k.id !== id);
      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  async function loadKeyGrants(keyId: string): Promise<ApiKeyGrantDto[] | null> {
    error.value = null;

    try {
      const { data, error: e } = await custos.GET(pathsFor(keys.value.find((k) => k.id === keyId)).grants, {
        params: { path: { key_id: keyId } },
      });

      if (e || !data) {
        error.value = errorHint(e, 'Failed to load key grants');
        return null;
      }

      return data;
    } catch {
      error.value = "Can't reach the server";
      return null;
    }
  }

  /**
   * Grants (or upserts) a workspace-scope role for this key in the given
   * workspace. The grants endpoint is idempotent on the (principal, resource)
   * pair, so the same call both creates and updates a role. The caller reloads
   * the key's grants on success. Sets `error` and returns false on failure.
   */
  async function setKeyWorkspaceRole(keyId: string, slug: string, role: string): Promise<boolean> {
    error.value = null;

    try {
      const { error: e } = await custos.POST('/api/v2/custos/workspaces/{ws}/grants', {
        params: { path: { ws: slug } },
        body: { principal: { type: 'api_key', id: keyId }, role },
      });

      if (e) {
        error.value = errorHint(e, 'Failed to grant access');
        return false;
      }

      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  async function revokeKeyGrant(keyId: string, grantId: string): Promise<boolean> {
    error.value = null;

    try {
      const { error: e } = await custos.DELETE(pathsFor(keys.value.find((k) => k.id === keyId)).grant, {
        params: { path: { key_id: keyId, grant_id: grantId } },
      });

      if (e) {
        error.value = errorHint(e, 'Failed to revoke grant');
        return false;
      }

      return true;
    } catch {
      error.value = "Can't reach the server";
      return false;
    }
  }

  return {
    keys,
    loading,
    error,
    loadKeys,
    createKey,
    setKeyGlobal,
    setKeyScopes,
    setKeyFullAccess,
    revokeKey,
    loadKeyGrants,
    setKeyWorkspaceRole,
    revokeKeyGrant,
  };
});
