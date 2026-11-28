//! Steps 4 and 7 of a model import (ADR-0033): per material, the texture size and sources,
//! then the albedo (delighted, optionally stylized), normal, ORM and emissive maps, compressed.

use std::collections::BTreeMap;

use crate::color::ColorSpace;
use crate::mesh::MeshData;
use crate::model::{AlphaMode, Mesh, Model, ModelImage, TextureRef, TextureSlot};
use crate::pipeline::bake::BakedMaps;
use crate::pipeline::compress::BcFormat;
use crate::pipeline::config::{Budget, ImportConfig};
use crate::pipeline::delight::delight;
use crate::pipeline::filter::{Edge, Plane, uv_coverage};
use crate::pipeline::maps::{
    FLAT_NORMAL, OrmSources, apply_occlusion_strength, color_levels, encode, normal_levels,
    pack_orm, scale_normals,
};
use crate::pipeline::report::TextureRole;
use crate::pipeline::stylize::{stylize_albedo, stylize_normals};
use crate::pipeline::texel::{SurfaceStats, texture_size};
use crate::raster::{LinearImage, Rgba8Image};
use crate::texture::TextureData;

/// What a material of LOD0 gets: source textures, size, whether it is baked.
#[derive(Debug, Clone)]
pub(crate) struct MaterialPlan<'a> {
    /// Material index (`None`: primitives without material).
    pub material: Option<usize>,
    /// Source base color texture.
    pub base_color: Option<&'a Rgba8Image>,
    /// Source metallic-roughness texture.
    pub metallic_roughness: Option<&'a Rgba8Image>,
    /// Source normal map.
    pub normal: Option<&'a Rgba8Image>,
    /// Source occlusion texture.
    pub occlusion: Option<&'a Rgba8Image>,
    /// Source emissive texture.
    pub emissive: Option<&'a Rgba8Image>,
    /// glTF `normalTexture.scale` of the source normal map.
    pub normal_scale: f32,
    /// glTF `occlusionTexture.strength` of the source occlusion.
    pub occlusion_strength: f32,
    /// The material ignores alpha.
    pub opaque: bool,
    /// Surface and UV area of its triangles.
    pub stats: SurfaceStats,
    /// Texture size of every role (ADR-0033).
    pub size: u32,
    /// The profile bakes and Blender is available.
    pub wants_bake: bool,
    /// Baked: wanted, and the material has UVs.
    pub bake: bool,
}

/// One plan per material of `mesh` (the normalized source), sized from `budget`.
pub(crate) fn plan_materials<'a>(
    mesh: &Mesh,
    model: &'a Model,
    budget: &Budget,
    config: &ImportConfig,
    blender: bool,
) -> Vec<MaterialPlan<'a>> {
    let mut stats: BTreeMap<Option<usize>, SurfaceStats> = BTreeMap::new();
    for primitive in &mesh.primitives {
        let entry = stats.entry(primitive.material).or_default();
        *entry = entry.plus(SurfaceStats::of(&primitive.data));
    }
    stats
        .into_iter()
        .map(|(material, stats)| {
            let source = material.and_then(|i| model.materials.get(i));
            let image = |slot: TextureSlot| {
                source
                    .and_then(|m| m.texture(slot))
                    .and_then(|t: TextureRef| model.images.get(t.image))
                    .map(|image: &ModelImage| &image.image)
            };
            let base_color = image(TextureSlot::BaseColor);
            let metallic_roughness = image(TextureSlot::MetallicRoughness);
            let normal = image(TextureSlot::Normal);
            let occlusion = image(TextureSlot::Occlusion);
            let emissive = image(TextureSlot::Emissive);
            let source_edge = [base_color, metallic_roughness, normal, occlusion, emissive]
                .into_iter()
                .flatten()
                .map(|image| image.width().max(image.height()))
                .max();
            let wants_bake = blender && budget.bake;
            MaterialPlan {
                material,
                base_color,
                metallic_roughness,
                normal,
                occlusion,
                emissive,
                normal_scale: source.map_or(1.0, |m| m.normal_scale),
                occlusion_strength: source.map_or(1.0, |m| m.occlusion_strength),
                opaque: source.is_none_or(|m| m.alpha_mode == AlphaMode::Opaque),
                stats,
                size: texture_size(
                    stats,
                    budget,
                    config.texel_density,
                    config.min_texture_size,
                    source_edge,
                ),
                wants_bake,
                bake: wants_bake && stats.uv_area > 0.0,
            }
        })
        .collect()
}

