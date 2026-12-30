use std::net::IpAddr;

pub fn is_elevated() -> bool {
    false
}

pub fn process_name_by_pid(_pid: u32) -> String {
    String::new()
}

pub fn lookup_tcp_owner_pid(_local_ip: IpAddr, _local_port: u16, _remote_port: u16) -> Option<u32> {
    None
}

pub fn lookup_udp_owner_pid(_local_port: u16, _is_v6: bool) -> Option<u32> {
    None
}

pub fn listener_process(_port: u16) -> String {
    String::new()
}
