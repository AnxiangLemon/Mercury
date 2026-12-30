/**
 * 筛选当前解析会话的 dissect:result 事件，并判断是否已收完。
 *
 * Wails 对超过 8KB 的事件改为前端异步拉取，后续事件依次排队，所以帧会晚于
 * StartDissectSession / StopDissectSession 的返回值到达。事件之间保持顺序，
 * 因此以会话的 closed 事件作为收完的标志，不能以调用返回为准。
 */
export function createDissectEventGate() {
  let connKey = '';
  let sessionId = '';
  let previousId = '';
  let closed = false;
  let lastEventAt = 0;
  let finishWait = null;

  return {
    /** 准备接收 connKey 的新会话；旧会话仍在排队的事件不再接收 */
    begin(key) {
      finishWait?.(false);
      previousId = sessionId || previousId;
      connKey = key;
      sessionId = '';
      closed = false;
    },
    bind(id) {
      sessionId = id;
    },
    get closed() {
      return closed;
    },
    accept(ev) {
      lastEventAt = Date.now();
      if (!ev?.sessionId) return false;
      // opened 可能早于调用返回；其它连接（含 HTTP 短交换）不能占用本会话
      if (!sessionId && ev.status === 'opened' && connKey && ev.connKey === connKey && ev.sessionId !== previousId) {
        sessionId = ev.sessionId;
      }
      if (!sessionId || ev.sessionId !== sessionId) return false;
      if (ev.status === 'closed') {
        closed = true;
        finishWait?.(true);
      }
      return true;
    },
    /** 等到 closed；持续 idleMs 没有任何事件则返回 false */
    waitClosed(idleMs = 5000) {
      if (closed) return Promise.resolve(true);
      lastEventAt = Date.now();
      return new Promise((resolve) => {
        let timer = null;
        finishWait = (ok) => {
          clearTimeout(timer);
          finishWait = null;
          resolve(ok);
        };
        const check = () => {
          const left = lastEventAt + idleMs - Date.now();
          if (left <= 0) finishWait?.(false);
          else timer = setTimeout(check, left);
        };
        check();
      });
    },
  };
}
