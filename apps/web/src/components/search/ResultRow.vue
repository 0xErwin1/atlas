<script setup lang="ts">
import { computed } from 'vue';
import Avatar from '@/components/ui/Avatar.vue';
import Chip from '@/components/ui/Chip.vue';
import Icon from '@/components/ui/Icon.vue';
import { relativeTime } from '@/lib/relativeTime';
import { sanitizeSnippet } from '@/lib/sanitize';
import type { SearchHitDto } from '@/stores/search';

const props = withDefaults(
  defineProps<{
    hit: SearchHitDto;
    active?: boolean;
  }>(),
  {
    active: false,
  },
);

const isTask = computed(() => props.hit.kind === 'task');

const kindLabel = computed(() => (isTask.value ? 'TASK' : 'NOTE'));

const iconName = computed(() => (isTask.value ? 'tasks' : 'file'));

/**
 * Snippet HTML is sanitized to only allow <mark> before it reaches v-html.
 * sanitizeSnippet strips every other tag, so a malicious snippet (e.g.
 * <img onerror> or <script>) cannot inject anything (REQ-W25).
 */
const safeSnippet = computed(() => (props.hit.snippet ? sanitizeSnippet(props.hit.snippet) : null));

const updatedLabel = computed(() => relativeTime(props.hit.updated_at));

// Search hits carry no author/actor field (SearchHitDto has no `who`/`created_by`),
// so the author box falls back to the result title's initials. There is likewise
// no agent flag on a hit, so the sparkles/agent variant cannot be driven from real
// data and is not shown.
const authorInitials = computed(() => props.hit.title);
</script>

<template>
  <button
    type="button"
    class="atl-result flex w-full text-left items-start"
    data-kind="search-result"
    :data-active="active ? 'true' : 'false'"
    :class="{ on: active }"
    :style="{
      gap: '11px',
      padding: '11px 13px',
      cursor: 'pointer',
      borderBottom: '1px solid var(--c-row-divider)',
    }"
  >
    <Icon
      :name="iconName"
      :size="16"
      :style="{
        color: active ? 'var(--c-primary)' : 'var(--c-muted)',
        flex: '0 0 auto',
        marginTop: '2px',
      }"
    />

    <span class="flex-1 min-w-0">
      <span
        class="block truncate"
        :title="hit.title"
        :style="{
          fontSize: 'var(--fs-sm)',
          fontWeight: 'var(--fw-semibold)',
          color: 'var(--c-strong)',
          marginBottom: '3px',
        }"
      >
        <span
          v-if="isTask && hit.readable_id"
          :style="{ fontFamily: 'var(--font-mono)', color: 'var(--c-muted)', marginRight: '6px' }"
        >{{ hit.readable_id }}</span>{{ hit.title }}
      </span>

      <!-- eslint-disable-next-line vue/no-v-html -- sanitizeSnippet allows only <mark> (REQ-W25) -->
      <span
        v-if="safeSnippet"
        class="block"
        data-testid="snippet"
        :style="{
          fontSize: 'var(--fs-xs)',
          color: 'var(--c-muted)',
          lineHeight: '1.4',
          marginBottom: '6px',
        }"
        v-html="safeSnippet"
      />

      <span class="flex items-center flex-wrap" :style="{ gap: '10px' }">
        <Chip tone="neutral">{{ kindLabel }}</Chip>
        <span
          v-if="hit.project_slug"
          class="flex items-center"
          :style="{ gap: '4px', fontSize: 'var(--fs-xs)', color: 'var(--c-muted)' }"
        >
          <Icon name="folder" :size="12" />
          {{ hit.project_slug }}
        </span>
        <span
          class="flex items-center"
          :style="{ gap: '5px', fontSize: 'var(--fs-xs)', color: 'var(--c-muted)' }"
        >
          <Avatar :name="authorInitials" :size="16" />
          {{ updatedLabel }}
        </span>
      </span>
    </span>
  </button>
</template>

<style scoped>
.atl-result {
  position: relative;
}

.atl-result:hover {
  background: var(--c-hover);
}

.atl-result.on {
  background: var(--c-wash-item);
}

.atl-result.on::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  width: var(--bw-emphasis);
  background: var(--c-primary);
}

.atl-result :deep(mark) {
  background: color-mix(in srgb, var(--c-warning) 25%, transparent);
  color: var(--c-foreground);
  padding: 0 2px;
}
</style>
