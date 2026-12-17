//! Fuzz targets for the Kitty graphics foundations.

use tililix_engine::graphics::base64::{B64Error, B64Stream};
use tililix_engine::graphics::command::{Command, ControlKeys, Payload, KEYS};

fn decode_in_slices(text: &[u8], cuts: &[usize]) -> Result<Vec<u8>, B64Error> {
    let mut stream = B64Stream::new();
    let mut out = Vec::new();
    let mut at = 0;
    for &cut in cuts {
        let end = at.max(cut.min(text.len()));
        stream.feed(&text[at..end], &mut out)?;
        at = end;
    }
    stream.feed(&text[at..], &mut out)?;
    stream.finish(&mut out)?;
    Ok(out)
}

#[test]
fn the_control_parser_never_panics() {
    bolero::check!().for_each(|input: &[u8]| {
        if let Ok(keys) = ControlKeys::parse(input) {
            for def in KEYS {
                let _ = keys.get(def.key);
            }
        }
        let _ = Command::parse(input, Payload::None);
    });
}

#[test]
fn the_decoder_never_panics_and_agrees_across_slicings() {
    bolero::check!()
        .with_type::<(Vec<u8>, usize)>()
        .for_each(|(input, cut)| {
            let whole = decode_in_slices(input, &[]);
            let cut = cut % (input.len() + 1);
            let split = decode_in_slices(input, &[cut]);
            assert_eq!(
                whole, split,
                "the result must not depend on where the slices end"
            );
        });
}
