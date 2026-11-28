//! GPU device creation without a window, honoring wgpu's environment overrides (ADR-0023).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::RenderError;

/// How to pick the GPU adapter (ADR-0023).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterRequest {
    /// Backends to enumerate.
    pub backends: wgpu::Backends,
    /// Keep only adapters whose name contains this text, ignoring case.
    pub adapter_name: Option<String>,
    /// Preferred adapter class among the adapters left; ties go to the first enumerated.
    pub power_preference: wgpu::PowerPreference,
    /// Keep only software adapters (lavapipe on Linux, WARP on Windows).
    pub force_fallback_adapter: bool,
}

impl Default for AdapterRequest {
    /// Vulkan, DX12 or Metal, preferring the high-performance hardware adapter.
    fn default() -> Self {
        Self {
            backends: wgpu::Backends::PRIMARY,
            adapter_name: None,
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
        }
    }
}

impl AdapterRequest {
    /// The default request overridden by wgpu's variables `WGPU_BACKEND`, `WGPU_ADAPTER_NAME`
    /// and `WGPU_POWER_PREF` (ADR-0008: `WGPU_BACKEND=vulkan WGPU_ADAPTER_NAME=llvmpipe`).
    pub fn from_env() -> Self {
        let default = Self::default();
        let adapter_name = std::env::var("WGPU_ADAPTER_NAME")
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        Self {
            backends: wgpu::Backends::from_env().unwrap_or(default.backends),
            adapter_name,
            power_preference: wgpu::PowerPreference::from_env().unwrap_or(default.power_preference),
            force_fallback_adapter: false,
        }
    }

    /// The same request restricted to software (fallback) adapters.
    pub fn software(self) -> Self {
        Self {
            force_fallback_adapter: true,
            ..self
        }
    }

    /// Index of the adapter this request selects among `adapters` (in enumeration order): the
    /// name and software filters first, then the power preference in wgpu's order, then the
    /// first enumerated. Unlike wgpu's `initialize_adapter_from_env`, which takes the first
    /// name match, `radeon` picks the discrete Radeon over a Radeon iGPU (ADR-0023).
    fn choose(&self, adapters: &[AdapterInfo]) -> Option<usize> {
        let wanted = self.adapter_name.as_deref().map(str::to_lowercase);
        adapters
            .iter()
            .enumerate()
            .filter(|(_, info)| {
                !self.force_fallback_adapter || info.device_type == GpuDeviceType::Cpu
            })
            .filter(|(_, info)| {
                wanted
                    .as_deref()
                    .is_none_or(|wanted| info.name.to_lowercase().contains(wanted))
            })
            .min_by_key(|(_, info)| preference_rank(self.power_preference, info.device_type))
            .map(|(index, _)| index)
    }

    /// The request in words, for errors.
    fn describe(&self) -> String {
        let mut parts = vec![format!("backends {}", backend_names(self.backends))];
        if let Some(name) = &self.adapter_name {
            parts.push(format!("name containing `{name}` (WGPU_ADAPTER_NAME)"));
        }
        if self.force_fallback_adapter {
            parts.push("software adapters only".to_owned());
        }
        parts.join(", ")
    }
}

/// Rank of a device type for a power preference: lower is better. Same order as wgpu-core's
/// `request_adapter`, so the choice matches what wgpu would pick.
fn preference_rank(preference: wgpu::PowerPreference, device_type: GpuDeviceType) -> u8 {
    let low_power = match preference {
        wgpu::PowerPreference::HighPerformance => false,
        wgpu::PowerPreference::LowPower => true,
        _ => return 0,
    };
    match device_type {
        GpuDeviceType::DiscreteGpu if low_power => 2,
        GpuDeviceType::IntegratedGpu if low_power => 1,
        GpuDeviceType::DiscreteGpu => 1,
        GpuDeviceType::IntegratedGpu => 2,
        GpuDeviceType::Other => 3,
        GpuDeviceType::VirtualGpu => 4,
        GpuDeviceType::Cpu => 5,
    }
}

fn backend_names(backends: wgpu::Backends) -> String {
    let names: Vec<&str> = [
        (wgpu::Backends::VULKAN, "vulkan"),
        (wgpu::Backends::DX12, "dx12"),
        (wgpu::Backends::METAL, "metal"),
        (wgpu::Backends::GL, "gl"),
        (wgpu::Backends::BROWSER_WEBGPU, "webgpu"),
        (wgpu::Backends::NOOP, "noop"),
    ]
    .into_iter()
    .filter(|(flag, _)| backends.contains(*flag))
    .map(|(_, name)| name)
    .collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join("|")
    }
}

