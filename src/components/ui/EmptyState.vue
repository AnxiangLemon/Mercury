<template>
  <div class="ui-empty-state" :class="`is-${size}`" role="status">
    <div class="ui-empty-icon" aria-hidden="true">
      <slot name="icon">{{ icon }}</slot>
    </div>
    <div class="ui-empty-title">{{ title }}</div>
    <div v-if="hint" class="ui-empty-hint">{{ hint }}</div>
    <div v-if="$slots.actions" class="ui-empty-actions"><slot name="actions" /></div>
  </div>
</template>

<script setup>
defineProps({
  title: { type: String, required: true },
  hint: { type: String, default: '' },
  icon: { type: String, default: '◇' },
  size: { type: String, default: 'panel' },
})
</script>

<style scoped>
.ui-empty-state {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
  padding: 40px 18px;
  text-align: center;
  color: var(--secondary-text);
}

.ui-empty-state.is-inline { padding: 24px 12px; }
.ui-empty-state.is-page { padding: 72px 20px; }

.ui-empty-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 40px;
  height: 40px;
  margin-bottom: 12px;
  border: 1px solid color-mix(in srgb, var(--primary-color) 28%, var(--divider-color));
  border-radius: 12px;
  color: var(--primary-color);
  font: 600 15px/1 var(--font-sans);
  letter-spacing: 0;
  background: color-mix(in srgb, var(--primary-color) 12%, var(--input-bg, transparent));
  box-shadow: inset 0 1px 0 color-mix(in srgb, #fff 8%, transparent);
}

.ui-empty-title {
  color: var(--editor-text-color);
  font-size: var(--ui-base-font-size);
  font-weight: 600;
  line-height: 1.5;
}

.ui-empty-hint {
  max-width: 440px;
  margin-top: 5px;
  font-size: var(--ui-small-font-size);
  line-height: 1.6;
}

.ui-empty-actions { margin-top: 14px; }
</style>
