//! Color grading 3D LUTs (ADR-0104): the `.cube` text format, the identity built in code and
//! the GPU texture the tonemap pass samples trilinearly.

use bytemuck::{Pod, Zeroable};
use ferro_core::Diagnostic;
use half::f16;

/// Smallest and largest LUT edge.
pub const LUT_SIZE_RANGE: (u32, u32) = (2, 128);

/// A 3D color lookup table: `size³` output colors over a cube of input colors, red fastest,
/// then green, then blue (the `.cube` order). Inputs outside `[domain_min, domain_max]` clamp.
#[derive(Debug, Clone, PartialEq)]
pub struct Lut3d {
    size: u32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    data: Vec<[f32; 3]>,
}

impl Lut3d {
    /// The LUT that changes nothing, `size` entries per edge (clamped to [`LUT_SIZE_RANGE`]).
    pub fn identity(size: u32) -> Self {
        let size = size.clamp(LUT_SIZE_RANGE.0, LUT_SIZE_RANGE.1);
        let step = 1.0 / (size - 1) as f32;
        let mut data = Vec::with_capacity((size * size * size) as usize);
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    data.push([r as f32 * step, g as f32 * step, b as f32 * step]);
                }
            }
        }
        Self {
            size,
            domain_min: [0.0; 3],
            domain_max: [1.0; 3],
            data,
        }
    }

    /// The LUT of `size` entries per edge whose entry for input `(r, g, b)` (each in [0, 1]) is
    /// `map([r, g, b])`: a grade built in code.
    pub fn from_fn(size: u32, map: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let mut lut = Self::identity(size);
        for entry in &mut lut.data {
            *entry = map(*entry);
        }
        lut
    }

    /// Parses the text of a `.cube` file (Adobe Cube LUT format, as written by Resolve and
    /// other grading tools); `file` names it in the diagnostics. Accepts `TITLE`,
    /// `LUT_3D_SIZE`, `DOMAIN_MIN`, `DOMAIN_MAX`, `LUT_3D_INPUT_RANGE`, `#` comment lines and
    /// `size³` data lines of three numbers.
    pub fn parse_cube(text: &str, file: &str) -> Result<Self, Diagnostic> {
        CubeParser::new(file).parse(text)
    }

    /// Entries per edge.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// The output colors, red fastest.
    pub fn data(&self) -> &[[f32; 3]] {
        &self.data
    }

    /// Input color mapped to the lower corner of the LUT.
    pub fn domain_min(&self) -> [f32; 3] {
        self.domain_min
    }

    /// Input color mapped to the upper corner of the LUT.
    pub fn domain_max(&self) -> [f32; 3] {
        self.domain_max
    }

    /// The LUT applied to `rgb` with trilinear interpolation, as the GPU samples it.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let last = (self.size - 1) as f32;
        let mut base = [0usize; 3];
        let mut fraction = [0.0f32; 3];
        for channel in 0..3 {
            let span = self.domain_max[channel] - self.domain_min[channel];
            let t = ((rgb[channel] - self.domain_min[channel]) / span).clamp(0.0, 1.0) * last;
            let low = t.floor().min(last - 1.0);
            base[channel] = low as usize;
            fraction[channel] = t - low;
        }
        let size = self.size as usize;
        let at = |r: usize, g: usize, b: usize| self.data[(b * size + g) * size + r];
        let mut out = [0.0; 3];
        for corner in 0..8usize {
            let offset = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
            let weight: f32 = (0..3)
                .map(|c| {
                    if offset[c] == 1 {
                        fraction[c]
                    } else {
                        1.0 - fraction[c]
                    }
                })
                .product();
            let value = at(
                base[0] + offset[0],
                base[1] + offset[1],
                base[2] + offset[2],
            );
            for (o, v) in out.iter_mut().zip(value) {
                *o += weight * v;
            }
        }
        out
    }

    /// The uniform of the tonemap pass: domain and size.
    pub(crate) fn uniform(&self) -> LutUniform {
        let [r0, g0, b0] = self.domain_min;
        let scale = [0, 1, 2].map(|c| 1.0 / (self.domain_max[c] - self.domain_min[c]));
        LutUniform {
            domain_min: [r0, g0, b0, self.size as f32],
            domain_scale: [scale[0], scale[1], scale[2], 0.0],
        }
    }

    /// Texels of an `Rgba16Float` 3D texture holding the LUT.
    pub(crate) fn texels(&self) -> Vec<u8> {
        self.data
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 1.0])
            .flat_map(|v| f16::from_f32(v).to_le_bytes())
            .collect()
    }
}

