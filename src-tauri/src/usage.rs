//! Local Windows performance counters only. No sockets, endpoints or packet data.
use crate::Reply;
use mercury_core::Context;
use serde_json::Value;

pub const METHODS: &[&str] = &["NetworkTotals"];

pub fn dispatch(_: &str, _: &[Value], _: &Context) -> Reply {
    #[cfg(windows)]
    {
        windows::snapshot()
    }
    #[cfg(not(windows))]
    {
        Err("网卡用量统计当前仅支持 Windows".into())
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use serde_json::json;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2, MIB_IF_TABLE2,
        },
        Ndis::IfOperStatusUp,
    };

    struct Table(*mut MIB_IF_TABLE2);
    impl Drop for Table {
        fn drop(&mut self) {
            // SAFETY: created exactly once from the non-null buffer returned by GetIfTable2.
            unsafe { FreeMibTable(self.0.cast()) }
        }
    }

    pub(super) fn snapshot() -> Reply {
        let mut raw = std::ptr::null_mut();
        // SAFETY: raw points to valid writable storage for an OS-allocated table.
        let error = unsafe { GetIfTable2(&mut raw) };
        if error != 0 || raw.is_null() {
            return Err(format!("无法读取网络用量（系统错误 {error}）"));
        }
        let table = Table(raw);
        // SAFETY: the OS supplies NumEntries consecutive rows at the aligned Table offset.
        // The slice is only borrowed until the owner is dropped below.
        let rows = unsafe {
            std::slice::from_raw_parts(
                std::ptr::addr_of!((*table.0).Table).cast::<MIB_IF_ROW2>(),
                (*table.0).NumEntries as usize,
            )
        };
        let mut indices = Vec::new();
        let mut output = aggregate(rows, &mut indices);
        drop(table);
        // A change of interfaces starts a new baseline even when the number stays the same.
        static ACTIVE: Mutex<(Vec<u32>, u64)> = Mutex::new((Vec::new(), 0));
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        let mut previous = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        indices.sort_unstable();
        if previous.0 != indices {
            previous.0 = indices;
            previous.1 = previous.1.wrapping_add(1);
        }
        output["generation"] = json!(previous.1);
        output["tickMs"] = json!(EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64);
        Ok(output)
    }

    fn aggregate(rows: &[MIB_IF_ROW2], indices: &mut Vec<u32>) -> Value {
        let active = |r: &&MIB_IF_ROW2| {
            r.OperStatus == IfOperStatusUp && r.Type != IF_TYPE_SOFTWARE_LOOPBACK
        };
        // HardwareInterface is the first flag of InterfaceAndOperStatusFlags.
        let hardware = |r: &MIB_IF_ROW2| r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
        let physical = rows.iter().filter(active).any(hardware);
        let mut values = [0_u64; 6];
        for row in rows
            .iter()
            .filter(active)
            .filter(|r| !physical || hardware(r))
        {
            indices.push(row.InterfaceIndex);
            let counts = [
                row.InOctets,
                row.OutOctets,
                row.InUcastPkts.saturating_add(row.InNUcastPkts),
                row.OutUcastPkts.saturating_add(row.OutNUcastPkts),
                row.InDiscards.saturating_add(row.OutDiscards),
                row.InErrors.saturating_add(row.OutErrors),
            ];
            for (total, n) in values.iter_mut().zip(counts) {
                *total = total.saturating_add(n);
            }
        }
        // Neither the interface identifiers nor their names/addresses cross IPC.
        json!({"adapters":indices.len(), "physical":physical,
            "received":values[0], "sent":values[1], "rxPackets":values[2], "txPackets":values[3],
            "discarded":values[4],"errors":values[5]})
    }

    #[test]
    fn uses_active_hardware_without_double_counting_virtual_interfaces() {
        let mut wifi = MIB_IF_ROW2 {
            InterfaceIndex: 3,
            Type: 71,
            OperStatus: IfOperStatusUp,
            InOctets: 19,
            OutOctets: 12,
            InUcastPkts: 7,
            InNUcastPkts: 1,
            OutDiscards: 1,
            ..Default::default()
        };
        wifi.InterfaceAndOperStatusFlags._bitfield = 1;
        let mut virt = wifi;
        virt.InterfaceAndOperStatusFlags._bitfield = 0;
        let mut loopback = wifi;
        loopback.Type = IF_TYPE_SOFTWARE_LOOPBACK;
        let mut down = wifi;
        down.OperStatus = 2;
        let mut ids = Vec::new();
        let v = aggregate(&[wifi, virt, loopback, down], &mut ids);
        assert_eq!(ids, [3]);
        assert_eq!(
            v,
            json!({"adapters":1,"physical":true,"received":19,"sent":12,"rxPackets":8,
            "txPackets":0,"discarded":1,"errors":0})
        );
        let v = aggregate(&[virt, loopback, down], &mut vec![]);
        assert_eq!(v["adapters"], 1);
        assert_eq!(v["physical"], false);
    }
}
