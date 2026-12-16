//! The image store and placements of one screen, and the host that runs the APC machine over it.

mod check;
pub(crate) mod evict;
mod exec;
pub(crate) mod hooks;
mod host;
mod images;
mod life;
mod place;
pub mod port;
pub mod rules;
mod state;

#[doc(hidden)]
pub mod rig;

pub use evict::StateEvictor;
pub use host::{ScreenHost, StoreView};
pub use images::{Image, ImageData, ImageStore, StoreStats};
pub use state::{GraphicsConfig, GraphicsState, GraphicsUsage};
