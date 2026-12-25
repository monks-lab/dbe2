//! Which dedicated graphics cards this computer has.
//!
//! The NVIDIA driver and the Vulkan loader are opened while running, never linked, so the app starts the same on
//! computers without them.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub name: String,
    /// Dedicated memory.
    pub memory_mb: u64,
    /// `cuda` (NVIDIA) or `vulkan`.
    pub backend: &'static str,
    /// CUDA only: the newest CUDA version the driver runs, as `major * 1000 + minor * 10`.
    pub driver_cuda: Option<i32>,
    /// CUDA only: the card's compute capability, `major * 10 + minor` (61 for a GTX 1050 Ti).
    pub compute: Option<i32>,
}

/// Dedicated cards, each once; NVIDIA cards through CUDA. Detected once per run.
pub fn detect() -> Vec<Gpu> {
    static FOUND: std::sync::OnceLock<Vec<Gpu>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let mut all = cuda().unwrap_or_default();
            for g in vulkan().unwrap_or_default() {
                if !all.iter().any(|a| a.name == g.name || g.name.contains(&a.name)) {
                    all.push(g);
                }
            }
            all
        })
        .clone()
}

#[cfg(any(windows, target_os = "linux"))]
fn cuda() -> Option<Vec<Gpu>> {
    use std::ffi::{c_char, c_int, CStr};
    type Get<T> = unsafe extern "C" fn(*mut T) -> c_int;
    #[cfg(windows)]
    const DRIVER: &str = "nvcuda.dll";
    #[cfg(not(windows))]
    const DRIVER: &str = "libcuda.so.1";
    // SAFETY: the NVIDIA driver library, with the signatures of `cuda.h`. Buffers outlive the calls, and every call's
    // status is checked before its output is read.
    unsafe {
        let lib = libloading::Library::new(DRIVER).ok()?;
        let init: libloading::Symbol<unsafe extern "C" fn(u32) -> c_int> = lib.get(b"cuInit\0").ok()?;
        let version: libloading::Symbol<Get<c_int>> = lib.get(b"cuDriverGetVersion\0").ok()?;
        let count: libloading::Symbol<Get<c_int>> = lib.get(b"cuDeviceGetCount\0").ok()?;
        let device: libloading::Symbol<unsafe extern "C" fn(*mut c_int, c_int) -> c_int> =
            lib.get(b"cuDeviceGet\0").ok()?;
        let name: libloading::Symbol<unsafe extern "C" fn(*mut c_char, c_int, c_int) -> c_int> =
            lib.get(b"cuDeviceGetName\0").ok()?;
        let memory: libloading::Symbol<unsafe extern "C" fn(*mut usize, c_int) -> c_int> =
            lib.get(b"cuDeviceTotalMem_v2\0").ok()?;
        let attribute: libloading::Symbol<unsafe extern "C" fn(*mut c_int, c_int, c_int) -> c_int> =
            lib.get(b"cuDeviceGetAttribute\0").ok()?;
        if init(0) != 0 {
            return None;
        }
        let (mut v, mut n) = (0, 0);
        if version(&raw mut v) != 0 || count(&raw mut n) != 0 {
            return None;
        }
        let mut out = Vec::new();
        for i in 0..n {
            let (mut d, mut bytes, mut text) = (0, 0usize, [0 as c_char; 128]);
            if device(&raw mut d, i) != 0 || name(text.as_mut_ptr(), 128, d) != 0 || memory(&raw mut bytes, d) != 0 {
                continue;
            }
            let attr = |id: c_int| {
                let mut value = 0;
                (attribute(&raw mut value, id, d) == 0).then_some(value)
            };
            // CU_DEVICE_ATTRIBUTE_INTEGRATED: shares the processor's memory.
            if attr(18) == Some(1) {
                continue;
            }
            // CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR and _MINOR.
            let compute = attr(75).zip(attr(76)).map(|(a, b)| a * 10 + b);
            out.push(Gpu {
                name: CStr::from_ptr(text.as_ptr()).to_string_lossy().trim().to_string(),
                memory_mb: (bytes / (1024 * 1024)) as u64,
                backend: "cuda",
                driver_cuda: Some(v),
                compute,
            });
        }
        Some(out)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn cuda() -> Option<Vec<Gpu>> {
    None
}

#[cfg(any(windows, target_os = "linux"))]
fn vulkan() -> Option<Vec<Gpu>> {
    use ash::vk;
    // SAFETY: the system's Vulkan loader; the instance is destroyed before the loader is dropped, and nothing made
    // from it is kept.
    unsafe {
        let entry = ash::Entry::load().ok()?;
        let info = vk::InstanceCreateInfo::default();
        let instance = entry.create_instance(&info, None).ok()?;
        let devices = instance.enumerate_physical_devices().unwrap_or_default();
        let out = devices
            .into_iter()
            .filter_map(|d| {
                let p = instance.get_physical_device_properties(d);
                if p.device_type != vk::PhysicalDeviceType::DISCRETE_GPU {
                    return None;
                }
                let m = instance.get_physical_device_memory_properties(d);
                let bytes: u64 = m.memory_heaps[..m.memory_heap_count as usize]
                    .iter()
                    .filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
                    .map(|h| h.size)
                    .max()?;
                Some(Gpu {
                    name: p.device_name_as_c_str().ok()?.to_string_lossy().trim().to_string(),
                    memory_mb: bytes / (1024 * 1024),
                    backend: "vulkan",
                    driver_cuda: None,
                    compute: None,
                })
            })
            .collect();
        instance.destroy_instance(None);
        Some(out)
    }
}

/// On Apple silicon the engine uses the graphics cores through Metal without any setting.
#[cfg(not(any(windows, target_os = "linux")))]
fn vulkan() -> Option<Vec<Gpu>> {
    None
}

#[cfg(test)]
mod tests {
    /// Runs on every machine, with or without a card: detection must never fail the app.
    #[test]
    fn detection_never_panics() {
        for g in super::detect() {
            eprintln!("{g:?}");
            assert!(!g.name.is_empty() && g.memory_mb > 0);
        }
    }
}
