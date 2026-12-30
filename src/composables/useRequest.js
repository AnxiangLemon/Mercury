import { formatBytes } from '@/utils/swagger'
import { emptyRow } from '@/utils/requestModel'
import { useRequestCollection } from './request/useRequestCollection'
import { useRequestImport } from './request/useRequestImport'
import { useRequestSend } from './request/useRequestSend'

export function useRequest() {
  const collection = useRequestCollection()
  const imp = useRequestImport(collection)
  const send = useRequestSend(collection)
  return {
    ...collection,
    ...imp,
    ...send,
    formatBytes,
    emptyRow,
  }
}

export { emptyRow } from '@/utils/requestModel'
