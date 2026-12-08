<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue';
import Icon from '@/components/ui/Icon.vue';
import Kbd from '@/components/ui/Kbd.vue';
import SectionLabel from '@/components/ui/SectionLabel.vue';
import { useOverlayEscape } from '@/composables/useOverlayEscape';
import {
  filterLocalActions,
  type LocalAction,
  type LocalActionKind,
  useSearch,
} from '@/composables/useSearch';
import { sanitizeSnippet } from '@/lib/sanitize';
import type { SearchHitDto } from '@/stores/search';

export type PaletteSelection = { type: 'action'; action: LocalAction } | { type: 'hit'; hit: SearchHitDto };

const ACTION_ICONS: Record<LocalActionKind, string> = {
  navigate: 'corner-down-right',
  action: 'plus',
  workspace: 'arrow-right-left',
};

const props = withDefaults(
  defineProps<{
    ws: string;
    open: boolean;
    actions?: LocalAction[];
  }>(),
  {
    actions: () => [],
  },
);

const emit = defineEmits<{
  (e: 'select', payload: PaletteSelection): void;
  (e: 'close'): void;
}>();

type Entry = { kind: 'action'; action: LocalAction } | { kind: 'hit'; hit: SearchHitDto };

const { store, onQueryInput } = useSearch(props.ws);

const inputEl = ref<HTMLInputElement | null>(null);
const activeIndex = ref(0);
const queryText = ref('');

const matchedActions = computed(() => filterLocalActions(props.actions, queryText.value));

const entries = computed<Entry[]>(() => [
  ...matchedActions.value.map((action): Entry => ({ kind: 'action', action })),
  ...store.results.map((hit): Entry => ({ kind: 'hit', hit })),
]);

const hasQuery = computed(() => queryText.value.trim() !== '');
const showEmpty = computed(() => hasQuery.value && entries.value.length === 0 && !store.loading);

const firstActionIndex = computed(() => entries.value.findIndex((e) => e.kind === 'action'));
const firstHitIndex = computed(() => entries.value.findIndex((e) => e.kind === 'hit'));

function hitTag(hit: SearchHitDto): string {
  return hit.kind === 'task' ? (hit.readable_id ?? 'task') : 'note';
}

function onInput(event: Event): void {
  const value = (event.target as HTMLInputElement).value;
  queryText.value = value;
  activeIndex.value = 0;
  onQueryInput(value);
}

function clampActive(): void {
  const max = entries.value.length - 1;
  if (activeIndex.value > max) activeIndex.value = Math.max(0, max);
  if (activeIndex.value < 0) activeIndex.value = 0;
}

function move(delta: number): void {
  const count = entries.value.length;
  if (count === 0) return;
  activeIndex.value = (activeIndex.value + delta + count) % count;
}

function selectEntry(entry: Entry | undefined): void {
  if (entry === undefined) return;
  if (entry.kind === 'action') {
    emit('select', { type: 'action', action: entry.action });
  } else {
    emit('select', { type: 'hit', hit: entry.hit });
  }
}

function onKeydown(event: KeyboardEvent): void {
  switch (event.key) {
    case 'ArrowDown':
      event.preventDefault();
      move(1);
      break;
    case 'ArrowUp':
      event.preventDefault();
      move(-1);
      break;
    case 'Enter':
      event.preventDefault();
      selectEntry(entries.value[activeIndex.value]);
      break;
    case 'Escape':
      event.preventDefault();
      emit('close');
      break;
  }
}

function snippetHtml(hit: SearchHitDto): string {
  return hit.snippet ? sanitizeSnippet(hit.snippet) : '';
}

useOverlayEscape(
  () => props.open,
  () => emit('close'),
);

watch(entries, clampActive);

