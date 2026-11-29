//! Resources uploaded to a [`Renderer`] once and referenced by handle (ADR-0020): meshes,
//! textures, materials, HDR environments and probe grids (ADR-0102), color grading LUTs
//! (ADR-0104).

use ferro_assets::{TextureData, TextureFormat};

use super::Renderer;
use crate::error::RenderError;
use crate::gpu::catch_errors;
use crate::handle::{
    EnvironmentHandle, LutHandle, MaterialHandle, MeshHandle, ProbeGridHandle, TextureHandle,
};
use crate::ibl::EnvironmentMaps;
use crate::lut::{GpuLut, Lut3d};
use crate::material::{GpuMaterial, MaterialDesc, MaterialError, TextureSlot};
use crate::mesh;
use crate::probes::{GpuProbeGrid, ProbeGrid};
use crate::texture::{self, GpuTexture};

/// Textures bound to material slots left empty (and to the decal atlas of scenes without one).
#[derive(Debug)]
pub(super) struct DefaultTextures {
    pub(super) albedo: GpuTexture,
    pub(super) normal: GpuTexture,
    orm: GpuTexture,
}

impl DefaultTextures {
    /// White albedo, flat normal (128, 128, 255), white ORM.
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        adapter: &str,
    ) -> Result<Self, RenderError> {
        let solid = |label: &str, format, rgba| {
            texture::upload(device, queue, adapter, label, &texture::solid(format, rgba)).map_err(
                |source| RenderError::Texture {
                    label: label.to_owned(),
                    source,
                },
            )
        };
        Ok(Self {
            albedo: solid("default albedo", TextureFormat::Rgba8UnormSrgb, [255; 4])?,
            normal: solid(
                "default normal",
                TextureFormat::Rgba8Unorm,
                [128, 128, 255, 255],
            )?,
            orm: solid("default orm", TextureFormat::Rgba8Unorm, [255; 4])?,
        })
    }
}

/// Index of the next resource of `kind`, or an error past `u32::MAX` resources.
pub(super) fn next_index(kind: &'static str, count: usize) -> Result<u32, RenderError> {
    u32::try_from(count).map_err(|_| RenderError::TooManyResources {
        kind,
        max: u32::MAX,
    })
}

/// Smallest height of an environment image.
const MIN_ENVIRONMENT_HEIGHT: u32 = 8;

/// Fails unless `image` is an equirectangular HDR image the bake can read (ADR-0102).
fn check_equirect(label: &str, image: &TextureData, max_side: u32) -> Result<(), RenderError> {
    let invalid = |expected: String, found: String| RenderError::InvalidEnvironment {
        label: label.to_owned(),
        expected,
        found,
    };
    if !matches!(
        image.format,
        TextureFormat::Rgba16Float | TextureFormat::Rgba32Float
    ) {
        return Err(invalid(
            "an HDR image in Rgba16Float or Rgba32Float (load .hdr or .exr files)".to_owned(),
            format!("{:?}", image.format),
        ));
    }
    if image.cube || image.layers != 1 {
        return Err(invalid(
            "a single equirectangular image".to_owned(),
            format!("{} layers (cube: {})", image.layers, image.cube),
        ));
    }
    if image.width != 2 * image.height || image.height < MIN_ENVIRONMENT_HEIGHT {
        return Err(invalid(
            format!(
                "an equirectangular image twice as wide as tall, at least {}x{MIN_ENVIRONMENT_HEIGHT}",
                2 * MIN_ENVIRONMENT_HEIGHT
            ),
            format!("{}x{}", image.width, image.height),
        ));
    }
    if image.width > max_side {
        return Err(invalid(
            format!("at most {max_side} pixels wide (device limit)"),
            format!("{} pixels", image.width),
        ));
    }
    image
        .validate()
        .map_err(|err| invalid("consistent pixel data".to_owned(), err.to_string()))?;
    // One infinite texel would turn every SH coefficient and much of the specular cube into
    // NaN, and with them the light of every surface (ADR-0102).
    match first_non_finite(image) {
        Some((x, y, value)) => Err(invalid(
            "finite radiance in every texel".to_owned(),
            format!("{value} at texel ({x}, {y})"),
        )),
        None => Ok(()),
    }
}