/// GPU mirror of the WGSL `LutInfo` struct (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct LutUniform {
    /// rgb: input mapped to the first entry; a: entries per edge.
    domain_min: [f32; 4],
    /// rgb: 1 / (domain max - domain min); a: unused.
    domain_scale: [f32; 4],
}

#[cfg(test)]
impl LutUniform {
    /// Every field with its byte offset (layout test, ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("domain_min", offset_of!(Self, domain_min)),
            ("domain_scale", offset_of!(Self, domain_scale)),
        ]
    }
}

/// A LUT on the GPU: group 2 of the tonemap pass.
#[derive(Debug)]
pub(crate) struct GpuLut {
    pub bind_group: wgpu::BindGroup,
    /// GPU memory of the texture in bytes.
    pub bytes: u64,
}

impl GpuLut {
    /// Uploads `lut` as a trilinearly filtered `Rgba16Float` 3D texture.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        lut: &Lut3d,
    ) -> Self {
        let size = lut.size();
        let extent = wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let texels = lut.texels();
        queue.write_texture(
            texture.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 8),
                rows_per_image: Some(size),
            },
            extent,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size_of::<LutUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&lut.uniform()));
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(label),
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        Self {
            bind_group,
            bytes: texels.len() as u64,
        }
    }
}

/// State of one `.cube` parse.
struct CubeParser<'a> {
    file: &'a str,
    size: Option<u32>,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    data: Vec<[f32; 3]>,
}

/// One whitespace-separated word of a line with its 1-based column.
struct Word<'a> {
    text: &'a str,
    column: u32,
}

fn words(line: &str) -> Vec<Word<'_>> {
    let mut out = Vec::new();
    let mut start = None;
    for (index, c) in line.char_indices().chain([(line.len(), ' ')]) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(index),
            (true, Some(begin)) => {
                let column = line[..begin].chars().count() + 1;
                out.push(Word {
                    text: &line[begin..index],
                    column: u32::try_from(column).unwrap_or(u32::MAX),
                });
                start = None;
            }
            _ => {}
        }
    }
    out
}

impl<'a> CubeParser<'a> {
    fn new(file: &'a str) -> Self {
        Self {
            file,
            size: None,
            domain_min: [0.0; 3],
            domain_max: [1.0; 3],
            data: Vec::new(),
        }
    }

    fn error(
        &self,
        line: u32,
        column: u32,
        field: &str,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) -> Diagnostic {
        Diagnostic::error("invalid 3D LUT")
            .in_file(self.file)
            .at(line, column)
            .field(field)
            .expected(expected)
            .found(found)
    }

    fn parse(mut self, text: &str) -> Result<Lut3d, Diagnostic> {
        let mut last_line = 1;
        for (index, line) in text.lines().enumerate() {
            let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
            last_line = number;
            let words = words(line);
            let Some(first) = words.first() else {
                continue;
            };
            if first.text.starts_with('#') {
                continue;
            }
            if first.text.starts_with(|c: char| c.is_ascii_alphabetic()) {
                self.keyword(number, &words)?;
            } else {
                self.entry(number, &words)?;
            }
        }
        let Some(size) = self.size else {
            return Err(self.error(
                last_line,
                1,
                "LUT_3D_SIZE",
                "a `LUT_3D_SIZE N` line before the data",
                "none",
            ));
        };
        let expected = (size as usize).pow(3);
        if self.data.len() != expected {
            return Err(self.error(
                last_line,
                1,
                "data",
                format!("{expected} entries ({size}³)"),
                format!("{} entries", self.data.len()),
            ));
        }
        for channel in 0..3 {
            if self.domain_max[channel] <= self.domain_min[channel] {
                return Err(self.error(
                    last_line,
                    1,
                    "DOMAIN_MAX",
                    format!(
                        "values above DOMAIN_MIN ({:?}) in every channel",
                        self.domain_min
                    ),
                    format!("{:?}", self.domain_max),
                ));
            }
        }
        Ok(Lut3d {
            size,
            domain_min: self.domain_min,
            domain_max: self.domain_max,
            data: self.data,
        })
    }

