//! URIs inside glTF files: `data:` URIs (base64), percent-encoded relative paths, and joining a
//! relative path onto the asset that references it.

use ferro_core::AssetPath;

/// A glTF URI, classified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Uri {
    /// Bytes embedded in a `data:` URI.
    Data(Vec<u8>),
    /// A relative path, percent-decoded, with `/` separators.
    Relative(String),
}

/// Classifies and decodes `uri`; the error says what is wrong with it.
pub(crate) fn parse_uri(uri: &str) -> Result<Uri, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, payload) = rest.split_once(";base64,").ok_or_else(|| {
            "is a data URI without `;base64,` (only base64 is supported)".to_owned()
        })?;
        return decode_base64(payload).map(Uri::Data);
    }
    if has_scheme(uri) || uri.starts_with('/') || uri.starts_with('\\') {
        return Err(
            "is absolute or has a URI scheme; only relative paths and `data:` URIs are \
                    supported"
                .to_owned(),
        );
    }
    percent_decode(uri).map(Uri::Relative)
}

/// True if `uri` starts with an RFC 3986 scheme (`http:`, `file:`, `C:` ...).
fn has_scheme(uri: &str) -> bool {
    let Some((scheme, _)) = uri.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Decodes `%XX` escapes; the result must be UTF-8.
fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| format!("has an invalid percent escape at byte {i}"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "is not UTF-8 after percent-decoding".to_owned())
}

/// Decodes standard base64 (RFC 4648 alphabet, `=` padding optional).
fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let digits = text.trim_end_matches('=');
    if digits.len() % 4 == 1 || text.len() - digits.len() > 2 {
        return Err("has a base64 payload of invalid length".to_owned());
    }
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    let mut accumulator = 0u32;
    let mut bits = 0;
    for (position, byte) in digits.bytes().enumerate() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                return Err(format!(
                    "has an invalid base64 character at position {position}"
                ));
            }
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// Joins `relative` (a decoded glTF URI path) onto the folder of `base`, resolving `.` and
/// `..`; the result must stay inside the content folder.
pub(crate) fn join_relative(base: &AssetPath, relative: &str) -> Result<AssetPath, String> {
    if relative.contains('#') {
        return Err("contains `#`, which asset paths reserve for labels".to_owned());
    }
    let mut segments: Vec<&str> = base.path().split('/').collect();
    segments.pop(); // The file name of the referencing asset.
    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err("points outside the content folder".to_owned());
                }
            }
            other => segments.push(other),
        }
    }
    AssetPath::parse(&segments.join("/")).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{Uri, decode_base64, join_relative, parse_uri};

    #[test]
    fn decodes_base64_with_and_without_padding() {
        assert_eq!(decode_base64("").expect("empty"), b"");
        assert_eq!(decode_base64("Zg==").expect("f"), b"f");
        assert_eq!(decode_base64("Zm8").expect("fo"), b"fo");
        assert_eq!(decode_base64("Zm9vYmFy").expect("foobar"), b"foobar");
        assert_eq!(decode_base64("+/8=").expect("bytes"), [0xfb, 0xff]);
        assert!(decode_base64("Zm9v!").is_err());
        assert!(decode_base64("Z").is_err());
        assert!(decode_base64("Zg===").is_err());
    }

    #[test]
    fn classifies_uris() {
        assert_eq!(
            parse_uri("data:application/octet-stream;base64,AAEC").expect("data"),
            Uri::Data(vec![0, 1, 2])
        );
        assert_eq!(
            parse_uri("textures/albedo%20map.png").expect("relative"),
            Uri::Relative("textures/albedo map.png".to_owned())
        );
        assert_eq!(
            parse_uri("../shared/a+b.bin").expect("relative"),
            Uri::Relative("../shared/a+b.bin".to_owned())
        );
        for bad in [
            "http://example.com/a.bin",
            "file:///c/a.bin",
            "C:/a.bin",
            "/a.bin",
            "data:text/plain,hello",
            "a%2.bin",
            "a%ff.bin",
        ] {
            assert!(parse_uri(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn joins_relative_paths_inside_the_content_folder() {
        let base = AssetPath::parse("models/props/crate.gltf").expect("valid");
        let join = |relative| join_relative(&base, relative).map(|p| p.to_string());
        assert_eq!(join("crate.bin").as_deref(), Ok("models/props/crate.bin"));
        assert_eq!(join("./tex/a.png").as_deref(), Ok("models/props/tex/a.png"));
        assert_eq!(
            join("../../textures/a.png").as_deref(),
            Ok("textures/a.png")
        );
        assert!(join("../../../secret.bin").is_err());
        assert!(join("a#b.png").is_err());
        let top = AssetPath::parse("crate.gltf").expect("valid");
        assert_eq!(
            join_relative(&top, "crate.bin").map(|p| p.to_string()),
            Ok("crate.bin".to_owned())
        );
    }
}
