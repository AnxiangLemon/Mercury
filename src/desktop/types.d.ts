export interface Field {
  number: number
  type: string
  value?: string
  fields?: Field[]
}
export interface LocalExtensionDataAction {
  id: string
  label: string
  action: string
  options?: Record<string, string>
  successMessage?: string
}
export interface LocalExtension {
  id: string
  label: string
  dataActions: LocalExtensionDataAction[]
  codecTools: Array<{ id: string, label: string, actions: Array<{id: string, label: string}> }>
}
export interface OpParam {
  key: string
  label: string
  type?: string
  default?: string
  hint?: string
  required?: boolean
  options?: string[]
}
export interface AnalysisValue {
  kind: 'bytes' | 'text'
  text: string
  size: number
}
export interface RunResult {
  success: boolean
  steps: Array<{op: string, input: AnalysisValue, output?: AnalysisValue, summary: string, error?: string}>
  output?: AnalysisValue
  error?: string
}
