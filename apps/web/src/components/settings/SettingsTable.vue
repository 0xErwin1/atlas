<script setup lang="ts">
// Settings table shell with an uppercase muted header row.
// The `head` slot provides the header cells and the default slot provides the
// rows (typically ExpandableRow instances). Column widths are owned by the
// caller so the header cells and the row summary cells stay in sync.
</script>

<template>
  <div class="atl-settings-table">
    <div class="atl-settings-head">
      <slot name="head" />
    </div>
    <slot />
  </div>
</template>

<style scoped>
.atl-settings-table {
  overflow: hidden;
}

/* The rule under the head is the one line a reader has to resolve on its own,
   so it uses the strong border; row rules below it are the quiet row divider. */
.atl-settings-head {
  display: flex;
  align-items: center;
  height: 32px;
  padding: 0 12px;
  border-bottom: var(--bw-thin) solid var(--c-border-strong);
  font-stretch: var(--stretch-display);
  font-size: var(--fs-label-sm);
  font-weight: var(--fw-label);
  letter-spacing: var(--ls-label);
  text-transform: uppercase;
  color: var(--c-muted);
}
</style>