/// `nan`, `inf` or `-inf` for a value that is not finite, from whether it is a NaN and its sign.
fn non_finite_name(nan: bool, negative: bool) -> &'static str {
    match (nan, negative) {
        (true, _) => "nan",
        (false, false) => "inf",
        (false, true) => "-inf",
    }
}

/// The name of the little-endian `f16` in `bytes` if it is not finite (all exponent bits set).
fn non_finite_f16(bytes: [u8; 2]) -> Option<&'static str> {
    let bits = u16::from_le_bytes(bytes);
    (bits & 0x7c00 == 0x7c00).then(|| non_finite_name(bits & 0x03ff != 0, bits & 0x8000 != 0))
}

/// The name of the little-endian `f32` in `bytes` if it is not finite.
fn non_finite_f32(bytes: [u8; 4]) -> Option<&'static str> {
    let value = f32::from_le_bytes(bytes);
    (!value.is_finite()).then(|| non_finite_name(value.is_nan(), value.is_sign_negative()))
}

/// The first texel of level 0 of the HDR `image` (row by row) whose radiance (RGB) is not
/// finite, with its value: `inf`, `-inf` or `nan`.
fn first_non_finite(image: &TextureData) -> Option<(u32, u32, &'static str)> {
    let level = image.mips.first()?;
    let (index, value) = match image.format {
        TextureFormat::Rgba16Float => {
            level
                .as_chunks::<8>()
                .0
                .iter()
                .enumerate()
                .find_map(|(index, texel)| {
                    let rgb = &texel.as_chunks::<2>().0[..3];
                    rgb.iter()
                        .find_map(|&c| non_finite_f16(c))
                        .map(|v| (index, v))
                })
        }
        TextureFormat::Rgba32Float => {
            level
                .as_chunks::<16>()
                .0
                .iter()
                .enumerate()
                .find_map(|(index, texel)| {
                    let rgb = &texel.as_chunks::<4>().0[..3];
                    rgb.iter()
                        .find_map(|&c| non_finite_f32(c))
                        .map(|v| (index, v))
                })
        }
        _ => None,
    }?;
    let index = u32::try_from(index).ok()?;
    Some((index % image.width, index / image.width, value))
}

