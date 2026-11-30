//! Names of the bench baselines (ADR-0203): the key of an adapter and the content path of the
//! baseline of a scene measured on it.

use ferro_app::BUILTIN_PREFIX;
use ferro_render::AdapterInfo;

/// Folder of the baselines in a game's content folder.
pub const BENCH_DIR: &str = "bench";

/// The key of `adapter` in baseline names: its name and backend in lowercase, every run of
/// characters other than ASCII letters and digits turned into one `-`
/// (`amd-radeon-rx-9070-xt-vulkan`). The driver is not part of it: a driver update must not
/// orphan the baselines.
pub fn adapter_key(adapter: &AdapterInfo) -> String {
    let text = format!("{} {}", adapter.name, adapter.backend.name());
    let mut key = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_lowercase());
        } else if !key.is_empty() && !key.ends_with('-') {
            key.push('-');
        }
    }
    let key = key.trim_end_matches('-');
    if key.is_empty() {
        "unknown".to_owned()
    } else {
        key.to_owned()
    }
}

/// The name of `scene` (`scenes/fps_course.ron` or `builtin:arena`) in baseline names: the file
/// name without its extension, as for goldens (`fps_course`), or `builtin-<name>`; characters
/// other than ASCII letters, digits, `_` and `-` become `-`.
pub fn scene_label(scene: &str) -> String {
    let (prefix, name) = match scene.strip_prefix(BUILTIN_PREFIX) {
        Some(name) => ("builtin-", name),
        None => {
            let file = scene.rsplit('/').next().unwrap_or(scene);
            ("", file.rsplit_once('.').map_or(file, |(stem, _)| stem))
        }
    };
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{prefix}{name}")
}

/// The content path of the baseline of `scene` on the adapter whose key is `key`:
/// `bench/<scene>.<key>.json`.
pub fn baseline_path(scene: &str, key: &str) -> String {
    format!("{BENCH_DIR}/{}.{key}.json", scene_label(scene))
}

#[cfg(test)]
mod tests {
    use ferro_render::{AdapterInfo, GpuBackend, GpuDeviceType};

    use super::{adapter_key, baseline_path, scene_label};

    fn adapter(name: &str, backend: GpuBackend) -> AdapterInfo {
        AdapterInfo {
            name: name.to_owned(),
            backend,
            device_type: GpuDeviceType::DiscreteGpu,
            vendor: 0x1002,
            device: 0x7550,
            driver: "AMD proprietary driver".to_owned(),
            driver_info: "25.10.1".to_owned(),
        }
    }

    #[test]
    fn adapter_keys_are_name_and_backend_in_lowercase() {
        assert_eq!(
            adapter_key(&adapter("AMD Radeon RX 9070 XT", GpuBackend::Vulkan)),
            "amd-radeon-rx-9070-xt-vulkan"
        );
        assert_eq!(
            adapter_key(&adapter("AMD Radeon RX 9070 XT", GpuBackend::Dx12)),
            "amd-radeon-rx-9070-xt-dx12"
        );
        assert_eq!(
            adapter_key(&adapter(
                "llvmpipe (LLVM 20.1.2, 256 bits)",
                GpuBackend::Vulkan
            )),
            "llvmpipe-llvm-20-1-2-256-bits-vulkan"
        );
        assert_eq!(
            adapter_key(&adapter("  --  ", GpuBackend::Gl)),
            "gl",
            "separators at the ends are dropped"
        );
        let mut info = adapter("AMD Radeon RX 9070 XT", GpuBackend::Vulkan);
        info.driver_info = "26.1.1".to_owned();
        assert_eq!(
            adapter_key(&info),
            "amd-radeon-rx-9070-xt-vulkan",
            "no driver"
        );
    }

    #[test]
    fn baselines_are_named_after_the_scene_file_and_the_adapter() {
        assert_eq!(scene_label("scenes/fps_course.ron"), "fps_course");
        assert_eq!(scene_label("scenes/drills/peek wide.ron"), "peek-wide");
        assert_eq!(scene_label("builtin:arena"), "builtin-arena");
        assert_eq!(scene_label("range_a"), "range_a");
        assert_eq!(
            baseline_path("scenes/fps_course.ron", "amd-radeon-rx-9070-xt-vulkan"),
            "bench/fps_course.amd-radeon-rx-9070-xt-vulkan.json"
        );
    }
}
