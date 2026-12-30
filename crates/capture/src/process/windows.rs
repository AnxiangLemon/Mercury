use std::net::IpAddr;
use std::path::Path;
use std::ptr;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

pub fn process_name_by_pid(pid: u32) -> String {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&full)
            .to_owned()
    }
}

fn read_u16_be(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn scan_tcp_table(
    family: u32,
    row_size: usize,
    mut matcher: impl FnMut(&[u8]) -> Option<u32>,
) -> Option<u32> {
    let mut size: u32 = 0;
    let mut ret = unsafe {
        GetExtendedTcpTable(
            ptr::null_mut(),
            &mut size,
            0,
            family,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    for _ in 0..4 {
        if ret != ERROR_INSUFFICIENT_BUFFER || size < 4 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        ret = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if ret != 0 {
            continue;
        }
        let count = read_u32_le(&buf[0..4]) as usize;
        for i in 0..count {
            let off = 4 + i * row_size;
            if off + row_size > buf.len() {
                break;
            }
            if let Some(pid) = matcher(&buf[off..off + row_size]) {
                return Some(pid);
            }
        }
        return None;
    }
    None
}

fn scan_udp_table(
    family: u32,
    row_size: usize,
    mut matcher: impl FnMut(&[u8]) -> Option<u32>,
) -> Option<u32> {
    let mut size: u32 = 0;
    let mut ret = unsafe {
        GetExtendedUdpTable(
            ptr::null_mut(),
            &mut size,
            0,
            family,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    for _ in 0..4 {
        if ret != ERROR_INSUFFICIENT_BUFFER || size < 4 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        ret = unsafe {
            GetExtendedUdpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                UDP_TABLE_OWNER_PID,
                0,
            )
        };
        if ret != 0 {
            continue;
        }
        let count = read_u32_le(&buf[0..4]) as usize;
        for i in 0..count {
            let off = 4 + i * row_size;
            if off + row_size > buf.len() {
                break;
            }
            if let Some(pid) = matcher(&buf[off..off + row_size]) {
                return Some(pid);
            }
        }
        return None;
    }
    None
}

pub fn lookup_tcp_owner_pid(local_ip: IpAddr, local_port: u16, remote_port: u16) -> Option<u32> {
    match local_ip {
        IpAddr::V4(_) => {
            // MIB_TCPROW_OWNER_PID (24 bytes):
            // 0..4 state, 4..8 localAddr, 8..12 localPort (be in first 2 bytes),
            // 12..16 remoteAddr, 16..20 remotePort, 20..24 pid
            scan_tcp_table(AF_INET as u32, 24, |row| {
                let lport = read_u16_be(&row[8..10]);
                let rport = read_u16_be(&row[16..18]);
                if lport == local_port && (remote_port == 0 || rport == remote_port) {
                    Some(read_u32_le(&row[20..24]))
                } else {
                    None
                }
            })
        }
        IpAddr::V6(_) => {
            // MIB_TCP6ROW_OWNER_PID (56 bytes):
            // 0..16 localAddr, 16..20 localScopeId, 20..24 localPort,
            // 24..40 remoteAddr, 40..44 remoteScopeId, 44..48 remotePort,
            // 48..52 state, 52..56 pid
            scan_tcp_table(AF_INET6 as u32, 56, |row| {
                let lport = read_u16_be(&row[20..22]);
                let rport = read_u16_be(&row[44..46]);
                if lport == local_port && (remote_port == 0 || rport == remote_port) {
                    Some(read_u32_le(&row[52..56]))
                } else {
                    None
                }
            })
        }
    }
}

pub fn lookup_udp_owner_pid(local_port: u16, is_v6: bool) -> Option<u32> {
    if !is_v6 {
        // MIB_UDPROW_OWNER_PID (12 bytes): 0..4 localAddr, 4..8 localPort, 8..12 pid
        if let Some(pid) = scan_udp_table(AF_INET as u32, 12, |row| {
            if read_u16_be(&row[4..6]) == local_port {
                Some(read_u32_le(&row[8..12]))
            } else {
                None
            }
        }) {
            return Some(pid);
        }
    }
    // MIB_UDP6ROW_OWNER_PID (28 bytes): 0..16 localAddr, 16..20 scope, 20..24 localPort, 24..28 pid
    scan_udp_table(AF_INET6 as u32, 28, |row| {
        if read_u16_be(&row[20..22]) == local_port {
            Some(read_u32_le(&row[24..28]))
        } else {
            None
        }
    })
}

pub fn listener_process(port: u16) -> String {
    const STATE_LISTEN: u32 = 2;
    let pid = scan_tcp_table(AF_INET as u32, 24, |row| {
        if read_u32_le(&row[0..4]) == STATE_LISTEN && read_u16_be(&row[8..10]) == port {
            Some(read_u32_le(&row[20..24]))
        } else {
            None
        }
    })
    .or_else(|| {
        scan_tcp_table(AF_INET6 as u32, 56, |row| {
            if read_u32_le(&row[48..52]) == STATE_LISTEN && read_u16_be(&row[20..22]) == port {
                Some(read_u32_le(&row[52..56]))
            } else {
                None
            }
        })
    });
    pid.map(process_name_by_pid).unwrap_or_default()
}
