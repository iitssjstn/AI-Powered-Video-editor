//! Everything that touches media files. FFmpeg does decoding, encoding and audio filters;
//! compositing happens here so that export follows `cutline_core::eval` exactly.

pub mod analyze;
pub mod audio;
pub mod caps;
pub mod compose;
pub mod derive;
pub mod highlights;
pub mod probe;
pub mod proc;
pub mod render;
pub mod speech;
pub mod text;
pub mod video;

use probe::Probe;
use std::path::PathBuf;

/// A source file as the engine sees it.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub probe: Probe,
}