/// The textures of one material, by role (ADR-0033). Reused source maps get the material's
/// normal scale and occlusion strength applied to their texels (a bake already includes them),
/// because the processed GLB has no texture references to carry them.
pub(crate) fn material_textures(
    plan: &MaterialPlan<'_>,
    primitives: &[&MeshData],
    baked: Option<&BakedMaps>,
    config: &ImportConfig,
    palette: &[[f32; 3]],
    stylize: bool,
    threads: usize,
) -> Vec<(TextureRole, TextureData)> {
    let size = plan.size;
    // Texels touched by a triangle (one texel of slack for bilinear filtering at borders).
    let coverage = uv_coverage(primitives, size as usize, 1);
    let source = |image: &Rgba8Image, space: ColorSpace| image.to_linear(space).resized(size, size);
    let baked = baked.map(|maps| filled(maps, &coverage));
    let occlusion = match &baked {
        Some((_, ao)) => Some(ao.clone()),
        None => plan.occlusion.map(|image| {
            let mut occlusion = source(image, ColorSpace::Linear);
            apply_occlusion_strength(&mut occlusion, plan.occlusion_strength);
            occlusion
        }),
    };
    let mut out = Vec::new();

    if let Some(image) = plan.base_color {
        let mut albedo = source(image, ColorSpace::Srgb);
        if plan.opaque {
            for pixel in albedo.pixels_mut() {
                pixel[3] = 1.0;
            }
        }
        delight(
            &mut albedo,
            occlusion.as_ref(),
            Some(&coverage),
            &config.delight,
            palette,
        );
        if stylize {
            stylize_albedo(
                &mut albedo,
                Some(&coverage),
                &config.stylize,
                palette,
                Edge::Clamp,
            );
        }
        let levels = color_levels(&albedo, ColorSpace::Srgb);
        out.push((
            TextureRole::Albedo,
            encode(&levels, BcFormat::Bc7Srgb, threads),
        ));
    }

    let normal = match &baked {
        Some((normal, _)) => Some(normal.clone()),
        None => plan.normal.map(|image| {
            let mut normal = source(image, ColorSpace::Linear);
            scale_normals(&mut normal, plan.normal_scale);
            normal
        }),
    };
    if let Some(mut normal) = normal {
        if stylize {
            stylize_normals(&mut normal, &config.stylize);
        }
        out.push((
            TextureRole::Normal,
            encode(&normal_levels(&normal), BcFormat::Bc5, threads),
        ));
    }

    let metallic_roughness = plan
        .metallic_roughness
        .map(|image| source(image, ColorSpace::Linear));
    let orm_sources = OrmSources {
        baked_ao: None,
        occlusion: occlusion.as_ref(),
        metallic_roughness: metallic_roughness.as_ref(),
        roughness: None,
        metallic: None,
    };
    if !orm_sources.is_empty() {
        let orm = pack_orm(size, &orm_sources);
        out.push((
            TextureRole::Orm,
            encode(
                &color_levels(&orm, ColorSpace::Linear),
                BcFormat::Bc7Linear,
                threads,
            ),
        ));
    }

    if let Some(image) = plan.emissive {
        let emissive = source(image, ColorSpace::Srgb);
        out.push((
            TextureRole::Emissive,
            encode(
                &color_levels(&emissive, ColorSpace::Srgb),
                BcFormat::Bc7Srgb,
                threads,
            ),
        ));
    }
    out
}

/// Baked maps with the texels the bake never wrote (outside the UV islands and Blender's
/// margin) set to neutral values (flat normal, no occlusion), so mips do not bleed the clear
/// color. Outside `coverage`, a normal that is not a unit vector (the clear color decodes to a
/// vector of length about 1.7) is unwritten, and so is an AO of exactly 0 (the AO map is baked
/// at half size, so its margin does not match the normal map's).
fn filled(maps: &BakedMaps, coverage: &Plane) -> (LinearImage, LinearImage) {
    let mut normal = maps.normal.clone();
    let mut ao = maps.ao.clone();
    let count = coverage.values.len();
    if normal.pixels().len() != count || ao.pixels().len() != count {
        return (normal, ao);
    }
    for ((n, o), inside) in normal
        .pixels_mut()
        .iter_mut()
        .zip(ao.pixels_mut())
        .zip(&coverage.values)
    {
        if *inside > 0.0 {
            continue;
        }
        let length = (0..3)
            .map(|c| (n[c] * 2.0 - 1.0) * (n[c] * 2.0 - 1.0))
            .sum::<f32>()
            .sqrt();
        let normal_unwritten = !(0.5..=1.5).contains(&length);
        if normal_unwritten {
            *n = FLAT_NORMAL;
        }
        if normal_unwritten || o[0] == 0.0 {
            *o = [1.0; 4];
        }
    }
    (normal, ao)
}

#[cfg(test)]
mod tests {
    use super::filled;
    use crate::pipeline::bake::BakedMaps;
    use crate::pipeline::filter::Plane;
    use crate::pipeline::maps::FLAT_NORMAL;
    use crate::raster::LinearImage;

    #[test]
    fn only_unwritten_texels_outside_the_islands_are_neutralized() {
        let clear = [0.0, 0.0, 0.0, 1.0];
        let tilted = [0.8, 0.5, 0.9, 1.0];
        let maps = BakedMaps {
            normal: LinearImage::new(3, 1, vec![clear, clear, tilted]).expect("valid"),
            ao: LinearImage::new(3, 1, vec![[0.0; 4], [0.0; 4], [0.3; 4]]).expect("valid"),
        };
        let coverage = Plane {
            width: 3,
            height: 1,
            values: vec![0.0, 1.0, 0.0],
        };
        let (normal, ao) = filled(&maps, &coverage);
        assert_eq!(normal.pixel(0, 0), Some(FLAT_NORMAL), "unwritten, outside");
        assert_eq!(ao.pixel(0, 0), Some([1.0; 4]));
        assert_eq!(normal.pixel(1, 0), Some(clear), "inside an island: kept");
        assert_eq!(
            normal.pixel(2, 0),
            Some(tilted),
            "margin written by Blender: kept"
        );
        assert_eq!(ao.pixel(2, 0), Some([0.3; 4]));
        let maps = BakedMaps {
            normal: LinearImage::new(1, 1, vec![tilted]).expect("valid"),
            ao: LinearImage::new(1, 1, vec![[0.0; 4]]).expect("valid"),
        };
        let outside = Plane {
            width: 1,
            height: 1,
            values: vec![0.0],
        };
        let (_, ao) = filled(&maps, &outside);
        assert_eq!(
            ao.pixel(0, 0),
            Some([1.0; 4]),
            "AO margin smaller than the normal's"
        );
    }
}
