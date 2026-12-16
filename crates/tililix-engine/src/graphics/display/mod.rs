//! Display: geometry, cursor rule, region hooks, erase.

pub mod cells;
pub mod cursor;
pub mod geometry;
pub mod region;
#[doc(hidden)]
pub mod rig;
pub mod virt;

use crate::graphics::budget::WorkMeter;
use crate::graphics::store::port::ScreenPort;
use crate::graphics::store::GraphicsState;
use crate::storage::Region;
use region::ScrollPlan;

impl GraphicsState {
    /// See [`region::before_region_scroll`].
    pub fn before_region_scroll(
        &mut self,
        scr: &mut dyn ScreenPort,
        region: Region,
        delta: i32,
        meter: &mut WorkMeter,
    ) -> ScrollPlan {
        region::before_region_scroll(&mut self.images, scr, region, delta, meter)
    }

    /// See [`region::after_region_scroll`].
    pub fn after_region_scroll(&mut self, scr: &mut dyn ScreenPort, plan: ScrollPlan) {
        region::after_region_scroll(&mut self.images, scr, plan);
    }
}
pub mod erase;

impl GraphicsState {
    /// See [`erase::erase_display`].
    pub fn erase_display(&mut self, scr: &mut dyn ScreenPort) {
        erase::erase_display(&mut self.images, scr);
    }
}
