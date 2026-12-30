import { replaceGrpcFrame } from './hexGrid.js'

/** Ask only when writing over a source that contains fields absent from the schema. */
export async function applyProtoEdit(unknown, confirm, current, write) {
  if (unknown) {
    try {
      await confirm('写回会丢失 schema 未覆盖的 ' + unknown + ' 字节。取消后可清除消息类型，按字段编辑。',
        '确认写回 Protobuf', { type: 'warning', confirmButtonText: '丢弃并写回', cancelButtonText: '取消' })
    } catch {
      return false
    }
  }
  return current() && write() !== false
}

/** The editor displays frame numbers starting at 1, Rust uses zero-based indices. */
export function protoFrameIndex(number, count) {
  if (!Number.isSafeInteger(number) || number < 1 || number > Math.max(1, count)) {
    throw new Error('请选择有效的 gRPC 消息序号')
  }
  return number - 1
}

/** A multi-message edit must replace exactly one complete, length-prefixed frame. */
export function replaceProtoMessage(source, count, number, frame) {
  const index = protoFrameIndex(number, count)
  const data = new DataView(source.buffer, source.byteOffset, source.byteLength)
  let pos = 0
  let seen = 0
  while (pos + 5 <= source.length && source[pos] <= 1) {
    pos += 5 + data.getUint32(pos + 1)
    seen++
  }
  if (pos !== source.length || seen !== count || index >= seen) {
    throw new Error('gRPC 消息数量或长度不符，未修改原始数据')
  }
  if (frame.length < 5 || frame[0] > 1 ||
      new DataView(frame.buffer, frame.byteOffset, frame.byteLength).getUint32(1) !== frame.length - 5) {
    throw new Error('新的 gRPC 消息缺少完整帧头')
  }
  return replaceGrpcFrame(source, index, frame)
}

/** A delayed native conversion must not change another field or discard newer edits. */
export async function convertEditorField(fields, index, type, convert) {
  const current = fields[index]
  const before = JSON.stringify(current)
  const converted = await convert(before, type)
  const destination = fields.indexOf(current)
  if (destination < 0 || JSON.stringify(current) !== before) return false
  fields[destination] = converted
  return true
}
