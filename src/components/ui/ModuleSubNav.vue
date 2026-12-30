<template>
  <div
    class="module-subnav"
    :class="[`is-${variant}`, { 'allow-wrap': wrap }]"
    role="tablist"
    :aria-label="ariaLabel"
  >
    <template v-for="item in items" :key="item[keyField]">
      <input
        v-if="editableKey === item[keyField]"
        ref="editInput"
        class="module-subnav-edit"
        :value="editValue"
        @input="onEditInput"
        @keyup.enter="$emit('edit-enter', item)"
        @blur="$emit('edit-blur', item)"
      />
      <button
        v-else
        type="button"
        role="tab"
        class="module-subnav-item"
        :class="{ active: modelValue === item[keyField] }"
        :aria-selected="modelValue === item[keyField]"
        :tabindex="keyboardNavigation ? (modelValue === item[keyField] ? 0 : -1) : undefined"
        @keydown="onTabKey($event, item)"
        :disabled="item.disabled"
        :title="getTitle ? getTitle(item) : item.title"
        @click="$emit('update:modelValue', item[keyField])"
        @dblclick="$emit('item-dblclick', item)"
      >
        <slot name="item" :item="item">{{ item[labelField] }}</slot>
        <slot name="item-suffix" :item="item" />
      </button>
    </template>
    <button
      v-if="addable"
      type="button"
      class="module-subnav-item module-subnav-add"
      :disabled="addDisabled"
      :title="addTitle"
      @click="$emit('add')"
    >
      +
    </button>
    <slot name="trailing" />
  </div>
</template>

<script setup>
import { nextTick, ref } from 'vue'

const editInput = ref(null)

async function focusEdit() {
  await nextTick()
  const input = Array.isArray(editInput.value) ? editInput.value[0] : editInput.value
  input?.focus?.()
  input?.select?.()
}

defineExpose({ focusEdit })

/** @typedef {{ key?: string | number, id?: string, name?: string, label?: string, title?: string, disabled?: boolean }} NavItem */
const props = defineProps({
  keyboardNavigation: Boolean,
  items: { type: /** @type {import('vue').PropType<readonly NavItem[]>} */ (Array), default: () => [] },
  modelValue: { type: [String, Number], default: '' },
  variant: { type: String, default: 'underline' },
  wrap: Boolean,
  keyField: { type: String, default: 'key' },
  labelField: { type: String, default: 'label' },
  ariaLabel: { type: String, default: '模块导航' },
  addable: Boolean,
  addDisabled: Boolean,
  addTitle: { type: String, default: '新建' },
  editableKey: { type: [String, Number], default: null },
  editValue: { type: String, default: '' },
  getTitle: { type: Function, default: null },
})

const emit = defineEmits([
  'update:modelValue',
  'update:editValue',
  'item-dblclick',
  'edit-enter',
  'edit-blur',
  'add',
])

/** @param {Event} event */
function onEditInput(event) {
  if (event.target instanceof HTMLInputElement) emit('update:editValue', event.target.value)
}

function onTabKey(event, item) {
  if (!props.keyboardNavigation) return
  const enabled = props.items.filter(entry => !entry.disabled)
  if (!enabled.length) return
  const index = enabled.findIndex(entry => entry[props.keyField] === item[props.keyField])
  let next = index
  if (event.key === 'ArrowRight') next = (index + 1) % enabled.length
  else if (event.key === 'ArrowLeft') next = (index - 1 + enabled.length) % enabled.length
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = enabled.length - 1
  else return
  event.preventDefault()
  const root = event.currentTarget.parentElement
  emit('update:modelValue', enabled[next][props.keyField])
  nextTick(() => root.querySelector('[role="tab"][aria-selected="true"]')?.focus())
}
</script>

<style scoped>
.module-subnav {
  display: flex;
  align-items: center;
  gap: 3px;
  min-width: 0;
  flex-shrink: 0;
}

.module-subnav.is-underline {
  min-height: var(--ui-control-height-main);
  padding: 0 2px;
  border-bottom: 1px solid var(--divider-color);
  overflow-x: auto;
}

.module-subnav.is-underline.allow-wrap {
  flex-wrap: wrap;
  align-content: flex-start;
  overflow-x: visible;
  padding-bottom: 8px;
}

.module-subnav-item {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  height: var(--ui-control-height);
  padding: 0 var(--ui-spacing-md);
  border: 0;
  border-radius: var(--ui-radius) var(--ui-radius) 0 0;
  background: transparent;
  color: var(--secondary-text);
  font: 500 13px/1 var(--font-sans);
  white-space: nowrap;
  cursor: pointer;
  transition: color 0.15s, background 0.15s, box-shadow 0.15s;
}

.module-subnav-item:hover:not(:disabled) {
  color: var(--editor-text-color);
  background: color-mix(in srgb, var(--tree-hover) 68%, transparent);
}

.module-subnav-item.active {
  color: var(--primary-text-color, var(--primary-color));
  font-weight: 650;
  box-shadow: inset 0 -2px 0 var(--primary-color);
}

.module-subnav-item:disabled {
  color: var(--btn-disabled-text);
  cursor: not-allowed;
}

.module-subnav.is-segmented {
  gap: 2px;
  padding: 2px;
  border: 1px solid var(--divider-color);
  border-radius: var(--ui-radius);
  background: color-mix(in srgb, var(--input-bg) 78%, transparent);
}

.is-segmented .module-subnav-item {
  height: var(--ui-control-height-compact);
  padding: 0 10px;
  border-radius: 4px;
}

.is-segmented .module-subnav-item.active {
  color: var(--primary-text-color, var(--primary-color));
  background: var(--primary-muted-bg);
  box-shadow: none;
}

.module-subnav.is-pills {
  gap: 4px;
  min-height: var(--ui-control-height-main);
  padding: 4px 0;
  overflow-x: auto;
}

.module-subnav.is-pills.allow-wrap {
  flex-wrap: wrap;
  align-content: flex-start;
  overflow-x: visible;
}

.is-pills .module-subnav-item {
  height: auto;
  min-height: 28px;
  padding: 4px 12px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--secondary-text);
  font-weight: 500;
  box-shadow: none;
}

.is-pills .module-subnav-item:hover:not(:disabled) {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.is-pills .module-subnav-item.active {
  color: var(--primary-text-color, var(--primary-color));
  border-color: var(--primary-muted-border);
  background: var(--primary-muted-bg);
  font-weight: 600;
  box-shadow: none;
}

.module-subnav-add {
  min-width: var(--ui-control-height);
  padding: 0;
  font-size: 18px;
}

.module-subnav-edit {
  width: 96px;
  height: var(--ui-control-height-compact);
  box-sizing: border-box;
  padding: 0 8px;
  border: 1px solid var(--primary-color);
  border-radius: var(--ui-radius);
  outline: none;
  background: var(--input-bg);
  color: var(--editor-text-color);
  font: 13px var(--font-sans);
}
</style>
