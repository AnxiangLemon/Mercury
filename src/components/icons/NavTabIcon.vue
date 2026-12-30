<template>
  <svg
    class="nav-tab-icon"
    viewBox="0 0 24 24"
    aria-hidden="true"
    focusable="false"
    :stroke-width="def['stroke-width']"
    :stroke-linecap="def['stroke-linecap']"
    :stroke-linejoin="def['stroke-linejoin']"
  >
    <path
      v-for="(d, i) in def.paths || []"
      :key="'s' + i"
      :d="d"
      fill="none"
      stroke="currentColor"
    />
    <path
      v-for="(f, i) in def.fills || []"
      :key="'f' + i"
      :d="f.d"
      :fill="f.fill || 'currentColor'"
      :fill-rule="f['fill-rule'] || 'nonzero'"
      stroke="none"
    />
  </svg>
</template>

<script setup>
import { computed } from 'vue'
import { NAV_ICONS } from './NavTabIcons'

const props = defineProps({
  name: {
    type: String,
    required: true,
  },
})

const def = computed(() => NAV_ICONS[props.name] || NAV_ICONS.Tool)
</script>

<style scoped>
.nav-tab-icon {
  width: 17px;
  height: 17px;
  flex-shrink: 0;
  display: block;
}
</style>
