<script setup lang="ts">
/**
 * Says out loud when live updates are not arriving.
 *
 * The broker retries a dropped stream and eventually gives up, and until this
 * existed both of those were silent: the app kept rendering the last data it
 * had and looked exactly as live as before. It shows nothing while the stream
 * is healthy — a permanent "connected" light is noise nobody reads.
 */
import { computed, ref } from 'vue';
import Icon from '@/components/ui/Icon.vue';
import { useLiveUpdates } from '@/composables/useLiveUpdates';
import type { LiveConnectionState } from '@/lib/workspaceLiveUpdates';

/**
 * `alert` (default) renders only while the stream is degraded. `dot` and
 * `chip` always render the state, as the rail diamond and the status-bar chip.
 */
const props = withDefaults(defineProps<{ ws: string; variant?: 'alert' | 'dot' | 'chip' }>(), {
  variant: 'alert',
});

const state = ref<LiveConnectionState>('connected');

useLiveUpdates(
  computed(() => props.ws),
  {
    onEvent: () => undefined,
    onResync: () => undefined,
    onConnectionState: (next) => {
      state.value = next;
    },
  },
);

const label = computed(() => {
  if (state.value === 'connected') return 'Live updates: connected';
  return state.value === 'reconnecting'
    ? 'Reconnecting to live updates…'
    : 'Live updates are offline — this view may be out of date';
});

const chipText = computed(() => {
  if (state.value === 'connected') return 'Connected';
  return state.value === 'reconnecting' ? 'Reconnecting…' : 'Offline';
});

const diamondTone = computed(() => {
  if (state.value === 'connected') return 'ok';
  return state.value === 'reconnecting' ? 'warn' : 'bad';
});

const visible = computed(() => props.variant !== 'alert' || state.value !== 'connected');
</script>

<template>
  <div
    v-if="visible"
    class="atl-live-status"
    :class="[`variant-${variant}`, { offline: state === 'offline' }]"
    role="status"
    :title="label"
    :aria-label="label"
  >
    <template v-if="variant === 'alert'">
      <Icon :name="state === 'offline' ? 'cloud-off' : 'refresh-cw'" :size="14" />
    </template>
    <template v-else>
      <span class="atl-live-diamond" :class="diamondTone" aria-hidden="true" />
      <template v-if="variant === 'chip'">{{ chipText }}</template>
    </template>
  </div>
</template>

<style scoped>
.atl-live-status {
  display: flex;
  align-items: center;
  justify-content: center;
  width: var(--shell-rail-button);
  height: 32px;
  color: var(--c-muted);
}

.atl-live-status.offline {
  color: var(--c-danger);
}

.atl-live-status.variant-dot {
  height: var(--h-compact);
}

.atl-live-status.variant-chip {
  gap: 7px;
  width: auto;
  height: var(--shell-status-chip);
  padding: 0 10px;
  background: color-mix(in srgb, var(--c-panel) 85%, transparent);
  color: var(--c-foreground);
  font-size: var(--fs-xs);
  white-space: nowrap;
  clip-path: polygon(
    var(--cut-control) 0,
    100% 0,
    100% calc(100% - var(--cut-control)),
    calc(100% - var(--cut-control)) 100%,
    0 100%,
    0 var(--cut-control)
  );
}

.atl-live-diamond {
  width: 7px;
  height: 7px;
  flex: none;
  background: var(--c-muted);
  clip-path: polygon(50% 0, 100% 50%, 50% 100%, 0 50%);
}

.atl-live-diamond.ok {
  background: var(--c-success);
}

.atl-live-diamond.warn {
  background: var(--c-warning);
}

.atl-live-diamond.bad {
  background: var(--c-danger);
}
</style>
