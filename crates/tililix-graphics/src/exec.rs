//! Command execution engine dispatching parsed commands to storage.
//!
//! Takes a fully-parsed [`Command`] and executes it against [`ImageStorage`],
//! performing transmit, display, delete, and query operations. Returns an
//! optional [`Response`] for the client.

use crate::command::*;
use crate::image::LoadingImage;
use crate::response::Response;
use crate::storage::{ImageStorage, Placement, SourceRect, StoredImage};

/// Executes a Kitty graphics command against the given storage.
///
/// Returns an optional response to write back to the PTY. The response
/// may be suppressed by the command's quiet setting.
///
/// `scrollback_row` and `col` are the cursor position at time of command,
/// expressed as a scrollback-absolute row and column index.
pub fn execute(
    storage: &mut ImageStorage,
    cmd: &Command,
    scrollback_row: u64,
    col: usize,
) -> Option<Response> {
    let response = match cmd.action {
        Action::Query => Some(Response::ok(cmd.image_id, 0)),
        Action::Delete => {
            execute_delete(storage, cmd);
            None
        }
        Action::Transmit => execute_transmit(storage, cmd, scrollback_row, col, false),
        Action::TransmitAndDisplay => execute_transmit(storage, cmd, scrollback_row, col, true),
        Action::Display => execute_display(storage, cmd, scrollback_row, col),
    };

    apply_quiet(response, cmd.quiet)
}

/// Applies the quiet suppression rules to the response.
///
/// - `SuppressAll`: always returns `None`.
/// - `SuppressOk`: returns `None` if the response is ok.
/// - `No`: returns the response unchanged.
fn apply_quiet(response: Option<Response>, quiet: Quiet) -> Option<Response> {
    match quiet {
        Quiet::SuppressAll => None,
        Quiet::SuppressOk => response.filter(|r| !r.is_ok()),
        Quiet::No => response,
    }
}

/// Executes a delete command by dispatching to the appropriate storage method.
fn execute_delete(storage: &mut ImageStorage, cmd: &Command) {
    let delete = match &cmd.delete {
        Some(d) => d,
        None => return,
    };

    match delete.target {
        DeleteTarget::AllVisible => storage.delete_all_visible(),
        DeleteTarget::All => storage.delete_all(true),
        DeleteTarget::ById => storage.delete_placements_by_image(delete.image_id, false),
        DeleteTarget::ByIdFreeData => storage.delete_placements_by_image(delete.image_id, true),
        DeleteTarget::AtCursor => storage.delete_placements_by_image(delete.image_id, false),
        DeleteTarget::AtCursorFreeData => storage.delete_placements_by_image(delete.image_id, true),
        DeleteTarget::ByPosition => {
            storage.delete_placement(delete.image_id, delete.placement_id, false)
        }
        DeleteTarget::ByPositionFreeData => {
            storage.delete_placement(delete.image_id, delete.placement_id, true)
        }
        DeleteTarget::ByZIndex => storage.delete_by_z_index(delete.z_index, false),
        DeleteTarget::ByZIndexFreeData => storage.delete_by_z_index(delete.z_index, true),
    }
}

