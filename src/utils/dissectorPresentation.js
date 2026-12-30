// Display decisions come from the selected dissector, never from payload bytes
// or protocol-specific words in titles, summaries, or field trees.
export function dissectorPresentation(event = {}) {
  return {
    direction: event.direction || '',
    cgi: event.cgi || 0,
    hidden: event.hidden === true,
  };
}

/** 「路径包含」「端口」按逗号、| 或空白拆成多项，与后端 splitPathList 一致 */
export function splitPathList(text) {
  return String(text || '').split(/[,，|\s]+/).filter(Boolean);
}

function portInList(port, list) {
  return list.some((item) => {
    const [from, to = from] = String(item).split('-').map(Number);
    return port >= from && port <= to;
  });
}

/** 找出声明了该连接协议与端口的解析器，多个匹配时取优先级最高的 */
export function findDissectorForConnection(dissectors, conn) {
  const binding = conn?.protocol === 'UDP' ? 'udp' : 'tcp-stream';
  return (dissectors || [])
    .filter(({ match }) => {
      const bindings = match?.bindings?.length ? match.bindings : ['tcp-stream'];
      const ports = match?.dstPort || [];
      return bindings.includes(binding) && (portInList(conn?.dstPort, ports) || portInList(conn?.srcPort, ports));
    })
    .sort((a, b) => (b.match.priority || 0) - (a.match.priority || 0))[0];
}

export function isHiddenDissectorFrame(frame) {
  return frame?.hidden === true;
}