/// Graphics API of an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackend {
    /// Vulkan (Windows, Linux; lavapipe).
    Vulkan,
    /// Direct3D 12 (Windows; WARP).
    Dx12,
    /// Metal (Apple).
    Metal,
    /// OpenGL / GLES.
    Gl,
    /// WebGPU in a browser.
    WebGpu,
    /// wgpu's no-op test backend.
    Noop,
}

impl GpuBackend {
    /// Lowercase name as wgpu writes it (`vulkan`, `dx12`, ...): the backend of the golden gate
    /// (ADR-0070).
    pub fn name(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::Dx12 => "dx12",
            Self::Metal => "metal",
            Self::Gl => "gl",
            Self::WebGpu => "webgpu",
            Self::Noop => "noop",
        }
    }
}

impl From<wgpu::Backend> for GpuBackend {
    fn from(backend: wgpu::Backend) -> Self {
        match backend {
            wgpu::Backend::Vulkan => Self::Vulkan,
            wgpu::Backend::Dx12 => Self::Dx12,
            wgpu::Backend::Metal => Self::Metal,
            wgpu::Backend::Gl => Self::Gl,
            wgpu::Backend::BrowserWebGpu => Self::WebGpu,
            wgpu::Backend::Noop => Self::Noop,
        }
    }
}

/// Kind of adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuDeviceType {
    /// Dedicated GPU.
    DiscreteGpu,
    /// GPU sharing memory with the CPU.
    IntegratedGpu,
    /// Virtualized or hosted GPU.
    VirtualGpu,
    /// Software rasterizer (lavapipe, WARP).
    Cpu,
    /// Unknown.
    Other,
}

impl From<wgpu::DeviceType> for GpuDeviceType {
    fn from(device_type: wgpu::DeviceType) -> Self {
        match device_type {
            wgpu::DeviceType::DiscreteGpu => Self::DiscreteGpu,
            wgpu::DeviceType::IntegratedGpu => Self::IntegratedGpu,
            wgpu::DeviceType::VirtualGpu => Self::VirtualGpu,
            wgpu::DeviceType::Cpu => Self::Cpu,
            wgpu::DeviceType::Other => Self::Other,
        }
    }
}

/// Identity of an adapter: written in every capture sidecar and used to gate golden tests
/// (ADR-0008: lavapipe with a pinned Mesa).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdapterInfo {
    /// Adapter name (`llvmpipe (LLVM 20.1.2, 256 bits)`, `AMD Radeon RX 9070 XT`).
    pub name: String,
    /// Graphics API.
    pub backend: GpuBackend,
    /// Hardware or software.
    pub device_type: GpuDeviceType,
    /// Backend-specific vendor id (usually the PCI vendor id).
    pub vendor: u32,
    /// Backend-specific device id (usually the PCI device id).
    pub device: u32,
    /// Driver name (`llvmpipe`, `AMD proprietary driver`).
    pub driver: String,
    /// Driver details, such as the version (`Mesa 25.2.8-0ubuntu0.24.04.5 (LLVM 20.1.2)`).
    pub driver_info: String,
}

impl AdapterInfo {
    /// True for software rasterizers such as lavapipe and WARP.
    pub fn is_software(&self) -> bool {
        self.device_type == GpuDeviceType::Cpu
    }

    /// One-line description for error messages.
    fn line(&self) -> String {
        format!(
            "`{}` ({:?}, {:?})",
            self.name, self.backend, self.device_type
        )
    }
}

impl From<&wgpu::AdapterInfo> for AdapterInfo {
    fn from(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend.into(),
            device_type: info.device_type.into(),
            vendor: info.vendor,
            device: info.device,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }
}

/// Optional device features the renderer enabled because the adapter has them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GpuFeatures {
    /// BC1-7 compressed textures (`TEXTURE_COMPRESSION_BC`).
    pub bc_textures: bool,
    /// GPU timestamps for pass timings (`TIMESTAMP_QUERY`).
    pub timestamp_queries: bool,
}

impl GpuFeatures {
    fn of(features: wgpu::Features) -> Self {
        Self {
            bc_textures: features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            timestamp_queries: features.contains(wgpu::Features::TIMESTAMP_QUERY),
        }
    }

    fn wgpu(self) -> wgpu::Features {
        let mut features = wgpu::Features::empty();
        if self.bc_textures {
            features.insert(wgpu::Features::TEXTURE_COMPRESSION_BC);
        }
        if self.timestamp_queries {
            features.insert(wgpu::Features::TIMESTAMP_QUERY);
        }
        features
    }
}

