use super::{ComputeBackend, GpuMonitor, RecoveryError};
use async_trait::async_trait;
use serde_json::Value;
use std::ffi::{c_void, CStr};
use std::time::Duration;
use tokio::sync::OnceCell;

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> *mut c_void;
}
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_release(object: *mut c_void);
}

fn read_sysctl(name: &CStr, bytes: &mut [u8]) -> Option<usize> {
    let mut length = bytes.len();
    // SAFETY: a read-only query with a terminated key and a caller-owned byte buffer.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0).then_some(length)
}

fn sysctl<const N: usize>(name: &CStr) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    (read_sysctl(name, &mut bytes)? == N).then_some(bytes)
}

fn sysctl_text(name: &CStr) -> Option<String> {
    let mut bytes = [0u8; 256];
    let len = read_sysctl(name, &mut bytes)?;
    let text = CStr::from_bytes_until_nul(bytes.get(..len)?)
        .ok()?
        .to_str()
        .ok()?
        .trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn unified_memory_bytes() -> Option<u64> {
    sysctl(c"hw.memsize").map(u64::from_ne_bytes)
}

#[derive(Debug, serde::Serialize)]
pub struct MacHardware {
    pub device_name: Option<String>,
    pub chip_name: Option<String>,
    pub cpu_cores: Option<u32>,
    pub gpu_cores: Option<u32>,
}

fn profile_text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn gpu_cores(profile: &Value, chip: &str) -> Option<u32> {
    let gpu = profile["SPDisplaysDataType"]
        .as_array()?
        .iter()
        .find(|gpu| {
            profile_text(&gpu["sppci_model"]).or_else(|| profile_text(&gpu["_name"])) == Some(chip)
        })?;
    // Different configurations of the same chip can have different GPU counts.
    let count = &gpu["sppci_cores"];
    count
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| profile_text(count)?.parse().ok())
        .filter(|n| *n > 0)
}

impl MacHardware {
    fn from_profile(profile: &Value) -> Self {
        let hardware = &profile["SPHardwareDataType"][0];
        let chip_name = profile_text(&hardware["chip_type"])
            .map(str::to_owned)
            .or_else(|| sysctl_text(c"machdep.cpu.brand_string"));
        Self {
            device_name: profile_text(&hardware["machine_name"])
                .map(str::to_owned)
                .or_else(|| sysctl_text(c"hw.model")),
            cpu_cores: sysctl(c"hw.physicalcpu_max")
                .or_else(|| sysctl(c"hw.physicalcpu"))
                .map(u32::from_ne_bytes)
                .filter(|n| *n > 0),
            gpu_cores: chip_name
                .as_deref()
                .and_then(|chip| gpu_cores(profile, chip)),
            chip_name,
        }
    }

    pub async fn detect() -> &'static Self {
        // Cache static model details only. Memory pressure must stay live.
        static INFO: OnceCell<MacHardware> = OnceCell::const_new();
        INFO.get_or_init(|| async {
            // The mini profile omits personal identifiers. Never send the raw report to the UI.
            let output = tokio::process::Command::new("/usr/sbin/system_profiler")
                .args([
                    "-json",
                    "-detailLevel",
                    "mini",
                    "-timeout",
                    "3",
                    "SPHardwareDataType",
                    "SPDisplaysDataType",
                ])
                .kill_on_drop(true)
                .output();
            let profile = tokio::time::timeout(Duration::from_secs(4), output)
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|out| out.status.success())
                .and_then(|out| serde_json::from_slice(&out.stdout).ok())
                .unwrap_or(Value::Null);
            Self::from_profile(&profile)
        })
        .await
    }
}

pub struct AppleSilicon {
    metal: bool,
}

impl Default for AppleSilicon {
    fn default() -> Self {
        // SAFETY: Metal's Create function returns a retained reference or nil.
        let device = unsafe { MTLCreateSystemDefaultDevice() };
        let metal = !device.is_null();
        if metal {
            unsafe { objc_release(device) };
        }
        Self {
            metal: metal && cfg!(target_arch = "aarch64"),
        }
    }
}

#[async_trait]
impl GpuMonitor for AppleSilicon {
    fn backend(&self) -> ComputeBackend {
        ComputeBackend::AppleMps
    }

    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        // Unified memory has no separate pool of free VRAM.
        Err(RecoveryError::QueryFailed)
    }

    fn unified_memory_ready(&self) -> Result<bool, RecoveryError> {
        if !self.metal {
            return Err(RecoveryError::MetalUnavailable);
        }
        match sysctl(c"kern.memorystatus_vm_pressure_level").map(u32::from_ne_bytes) {
            Some(1) => Ok(true),
            Some(2 | 4) => Ok(false),
            _ => Err(RecoveryError::QueryFailed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn profile_exposes_only_hardware_details_and_matches_the_integrated_gpu() {
        let report = json!({
            "SPHardwareDataType": [{"machine_name": "Mac Studio", "chip_type": "Apple M4 Max",
                "serial_number": "private", "number_processors": "proc 16:0:12:4"}],
            "SPDisplaysDataType": [
                {"_name": "Other GPU", "sppci_cores": "8"},
                {"sppci_model": "Apple M4 Max", "sppci_cores": "40"}
            ]
        });
        let info = MacHardware::from_profile(&report);
        assert_eq!(info.device_name.as_deref(), Some("Mac Studio"));
        assert_eq!(info.chip_name.as_deref(), Some("Apple M4 Max"));
        assert_eq!(info.gpu_cores, Some(40));
        assert!(!serde_json::to_string(&info).unwrap().contains("private"));
    }

    #[test]
    fn missing_gpu_counts_are_never_guessed_from_the_chip() {
        let mut report = json!({"SPDisplaysDataType":[{"_name":"Apple M4 Pro","sppci_cores":16}]});
        assert_eq!(gpu_cores(&report, "Apple M4 Pro"), Some(16));
        assert_eq!(gpu_cores(&report, "Apple M4"), None);
        for count in [Value::Null, json!(0), json!("-1"), json!("unknown")] {
            report["SPDisplaysDataType"][0]["sppci_cores"] = count;
            assert_eq!(gpu_cores(&report, "Apple M4 Pro"), None);
        }
        assert_eq!(MacHardware::from_profile(&Value::Null).gpu_cores, None);
    }
}
