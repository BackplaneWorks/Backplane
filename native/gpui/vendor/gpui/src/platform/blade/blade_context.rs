use anyhow::Context as _;
use blade_graphics as gpu;
use std::sync::Arc;
use util::ResultExt;

#[cfg(target_os = "linux")]
static AUTO_NARROWED_VK_DRIVER_FILES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Record whether `VK_DRIVER_FILES` was narrowed automatically by the application rather than set
/// by the user. When `true` and Vulkan context initialization fails on Linux, `BladeContext::new`
/// unsets `VK_DRIVER_FILES` and retries once with default Vulkan ICD discovery.
#[cfg(target_os = "linux")]
pub fn set_vk_driver_files_auto_narrowed(narrowed: bool) {
    AUTO_NARROWED_VK_DRIVER_FILES.store(narrowed, std::sync::atomic::Ordering::Release);
}

#[cfg(target_os = "linux")]
static ON_FAILURE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Backplane (PATCH.md): what to do when no GPU could be opened, before that is reported. For an application that chose
/// the Vulkan drivers itself and would start anew without that choice: unlike `set_vk_driver_files_auto_narrowed` this
/// changes no environment variable here, so the GPU can still be opened beside other threads.
#[cfg(target_os = "linux")]
pub fn on_gpu_init_failure(act: fn()) {
    let _ = ON_FAILURE.set(act);
}

/// Pure retry helper for auto-narrowed `VK_DRIVER_FILES` fallback (Backplane patch, PATCH.md).
/// Re-exported so the client can unit-test the fallback state machine deterministically.
#[cfg(target_os = "linux")]
pub fn init_gpu_with_vk_driver_fallback<T, E: std::fmt::Debug>(
    mut init: impl FnMut() -> Result<T, E>,
    should_retry: impl Fn(&E) -> bool,
    take_auto_narrowed: impl FnOnce() -> bool,
    clear_vk_driver_files: impl FnOnce(),
) -> Result<T, E> {
    match init() {
        Ok(ctx) => Ok(ctx),
        Err(err) if should_retry(&err) && take_auto_narrowed() => {
            log::warn!(
                "Vulkan init failed with auto-narrowed VK_DRIVER_FILES ({err:?}); \
                 unsetting VK_DRIVER_FILES and retrying with default ICD discovery"
            );
            clear_vk_driver_files();
            init()
        }
        Err(err) => Err(err),
    }
}

#[cfg_attr(target_os = "macos", derive(Clone))]
pub struct BladeContext {
    pub(super) gpu: Arc<gpu::Context>,
}

impl BladeContext {
    /// A client that narrowed Vulkan discovery may need to change the
    /// environment on failure. Keep that path ahead of any X11 workers.
    #[cfg(target_os = "linux")]
    pub(crate) fn may_retry_driver_discovery() -> bool {
        AUTO_NARROWED_VK_DRIVER_FILES.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn new() -> anyhow::Result<Self> {
        let device_id_forced = match std::env::var("ZED_DEVICE_ID") {
            Ok(val) => parse_pci_id(&val)
                .context("Failed to parse device ID from `ZED_DEVICE_ID` environment variable")
                .log_err(),
            Err(std::env::VarError::NotPresent) => None,
            err => {
                err.context("Failed to read value of `ZED_DEVICE_ID` environment variable")
                    .log_err();
                None
            }
        };
        let desc = gpu::ContextDesc {
            presentation: true,
            validation: false,
            device_id: device_id_forced.unwrap_or(0),
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        let ctx = init_gpu_with_vk_driver_fallback(
            || unsafe { gpu::Context::init(desc.clone()) },
            |err| {
                !matches!(
                    err,
                    gpu::NotSupportedError::Platform(gpu::PlatformError::Loading(_))
                )
            },
            || AUTO_NARROWED_VK_DRIVER_FILES.swap(false, std::sync::atomic::Ordering::AcqRel),
            || {
                // SAFETY: Linux clients call `BladeContext::new()` before `LinuxCommon::new()`
                // spawns worker/timer threads and before `main()` starts background threads. On
                // the primary incompatible-ICD failure path, Vulkan fails before creating any
                // instance or driver threads (late post-instance failures are a best-effort recovery
                // before panicking startup).
                unsafe {
                    std::env::remove_var("VK_DRIVER_FILES");
                }
            },
        )
        .map_err(|e| {
            if let Some(act) = ON_FAILURE.get() {
                log::warn!("Vulkan init failed: {e:?}");
                act();
            }
            anyhow::anyhow!("{e:?}")
        })?;
        #[cfg(not(target_os = "linux"))]
        let ctx = unsafe { gpu::Context::init(desc) }.map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let gpu = Arc::new(ctx);
        Ok(Self { gpu })
    }
}

fn parse_pci_id(id: &str) -> anyhow::Result<u32> {
    let mut id = id.trim();

    if id.starts_with("0x") || id.starts_with("0X") {
        id = &id[2..];
    }
    let is_hex_string = id.chars().all(|c| c.is_ascii_hexdigit());
    let is_4_chars = id.len() == 4;
    anyhow::ensure!(
        is_4_chars && is_hex_string,
        "Expected a 4 digit PCI ID in hexadecimal format"
    );

    u32::from_str_radix(id, 16).context("parsing PCI ID as hex")
}

#[cfg(test)]
mod tests {
    use super::parse_pci_id;

    #[test]
    fn test_parse_device_id() {
        assert!(parse_pci_id("0xABCD").is_ok());
        assert!(parse_pci_id("ABCD").is_ok());
        assert!(parse_pci_id("abcd").is_ok());
        assert!(parse_pci_id("1234").is_ok());
        assert!(parse_pci_id("123").is_err());
        assert_eq!(
            parse_pci_id(&format!("{:x}", 0x1234)).unwrap(),
            parse_pci_id(&format!("{:X}", 0x1234)).unwrap(),
        );

        assert_eq!(
            parse_pci_id(&format!("{:#x}", 0x1234)).unwrap(),
            parse_pci_id(&format!("{:#X}", 0x1234)).unwrap(),
        );
        assert_eq!(
            parse_pci_id(&format!("{:#x}", 0x1234)).unwrap(),
            parse_pci_id(&format!("{:#X}", 0x1234)).unwrap(),
        );
    }
}
