import { inject } from 'vue'

/** @typedef {(target: string, payload: { text: string, kind: string, displayText?: string }) => void} CodecTransfer */
/** @type {import('vue').InjectionKey<CodecTransfer>} */
export const CODEC_TRANSFER = Symbol('codec-transfer')
export function useCodecTransfer() {
  return inject(CODEC_TRANSFER, () => {})
}
