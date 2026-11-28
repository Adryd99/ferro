//! PNG reading and writing with the file path in every error.

use std::fs;
use std::path::{Path, PathBuf};

use image::{ImageFormat, RgbaImage};
use thiserror::Error;

/// A PNG that could not be read or written.
#[derive(Debug, Error)]
pub enum ImageIoError {
    /// The file is missing, unreadable or not a decodable image.
    #[error("cannot read image `{}`", path.display())]
    Read {
        /// File that was read.
        path: PathBuf,
        /// Decoder or I/O error.
        #[source]
        source: image::ImageError,
    },
    /// The image could not be encoded or the file not written.
    #[error("cannot write image `{}`", path.display())]
    Write {
        /// File that was written.
        path: PathBuf,
        /// Encoder or I/O error.
        #[source]
        source: image::ImageError,
    },
    /// The folder for the file could not be created.
    #[error("cannot create folder `{}`", path.display())]
    CreateDir {
        /// Folder that was created.
        path: PathBuf,
        /// I/O error.
        #[source]
        source: std::io::Error,
    },
}

/// Reads an image file (PNG or any enabled format) as RGBA8.
pub fn load_rgba(path: &Path) -> Result<RgbaImage, ImageIoError> {
    image::open(path)
        .map(image::DynamicImage::into_rgba8)
        .map_err(|source| ImageIoError::Read {
            path: path.to_path_buf(),
            source,
        })
}

/// Writes `image` as a PNG, creating the parent folders.
pub fn save_png(path: &Path, image: &RgbaImage) -> Result<(), ImageIoError> {
    create_parent(path)?;
    image
        .save_with_format(path, ImageFormat::Png)
        .map_err(|source| ImageIoError::Write {
            path: path.to_path_buf(),
            source,
        })
}

/// Creates the folder that will contain `path`.
pub(crate) fn create_parent(path: &Path) -> Result<(), ImageIoError> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::create_dir_all(parent).map_err(|source| ImageIoError::CreateDir {
                path: parent.to_path_buf(),
                source,
            })
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::{ImageIoError, load_rgba, save_png};

    #[test]
    fn png_round_trip_creates_folders() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("a").join("b").join("image.png");
        let image = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8 * 80, y as u8 * 120, 7, 200]));
        save_png(&path, &image).expect("save");
        assert_eq!(load_rgba(&path).expect("load"), image);
    }

    #[test]
    fn errors_name_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing.png");
        let err = load_rgba(&missing).expect_err("missing file");
        assert!(matches!(err, ImageIoError::Read { .. }));
        assert!(err.to_string().contains("missing.png"), "{err}");
        let not_png = dir.path().join("text.png");
        std::fs::write(&not_png, "not an image").expect("write");
        assert!(load_rgba(&not_png).is_err());
    }
}
