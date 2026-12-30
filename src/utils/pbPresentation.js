// PB layer selection belongs to the dissector. The host only displays its
// result and warning, or labels the schema-free fallback explicitly.
export function isHexBody(text) {
  const clean = String(text || '').replace(/\s+/g, '');
  return clean.length >= 2 && clean.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(clean);
}

function formatJson(json) {
  if (!json) return '';
  try {
    return JSON.stringify(typeof json === 'string' ? JSON.parse(json) : json, null, 2);
  } catch {
    return typeof json === 'string' ? json : '';
  }
}

export async function decodePbBody({ decode, decodeRaw }) {
  let warning = '';
  try {
    const raw = await decode();
    const response = typeof raw === 'string' ? JSON.parse(raw) : raw;
    const text = response?.ok && (String(response.text || '').trim() || formatJson(response.json));
    if (text) {
      return {
        text,
        label: `PB ${response.messageType || ''}`.trim(),
        warning: String(response.warning || ''),
      };
    }
    warning = String(response?.error || '解析器未返回命名 PB 结果');
  } catch (error) {
    warning = error?.message || String(error);
  }
  const fallback = await decodeRaw();
  return {
    text: String(fallback?.text || '').trim() || formatJson(fallback?.json),
    label: 'UnPb',
    warning: `仅按字段编号解析 PB: ${warning}`,
  };
}
