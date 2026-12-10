//! ComfyUI region edit: the parts of `comfyui.edit` that need no document.
//!
//! The user marks the areas to change with shapes on a layer named `@ai-edit…`, each with its
//! instruction in its note or name. The engine reads them from `document.inspect` and renders each
//! artboard they cover; this crate turns that into what a ComfyUI workflow takes and talks to the
//! ComfyUI server:
//!
//! - [`regions`]: the edit layers and boxes in `document.inspect`'s tree, the boxes clipped to each
//!   artboard and turned into pixel regions of its render, and the combined prompt;
//! - [`mask`]: the edit mask (255 edit, 0 keep), feathered, as a PNG;
//! - [`preset`]: model presets (a ComfyUI workflow in API format and the node inputs to write) and
//!   [`preset::patch_workflow`]; [`preset::builtin`] holds the Krea 2 Turbo preset;
//! - [`client`] (not in the web build): ComfyUI's HTTP API — upload, queue, wait, download;
//! - [`caption`] (not in the web build): the local captioner that writes Ideogram's JSON caption.
//!
//! Nothing here needs another VectorCraft crate.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

#[cfg(not(target_arch = "wasm32"))]
pub mod caption;
#[cfg(not(target_arch = "wasm32"))]
pub mod client;
#[cfg(all(feature = "fake-server", not(target_arch = "wasm32")))]
pub mod fake;
pub mod layout;
pub mod mask;
pub mod preset;
pub mod regions;
pub mod styles;

/// The ComfyUI server a run uses when none is named: ComfyUI's own default address.
pub const DEFAULT_URL: &str = "http://127.0.0.1:8188";

/// The environment variable that names another default ComfyUI server.
pub const URL_ENV: &str = "VECTORCRAFT_COMFYUI_URL";

/// Why a region edit failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The ComfyUI server could not be reached, or the connection failed.
    #[error("cannot reach ComfyUI at {url}: {message} (is ComfyUI running? Set its address with `url`)")]
    Unreachable { url: String, message: String },
    /// ComfyUI answered with an error.
    #[error("ComfyUI {0}")]
    Server(String),
    /// The run took longer than allowed.
    #[error("ComfyUI did not finish within {0} s")]
    TimedOut(u64),
    /// The run was stopped.
    #[error("canceled")]
    Cancelled,
    /// A preset or workflow that can't run as it is.
    #[error("{0}")]
    Preset(String),
    /// Bad input: a URL, an image or a parameter.
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The ComfyUI address `url` with no trailing slash, checked to be an http or https URL; the
/// default ([`URL_ENV`], else [`DEFAULT_URL`]) when it is `None` or blank.
pub fn server_url(url: Option<&str>) -> Result<String> {
    let given = url.map(str::trim).filter(|u| !u.is_empty());
    let from_env = std::env::var(URL_ENV).ok().filter(|u| !u.trim().is_empty());
    let url = given.map(str::to_string).or(from_env).unwrap_or_else(|| DEFAULT_URL.to_string());
    let url = url.trim().trim_end_matches('/').to_string();
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(host) if !host.is_empty() && !host.contains(char::is_whitespace) => Ok(url),
        _ => Err(Error::Invalid(format!("`url` must be the ComfyUI server's http:// address, such as {DEFAULT_URL}; got `{url}`"))),
    }
}

/// A random seed for a sampler, within the 2^53 ComfyUI's front end takes.
pub fn random_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(0x5eed);
    h.finish() & ((1 << 53) - 1)
}

/// The width and height in pixels of PNG `bytes`, from its header.
pub fn png_size(bytes: &[u8]) -> Result<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let bad = || Error::Invalid("not a PNG image".into());
    if !bytes.starts_with(SIGNATURE) || bytes.get(12..16) != Some(b"IHDR") {
        return Err(bad());
    }
    let word = |at: usize| bytes.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_be_bytes);
    match (word(16), word(20)) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_url_takes_http_addresses_only() {
        assert_eq!(server_url(Some(" http://10.0.0.2:8188/ ")).unwrap(), "http://10.0.0.2:8188");
        assert!(server_url(Some("ftp://host")).is_err());
        assert!(server_url(Some("http://")).is_err());
        assert!(server_url(Some("127.0.0.1:8188")).is_err());
    }
}
