//! PNG reading and writing with the file path in every error.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use image::{ImageFormat, RgbaImage};
use thiserror::Error;

/// How a Git LFS pointer file starts: what a clone without `git lfs` holds instead of a PNG
/// (`*.png` files are stored in LFS, see `.gitattributes`).
const LFS_POINTER_START: &[u8] = b"version https://git-lfs.github.com/spec/v1";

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
    /// The file is a Git LFS pointer: the LFS objects of the clone were never fetched.
    #[error(
        "cannot read image `{}`: it is a Git LFS pointer, not the image; fetch the LFS files \
         with `git lfs install && git lfs pull`",
        path.display()
    )]
    LfsPointer {
        /// File that was read.
        path: PathBuf,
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
        .map_err(|source| {
            if is_lfs_pointer(path) {
                ImageIoError::LfsPointer {
                    path: path.to_path_buf(),
                }
            } else {
                ImageIoError::Read {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })
}

/// True when `path` starts like a Git LFS pointer file.
fn is_lfs_pointer(path: &Path) -> bool {
    let mut start = [0; LFS_POINTER_START.len()];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut start))
        .is_ok_and(|()| start == LFS_POINTER_START)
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
        assert!(matches!(
            load_rgba(&not_png),
            Err(ImageIoError::Read { .. })
        ));
    }

    #[test]
    fn lfs_pointers_say_how_to_fetch_the_image() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pointer = dir.path().join("main_12.png");
        std::fs::write(
            &pointer,
            "version https://git-lfs.github.com/spec/v1\noid sha256:4d7a214614ab2935c943f9e0ff69d22\
             eadbb8f32b1258daaa5e2ca24d17e2393\nsize 12345\n",
        )
        .expect("write");
        let err = load_rgba(&pointer).expect_err("pointer");
        assert!(matches!(err, ImageIoError::LfsPointer { .. }));
        let text = err.to_string();
        assert!(text.contains("main_12.png"), "{text}");
        assert!(
            text.contains("it is a Git LFS pointer, not the image"),
            "{text}"
        );
        assert!(
            text.ends_with("`git lfs install && git lfs pull`"),
            "{text}"
        );
    }
}
