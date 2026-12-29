//! Discover AMD adapters without an SDK and check Windows-wide local VRAM use.
use super::{GpuDeviceInfo, GpuVendor};
use windows::{
    core::{Interface, Owned, HSTRING, PCWSTR},
    Win32::{
        Foundation::LUID,
        Graphics::Dxgi::{
            CreateDXGIFactory1, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
            DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
            DXGI_QUERY_VIDEO_MEMORY_INFO,
        },
        System::Performance::{
            PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
            PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_LARGE,
            PDH_HCOUNTER, PDH_HQUERY,
        },
    },
};

// Only infer an architecture from a known Radeon RX desktop model. Unknown
// names use the installer's device-all extra. HIP is authoritative when present.
fn rx_arch(name: &str) -> Option<&'static str> {
    let upper = name.to_ascii_uppercase();
    let mut tokens = upper.split_ascii_whitespace().skip_while(|s| *s != "RX");
    tokens.next()?;
    let model = tokens.next()?;
    if matches!(tokens.next(), Some("M" | "S")) {
        return None;
    }
    match model {
        "6800" | "6900" | "6950" => Some("gfx1030"),
        "6700" | "6750" => Some("gfx1031"),
        "6600" | "6650" => Some("gfx1032"),
        "7900" => Some("gfx1100"),
        "7800" | "7700" => Some("gfx1101"),
        "7600" => Some("gfx1102"),
        "9070" => Some("gfx1201"),
        "9060" | "9050" => Some("gfx1200"),
        _ => None,
    }
}

fn local_usage(luid: LUID) -> Option<u64> {
    // Counters are keyed by the adapter LUID and include other applications.
    // Some drivers expose only the dedicated-memory counter.
    let instance = format!(
        "luid_0x{:08X}_0x{:08X}_phys_0",
        luid.HighPart as u32, luid.LowPart
    );
    counter_bytes(&format!(
        r"\GPU Local Adapter Memory({instance})\Local Usage"
    ))
    .or_else(|| counter_bytes(&format!(r"\GPU Adapter Memory({instance})\Dedicated Usage")))
}

fn counter_bytes(path: &str) -> Option<u64> {
    let path = HSTRING::from(path);
    let mut query = PDH_HQUERY::default();
    let mut counter = PDH_HCOUNTER::default();
    let mut value = PDH_FMT_COUNTERVALUE::default();
    // SAFETY: the path and all output buffers live through the calls. Owned
    // closes the query (including its counter) on every return path.
    unsafe {
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
            return None;
        }
        let query = Owned::new(query);
        if PdhAddEnglishCounterW(*query, &path, 0, &mut counter) != 0
            || PdhCollectQueryData(*query) != 0
            || PdhGetFormattedCounterValue(counter, PDH_FMT_LARGE, None, &mut value) != 0
            || !matches!(value.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA)
        {
            return None;
        }
        u64::try_from(value.Anonymous.largeValue).ok()
    }
}

fn remaining_budget(adapter: &IDXGIAdapter1) -> Option<u64> {
    let adapter: IDXGIAdapter3 = adapter.cast().ok()?;
    let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: the COM object is alive and the result points to writable storage.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory) }
        .ok()?;
    Some(memory.Budget.saturating_sub(memory.CurrentUsage))
}

pub(super) fn probe() -> Option<GpuDeviceInfo> {
    // SAFETY: the factory owns its COM reference and the binding checks HRESULT.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut cards = Vec::new();
    for i in 0.. {
        // SAFETY: DXGI returns an error when the index is out of range.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.VendorId != 0x1002
            || desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || desc.DedicatedVideoMemory == 0
        {
            continue;
        }
        let name = String::from_utf16_lossy(&desc.Description);
        let name = name.trim_end_matches('\0').trim().to_owned();
        cards.push((name, adapter, desc));
    }
    let (name, adapter, desc) = cards.iter().max_by_key(|(name, _, desc)| {
        (
            name.to_ascii_uppercase().contains(" RX "),
            desc.DedicatedVideoMemory,
        )
    })?;
    let total = desc.DedicatedVideoMemory as u64;
    // Virtual displays can expose the same card under another LUID without
    // counters. Only try matching adapters, never borrow the iGPU's usage.
    let usage = cards
        .iter()
        .filter(|(other_name, _, d)| {
            other_name == name
                && d.DeviceId == desc.DeviceId
                && d.DedicatedVideoMemory == desc.DedicatedVideoMemory
        })
        .find_map(|(_, _, d)| local_usage(d.AdapterLuid));
    let available = usage
        .map(|used| total.saturating_sub(used))
        .or_else(|| remaining_budget(adapter))
        .unwrap_or(0);
    Some(GpuDeviceInfo {
        vendor: GpuVendor::Amd,
        arch: rx_arch(name).map(str::to_owned),
        name: name.clone(),
        // Only HIP can supply a HIP ordinal. The installed engine can query it.
        hip_device_index: None,
        total_vram_mb: total >> 20,
        available_vram_mb: available.min(total) >> 20,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rx_names_select_specific_wheels_without_guessing_unknown_architectures() {
        for (model, arch) in [
            ("RX 6800 XT", "gfx1030"),
            ("RX 6700 XT", "gfx1031"),
            ("RX 6600", "gfx1032"),
            ("RX 7900 XTX", "gfx1100"),
            ("RX 7800 XT", "gfx1101"),
            ("RX 7700 XT", "gfx1101"),
            ("RX 7600 XT", "gfx1102"),
            ("RX 9060 XT", "gfx1200"),
            ("rx 9070 xt", "gfx1201"),
        ] {
            assert_eq!(rx_arch(&format!("AMD Radeon {model}")), Some(arch));
        }
        for unknown in [
            "AMD Radeon(TM) Graphics",
            "Radeon RX 6800M",
            "RX 79000",
            "Radeon 9070",
        ] {
            assert_eq!(rx_arch(unknown), None);
        }
    }

    #[test]
    #[ignore = "requires a Radeon and an active Windows display driver"]
    fn real_dxgi_without_rocm_tools() {
        let card = probe().expect("DXGI should detect the display adapter");
        eprintln!("{card:?}");
        assert_eq!(card.vendor, GpuVendor::Amd);
        assert!(card.total_vram_mb > 0);
        assert!(card.available_vram_mb <= card.total_vram_mb);
        assert_eq!(card.hip_device_index, None);
    }
}