/// Executes a transmit (or transmit-and-display) command.
///
/// Handles both single-shot transfers and chunked multi-part transfers.
/// When `more` is true in the transmission metadata, data is accumulated
/// without producing a response. On the final chunk (or a single-shot
/// transfer), the image is finalized, stored, and optionally placed.
fn execute_transmit(
    storage: &mut ImageStorage,
    cmd: &Command,
    scrollback_row: u64,
    col: usize,
    and_display: bool,
) -> Option<Response> {
    let transmission = match &cmd.transmission {
        Some(t) => t,
        None => return Some(Response::error(cmd.image_id, "EINVAL")),
    };

    if transmission.more {
        // Start or continue a chunked transfer — accumulate data, no response yet.
        if !storage.is_loading() {
            storage.start_loading(
                cmd.image_id,
                transmission.format,
                transmission.width,
                transmission.height,
                transmission.compression,
                and_display,
                cmd.display.clone(),
                cmd.placement_id,
                scrollback_row,
                col,
            );
            storage.append_loading_chunk(&cmd.data);
        } else {
            storage.append_loading_chunk(&cmd.data);
        }
        return None;
    }

    // Final chunk or single-shot transfer.
    let (image_id, mut loading, and_display, display, placement_id, srow, scol) =
        if storage.is_loading() {
            // Finish a chunked transfer — append this final chunk's data.
            storage.append_loading_chunk(&cmd.data);
            storage.finish_loading()
        } else {
            // Single-shot transfer — create a LoadingImage from scratch.
            let loading = LoadingImage::new(
                transmission.format,
                transmission.width,
                transmission.height,
                transmission.compression,
            );
            (
                cmd.image_id,
                loading,
                and_display,
                cmd.display.clone(),
                cmd.placement_id,
                scrollback_row,
                col,
            )
        };

    // For single-shot, add the data now.
    if loading.accumulated_bytes() == 0 || !cmd.data.is_empty() {
        // Only add if we haven't already via append_loading_chunk above.
        if !storage.is_loading() {
            // We came from the single-shot branch, so data wasn't added yet.
            loading.add_chunk(&cmd.data);
        }
    }

    loading.mark_complete();

    // Finalize the image (decompress, decode, convert to ARGB32).
    let (width, height, argb_data) = match loading.finalize() {
        Ok(result) => result,
        Err(_) => return Some(Response::error(image_id, "EINVAL")),
    };

    // Assign an ID and store the image.
    let resolved_id = storage.assign_id(image_id, cmd.image_number);
    storage.store_image(StoredImage {
        id: resolved_id,
        width,
        height,
        data: argb_data,
    });
    storage.evict_if_needed();

    // Create a placement if this is a transmit-and-display.
    if and_display {
        let pid = storage.assign_placement_id(placement_id);
        let disp = display.unwrap_or(Display {
            columns: 0,
            rows: 0,
            x_offset: 0,
            y_offset: 0,
            width: 0,
            height: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
            z_index: 0,
            cursor_movement: CursorMovement::Move,
        });
        let source_rect =
            if disp.x_offset != 0 || disp.y_offset != 0 || disp.width != 0 || disp.height != 0 {
                Some(SourceRect {
                    x: disp.x_offset,
                    y: disp.y_offset,
                    width: disp.width,
                    height: disp.height,
                })
            } else {
                None
            };
        storage.add_placement(Placement {
            image_id: resolved_id,
            placement_id: pid,
            scrollback_row: srow as i64,
            col: scol as u32,
            columns: disp.columns,
            rows: disp.rows,
            source_rect,
            z_index: disp.z_index,
            cell_x_offset: disp.cell_x_offset,
            cell_y_offset: disp.cell_y_offset,
        });
    }

    Some(Response::ok(resolved_id, 0))
}

