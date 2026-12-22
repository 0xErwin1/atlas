<script lang="ts">
export interface WorkspaceRef {
  slug: string;
  name: string;
}

export interface RoleOption {
  value: string;
  label: string;
}

/**
 * Runs `assign` for each slug in turn, never stopping at a failure, and returns
 * the message naming the workspaces that failed, or null when all succeeded.
 * `errorOf` is read right after a failure because the next call resets it.
 */
export async function assignEach(
  slugs: string[],
  workspaces: WorkspaceRef[],
  assign: (slug: string) => Promise<boolean>,
  errorOf: () => string | null,
): Promise<string | null> {
  const failed: string[] = [];
  let hint: string | null = null;

  for (const slug of slugs) {
    if (await assign(slug)) continue;

    failed.push(workspaces.find((w) => w.slug === slug)?.name ?? slug);
    hint ??= errorOf();
  }

  if (failed.length === 0) return null;

  const message = `Couldn't update access for ${failed.join(', ')}`;
  return hint === null ? message : `${message}: ${hint}`;
}
</script>

<script setup lang="ts">
import { computed, ref } from 'vue';
import Btn from '@/components/ui/Btn.vue';
import ConfirmDialog from '@/components/ui/ConfirmDialog.vue';
import Dropdown, { type DropdownOption } from '@/components/ui/Dropdown.vue';
import Icon from '@/components/ui/Icon.vue';
import SquareCheckbox from '@/components/ui/SquareCheckbox.vue';

/**
 * Inline editor that assigns a principal's role across a fixed list of
 * workspaces, addressing each by slug so the active workspace never has to
 * switch. The parent owns the data: `roles` is the current `slug -> role`
 * lookup and the component emits `assign` / `assignMany` / `remove` for the
 * parent to persist. The bulk selection is cleared as soon as it is emitted.
 *
 * Removing access (role -> None) is gated behind a confirmation here so the
 * destructive intent is explained before the parent acts; assigning or changing
 * a role emits straight away.
 */
const props = withDefaults(
  defineProps<{
    workspaces: WorkspaceRef[];
    roles: Record<string, string>;
    options: RoleOption[];
    noAccessLabel?: string;
  }>(),
  {
    noAccessLabel: 'None',
  },
);

const emit = defineEmits<{
  assign: [slug: string, role: string];
  assignMany: [slugs: string[], role: string];
  remove: [slug: string];
}>();

const NONE = '';

const removeTarget = ref<WorkspaceRef | null>(null);

/**
 * The "None" entry (remove access) followed by the assignable roles. The
 * displayed value is driven entirely by `:model-value`, so selecting None never
 * changes the control optimistically — it only opens the remove confirmation.
 */
const roleOptions = computed<DropdownOption[]>(() => [
  { value: NONE, label: props.noAccessLabel },
  ...props.options,
]);

const selected = ref(new Set<string>());
const bulkRole = ref(NONE);

const selectedSlugs = computed(() =>
  props.workspaces.filter((w) => selected.value.has(w.slug)).map((w) => w.slug),
);

const allSelected = computed(() => selectedSlugs.value.length === props.workspaces.length);

function setSelected(slug: string, on: boolean): void {
  const next = new Set(selected.value);

  if (on) next.add(slug);
  else next.delete(slug);

  selected.value = next;
}

function setAllSelected(on: boolean): void {
  selected.value = new Set(on ? props.workspaces.map((w) => w.slug) : []);
}

function applyBulk(): void {
  if (selectedSlugs.value.length === 0 || bulkRole.value === NONE) return;

  emit('assignMany', selectedSlugs.value, bulkRole.value);
  selected.value = new Set();
}

function roleOf(slug: string): string {
  return props.roles[slug] ?? NONE;
}

function onChange(ws: WorkspaceRef, next: string): void {
  const current = roleOf(ws.slug);
  if (next === current) return;

  if (next === NONE) {
    removeTarget.value = ws;
    return;
  }

  emit('assign', ws.slug, next);
}

function confirmRemove(): void {
  const target = removeTarget.value;
  removeTarget.value = null;
  if (target === null) return;

  emit('remove', target.slug);
}

function cancelRemove(): void {
  removeTarget.value = null;
}
</script>

<template>
  <div>
    <div v-if="workspaces.length === 0" class="atl-wsa-empty">
      <Icon name="building-2" :size="13" style="color: var(--c-muted);" />
      <span>No workspaces to assign yet.</span>
    </div>

    <div v-else class="atl-wsa-list">
      <div class="atl-wsa-bulk">
        <label class="atl-wsa-select-all">
          <SquareCheckbox
            data-wsa-select-all
            :model-value="allSelected"
            label="Select all workspaces"
            @update:model-value="setAllSelected"
          />
          Select all
        </label>
        <div data-wsa-bulk-role>
          <Dropdown v-model="bulkRole" :options="options" placeholder="Role…" />
        </div>
        <Btn
          variant="secondary"
          size="sm"
          :disabled="selectedSlugs.length === 0 || bulkRole === NONE"
          @click="applyBulk"
        >
          Apply to {{ selectedSlugs.length }}
        </Btn>
      </div>

      <div v-for="ws in workspaces" :key="ws.slug" class="atl-wsa-row" data-wsa-row>
        <SquareCheckbox
          :model-value="selected.has(ws.slug)"
          :label="`Select ${ws.name}`"
          @update:model-value="(on) => setSelected(ws.slug, on)"
        />
        <Icon name="building-2" :size="13" style="color: var(--c-muted); flex: 0 0 auto;" />
        <span class="atl-wsa-name">{{ ws.name }}</span>

        <div class="atl-wsa-control" data-wsa-role>
          <Dropdown
            :options="roleOptions"
            :model-value="roleOf(ws.slug)"
            @change="(value) => onChange(ws, value)"
          />
        </div>
      </div>
    </div>

    <ConfirmDialog
      :open="removeTarget !== null"
      tone="danger"
      title="Remove workspace access?"
      :message="
        removeTarget
          ? `They lose access to ${removeTarget.name} and everything in it until re-added.`
          : undefined
      "
      :detail="removeTarget ? removeTarget.name : undefined"
      detail-icon="building-2"
      confirm-label="Remove access"
      confirm-icon="user-minus"
      @confirm="confirmRemove"
      @cancel="cancelRemove"
    />
  </div>
</template>

<style scoped>
.atl-wsa-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.atl-wsa-row {
  display: flex;
  align-items: center;
  gap: 7px;
  min-height: 32px;
  padding: 4px 6px;
}

.atl-wsa-bulk {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 0 6px 4px;
  border-bottom: 1px solid var(--c-border);
}

.atl-wsa-select-all {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-right: auto;
  font-size: var(--fs-sm);
  color: var(--c-muted);
  cursor: pointer;
}

.atl-wsa-row:hover {
  background: var(--c-raised);
}

.atl-wsa-name {
  flex: 1;
  min-width: 0;
  font-size: var(--fs-base);
  color: var(--c-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.atl-wsa-control {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
}

.atl-wsa-empty {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: var(--fs-sm);
  color: var(--c-muted);
  padding: 4px 0;
}
</style>
