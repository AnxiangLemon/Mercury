<template>
  <div class="crypt-page">
    <ModuleSubNav keyboard-navigation
      v-model="activeTab"
      :items="tabs"
      key-field="name"
      aria-label="Codec 工具"
    />

    <keep-alive>
      <component
        :is="activeTabComponent"
        :key="activeTab"
        v-bind="activeExtension ? { extension: activeExtension } : {}"
        ref="activeTabRef"
      />
    </keep-alive>
  </div>
</template>

<script setup>
import { ref, computed, markRaw, provide, nextTick } from 'vue'
import { CODEC_TRANSFER } from '@/composables/useCodecTransfer'
import { payloadBytes, payloadText, formatHexBytes } from '@/utils/codecBytes'
import { toastError } from '@/utils/notification'
import { requestDiffSide } from '@/composables/useDiffNavigation'
import { COMPONENTS } from '@/constants'
import { useCommandTarget } from '@/composables/useCommandPalette'
import './crypt.css'
import { localExtensions } from '@/services/localExtensions'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import CryptHashTab from './CryptHashTab.vue'
import CryptHmacTab from './CryptHmacTab.vue'
import CryptEncodeTab from './CryptEncodeTab.vue'
import CryptTimestampTab from './CryptTimestampTab.vue'
import CryptRegexTab from './CryptRegexTab.vue'
import CryptExtensionTab from './CryptExtensionTab.vue'
import CryptJwtTab from './CryptJwtTab.vue'
import CryptSymmetricTab from './CryptSymmetricTab.vue'
import CryptQrTab from './CryptQrTab.vue'

const builtInTabs = [
  { name: 'encode', label: 'Encode' },
  { name: 'hash', label: 'Hash' },
  { name: 'hmac', label: 'HMAC' },
  { name: 'crypto', label: 'Crypto' },
  { name: 'jwt', label: 'JWT' },
  { name: 'qr', label: 'QR' },
  { name: 'timestamp', label: 'Time' },
  { name: 'regex', label: 'Regex' },
]

const tabComponents = {
  hash: markRaw(CryptHashTab),
  hmac: markRaw(CryptHmacTab),
  encode: markRaw(CryptEncodeTab),
  regex: markRaw(CryptRegexTab),
  timestamp: markRaw(CryptTimestampTab),
  jwt: markRaw(CryptJwtTab),
  crypto: markRaw(CryptSymmetricTab),
  qr: markRaw(CryptQrTab),
}

const extensionTabs = computed(() => localExtensions.value
  .filter((extension) => extension.codecTools?.length)
  .map((extension) => ({ name: `extension:${extension.id}`, label: extension.label, extension }))
)
const tabs = computed(() => [...builtInTabs, ...extensionTabs.value])

const activeTab = ref('encode')
const activeTabRef = ref(null)
const activeExtension = computed(() => extensionTabs.value.find((tab) => tab.name === activeTab.value)?.extension)
const activeTabComponent = computed(() => activeExtension.value
  ? CryptExtensionTab
  : tabComponents[activeTab.value] ?? tabComponents.encode
)
useCommandTarget(COMPONENTS.CODEC, async ({ tab, section, op }) => {
  activeTab.value = tab
  await nextTick()
  if (section) await activeTabRef.value?.openSection(section, op)
})
const emit = defineEmits(['navigate'])
provide(CODEC_TRANSFER, async (target, payload) => {
  try {
    if (target.startsWith('diff-')) {
      requestDiffSide(target === 'diff-right' ? 'right' : 'left', payload.displayText ?? payload.text)
      emit('navigate', COMPONENTS.DIFFHEX)
      return
    }
    const normalized = target === 'json'
      ? { text: payloadText(payload), kind: 'text' }
      : target === 'base64' ? payload
        : { text: formatHexBytes(payloadBytes(payload)), kind: 'hex' }
    activeTab.value = ['hash', 'hmac', 'crypto'].includes(target) ? target : 'encode'
    await nextTick()
    activeTabRef.value.acceptResult(normalized, target)
  } catch (e) {
    toastError('继续处理失败：' + String(e?.message || e))
  }
})
</script>