watch(
  () => props.open,
  (open) => {
    if (open) {
      void nextTick(() => inputEl.value?.focus());
    }
  },
  { immediate: true },
);
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open"
      class="fixed inset-0 flex justify-center"
      :style="{ background: 'var(--c-overlay)', paddingTop: '12vh', zIndex: 70 }"
      data-kind="command-palette"
      @click.self="emit('close')"
    >
      <div class="atl-pal-float w-full">
        <div class="atl-pal atl-cut-overlay flex flex-col w-full">
          <div class="atl-pal-input">
            <Icon name="search" :size="18" :style="{ color: 'var(--c-primary)', flex: '0 0 auto' }" />
            <input
              ref="inputEl"
              type="text"
              placeholder="Search documents, tasks, or jump to…"
              :value="queryText"
              @input="onInput"
              @keydown="onKeydown"
            >
            <span v-if="hasQuery && entries.length > 0" class="atl-pal-count">{{ activeIndex + 1 }} / {{ entries.length }}</span>
            <Kbd>Esc</Kbd>
          </div>

          <div class="flex-1 overflow-y-auto" :style="{ minHeight: 0, padding: '6px 0' }">
            <template v-for="(entry, i) in entries" :key="entry.kind === 'action' ? `a-${entry.action.id}` : `h-${entry.hit.id}`">
              <SectionLabel v-if="i === firstActionIndex" style="padding: 12px 18px 6px;">Actions</SectionLabel>
              <SectionLabel v-if="i === firstHitIndex" style="padding: 12px 18px 6px;">Results</SectionLabel>

              <button
                type="button"
                class="atl-pal-row flex w-full items-center text-left"
                :class="{ on: i === activeIndex }"
                :data-active="i === activeIndex ? 'true' : 'false'"
                @mouseenter="activeIndex = i"
                @click="selectEntry(entry)"
              >
                <template v-if="entry.kind === 'action'">
                  <Icon
                    :name="ACTION_ICONS[entry.action.kind]"
                    :size="15"
                    :style="{ color: i === activeIndex ? 'var(--c-primary)' : 'var(--c-muted)', flex: '0 0 auto' }"
                  />
                  <span :style="{ fontSize: 'var(--fs-sm)', flex: 1 }">
                    {{ entry.action.label }}
                  </span>
                </template>

                <template v-else>
                  <Icon
                    :name="entry.hit.kind === 'task' ? 'square-check-big' : 'file-text'"
                    :size="15"
                    :style="{ color: i === activeIndex ? 'var(--c-primary)' : 'var(--c-muted)', flex: '0 0 auto' }"
                  />
                  <span class="flex-1 min-w-0">
                    <span class="block truncate" :title="entry.hit.title" :style="{ fontSize: 'var(--fs-sm)' }">{{ entry.hit.title }}</span>
                    <!-- eslint-disable-next-line vue/no-v-html -- sanitizeSnippet allows only <mark> (REQ-W25) -->
                    <span
                      v-if="entry.hit.snippet"
                      class="atl-pal-snip block truncate"
                      :style="{ fontSize: 'var(--fs-xs)', color: 'var(--c-muted)', marginTop: '1px' }"
                      v-html="snippetHtml(entry.hit)"
                    />
                  </span>
                  <span
                    :style="{ fontFamily: 'var(--font-mono)', fontSize: 'var(--fs-label)', fontWeight: 'var(--fw-medium)', color: 'var(--c-muted)', flex: '0 0 auto' }"
                  >{{ hitTag(entry.hit) }}</span>
                </template>
              </button>
            </template>

            <div
              v-if="showEmpty"
              :style="{ padding: '24px 18px', textAlign: 'center', fontSize: 'var(--fs-sm)', color: 'var(--c-muted)' }"
            >
              No results for "{{ queryText }}"
            </div>
          </div>

          <div class="atl-pal-foot">
            <span><Kbd>↑↓</Kbd>navigate</span>
            <span><Kbd>↵</Kbd>open</span>
            <span><Kbd>esc</Kbd>close</span>
            <span :style="{ flex: 1 }" />
            <span
              class="atl-cut-keycap"
              :style="{
                gap: '6px',
                height: '22px',
                padding: '0 8px',
                color: 'var(--c-agent)',
                boxShadow: 'inset 0 0 0 1px var(--c-agent-border)',
                background: 'var(--c-agent-bg)',
              }"
            >
              <span class="atl-pulse" :style="{ width: '6px', height: '6px', clipPath: 'polygon(50% 0, 100% 50%, 50% 100%, 0 50%)', background: 'var(--c-agent)', flex: '0 0 auto' }" />
              AI-first
            </span>
          </div>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
/* The soft shadow sits on a wrapper: on the chamfered panel it would be clipped. */
.atl-pal-float {
  max-width: 640px;
  filter: drop-shadow(0 18px 40px rgba(0, 0, 0, 0.5));
}

.atl-pal {
  max-height: 60vh;
  background: var(--c-panel);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
}

.atl-pal-input {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 56px;
  padding: 0 18px;
  border-bottom: 1px solid var(--c-border);
}

.atl-pal-input input {
  flex: 1;
  min-width: 0;
  background: transparent;
  border: none;
  outline: none;
  color: var(--c-strong);
  font-family: var(--font-ui);
  font-size: var(--fs-lg);
}

.atl-pal-input input:focus-visible {
  box-shadow: none;
}

.atl-pal-input input::placeholder {
  color: var(--c-muted);
}

.atl-pal-count {
  font-family: var(--font-mono);
  font-size: var(--fs-label);
  font-weight: var(--fw-medium);
  color: var(--c-muted);
}

.atl-pal-row {
  position: relative;
  gap: 12px;
  min-height: 38px;
  padding: 0 18px;
  border: none;
  background: transparent;
  color: var(--c-foreground);
  cursor: pointer;
}

.atl-pal-row.on {
  background: var(--c-wash-item);
  color: var(--c-strong);
}

.atl-pal-row.on::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0;
  width: var(--bw-emphasis);
  background: var(--c-primary);
}

.atl-pal-foot {
  display: flex;
  align-items: center;
  gap: 16px;
  height: 40px;
  padding: 0 18px;
  border-top: 1px solid var(--c-border);
  font-size: var(--fs-xs);
  color: var(--c-muted);
}

.atl-pal-foot > span {
  display: inline-flex;
  align-items: center;
  gap: 7px;
}

.atl-pal-snip :deep(mark) {
  background: color-mix(in srgb, var(--c-warning) 25%, transparent);
  color: var(--c-strong);
  padding: 0 2px;
}
</style>
