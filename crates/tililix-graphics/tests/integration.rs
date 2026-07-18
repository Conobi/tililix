//! End-to-end integration tests simulating a kitten icat session.

use tililix_graphics::{execute, parse_command, ApcInterceptor, ImageStorage};

/// Helper: create a minimal 2x2 PNG.
fn test_png() -> Vec<u8> {
    use image::{ImageBuffer, RgbaImage};
    let img: RgbaImage = ImageBuffer::from_raw(
        2,
        2,
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    )
    .unwrap();
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

/// Encode a Kitty APC command with framing + base64 payload.
fn encode_apc(control: &str, payload: &[u8]) -> Vec<u8> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(payload);
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1b_G");
    out.extend_from_slice(control.as_bytes());
    if !payload.is_empty() {
        out.push(b';');
        out.extend_from_slice(b64.as_bytes());
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

#[test]
fn end_to_end_single_image() {
    let png = test_png();
    let apc = encode_apc("a=T,f=100,i=1,c=4,r=3,q=2", &png);

    // Mix with regular terminal output
    let mut stream = Vec::new();
    stream.extend_from_slice(b"prompt$ ");
    stream.extend_from_slice(&apc);
    stream.extend_from_slice(b"\r\nnext line");

    // Intercept
    let mut interceptor = ApcInterceptor::new();
    let result = interceptor.feed(&stream);

    assert_eq!(result.passthrough, b"prompt$ \r\nnext line");
    assert_eq!(result.commands.len(), 1);

    // Parse + execute
    let mut storage = ImageStorage::new();
    let cmd = parse_command(&result.commands[0]).unwrap();
    let resp = execute(&mut storage, &cmd, 100, 8);

    // q=2 suppresses all responses
    assert!(resp.is_none());

    // Image is stored
    let img = storage.get_image(1).unwrap();
    assert_eq!(img.width, 2);
    assert_eq!(img.height, 2);

    // Placement is created
    let placements = storage.visible_placements(98, 10);
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].scrollback_row, 100);
    assert_eq!(placements[0].col, 8);
    assert_eq!(placements[0].columns, 4);
    assert_eq!(placements[0].rows, 3);
}

#[test]
fn end_to_end_chunked_image() {
    let png = test_png();
    let mid = png.len() / 2;
    let apc1 = encode_apc("a=T,f=100,i=2,c=4,r=3,m=1", &png[..mid]);
    let apc2 = encode_apc("m=0", &png[mid..]);

    let mut interceptor = ApcInterceptor::new();
    let r1 = interceptor.feed(&apc1);
    let r2 = interceptor.feed(&apc2);

    assert_eq!(r1.commands.len(), 1);
    assert_eq!(r2.commands.len(), 1);

    let mut storage = ImageStorage::new();
    let cmd1 = parse_command(&r1.commands[0]).unwrap();
    let resp1 = execute(&mut storage, &cmd1, 50, 0);
    assert!(resp1.is_none()); // no response for intermediate chunk

    let cmd2 = parse_command(&r2.commands[0]).unwrap();
    let resp2 = execute(&mut storage, &cmd2, 50, 0);
    assert!(resp2.is_some());
    assert!(resp2.unwrap().is_ok());
    assert!(storage.get_image(2).is_some());
}

#[test]
fn end_to_end_query_response() {
    let apc = encode_apc("a=q,i=99", &[]);
    let mut interceptor = ApcInterceptor::new();
    let result = interceptor.feed(&apc);

    let mut storage = ImageStorage::new();
    let cmd = parse_command(&result.commands[0]).unwrap();
    let resp = execute(&mut storage, &cmd, 0, 0);

    assert!(resp.is_some());
    let resp = resp.unwrap();
    assert!(resp.is_ok());
    assert_eq!(resp.encode(), b"\x1b_Gi=99;OK\x1b\\");
}

#[test]
fn end_to_end_delete_after_display() {
    let png = test_png();
    let display_apc = encode_apc("a=T,f=100,i=10,c=2,r=2", &png);
    let delete_apc = encode_apc("a=d,d=I,i=10", &[]);

    let mut interceptor = ApcInterceptor::new();
    let r1 = interceptor.feed(&display_apc);
    let r2 = interceptor.feed(&delete_apc);

    let mut storage = ImageStorage::new();

    // Display
    let cmd1 = parse_command(&r1.commands[0]).unwrap();
    execute(&mut storage, &cmd1, 0, 0);
    assert!(storage.get_image(10).is_some());

    // Delete (free data)
    let cmd2 = parse_command(&r2.commands[0]).unwrap();
    execute(&mut storage, &cmd2, 0, 0);
    assert!(storage.get_image(10).is_none());
    assert_eq!(storage.total_bytes(), 0);
}

#[test]
fn end_to_end_interleaved_text_and_images() {
    let png = test_png();
    let mut stream = Vec::new();
    stream.extend_from_slice(b"line1\r\n");
    stream.extend_from_slice(&encode_apc("a=T,f=100,i=1,c=4,r=3", &png));
    stream.extend_from_slice(b"line2\r\n");
    stream.extend_from_slice(&encode_apc("a=T,f=100,i=2,c=4,r=3", &png));
    stream.extend_from_slice(b"line3\r\n");

    let mut interceptor = ApcInterceptor::new();
    let result = interceptor.feed(&stream);

    assert_eq!(result.passthrough, b"line1\r\nline2\r\nline3\r\n");
    assert_eq!(result.commands.len(), 2);

    let mut storage = ImageStorage::new();
    for (i, raw_cmd) in result.commands.iter().enumerate() {
        let cmd = parse_command(raw_cmd).unwrap();
        execute(&mut storage, &cmd, i as u64 * 10, 0);
    }

    assert!(storage.get_image(1).is_some());
    assert!(storage.get_image(2).is_some());
    assert_eq!(storage.visible_placements(0, 100).len(), 2);
}
