<script setup lang="ts">
import Icon from '@/components/ui/Icon.vue';
import Popover from '@/components/ui/Popover.vue';

export interface DropdownOption {
  value: string;
  label: string;
  disabled?: boolean;
  /** Leading icon for the option (and the trigger when selected). */
  icon?: string;
  /** CSS color/token for `icon`; defaults to muted. */
  iconColor?: string;
  /** Leading colored dot, as an alternative to `icon`. */
  dot?: string;
}

const props = withDefaults(
  defineProps<{
    options: DropdownOption[];
    modelValue?: string;
    placeholder?: string;
    disabled?: boolean;
    /** Optional leading icon rendered before the label. */
    icon?: string;
  }>(),
  {
    modelValue: undefined,
    placeholder: 'Select…',
    disabled: false,
    icon: '',
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: string];
  change: [value: string];
}>();

function selectOption(opt: DropdownOption): void {
  if (opt.disabled) return;
  emit('update:modelValue', opt.value);
  emit('change', opt.value);
}

const selectedOption = (): DropdownOption | undefined =>
  props.options.find((o) => o.value === props.modelValue);

const selectedLabel = (): string => selectedOption()?.label ?? props.placeholder;
</script>

<template>
  <Popover placement="bottom-start" role="listbox" teleport>
    <template #trigger="{ open, toggle }">
      <button
        type="button"
        class="atl-dd atl-dd-trigger atl-cut-input"
        :class="{ 'atl-dd-trigger--open': open }"
        :disabled="disabled"
        @click="toggle"
      >
        <Icon
          v-if="selectedOption()?.icon"
          :name="selectedOption()!.icon!"
          :size="13"
          :style="{ color: selectedOption()!.iconColor ?? 'var(--c-muted)', flex: '0 0 auto' }"
        />
        <span
          v-else-if="selectedOption()?.dot"
          class="atl-dd-dot"
          :style="{ background: selectedOption()!.dot }"
        />
        <Icon v-else-if="icon" :name="icon" :size="13" style="color: var(--c-muted); flex: 0 0 auto;" />
        <span>{{ selectedLabel() }}</span>
        <Icon
          name="chevron-down"
          :size="12"
          :style="{
            flex: '0 0 auto',
            color: 'var(--c-muted)',
            transform: open ? 'rotate(180deg)' : 'none',
            transition: 'transform 0.1s',
          }"
        />
      </button>
    </template>

    <template #default="{ close }">
      <!-- The Popover panel is the listbox; the list markup is presentational
           so the options are owned directly by it in the accessibility tree. -->
      <ul role="presentation" style="list-style: none; padding: 4px; min-width: 100%;">
        <li
          v-for="opt in options"
          :key="opt.value"
          role="option"
          :aria-selected="opt.value === modelValue"
          :aria-disabled="opt.disabled"
          class="atl-mi atl-dd-option"
          :class="{ on: opt.value === modelValue, disabled: opt.disabled }"
          @click="selectOption(opt), !opt.disabled && close()"
        >
          <Icon
            v-if="opt.icon"
            :name="opt.icon"
            :size="13"
            :style="{ color: opt.iconColor ?? 'var(--c-muted)', flex: '0 0 auto' }"
          />
          <span
            v-else-if="opt.dot"
            class="atl-dd-dot"
            :style="{ background: opt.dot }"
          />
          {{ opt.label }}
        </li>
      </ul>
    </template>
  </Popover>
</template>

<style scoped>
.atl-dd-trigger {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  height: var(--h-input);
  padding: 0 10px;
  border: none;
  background: var(--c-input);
  box-shadow: inset 0 0 0 var(--bw-thin) var(--c-line-2);
  color: var(--c-strong);
  font-family: var(--font-ui);
  font-size: var(--fs-field);
  font-weight: var(--fw-medium);
  cursor: pointer;
  user-select: none;
}

.atl-dd-trigger:hover:not(:disabled) {
  background: var(--c-input);
}

.atl-dd-trigger--open,
.atl-dd-trigger:focus-visible {
  box-shadow: var(--shadow-ring);
}

.atl-dd-trigger:disabled {
  opacity: var(--opacity-disabled);
  cursor: not-allowed;
}

.atl-dd-option {
  height: var(--h-menu-row);
  padding: 0 14px;
}

/* A status dot is a diamond, as in the status bar. */
.atl-dd-dot {
  flex: 0 0 auto;
  width: 7px;
  height: 7px;
  clip-path: polygon(50% 0, 100% 50%, 50% 100%, 0 50%);
}
</style>