/// Uploads level 0 of the checked equirectangular `image` for the bake to read.
fn upload_equirect(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    image: &TextureData,
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: image.width,
        height: image.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: texture::wgpu_format(image.format),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (_, texel) = image.format.block();
    let bytes_per_row = image.width * u32::try_from(texel).unwrap_or(16);
    queue.write_texture(
        texture.as_image_copy(),
        &image.mips[0],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(image.height),
        },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

impl Renderer {
    /// Uploads `mesh`; tangents are generated if it has none (ADR-0021). `label` (usually the
    /// asset path) names the mesh in errors and GPU debuggers.
    pub fn add_mesh(
        &mut self,
        label: &str,
        mesh: &ferro_assets::MeshData,
    ) -> Result<MeshHandle, RenderError> {
        let handle = MeshHandle::new(next_index("mesh", self.meshes.len())?);
        let device = self.gpu.device();
        let layout = &self.layouts.wireframe;
        let uploaded = catch_errors(device, "uploading a mesh", || {
            mesh::upload(device, layout, label, mesh)
        })?
        .map_err(|source| RenderError::Mesh {
            label: label.to_owned(),
            source,
        })?;
        self.meshes.push(uploaded);
        Ok(handle)
    }

    /// Uploads `texture` with all its mip levels and layers. BC formats need an adapter with
    /// `TEXTURE_COMPRESSION_BC` and fail with a clear error otherwise.
    pub fn add_texture(
        &mut self,
        label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        let handle = TextureHandle::new(next_index("texture", self.textures.len())?);
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let adapter = &self.gpu.info().name;
        let uploaded = catch_errors(device, "uploading a texture", || {
            texture::upload(device, queue, adapter, label, texture)
        })?
        .map_err(|source| RenderError::Texture {
            label: label.to_owned(),
            source,
        })?;
        self.textures.push(uploaded);
        let bytes: usize = texture.mips.iter().map(Vec::len).sum();
        self.texture_bytes += bytes as u64;
        Ok(handle)
    }

    /// Creates a material. Textures must exist and match their slot (sRGB albedo, linear
    /// normal and ORM maps).
    pub fn add_material(
        &mut self,
        label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        let handle = MaterialHandle::new(next_index("material", self.materials.len())?);
        let material = self.build_material(label, desc)?;
        self.materials.push(material);
        Ok(handle)
    }

    /// Replaces material `handle` with `desc` (hot reload): instances keep the handle.
    pub fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        let Some(current) = self.materials.get(handle.slot()) else {
            return Err(RenderError::UnknownHandle {
                kind: "material",
                index: handle.index(),
                loaded: self.materials.len(),
            });
        };
        let label = current.label.clone();
        let material = self.build_material(&label, desc)?;
        self.materials[handle.slot()] = material;
        Ok(())
    }

    /// The description material `handle` was created from.
    pub fn material(&self, handle: MaterialHandle) -> Option<&MaterialDesc> {
        self.materials.get(handle.slot()).map(|m| &m.desc)
    }

    /// Number of triangles of mesh `handle`.
    pub fn mesh_triangles(&self, handle: MeshHandle) -> Option<u32> {
        self.meshes.get(handle.slot()).map(|m| m.triangle_count)
    }

    fn build_material(&self, label: &str, desc: &MaterialDesc) -> Result<GpuMaterial, RenderError> {
        let material_error = |source| RenderError::Material {
            label: label.to_owned(),
            source,
        };
        desc.validate().map_err(material_error)?;
        let slots = [
            (TextureSlot::Albedo, desc.albedo, &self.defaults.albedo),
            (TextureSlot::Normal, desc.normal, &self.defaults.normal),
            (TextureSlot::Orm, desc.orm, &self.defaults.orm),
        ];
        let mut views = Vec::with_capacity(slots.len());
        for (slot, handle, default) in slots {
            let texture = match handle {
                None => default,
                Some(handle) => self.textures.get(handle.slot()).ok_or_else(|| {
                    material_error(MaterialError::new(
                        slot.field(),
                        format!("a texture handle below {}", self.textures.len()),
                        handle.index().to_string(),
                    ))
                })?,
            };
            slot.check(&texture.info).map_err(material_error)?;
            views.push(&texture.view);
        }
        let textures = [views[0], views[1], views[2]];
        let device = self.gpu.device();
        catch_errors(device, "creating a material", || {
            GpuMaterial::new(
                device,
                self.gpu.queue(),
                &self.layouts.material,
                &self.sampler,
                label,
                desc,
                textures,
            )
        })
    }

    /// Bakes an HDR environment (ADR-0102) from the equirectangular `image` (`Rgba16Float` or
    /// `Rgba32Float`, twice as wide as tall, as `ferro_assets` loads `.hdr` and `.exr` files):
    /// its cube map, SH irradiance and prefiltered reflections are computed on the GPU now.
    /// Use it in [`crate::RenderScene::environment`].
    pub fn add_environment(
        &mut self,
        label: &str,
        image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        let handle = EnvironmentHandle::new(next_index("environment", self.environments.len())?);
        let device = self.gpu.device().clone();
        let queue = self.gpu.queue().clone();
        check_equirect(label, image, device.limits().max_texture_dimension_2d)?;
        let maps = catch_errors(&device, "baking an environment", || {
            let source = upload_equirect(&device, &queue, label, image);
            let maps = EnvironmentMaps::for_equirect(
                &device,
                &self.layouts.sky,
                &self.linear_sampler,
                label,
                image.width,
            );
            self.baker
                .bake_equirect(&device, &queue, &self.linear_sampler, &source, &maps)
                .map(|()| maps)
        })??;
        self.texture_bytes += maps.bytes;
        self.environments.push(maps);
        Ok(handle)
    }

    /// Uploads a light probe grid (ADR-0102) for [`crate::RenderScene::probes`].
    pub fn add_probe_grid(
        &mut self,
        label: &str,
        grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        let handle = ProbeGridHandle::new(next_index("probe grid", self.probe_grids.len())?);
        grid.validate().map_err(|source| RenderError::ProbeGrid {
            label: label.to_owned(),
            source,
        })?;
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let uploaded = catch_errors(device, "uploading a probe grid", || {
            GpuProbeGrid::new(
                device,
                queue,
                label,
                &grid.uniform(),
                &grid.gpu_coefficients(),
            )
        })?;
        self.probe_grids.push(uploaded);
        Ok(handle)
    }

    /// Uploads a color grading LUT (ADR-0104) for [`crate::RenderSettings::lut`].
    pub fn add_lut(&mut self, label: &str, lut: &Lut3d) -> Result<LutHandle, RenderError> {
        let handle = LutHandle::new(next_index("LUT", self.luts.len())?);
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let uploaded = catch_errors(device, "uploading a LUT", || {
            GpuLut::new(
                device,
                queue,
                &self.layouts.lut,
                &self.linear_sampler,
                label,
                lut,
            )
        })?;
        self.texture_bytes += uploaded.bytes;
        self.luts.push(uploaded);
        Ok(handle)
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::{TextureData, TextureFormat};

    use super::{check_equirect, next_index};
    use crate::error::RenderError;

    fn image(format: TextureFormat, width: u32, height: u32) -> TextureData {
        let (_, texel) = format.block();
        TextureData {
            width,
            height,
            layers: 1,
            cube: false,
            format,
            mips: vec![vec![0; width as usize * height as usize * texel]],
        }
    }

    fn found(result: Result<(), RenderError>) -> String {
        match result {
            Err(RenderError::InvalidEnvironment { found, .. }) => found,
            other => panic!("expected an invalid environment, got {other:?}"),
        }
    }

    #[test]
    fn environment_images_must_be_hdr_equirectangular() {
        let ok = image(TextureFormat::Rgba16Float, 64, 32);
        assert!(check_equirect("sky", &ok, 8192).is_ok());
        assert!(check_equirect("sky", &image(TextureFormat::Rgba32Float, 16, 8), 8192).is_ok());
        let ldr = image(TextureFormat::Rgba8UnormSrgb, 64, 32);
        assert_eq!(found(check_equirect("sky", &ldr, 8192)), "Rgba8UnormSrgb");
        let square = image(TextureFormat::Rgba16Float, 32, 32);
        let err = check_equirect("hdri/noon.exr", &square, 8192).expect_err("not 2:1");
        assert_eq!(
            err.to_string(),
            "environment `hdri/noon.exr`: expected an equirectangular image twice as wide as \
             tall, at least 16x8, found 32x32"
        );
        assert_eq!(found(check_equirect("sky", &ok, 32)), "64 pixels");
        let mut cube = ok.clone();
        cube.layers = 6;
        assert!(found(check_equirect("sky", &cube, 8192)).starts_with("6 layers"));
        let mut short = ok;
        short.mips[0].pop();
        assert!(check_equirect("sky", &short, 8192).is_err());
    }

    #[test]
    fn environment_texels_must_be_finite() {
        // Texel (5, 3) of a 16 x 8 image, channel g: one bad value poisons the whole bake.
        let texel = 3 * 16 + 5;
        let mut hot = image(TextureFormat::Rgba32Float, 16, 8);
        let at = texel * 16 + 4;
        hot.mips[0][at..at + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        let err = check_equirect("hdri/noon.exr", &hot, 8192).expect_err("an infinite texel");
        assert_eq!(
            err.to_string(),
            "environment `hdri/noon.exr`: expected finite radiance in every texel, found inf \
             at texel (5, 3)"
        );
        hot.mips[0][at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(
            found(check_equirect("sky", &hot, 8192)),
            "nan at texel (5, 3)"
        );
        // Half floats: +inf is 0x7c00, -inf 0xfc00, a NaN has mantissa bits too. The largest
        // finite half (65504, 0x7bff) is fine, and so is a non-finite alpha (never read).
        let mut half = image(TextureFormat::Rgba16Float, 16, 8);
        let at = texel * 8 + 2;
        for (bits, expected) in [(0x7c00_u16, "inf"), (0xfc00, "-inf"), (0x7e01, "nan")] {
            half.mips[0][at..at + 2].copy_from_slice(&bits.to_le_bytes());
            assert_eq!(
                found(check_equirect("sky", &half, 8192)),
                format!("{expected} at texel (5, 3)")
            );
        }
        half.mips[0][at..at + 2].copy_from_slice(&0x7bff_u16.to_le_bytes());
        half.mips[0][at + 4..at + 6].copy_from_slice(&0x7c00_u16.to_le_bytes());
        assert!(check_equirect("sky", &half, 8192).is_ok());
    }

    #[test]
    fn resource_indices_are_counted() {
        assert_eq!(next_index("mesh", 3).ok(), Some(3));
    }
}