/// An open GPU device: instance, adapter, device and queue. Cheap to clone (wgpu handles are
/// reference counted), so the UI can draw with the same device.
#[derive(Debug, Clone)]
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: AdapterInfo,
    features: GpuFeatures,
}

impl Gpu {
    /// Opens a device for offscreen rendering, without any window.
    pub fn new(request: &AdapterRequest) -> Result<Self, RenderError> {
        Self::with_instance(Self::create_instance(request), request, None)
    }

    /// The instance [`Gpu::new`] uses: create a window surface from it, then pass both to
    /// [`Gpu::with_instance`] to get an adapter that can present to the surface.
    pub fn create_instance(request: &AdapterRequest) -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        descriptor.backends = request.backends;
        wgpu::Instance::new(descriptor)
    }

    /// Opens a device on `instance`; with `surface`, only adapters that can present to it are
    /// considered.
    pub fn with_instance(
        instance: wgpu::Instance,
        request: &AdapterRequest,
        surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, RenderError> {
        let adapters: Vec<wgpu::Adapter> =
            pollster::block_on(instance.enumerate_adapters(request.backends))
                .into_iter()
                .filter(|adapter| surface.is_none_or(|s| adapter.is_surface_supported(s)))
                .collect();
        let infos: Vec<AdapterInfo> = adapters
            .iter()
            .map(|adapter| AdapterInfo::from(&adapter.get_info()))
            .collect();
        let Some(index) = request.choose(&infos) else {
            let available = if infos.is_empty() {
                "none".to_owned()
            } else {
                infos
                    .iter()
                    .map(AdapterInfo::line)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(RenderError::NoAdapter {
                request: request.describe(),
                available,
            });
        };
        let adapter = adapters[index].clone();
        let info = infos[index].clone();
        check_limits(&adapter, &info)?;

        let features = GpuFeatures::of(adapter.features());
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("ferro_render"),
            required_features: features.wgpu(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&descriptor)).map_err(|err| {
                RenderError::RequestDevice {
                    adapter: info.name.clone(),
                    message: err.to_string(),
                }
            })?;
        tracing::info!(
            adapter = %info.name,
            backend = ?info.backend,
            device_type = ?info.device_type,
            driver = %info.driver_info,
            bc_textures = features.bc_textures,
            timestamp_queries = features.timestamp_queries,
            "GPU device opened"
        );
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            info,
            features,
        })
    }

    /// The wgpu instance (create window surfaces from it).
    pub fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    /// The selected adapter.
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// The logical device.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The device's queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Identity of the adapter.
    pub fn info(&self) -> &AdapterInfo {
        &self.info
    }

    /// Optional features that were enabled.
    pub fn features(&self) -> GpuFeatures {
        self.features
    }
}

/// Runs `body` inside wgpu error scopes, turning validation and out-of-memory errors into
/// [`RenderError::Gpu`] instead of wgpu's default panic.
pub(crate) fn catch_errors<T>(
    device: &wgpu::Device,
    operation: &'static str,
    body: impl FnOnce() -> T,
) -> Result<T, RenderError> {
    let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = body();
    // Scopes pop in reverse order of creation.
    let validation_error = pollster::block_on(validation.pop());
    let memory_error = pollster::block_on(out_of_memory.pop());
    match validation_error.or(memory_error) {
        Some(error) => Err(RenderError::Gpu {
            operation,
            message: error.to_string(),
        }),
        None => Ok(value),
    }
}

