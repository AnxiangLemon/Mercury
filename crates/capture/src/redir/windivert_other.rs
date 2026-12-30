use crate::proxy::TransparentTarget;
use crate::redir::filter::RedirectFilter;
use std::net::SocketAddr;

pub fn windivert_available() -> bool {
    false
}

pub fn start_windivert(_shim_port: u16, _filter: RedirectFilter) -> Result<(), String> {
    Err(
        "透明内核重定向当前仅支持 Windows（WinDivert）；macOS/Linux 可使用透明端口或系统代理"
            .into(),
    )
}

pub fn stop_windivert() {}

pub fn lookup_original_target(
    _local: SocketAddr,
    _remote: SocketAddr,
) -> Option<TransparentTarget> {
    None
}
