//! The non-transmission commands of an APC `G`: placement and delete.

use crate::graphics::animation;
use crate::graphics::budget::Evictor;
use crate::graphics::command::{Command, Control, Display};
use crate::graphics::placement::ImageId;
use crate::graphics::response::{InvalWhat, KittyMessage, KittyResponse, NoEntWhat};
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::place::PlaceCx;
use crate::graphics::store::port::ScreenPort;
use crate::graphics::transfer::Transfers;

impl ImageStore {
    /// Runs `a=p` and `a=d`; the reply follows the command's `q=`.
    pub(crate) fn exec(
        &mut self,
        command: Command,
        transfers: &mut Transfers,
        scr: &mut dyn ScreenPort,
        inactive: Option<&mut dyn Evictor>,
    ) -> Option<KittyResponse> {
        let (quiet, mut ids) = (command.quiet, command.identifiers());
        let message = match command.control {
            Control::Display(d) => {
                let (message, found) = self.display(&d, transfers, scr, inactive);
                if let (Some(id), true) = (found, ids.image_number != 0) {
                    ids.image_id = id.get();
                }
                message
            }
            Control::Delete(del) => match self.delete(&del, transfers.meter_mut(), scr) {
                Ok(()) => return None,
                Err(message) => message,
            },
            Control::Animation(c) => match animation::control::animate(self, &c) {
                KittyMessage::Ok => return None,
                message => message,
            },
            Control::Compose(c) => {
                let (message, id) =
                    animation::control::compose(self, scr, inactive, &c, transfers.meter_mut());
                if ids.image_number != 0 {
                    ids.image_id = id;
                }
                return transfers.reply_frame(&ids, c.dest_frame, message, quiet);
            }
            _ => return None,
        };
        transfers.reply_to(&ids, message, quiet)
    }

    /// `a=p`: finds the image, then places. The ids are checked before anything is looked up.
    fn display(
        &mut self,
        d: &Display,
        transfers: &mut Transfers,
        scr: &mut dyn ScreenPort,
        inactive: Option<&mut dyn Evictor>,
    ) -> (KittyMessage, Option<ImageId>) {
        if d.image_id != 0 && d.image_number != 0 {
            return (KittyMessage::Inval(InvalWhat::IdAndNumber), None);
        }
        if d.virtual_placement && d.parent_id != 0 {
            return (KittyMessage::Inval(InvalWhat::VirtualParent), None);
        }
        let found = if d.image_id != 0 {
            ImageId::new(d.image_id).filter(|id| self.contains(*id))
        } else {
            self.newest_with_number(d.image_number)
        };
        let Some(image) = found else {
            return (KittyMessage::NoEnt(NoEntWhat::Image), None);
        };
        // `PlaceCx` has one lifetime for all three borrows and `&mut dyn` is invariant in its
        // object bound: re-borrow the evictor for it (as `LoadCx::charger` does).
        let inactive = inactive.map(|e| e as &mut dyn Evictor);
        let mut cx = PlaceCx {
            scr,
            inactive,
            meter: transfers.meter_mut(),
        };
        (self.place_message(image, d, &mut cx), Some(image))
    }
}