/// Executes a display-only command (places a previously transmitted image).
///
/// Returns an error response if the referenced image does not exist.
fn execute_display(
    storage: &mut ImageStorage,
    cmd: &Command,
    scrollback_row: u64,
    col: usize,
) -> Option<Response> {
    let resolved_id = storage.assign_id(cmd.image_id, cmd.image_number);

    // Check that the image exists.
    if storage.get_image(resolved_id).is_none() {
        return Some(Response::error(resolved_id, "ENOENT"));
    }

    let disp = cmd.display.clone().unwrap_or(Display {
        columns: 0,
        rows: 0,
        x_offset: 0,
        y_offset: 0,
        width: 0,
        height: 0,
        cell_x_offset: 0,
        cell_y_offset: 0,
        z_index: 0,
        cursor_movement: CursorMovement::Move,
    });

    let pid = storage.assign_placement_id(cmd.placement_id);
    let source_rect =
        if disp.x_offset != 0 || disp.y_offset != 0 || disp.width != 0 || disp.height != 0 {
            Some(SourceRect {
                x: disp.x_offset,
                y: disp.y_offset,
                width: disp.width,
                height: disp.height,
            })
        } else {
            None
        };

    storage.add_placement(Placement {
        image_id: resolved_id,
        placement_id: pid,
        scrollback_row: scrollback_row as i64,
        col: col as u32,
        columns: disp.columns,
        rows: disp.rows,
        source_rect,
        z_index: disp.z_index,
        cell_x_offset: disp.cell_x_offset,
        cell_y_offset: disp.cell_y_offset,
    });

    Some(Response::ok(resolved_id, pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::ImageStorage;

    fn make_test_png() -> Vec<u8> {
        use image::{ImageBuffer, RgbaImage};
        let img: RgbaImage = ImageBuffer::from_raw(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap();
        let mut buf = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn execute_transmit_and_display() {
        let mut storage = ImageStorage::new();
        let png = make_test_png();
        let cmd = Command {
            action: Action::TransmitAndDisplay,
            quiet: Quiet::No,
            image_id: 1,
            image_number: 0,
            placement_id: 0,
            transmission: Some(Transmission {
                format: ImageFormat::Png,
                medium: Medium::Direct,
                compression: Compression::None,
                width: 0,
                height: 0,
                size: 0,
                offset: 0,
                more: false,
            }),
            display: Some(Display {
                columns: 4,
                rows: 3,
                x_offset: 0,
                y_offset: 0,
                width: 0,
                height: 0,
                cell_x_offset: 0,
                cell_y_offset: 0,
                z_index: 0,
                cursor_movement: CursorMovement::Move,
            }),
            delete: None,
            data: png,
        };
        let resp = execute(&mut storage, &cmd, 50, 10);
        assert!(resp.is_some());
        assert!(resp.unwrap().is_ok());
        assert!(storage.get_image(1).is_some());
        let placements = storage.visible_placements(48, 10);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].scrollback_row, 50);
    }

    #[test]
    fn execute_query() {
        let mut storage = ImageStorage::new();
        let cmd = Command {
            action: Action::Query,
            quiet: Quiet::No,
            image_id: 31,
            image_number: 0,
            placement_id: 0,
            transmission: None,
            display: None,
            delete: None,
            data: Vec::new(),
        };
        let resp = execute(&mut storage, &cmd, 0, 0);
        assert!(resp.unwrap().is_ok());
    }

    #[test]
    fn execute_delete_all() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 1,
            height: 1,
            data: vec![0; 4],
        });
        let cmd = Command {
            action: Action::Delete,
            quiet: Quiet::No,
            image_id: 0,
            image_number: 0,
            placement_id: 0,
            transmission: None,
            display: None,
            delete: Some(Delete {
                target: DeleteTarget::All,
                image_id: 0,
                placement_id: 0,
                z_index: 0,
            }),
            data: Vec::new(),
        };
        let resp = execute(&mut storage, &cmd, 0, 0);
        assert!(resp.is_none());
        assert_eq!(storage.total_bytes(), 0);
    }

    #[test]
    fn execute_suppressed_response() {
        let mut storage = ImageStorage::new();
        let cmd = Command {
            action: Action::Query,
            quiet: Quiet::SuppressAll,
            image_id: 1,
            image_number: 0,
            placement_id: 0,
            transmission: None,
            display: None,
            delete: None,
            data: Vec::new(),
        };
        let resp = execute(&mut storage, &cmd, 0, 0);
        assert!(resp.is_none());
    }

    #[test]
    fn execute_display_nonexistent_image() {
        let mut storage = ImageStorage::new();
        let cmd = Command {
            action: Action::Display,
            quiet: Quiet::No,
            image_id: 99,
            image_number: 0,
            placement_id: 0,
            transmission: None,
            display: Some(Display {
                columns: 4,
                rows: 3,
                x_offset: 0,
                y_offset: 0,
                width: 0,
                height: 0,
                cell_x_offset: 0,
                cell_y_offset: 0,
                z_index: 0,
                cursor_movement: CursorMovement::Move,
            }),
            delete: None,
            data: Vec::new(),
        };
        let resp = execute(&mut storage, &cmd, 0, 0);
        assert!(resp.is_some());
        assert!(!resp.unwrap().is_ok());
    }

    #[test]
    fn execute_chunked_transmit() {
        let mut storage = ImageStorage::new();
        let png = make_test_png();
        let mid = png.len() / 2;

        // First chunk (more=true)
        let cmd1 = Command {
            action: Action::TransmitAndDisplay,
            quiet: Quiet::No,
            image_id: 5,
            image_number: 0,
            placement_id: 0,
            transmission: Some(Transmission {
                format: ImageFormat::Png,
                medium: Medium::Direct,
                compression: Compression::None,
                width: 0,
                height: 0,
                size: 0,
                offset: 0,
                more: true,
            }),
            display: Some(Display {
                columns: 4,
                rows: 3,
                x_offset: 0,
                y_offset: 0,
                width: 0,
                height: 0,
                cell_x_offset: 0,
                cell_y_offset: 0,
                z_index: 0,
                cursor_movement: CursorMovement::Move,
            }),
            delete: None,
            data: png[..mid].to_vec(),
        };
        let resp = execute(&mut storage, &cmd1, 0, 0);
        assert!(resp.is_none()); // no response until final chunk

        // Final chunk (more=false)
        let cmd2 = Command {
            action: Action::TransmitAndDisplay,
            quiet: Quiet::No,
            image_id: 5,
            image_number: 0,
            placement_id: 0,
            transmission: Some(Transmission {
                format: ImageFormat::Png,
                medium: Medium::Direct,
                compression: Compression::None,
                width: 0,
                height: 0,
                size: 0,
                offset: 0,
                more: false,
            }),
            display: None,
            delete: None,
            data: png[mid..].to_vec(),
        };
        let resp = execute(&mut storage, &cmd2, 10, 5);
        assert!(resp.is_some());
        assert!(resp.unwrap().is_ok());
        assert!(storage.get_image(5).is_some());
    }

    #[test]
    fn execute_transmit_only_no_placement() {
        let mut storage = ImageStorage::new();
        let png = make_test_png();
        let cmd = Command {
            action: Action::Transmit,
            quiet: Quiet::No,
            image_id: 7,
            image_number: 0,
            placement_id: 0,
            transmission: Some(Transmission {
                format: ImageFormat::Png,
                medium: Medium::Direct,
                compression: Compression::None,
                width: 0,
                height: 0,
                size: 0,
                offset: 0,
                more: false,
            }),
            display: None,
            delete: None,
            data: png,
        };
        let resp = execute(&mut storage, &cmd, 0, 0);
        assert!(resp.unwrap().is_ok());
        assert!(storage.get_image(7).is_some());
        // No placement created for transmit-only
        assert!(storage.visible_placements(0, 100).is_empty());
    }
}
