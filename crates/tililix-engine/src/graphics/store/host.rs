//! The host the facade builds for one APC event: the screen's state, its port and the other
//! screen's evictor. It runs the loader's machine (`ApcHost`) over the store.

use crate::effects::RequestId;
use crate::graphics::budget::{Evictor, GraphicsPool, PaneShare, WorkMeter};
use crate::graphics::command::Command;
use crate::graphics::decode::DecodeAnswer;
use crate::graphics::placement::ImageId;
use crate::graphics::request::{FileAnswer, FileMediums, RequestSink, Step};
use crate::graphics::response::{KittyMessage, KittyResponse};
use crate::graphics::store::hooks;
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::place::PlaceCx;
use crate::graphics::store::port::{sink, ScreenPort};
use crate::graphics::streams::ApcHost;
use crate::graphics::transfer::{LoadCx, Purpose, Transfers, TransmitStore, Transmitted};
use crate::storage::ScreenKey;
use crate::sync::Arc;

/// The store seen by the loader: it evicts and stores through the screen's anchor sink.
pub struct StoreView<'a> {
    pub(super) store: &'a mut ImageStore,
    pub(super) scr: &'a mut dyn ScreenPort,
}

impl<'a> StoreView<'a> {
    /// A view over `store` with `scr` as its screen.
    pub fn new(store: &'a mut ImageStore, scr: &'a mut dyn ScreenPort) -> StoreView<'a> {
        StoreView { store, scr }
    }
}

impl Evictor for StoreView<'_> {
    fn evict_one(&mut self) -> Option<u64> {
        self.store.evict_one(sink(&mut *self.scr))
    }

    fn evictable_bytes(&self) -> u64 {
        self.store.evictable_bytes()
    }
}

impl TransmitStore for StoreView<'_> {
    fn take_frame_reply(&mut self) -> Option<crate::graphics::animation::FrameReply> {
        self.store.anims.frame_reply.take()
    }

    fn pin(&mut self, image_id: u32, image_number: u32) {
        let target = ImageId::new(image_id)
            .filter(|id| self.store.contains(*id))
            .or_else(|| self.store.newest_with_number(image_number));
        self.store.pins = [target, None];
    }

    fn unpin(&mut self) {
        self.store.pins = [None, None];
    }

    fn id_in_use(&self, id: u32) -> bool {
        ImageId::new(id).is_some_and(|id| self.store.contains(id))
    }

    fn store(&mut self, t: Transmitted, meter: &mut WorkMeter) -> KittyMessage {
        match t.purpose {
            Purpose::Query => KittyMessage::Ok,
            Purpose::Frame(_) => hooks::store_frame(&mut *self.store, &mut *self.scr, t, meter),
            Purpose::Image => match self.store.add_image(t, sink(&mut *self.scr)) {
                Ok(_) => KittyMessage::Ok,
                Err(message) => message,
            },
            Purpose::ImageAndDisplay(display) => {
                let added = self.store.add_image(t, sink(&mut *self.scr));
                match added {
                    Ok(image) => {
                        // The loader hands over its meter but not the other screen's evictor:
                        // the placement charge evicts the active screen's images only.
                        let mut cx = PlaceCx {
                            scr: &mut *self.scr,
                            inactive: None,
                            meter,
                        };
                        self.store.place_message(image, &display, &mut cx)
                    }
                    Err(message) => message,
                }
            }
        }
    }
}

/// One APC event's view of a screen. Built by `GraphicsState::host`.
pub struct ScreenHost<'a> {
    pub(super) transfers: &'a mut Transfers,
    pub(super) view: StoreView<'a>,
    pub(super) pool: &'a Arc<GraphicsPool>,
    pub(super) pane: &'a Arc<PaneShare>,
    pub(super) screen: ScreenKey,
    pub(super) inactive: Option<&'a mut dyn Evictor>,
    pub(super) mediums: FileMediums,
    pub(super) enabled: bool,
}

impl ApcHost for ScreenHost<'_> {
    fn parts(&mut self) -> Option<(&mut Transfers, LoadCx<'_>)> {
        if !self.enabled {
            return None;
        }
        let inactive = self.inactive.as_deref_mut().map(|e| e as &mut dyn Evictor);
        Some((
            &mut *self.transfers,
            LoadCx {
                pool: self.pool,
                pane: self.pane,
                screen: self.screen,
                store: &mut self.view,
                inactive,
                mediums: self.mediums,
            },
        ))
    }

    fn exec_other(&mut self, command: Command) -> Option<KittyResponse> {
        if !self.enabled {
            return None;
        }
        let ScreenHost {
            transfers,
            view,
            inactive,
            ..
        } = self;
        let inactive = inactive.as_deref_mut().map(|e| e as &mut dyn Evictor);
        view.store
            .exec(command, transfers, &mut *view.scr, inactive)
    }
}

impl ScreenHost<'_> {
    /// Delivers a file read's answer to the loader.
    pub fn answer_file(
        &mut self,
        id: RequestId,
        answer: FileAnswer,
        requests: &mut dyn RequestSink,
    ) -> Step {
        match self.parts() {
            Some((transfers, mut cx)) => transfers.finish_file(id, answer, &mut cx, requests),
            None => Step::Resolved(None),
        }
    }

    /// Delivers a decode job's answer to the loader.
    pub fn answer_decode(
        &mut self,
        id: RequestId,
        answer: DecodeAnswer,
        requests: &mut dyn RequestSink,
    ) -> Step {
        match self.parts() {
            Some((transfers, mut cx)) => transfers.finish_decode(id, answer, &mut cx, requests),
            None => Step::Resolved(None),
        }
    }
}
