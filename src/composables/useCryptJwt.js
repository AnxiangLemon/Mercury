import { ref, computed } from 'vue'
import { toastWarning, toastError } from '@/utils/notification'
import { bytesToHex, bytesToBase64, formatDateTime } from '@/utils/cryptUtils'

const HS_ALGOS = { HS256: 'SHA-256', HS384: 'SHA-384', HS512: 'SHA-512' }
const RS_ALGOS = { RS256: 'SHA-256', RS384: 'SHA-384', RS512: 'SHA-512' }

function b64urlDecode(part) {
  let b64 = part.replace(/-/g, '+').replace(/_/g, '/')
  while (b64.length % 4 !== 0) b64 += '='
  const binary = atob(b64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

function decodePartText(part) {
  return new TextDecoder('utf-8', { fatal: false }).decode(b64urlDecode(part))
}

function tryParseJson(text) {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

function timingSafeEqual(a, b) {
  if (a.length !== b.length) return false
  let diff = 0
  for (let i = 0; i < a.length; i++) diff |= a[i] ^ b[i]
  return diff === 0
}

function pemToArrayBuffer(pem) {
  const cleaned = pem
    .replace(/-----BEGIN [^-]+-----/g, '')
    .replace(/-----END [^-]+-----/g, '')
    .replace(/\s+/g, '')
  return Uint8Array.from(atob(cleaned), (c) => c.charCodeAt(0)).buffer
}

const CLAIM_LABELS = {
  iss: '签发者 iss',
  sub: '主题 sub',
  aud: '受众 aud',
  exp: '过期时间 exp',
  nbf: '生效时间 nbf',
  iat: '签发时间 iat',
  jti: 'JWT ID jti',
}

function formatClaimValue(key, value) {
  if (typeof value === 'number' && (key === 'exp' || key === 'nbf' || key === 'iat')) {
    const d = new Date(value * 1000)
    if (!Number.isNaN(d.getTime())) {
      const label = formatDateTime(d)
      if (key === 'exp') {
        const delta = value * 1000 - Date.now()
        return delta >= 0 ? label + '（剩余 ' + Math.floor(delta / 60000) + ' 分钟）' : label + '（已过期 ' + Math.floor(-delta / 60000) + ' 分钟）'
      }
      return label
    }
  }
  if (typeof value === 'object' && value !== null) return JSON.stringify(value)
  return String(value)
}

export function useCryptJwt() {
  const jwtInput = ref('')
  const secretInput = ref('')
  const publicKeyInput = ref('')
  const verifyResult = ref(null) // { status, message }
  const encodeAlgo = ref('HS256')
  const encodeSecret = ref('')
  const encodePayload = ref('{\n  "sub": "1234567890",\n  "name": "Mercury",\n  "iat": 1716192000\n}')
  const encodedJwt = ref('')

  const parts = computed(() => {
    const raw = jwtInput.value.trim()
    if (!raw) return []
    return raw.split('.').map((p) => p.trim()).filter(Boolean)
  })

  const headerText = computed(() => {
    if (parts.value.length < 1) return ''
    try {
      return JSON.stringify(tryParseJson(decodePartText(parts.value[0])), null, 2) || decodePartText(parts.value[0])
    } catch {
      return ''
    }
  })

  const payloadText = computed(() => {
    if (parts.value.length < 2) return ''
    try {
      const text = decodePartText(parts.value[1])
      return JSON.stringify(tryParseJson(text), null, 2) || text
    } catch {
      return ''
    }
  })

  const headerObj = computed(() => {
    if (parts.value.length < 1) return null
    try {
      return tryParseJson(decodePartText(parts.value[0]))
    } catch {
      return null
    }
  })

  const payloadObj = computed(() => {
    if (parts.value.length < 2) return null
    try {
      return tryParseJson(decodePartText(parts.value[1]))
    } catch {
      return null
    }
  })

  const algorithm = computed(() => headerObj.value?.alg || '')

  const signatureBytes = computed(() => {
    if (parts.value.length < 3) return null
    try {
      return b64urlDecode(parts.value[2])
    } catch {
      return null
    }
  })

  const signatureB64 = computed(() => (signatureBytes.value ? parts.value[2] : ''))
  const signatureHex = computed(() => (signatureBytes.value ? bytesToHex(signatureBytes.value) : ''))

  const claims = computed(() => {
    const obj = payloadObj.value
    if (!obj || typeof obj !== 'object') return []
    return Object.entries(obj)
      .filter(([k]) => k in CLAIM_LABELS)
      .map(([k, v]) => ({ key: k, label: CLAIM_LABELS[k], value: formatClaimValue(k, v) }))
  })

  const isRsaAlgo = computed(() => algorithm.value in RS_ALGOS)

  async function verify() {
    verifyResult.value = null
    if (parts.value.length < 2) {
      toastWarning('请输入完整的 JWT')
      return
    }
    const alg = algorithm.value
    if (!alg) {
      verifyResult.value = { status: 'error', message: '无法识别签名算法（Header 缺少 alg）' }
      return
    }
    if (alg === 'none') {
      verifyResult.value = parts.value.length === 2
        ? { status: 'valid', message: 'alg=none 无签名 JWT（不安全，不应被服务端接受）' }
        : { status: 'invalid', message: 'alg=none 不应携带签名部分' }
      return
    }
    const signingInput = parts.value[0] + '.' + parts.value[1]
    const sig = signatureBytes.value
    if (!sig) {
      verifyResult.value = { status: 'invalid', message: '缺少签名部分（第 3 段）' }
      return
    }

    try {
      if (alg in HS_ALGOS) {
        const secret = secretInput.value
        if (!secret) {
          verifyResult.value = { status: 'unverified', message: 'HS 系列算法需要填写密钥后验证' }
          return
        }
        const key = await crypto.subtle.importKey(
          'raw',
          new TextEncoder().encode(secret),
          { name: 'HMAC', hash: HS_ALGOS[alg] },
          false,
          ['sign']
        )
        const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(signingInput)))
        verifyResult.value = timingSafeEqual(mac, sig)
          ? { status: 'valid', message: '签名有效：HMAC 与签名一致' }
          : { status: 'invalid', message: '签名无效：密钥错误或 JWT 被篡改' }
      } else if (alg in RS_ALGOS) {
        const pem = publicKeyInput.value.trim()
        if (!pem) {
          verifyResult.value = { status: 'unverified', message: 'RS 系列算法需要填写公钥（PEM）后验证' }
          return
        }
        const key = await crypto.subtle.importKey(
          'spki',
          pemToArrayBuffer(pem),
          { name: 'RSASSA-PKCS1-v1_5', hash: RS_ALGOS[alg] },
          false,
          ['verify']
        )
        const ok = await crypto.subtle.verify(
          { name: 'RSASSA-PKCS1-v1_5', hash: RS_ALGOS[alg] },
          key,
          sig,
          new TextEncoder().encode(signingInput)
        )
        verifyResult.value = ok
          ? { status: 'valid', message: '签名有效：公钥验证通过' }
          : { status: 'invalid', message: '签名无效：公钥不匹配或 JWT 被篡改' }
      } else {
        verifyResult.value = { status: 'error', message: '暂不支持的算法：' + alg }
      }
    } catch (e) {
      verifyResult.value = { status: 'error', message: '验证失败：' + (e?.message || e) }
    }
  }

  async function doEncode() {
    encodedJwt.value = ''
    const payload = encodePayload.value.trim()
    if (!payload) {
      toastWarning('请输入 Payload JSON')
      return
    }
    let payloadObj
    try {
      payloadObj = JSON.parse(payload)
    } catch {
      toastError('Payload 不是合法 JSON')
      return
    }
    const alg = encodeAlgo.value
    if (!encodeSecret.value) {
      toastWarning('请输入 HMAC 密钥')
      return
    }
    const header = { alg, typ: 'JWT' }
    const enc = (obj) => btoa(JSON.stringify(obj)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
    const signingInput = enc(header) + '.' + enc(payloadObj)
    const key = await crypto.subtle.importKey(
      'raw',
      new TextEncoder().encode(encodeSecret.value),
      { name: 'HMAC', hash: HS_ALGOS[alg] },
      false,
      ['sign']
    )
    const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(signingInput)))
    const sig = bytesToBase64(mac).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
    encodedJwt.value = signingInput + '.' + sig
  }

  const clearJwt = () => {
    jwtInput.value = ''
    secretInput.value = ''
    publicKeyInput.value = ''
    verifyResult.value = null
  }

  return {
    jwtInput,
    parts,
    headerObj,
    HS_ALGOS,
    headerText,
    payloadText,
    claims,
    algorithm,
    signatureB64,
    signatureHex,
    secretInput,
    publicKeyInput,
    isRsaAlgo,
    verifyResult,
    verify,
    encodeAlgo,
    encodeSecret,
    encodePayload,
    encodedJwt,
    doEncode,
    clearJwt,
  }
}