/// Fails unless the adapter provides WebGPU's default limits, listing the missing ones.
fn check_limits(adapter: &wgpu::Adapter, info: &AdapterInfo) -> Result<(), RenderError> {
    let mut missing = Vec::new();
    wgpu::Limits::default().check_limits_with_fail_fn(
        &adapter.limits(),
        false,
        |name, wanted, available| missing.push(format!("{name} {available} (needs {wanted})")),
    );
    if missing.is_empty() {
        Ok(())
    } else {
        Err(RenderError::UnsupportedAdapter {
            adapter: info.name.clone(),
            reason: format!("below the WebGPU default limits: {}", missing.join(", ")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AdapterInfo, AdapterRequest, GpuBackend, GpuDeviceType, GpuFeatures};

    fn adapter(name: &str, device_type: GpuDeviceType) -> AdapterInfo {
        AdapterInfo {
            name: name.to_owned(),
            backend: GpuBackend::Vulkan,
            device_type,
            vendor: 0,
            device: 0,
            driver: String::new(),
            driver_info: String::new(),
        }
    }

    fn machine() -> Vec<AdapterInfo> {
        vec![
            adapter("llvmpipe (LLVM 20.1.2, 256 bits)", GpuDeviceType::Cpu),
            adapter("Intel(R) UHD Graphics", GpuDeviceType::IntegratedGpu),
            adapter("AMD Radeon RX 9070 XT", GpuDeviceType::DiscreteGpu),
        ]
    }

    #[test]
    fn default_prefers_the_discrete_gpu() {
        let request = AdapterRequest::default();
        assert_eq!(request.choose(&machine()), Some(2));
        let low = AdapterRequest {
            power_preference: wgpu::PowerPreference::LowPower,
            ..AdapterRequest::default()
        };
        assert_eq!(low.choose(&machine()), Some(1));
        let none = AdapterRequest {
            power_preference: wgpu::PowerPreference::None,
            ..AdapterRequest::default()
        };
        assert_eq!(none.choose(&machine()), Some(0), "enumeration order");
    }

    #[test]
    fn adapter_name_matches_a_case_insensitive_substring() {
        let request = AdapterRequest {
            adapter_name: Some("LLVMpipe".to_owned()),
            ..AdapterRequest::default()
        };
        assert_eq!(request.choose(&machine()), Some(0));
        let missing = AdapterRequest {
            adapter_name: Some("geforce".to_owned()),
            ..AdapterRequest::default()
        };
        assert_eq!(missing.choose(&machine()), None);
    }

    #[test]
    fn power_preference_decides_among_name_matches() {
        // A Ryzen iGPU enumerated before the discrete card, both named "Radeon".
        let adapters = [
            adapter("AMD Radeon(TM) Graphics", GpuDeviceType::IntegratedGpu),
            adapter("AMD Radeon RX 9070 XT", GpuDeviceType::DiscreteGpu),
            adapter("llvmpipe (LLVM 20.1.2, 256 bits)", GpuDeviceType::Cpu),
        ];
        let radeon = |power_preference| AdapterRequest {
            adapter_name: Some("radeon".to_owned()),
            power_preference,
            ..AdapterRequest::default()
        };
        let high = radeon(wgpu::PowerPreference::HighPerformance);
        assert_eq!(high.choose(&adapters), Some(1));
        let low = radeon(wgpu::PowerPreference::LowPower);
        assert_eq!(low.choose(&adapters), Some(0));
        let none = radeon(wgpu::PowerPreference::None);
        assert_eq!(none.choose(&adapters), Some(0), "first match, like wgpu");
    }

    #[test]
    fn software_keeps_only_cpu_adapters() {
        let request = AdapterRequest::default().software();
        assert_eq!(request.choose(&machine()), Some(0));
        assert_eq!(request.choose(&machine()[1..]), None);
        assert!(request.describe().contains("software adapters only"));
        assert!(machine()[0].is_software());
    }

    #[test]
    fn description_lists_backends_and_name() {
        let request = AdapterRequest {
            backends: wgpu::Backends::VULKAN,
            adapter_name: Some("llvmpipe".to_owned()),
            ..AdapterRequest::default()
        };
        assert_eq!(
            request.describe(),
            "backends vulkan, name containing `llvmpipe` (WGPU_ADAPTER_NAME)"
        );
        assert!(
            AdapterRequest::default()
                .describe()
                .starts_with("backends vulkan|dx12|metal")
        );
    }

    #[test]
    fn info_serializes_with_snake_case_enums() {
        let json = serde_json::to_value(adapter("llvmpipe", GpuDeviceType::Cpu)).expect("json");
        assert_eq!(json["backend"], "vulkan");
        assert_eq!(json["device_type"], "cpu");
        // The backend names are wgpu's `Backend::to_str`, which the golden gate compares.
        for backend in [
            wgpu::Backend::Vulkan,
            wgpu::Backend::Dx12,
            wgpu::Backend::Metal,
            wgpu::Backend::Gl,
            wgpu::Backend::BrowserWebGpu,
            wgpu::Backend::Noop,
        ] {
            assert_eq!(
                GpuBackend::from(backend).name(),
                backend.to_str(),
                "{backend:?}"
            );
        }
        let features = GpuFeatures::default();
        assert!(features.wgpu().is_empty());
        let both = GpuFeatures {
            bc_textures: true,
            timestamp_queries: true,
        };
        assert_eq!(GpuFeatures::of(both.wgpu()), both);
    }
}
