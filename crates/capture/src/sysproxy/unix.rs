use super::ProxyConfig;

pub fn get_system_proxy() -> Result<ProxyConfig, String> {
    // Future: macOS networksetup / Linux gsettings
    Ok(ProxyConfig::default())
}

pub fn set_system_proxy(_enabled: bool, _server: &str, _bypass: &str) -> Result<(), String> {
    Ok(())
}
