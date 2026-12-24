//! The numeric limits of Kitty graphics in one validated value.
//!
//! Defaults are the spec's table; the host overrides the screen and pool sizes (its own
//! constants), tests use [`GraphicsLimits::tiny`].

use crate::graphics::decode::{MAX_PIXELS, MAX_SIDE};
use crate::graphics::kernels::MAX_CHAIN;

/// Largest value any byte or pixel limit may take (1 TiB): keeps every sum far from `u64`.
const LIMIT_CEILING: u64 = 1_099_511_627_776;

/// A limit that failed validation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LimitsError {
    /// The named field is zero, over its ceiling, or inconsistent with another field.
    Invalid(&'static str),
}

macro_rules! limits {
    ($( $(#[$doc:meta])* $field:ident, $with:ident: $ty:ty = $default:expr; )*) => {
        /// Every Kitty graphics limit. Fields are private; read them with the getters and
        /// build variants with the `with_*` setters, then call [`GraphicsLimits::validated`].
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct GraphicsLimits {
            $( $field: $ty, )*
        }

        impl Default for GraphicsLimits {
            fn default() -> Self {
                Self { $( $field: $default, )* }
            }
        }

        impl GraphicsLimits {
            $(
                $(#[$doc])*
                pub const fn $field(&self) -> $ty {
                    self.$field
                }

                #[doc = concat!("Returns the limits with `", stringify!($field), "` replaced.")]
                pub const fn $with(mut self, value: $ty) -> Self {
                    self.$field = value;
                    self
                }
            )*
        }
    };
}

limits! {
    /// Bytes one screen may hold (images, frames, placements, staging, loading, pending output); 0 disables graphics.
    screen_bytes, with_screen_bytes: u64 = 320_000_000;
    /// Bytes the whole process may hold across every pane.
    pool_bytes, with_pool_bytes: u64 = 1_000_000_000;
    /// Bytes of unfinished transfers one pane may hold across both screens.
    in_flight_bytes, with_in_flight_bytes: u64 = 250_000_000;
    /// Bytes of one loading transfer.
    loading_bytes, with_loading_bytes: u64 = 160_000_000;
    /// Images per screen.
    images, with_images: u32 = 65_536;
    /// Placements per screen.
    placements, with_placements: u32 = 16_384;
    /// Frames per image.
    frames, with_frames: u32 = 1_000;
    /// Longest image side in pixels.
    image_side, with_image_side: u32 = 10_000;
    /// Pixels per image.
    image_pixels, with_image_pixels: u64 = 64_000_000;
    /// Bytes of a compressed PNG file.
    png_bytes, with_png_bytes: u64 = 50_331_648;
    /// Bytes of the control section of one command.
    control_bytes, with_control_bytes: u32 = 1_024;
    /// Work-meter credit at the start.
    work_burst, with_work_burst: u64 = 4_000_000;
    /// Work-meter credit ceiling.
    work_cap, with_work_cap: u64 = 16_000_000;
    /// Work-meter credit earned per APC byte.
    work_per_byte, with_work_per_byte: u64 = 96;
    /// Frame-work credit at the start: the per-pixel cost of blending or copying the pixels of
    /// `a=f` frames, a pool of its own so animations get room without loosening the main meter.
    frame_work_burst, with_frame_work_burst: u64 = 16_000_000;
    /// Frame-work credit ceiling: pays one blended rectangle of `compose_pixels` (5 units a pixel).
    frame_work_cap, with_frame_work_cap: u64 = 80_000_000;
    /// Frame-work credit earned per byte the program sent or a file medium read. A flat-colour
    /// 1200 x 768 GIF frame costs about 190 units a byte; 512 keeps such animations whole.
    frame_work_per_byte, with_frame_work_per_byte: u64 = 512;
    /// Pixels of one compose or frame-copy rectangle.
    compose_pixels, with_compose_pixels: u64 = 16_000_000;
    /// Longest parent chain, in links.
    parent_chain, with_parent_chain: u8 = 8;
}

impl GraphicsLimits {
    /// Small limits for tests: every cap is reachable with a few kilobytes.
    #[doc(hidden)]
    pub fn tiny() -> GraphicsLimits {
        GraphicsLimits {
            screen_bytes: 4_096,
            pool_bytes: 16_384,
            in_flight_bytes: 8_192,
            loading_bytes: 2_048,
            images: 8,
            placements: 8,
            frames: 4,
            image_side: 64,
            image_pixels: 1_024,
            png_bytes: 1_024,
            control_bytes: 128,
            work_burst: 1_000,
            work_cap: 4_000,
            work_per_byte: 4,
            frame_work_burst: 1_000,
            frame_work_cap: 4_000,
            frame_work_per_byte: 4,
            compose_pixels: 256,
            parent_chain: 8,
        }
    }

    /// Checks the limits against each other and against their ceilings; the error names the
    /// first offending field.
    pub fn validated(self) -> Result<GraphicsLimits, LimitsError> {
        let checks: &[(bool, &'static str)] = &[
            (
                self.pool_bytes == 0 || self.pool_bytes > LIMIT_CEILING,
                "pool_bytes",
            ),
            (self.screen_bytes > self.pool_bytes, "screen_bytes"),
            (
                self.in_flight_bytes == 0 || self.in_flight_bytes > self.pool_bytes,
                "in_flight_bytes",
            ),
            (
                self.loading_bytes == 0 || self.loading_bytes > self.in_flight_bytes,
                "loading_bytes",
            ),
            (self.images == 0, "images"),
            (self.placements == 0, "placements"),
            (self.frames == 0, "frames"),
            // The decoder refuses what is past its own ceilings, so a larger limit would accept
            // raw images the same host then cannot decode; a file read is sized in 32 bits.
            (
                self.image_side == 0 || self.image_side > MAX_SIDE,
                "image_side",
            ),
            (
                self.image_pixels == 0 || self.image_pixels > MAX_PIXELS,
                "image_pixels",
            ),
            (
                self.png_bytes == 0 || self.png_bytes > u64::from(u32::MAX),
                "png_bytes",
            ),
            (
                self.control_bytes == 0 || self.control_bytes > 65_536,
                "control_bytes",
            ),
            (self.work_per_byte == 0, "work_per_byte"),
            (self.frame_work_per_byte == 0, "frame_work_per_byte"),
            (
                self.frame_work_cap == 0 || self.frame_work_cap < self.frame_work_burst,
                "frame_work_cap",
            ),
            (
                self.work_cap == 0 || self.work_cap < self.work_burst,
                "work_cap",
            ),
            (self.compose_pixels == 0, "compose_pixels"),
            (
                self.parent_chain == 0 || self.parent_chain > MAX_CHAIN,
                "parent_chain",
            ),
        ];
        match checks.iter().find(|(bad, _)| *bad) {
            Some((_, name)) => Err(LimitsError::Invalid(name)),
            None => Ok(self),
        }
    }
}
