//! The small drawing library of Pilune. It has only what the mockup needs.
//!
//! A screen is described by a tree of [`node::Node`]. The lower level works out the layout, draws each layer once with
//! Direct2D, and leaves the motion to Windows.UI.Composition.

mod glyphs;
pub mod hit;
pub mod icons;
mod reicon;
pub mod layer;
pub mod layout;
#[cfg(feature = "measure")]
pub mod measure;
#[cfg(any(test, feature = "sample"))]
pub mod sample;
pub mod node;
pub mod paint;
pub mod painter;
pub mod spring;
pub mod surface;
pub mod svg;
pub mod text;
mod thumbs;
pub use thumbs::CornerEdges;
pub mod win;

pub use layout::{Laid, RectF, layout};
#[cfg(any(test, feature = "sample"))]
pub use sample::{Diff, changes, compare_with, covered, sample_pic, save_png};
pub use paint::{Ink, backdrop, load, load_cover, paint, paint_layer};
pub use surface::Surface;
pub use win::{Frame, Input, Shadow, Ui, Win, run};
pub mod grid;