    fn keyword(&mut self, line: u32, words: &[Word<'_>]) -> Result<(), Diagnostic> {
        let keyword = &words[0];
        if !self.data.is_empty() {
            return Err(self.error(
                line,
                keyword.column,
                keyword.text,
                "keywords before the first data line",
                format!("`{}` after the data", keyword.text),
            ));
        }
        match keyword.text {
            "TITLE" => Ok(()),
            "LUT_3D_SIZE" => {
                let [value] = self.numbers::<1>(line, words, "LUT_3D_SIZE", "an integer")?;
                let (min, max) = LUT_SIZE_RANGE;
                let size = value as u32;
                if value.fract() != 0.0 || !(min..=max).contains(&size) || value < 0.0 {
                    return Err(self.error(
                        line,
                        words[1].column,
                        "LUT_3D_SIZE",
                        format!("an integer between {min} and {max}"),
                        words[1].text,
                    ));
                }
                if self.size.is_some() {
                    return Err(self.error(
                        line,
                        keyword.column,
                        "LUT_3D_SIZE",
                        "one LUT_3D_SIZE line",
                        "a second one",
                    ));
                }
                self.size = Some(size);
                Ok(())
            }
            "DOMAIN_MIN" => {
                self.domain_min = self.numbers::<3>(line, words, "DOMAIN_MIN", "three numbers")?;
                Ok(())
            }
            "DOMAIN_MAX" => {
                self.domain_max = self.numbers::<3>(line, words, "DOMAIN_MAX", "three numbers")?;
                Ok(())
            }
            "LUT_3D_INPUT_RANGE" => {
                let [min, max] =
                    self.numbers::<2>(line, words, "LUT_3D_INPUT_RANGE", "two numbers")?;
                self.domain_min = [min; 3];
                self.domain_max = [max; 3];
                Ok(())
            }
            "LUT_1D_SIZE" => Err(self.error(
                line,
                keyword.column,
                "LUT_1D_SIZE",
                "a 3D LUT (`LUT_3D_SIZE`); export the grade as a 3D LUT",
                "a 1D LUT",
            )),
            other => Err(self.error(
                line,
                keyword.column,
                "keyword",
                "TITLE, LUT_3D_SIZE, DOMAIN_MIN, DOMAIN_MAX or LUT_3D_INPUT_RANGE",
                format!("`{other}`"),
            )),
        }
    }

    /// The `N` numbers after the keyword of `words`.
    fn numbers<const N: usize>(
        &self,
        line: u32,
        words: &[Word<'_>],
        field: &str,
        expected: &str,
    ) -> Result<[f32; N], Diagnostic> {
        let values = &words[1..];
        if values.len() != N {
            let column = values.first().map_or(words[0].column, |w| w.column);
            return Err(self.error(
                line,
                column,
                field,
                expected,
                format!("{} values", values.len()),
            ));
        }
        let mut out = [0.0; N];
        for (slot, word) in out.iter_mut().zip(values) {
            *slot = self.number(line, word, field)?;
        }
        Ok(out)
    }

    fn number(&self, line: u32, word: &Word<'_>, field: &str) -> Result<f32, Diagnostic> {
        match word.text.parse::<f32>() {
            Ok(value) if value.is_finite() => Ok(value),
            _ => Err(self.error(
                line,
                word.column,
                field,
                "a finite number",
                format!("`{}`", word.text),
            )),
        }
    }

    fn entry(&mut self, line: u32, words: &[Word<'_>]) -> Result<(), Diagnostic> {
        let Some(size) = self.size else {
            return Err(self.error(
                line,
                words[0].column,
                "LUT_3D_SIZE",
                "a `LUT_3D_SIZE N` line before the data",
                "a data line",
            ));
        };
        if words.len() != 3 {
            return Err(self.error(
                line,
                words[0].column,
                "data",
                "three numbers (red, green, blue)",
                format!("{} values", words.len()),
            ));
        }
        if self.data.len() == (size as usize).pow(3) {
            return Err(self.error(
                line,
                words[0].column,
                "data",
                format!("{} entries ({size}³)", self.data.len()),
                "more lines",
            ));
        }
        let mut rgb = [0.0; 3];
        for (slot, word) in rgb.iter_mut().zip(words) {
            *slot = self.number(line, word, "data")?;
        }
        self.data.push(rgb);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Lut3d;

    fn cube(size: u32, body: &str) -> String {
        format!("# a comment\nTITLE \"test # not a comment\"\nLUT_3D_SIZE {size}\n\n{body}")
    }

    fn identity_text(size: u32) -> String {
        let lut = Lut3d::identity(size);
        let mut text = String::new();
        for [r, g, b] in lut.data() {
            text.push_str(&format!("{r} {g} {b}\n"));
        }
        cube(size, &text)
    }

    #[test]
    fn identity_maps_every_color_to_itself() {
        let lut = Lut3d::identity(17);
        assert_eq!(lut.size(), 17);
        assert_eq!(lut.data().len(), 17 * 17 * 17);
        for rgb in [[0.0, 0.0, 0.0], [0.3, 0.6, 0.9], [1.0, 0.25, 0.5]] {
            let out = lut.apply(rgb);
            for (a, b) in out.iter().zip(rgb) {
                assert!((a - b).abs() < 1e-5, "{out:?} vs {rgb:?}");
            }
        }
        assert_eq!(Lut3d::identity(1).size(), 2, "clamped to the smallest LUT");
        // Red is the fastest index, as in .cube files.
        assert_eq!(Lut3d::identity(2).data()[1], [1.0, 0.0, 0.0]);
        assert_eq!(Lut3d::identity(2).data()[2], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn cube_files_parse_with_comments_title_and_domain() {
        let lut = Lut3d::parse_cube(&identity_text(4), "luts/id.cube").expect("valid");
        assert_eq!(lut, Lut3d::identity(4));
        let text = "LUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n\
                    0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
        let lut = Lut3d::parse_cube(text, "a.cube").expect("valid");
        assert_eq!(lut.domain_max(), [2.0; 3]);
        let half = lut.apply([1.0, 1.0, 1.0]);
        assert!(half.iter().all(|v| (v - 0.5).abs() < 1e-6), "{half:?}");
        let ranged = "LUT_3D_INPUT_RANGE 0 4\nLUT_3D_SIZE 2\n\
                      0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
        assert_eq!(
            Lut3d::parse_cube(ranged, "a.cube")
                .expect("valid")
                .domain_max(),
            [4.0; 3]
        );
    }

    #[test]
    fn cube_errors_name_the_line_and_what_was_expected() {
        let err = Lut3d::parse_cube("LUT_1D_SIZE 16\n", "luts/curve.cube").expect_err("1D");
        assert_eq!(err.file.as_deref(), Some("luts/curve.cube"));
        assert_eq!(
            (err.line, err.field.as_deref()),
            (Some(1), Some("LUT_1D_SIZE"))
        );

        let text = cube(2, "0 0 0\n1 0 0\n0 1\n");
        let err = Lut3d::parse_cube(&text, "a.cube").expect_err("short line");
        assert_eq!((err.line, err.column), (Some(7), Some(1)));
        assert_eq!(err.found.as_deref(), Some("2 values"));

        let text = cube(2, "0 0 0\n1 0 0\n0 x 0\n");
        let err = Lut3d::parse_cube(&text, "a.cube").expect_err("not a number");
        assert_eq!((err.line, err.column), (Some(7), Some(3)));
        assert_eq!(err.found.as_deref(), Some("`x`"));

        let err = Lut3d::parse_cube(&cube(2, "0 0 0\n"), "a.cube").expect_err("too few");
        assert_eq!(err.expected.as_deref(), Some("8 entries (2³)"));
        assert_eq!(err.found.as_deref(), Some("1 entries"));

        let err = Lut3d::parse_cube("LUT_3D_SIZE 300\n", "a.cube").expect_err("too large");
        assert_eq!(
            err.to_string(),
            "a.cube:1:13: error: invalid 3D LUT (field `LUT_3D_SIZE`, expected an integer \
             between 2 and 128, found 300)"
        );
        let err = Lut3d::parse_cube("0 0 0\n", "a.cube").expect_err("no size");
        assert_eq!(err.field.as_deref(), Some("LUT_3D_SIZE"));
        let err = Lut3d::parse_cube("LUT_3D_SIZE 2\nGAMMA 2.2\n", "a.cube").expect_err("keyword");
        assert_eq!((err.line, err.found.as_deref()), (Some(2), Some("`GAMMA`")));
        let mut text = identity_text(2);
        text.push_str("0 0 0\n");
        let err = Lut3d::parse_cube(&text, "a.cube").expect_err("too many");
        assert_eq!(err.found.as_deref(), Some("more lines"));
    }

    #[test]
    fn texels_are_half_floats_with_opaque_alpha() {
        let lut = Lut3d::from_fn(2, |[r, g, b]| [1.0 - r, g, b]);
        assert_eq!(lut.data()[0], [1.0, 0.0, 0.0], "inverted red");
        let texels = lut.texels();
        assert_eq!(texels.len(), 8 * 8);
        assert_eq!(&texels[..8], &[0x00, 0x3c, 0, 0, 0, 0, 0x00, 0x3c]);
        let uniform = lut.uniform();
        assert_eq!(uniform.domain_min, [0.0, 0.0, 0.0, 2.0]);
        assert_eq!(uniform.domain_scale, [1.0, 1.0, 1.0, 0.0]);
    }
}
