/** 后端算子在 Codec 页的归类：每个分区列出其中的算子 ID */
export const CRYPTO_SECTIONS = [
  { name: 'block', label: 'AES / SM4 / DES' },
  { name: 'stream', label: 'ChaCha20 / RC4', ops: ['chacha20', 'chacha20poly1305_encrypt', 'chacha20poly1305_decrypt', 'rc4', 'xor'] },
  { name: 'sm2', label: 'SM2', ops: ['sm2_encrypt', 'sm2_decrypt', 'sm2_sign', 'sm2_verify'] },
  { name: 'rsa', label: 'RSA / ECDSA', ops: ['rsa_encrypt', 'rsa_decrypt', 'sign', 'verify'] },
  { name: 'key', label: '密钥 / 证书', ops: ['keypair', 'x509_parse', 'asn1_decode', 'pbkdf2', 'hkdf'] },
]

export const ENCODE_OP_SECTIONS = [
  { name: 'msgpack', label: 'MsgPack / CBOR', ops: ['msgpack_decode', 'msgpack_encode', 'cbor_decode', 'cbor_encode'] },
  { name: 'jsonpath', label: 'JSON Path', ops: ['json_get'] },
  { name: 'bytes', label: 'Bytes', ops: ['slice', 'reverse', 'grpc_unframe', 'grpc_frame'] },
]

// 这些算子在对应标签页里已有专门界面，只在分析方案中作为步骤出现。
const DEDICATED = {
  symmetric_encrypt: { tab: 'crypto', section: 'block' },
  symmetric_decrypt: { tab: 'crypto', section: 'block' },
  hash: { tab: 'hash' },
  hmac: { tab: 'hmac' },
  url_encode: { tab: 'encode', section: 'url' },
  url_decode: { tab: 'encode', section: 'url' },
}

/** 算子所在的标签页与分区；没有归类时返回 null */
export function codecOpTarget(id) {
  if (DEDICATED[id]) return DEDICATED[id]
  for (const [tab, sections] of Object.entries({ crypto: CRYPTO_SECTIONS, encode: ENCODE_OP_SECTIONS })) {
    const section = sections.find((item) => item.ops?.includes(id))
    if (section) return { tab, section: section.name, op: id }
  }
  return null
}
