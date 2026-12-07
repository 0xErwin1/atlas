<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { BtnVariant } from '@/components/ui/Btn.vue';
import Btn from '@/components/ui/Btn.vue';
import Icon from '@/components/ui/Icon.vue';
import Kbd from '@/components/ui/Kbd.vue';
import { useOverlayEscape } from '@/composables/useOverlayEscape';

export type ConfirmTone = 'danger' | 'warning' | 'primary';

/**
 * A blocking confirmation modal. The parent owns visibility via `open` and reacts
 * to `confirm` / `cancel`. Escape, backdrop, and the close button all cancel, so a
 * dismissal never reads as a confirmation.
 *
 * Verbose by design: beyond the title + consequence (`message`), it can show the
 * exact affected resource (`detail`, mono) and the secondary fallout (`note`),
 * tone-colored to signal destructive (`danger`) vs reversible-but-lossy
 * (`warning`) actions.
 */
const props = withDefaults(
  defineProps<{
    open: boolean;
    title: string;
    message?: string;
    detail?: string;
    detailIcon?: string;
    note?: string;
    confirmLabel?: string;
    cancelLabel?: string;
    confirmIcon?: string;
    icon?: string;
    confirmationText?: string;
    tone?: ConfirmTone;
    /** @deprecated prefer `tone="danger"`; kept for existing call sites. */
    danger?: boolean;
    width?: number;
  }>(),
  {
    confirmLabel: 'Confirm',
    cancelLabel: 'Cancel',
    detailIcon: 'file',
    danger: false,
    width: 440,
  },
);

const emit = defineEmits<{
  confirm: [];
  cancel: [];
}>();

interface ToneStyle {
  accent: string;
  wash: string;
  variant: BtnVariant;
  icon: string;
}

const TONE: Record<ConfirmTone, ToneStyle> = {
  danger: {
    accent: 'var(--c-danger)',
    wash: 'color-mix(in srgb, var(--c-danger) 14%, transparent)',
    variant: 'danger',
    icon: 'trash-2',
  },
  warning: {
    accent: 'var(--c-warning)',
    wash: 'color-mix(in srgb, var(--c-warning) 14%, transparent)',
    variant: 'primary',
    icon: 'triangle-alert',
  },
  primary: {
    accent: 'var(--c-info)',
    wash: 'color-mix(in srgb, var(--c-info) 14%, transparent)',
    variant: 'primary',
    icon: 'info',
  },
};

const tone = computed<ConfirmTone>(() => props.tone ?? (props.danger ? 'danger' : 'primary'));
const toneStyle = computed<ToneStyle>(() => TONE[tone.value]);
const badgeIcon = computed(() => props.icon ?? toneStyle.value.icon);
const confirmationValue = ref('');
const confirmationMatches = computed(
  () => props.confirmationText === undefined || confirmationValue.value === props.confirmationText,
);

watch(
  () => props.open,
  (open) => {
    if (open) confirmationValue.value = '';
  },
);

useOverlayEscape(
  () => props.open,
  () => emit('cancel'),
);
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open"
      class="fixed inset-0 flex items-center justify-center"
      style="background: var(--c-overlay); z-index: 300; padding: 24px;"
      @mousedown.self="emit('cancel')"
    >
      <div class="atl-dialog-float" :style="{ width: `${width}px`, maxWidth: '100%' }">
        <div role="dialog" aria-modal="true" class="atl-dialog-frame atl-cut-modal" style="font-family: var(--font-ui);">
          <div class="atl-dialog-island atl-cut-card">
            <div class="flex items-start" style="gap: 14px; padding: 20px 20px 0;">
              <span
                class="atl-cut-input flex items-center justify-center shrink-0"
                :style="{
                  width: '32px',
                  height: '32px',
                  color: toneStyle.accent,
                  background: toneStyle.wash,
                }"
              >
                <Icon :name="badgeIcon" :size="17" />
              </span>

              <div class="flex-1 min-w-0" style="padding-top: 1px;">
                <h2 style="font-size: var(--fs-lg); font-weight: var(--fw-bold); line-height: 1.3; color: var(--c-strong); margin: 0;">
                  {{ title }}
                </h2>
                <p
                  v-if="message"
                  style="font-size: var(--fs-base); line-height: 1.5; color: var(--c-muted); margin: 6px 0 0;"
                >
                  {{ message }}
                </p>
              </div>

              <button
                type="button"
                data-test="close"
                class="atl-gbtn atl-cut-control shrink-0"
                title="Close"
                aria-label="Close"
                @click="emit('cancel')"
              >
                <Icon name="x" :size="14" />
              </button>
            </div>

            <div
              v-if="detail"
              data-test="detail"
              class="atl-cut-keycap flex items-center"
              style="margin: 12px 20px 0; padding: 0 8px; height: 22px; gap: 6px; align-self: flex-start; width: fit-content; max-width: calc(100% - 40px); background: color-mix(in srgb, var(--c-strong) 10%, transparent); font-family: var(--font-mono); font-size: var(--fs-xs); color: var(--c-foreground); white-space: nowrap; overflow: hidden;"
            >
              <Icon :name="detailIcon" :size="12" style="color: var(--c-muted); flex: 0 0 auto;" />
              <span style="flex: 1; overflow: hidden; text-overflow: ellipsis;">{{ detail }}</span>
            </div>

            <label
              v-if="confirmationText"
              class="flex flex-col"
              style="gap: 6px; margin: 12px 20px 0; font-size: var(--fs-sm); color: var(--c-muted);"
            >
              Type <code style="color: var(--c-strong); font-family: var(--font-mono);">{{ confirmationText }}</code> to confirm
              <input v-model="confirmationValue" class="atl-confirm-input atl-cut-input" autocomplete="off" />
            </label>

            <div
              v-if="note"
              data-test="note"
              class="flex"
              style="gap: 8px; margin: 12px 20px 0; font-size: var(--fs-sm); line-height: 1.5; color: var(--c-muted);"
            >
              <Icon name="triangle-alert" :size="14" :style="{ color: toneStyle.accent, flex: '0 0 auto', marginTop: '1px' }" />
              <span>{{ note }}</span>
            </div>

            <div style="height: 22px;" aria-hidden="true" />
          </div>

          <!-- The footer sits on the desk below the island, as in the design. -->
          <div class="flex justify-end" style="gap: 8px; padding: 10px 0 2px;">
            <Btn variant="secondary" data-test="cancel" @click="emit('cancel')">
              {{ cancelLabel }}
              <template #kbd><Kbd>Esc</Kbd></template>
            </Btn>
            <Btn :variant="toneStyle.variant" data-test="confirm" :disabled="!confirmationMatches" @click="emit('confirm')">
              <Icon v-if="confirmIcon" :name="confirmIcon" :size="14" />
              {{ confirmLabel }}
            </Btn>
          </div>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
/* The soft overlay shadow is a drop-shadow on a wrapper: a shadow on the
   chamfered frame itself would be clipped away with the corners. */
.atl-dialog-float {
  filter: drop-shadow(0 18px 40px rgba(0, 0, 0, 0.5));
}

.atl-dialog-frame {
  padding: 8px;
  background: var(--c-desk);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
}

.atl-dialog-island {
  background: var(--c-panel);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-island-edge);
  overflow: hidden;
}

.atl-confirm-input {
  height: var(--h-input);
  padding: 0 10px;
  border: none;
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  background: var(--c-input);
  color: var(--c-strong);
  font-size: var(--fs-field);
}

.atl-confirm-input:focus-visible {
  box-shadow: var(--shadow-ring);
}
</style>
