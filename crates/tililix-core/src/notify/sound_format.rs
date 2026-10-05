//! Content sniffing for custom sound files. Only Ogg Vorbis and PCM WAV
//! play, because those are all libcanberra decodes: a file refused here
//! never reaches a decoder.
//!
//! The WAV rules mirror libcanberra 0.30's `ca_wav_open`: chunks walked
//! without pad bytes, a chunk sized 0 or at least 64 MiB refused, `fmt `
//! sizes 16/18 with tag 1 or size 40 with the PCM sub-format, 8 or 16 bits.
//! So a header accepted here is one its reader accepts. Size 14 is refused:
//! canberra reads the bit depth past such a chunk.

/// How much of a file the sniffer is given.
pub const SNIFF_BYTES: usize = 4096;

/// libcanberra's `FILE_SIZE_MAX`, which bounds every RIFF chunk size.
const CHUNK_MAX: u32 = 64 * 1024 * 1024;
/// `KSDATAFORMAT_SUBTYPE_PCM`; the IEEE-float sub-format differs in byte 0 only.
const PCM_GUID: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

/// A format libcanberra plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundFormat {
    OggVorbis,
    PcmWav,
}

/// What a file's first bytes say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniffed {
    Supported(SoundFormat),
    /// A recognised format libcanberra cannot play, by name (`"MP3"`).
    Unsupported(&'static str),
    Unknown,
}

/// The playable format of a file starting with `head`, if any.
pub fn sniff(head: &[u8]) -> Option<SoundFormat> {
    match classify(head) {
        Sniffed::Supported(format) => Some(format),
        Sniffed::Unsupported(_) | Sniffed::Unknown => None,
    }
}

/// [`sniff`], naming the formats people commonly try (MP3, FLAC, Opus…),
/// so the refusal can say what to convert.
pub fn classify(head: &[u8]) -> Sniffed {
    if head.starts_with(b"OggS") {
        return classify_ogg(head);
    }
    if head.starts_with(b"RIFF") && head.get(8..12) == Some(&b"WAVE"[..]) {
        return classify_wav(head).unwrap_or(Sniffed::Unknown);
    }
    if head.starts_with(b"ID3") {
        return Sniffed::Unsupported(after_id3(head));
    }
    if head.starts_with(b"fLaC") {
        return Sniffed::Unsupported("FLAC");
    }
    if is_mpeg_audio_frame(head) {
        return Sniffed::Unsupported("MP3");
    }
    if head.get(4..8) == Some(&b"ftyp"[..]) {
        return Sniffed::Unsupported("AAC/M4A");
    }
    Sniffed::Unknown
}

/// The first page (RFC 3533): version 0, beginning of stream, and the first
/// packet right after the segment table.
fn classify_ogg(head: &[u8]) -> Sniffed {
    let (Some(&version), Some(&flags), Some(&segments)) = (head.get(4), head.get(5), head.get(26))
    else {
        return Sniffed::Unknown;
    };
    if version != 0 || flags & 0x02 == 0 {
        return Sniffed::Unknown;
    }
    let Some(packet) = head.get(27 + usize::from(segments)..) else {
        return Sniffed::Unknown;
    };
    if packet.starts_with(b"\x01vorbis") {
        Sniffed::Supported(SoundFormat::OggVorbis)
    } else if packet.starts_with(b"OpusHead") {
        Sniffed::Unsupported("Ogg Opus")
    } else if packet.starts_with(b"\x7fFLAC") {
        Sniffed::Unsupported("Ogg FLAC")
    } else if packet.starts_with(b"Speex   ") {
        Sniffed::Unsupported("Ogg Speex")
    } else {
        Sniffed::Unknown
    }
}

/// Walks the chunks like `ca_wav_open` up to `fmt `; `None` = Unknown.
fn classify_wav(head: &[u8]) -> Option<Sniffed> {
    let riff = le32(head, 4)?;
    if riff == 0 || riff >= CHUNK_MAX {
        return None;
    }
    let mut pos = 12;
    loop {
        let id = head.get(pos..pos + 4)?;
        let size = le32(head, pos + 4)?;
        if size == 0 || size >= CHUNK_MAX {
            return None;
        }
        let body = pos + 8;
        let end = body + usize::try_from(size).ok()?;
        if id == b"fmt " {
            return classify_fmt(head.get(body..end)?);
        }
        pos = end;
    }
}

fn classify_fmt(fmt: &[u8]) -> Option<Sniffed> {
    let extensible = match fmt.len() {
        16 | 18 => false,
        40 => true,
        _ => return None,
    };
    let tag = le16(fmt, 0)?;
    if extensible != (tag == 0xFFFE) {
        return None;
    }
    let channels = le16(fmt, 2)?;
    let rate = le32(fmt, 4)?;
    let bits = le16(fmt, 14)?;
    let sub = fmt.get(24..40);
    let float = tag == 3 || sub.is_some_and(|g| g[0] == 0x03 && g[1..] == PCM_GUID[1..]);
    if float {
        return Some(Sniffed::Unsupported("floating-point WAV"));
    }
    let pcm = if extensible {
        sub == Some(&PCM_GUID[..])
    } else {
        tag == 1
    };
    if !pcm {
        return Some(Sniffed::Unsupported("compressed WAV"));
    }
    if channels == 0 || rate == 0 {
        return None;
    }
    Some(match bits {
        8 | 16 => Sniffed::Supported(SoundFormat::PcmWav),
        24 => Sniffed::Unsupported("24-bit WAV"),
        32 => Sniffed::Unsupported("32-bit WAV"),
        _ => return None,
    })
}

/// What follows an ID3v2 tag: FLAC when its marker is there, MP3 otherwise
/// (including a tag longer than the sniffed bytes).
fn after_id3(head: &[u8]) -> &'static str {
    let size = head.get(6..10).map(|s| {
        s.iter()
            .fold(0usize, |acc, b| (acc << 7) | usize::from(b & 0x7f))
    });
    let footer = head.get(5).is_some_and(|flags| flags & 0x10 != 0);
    let start = size.map(|s| 10 + s + if footer { 10 } else { 0 });
    match start.and_then(|s| head.get(s..s + 4)) {
        Some(b"fLaC") => "FLAC",
        _ => "MP3",
    }
}

/// An MPEG audio frame header: 11 sync bits and a non-reserved layer. ADTS
/// AAC has layer 00, so it is not taken for MP3.
fn is_mpeg_audio_frame(head: &[u8]) -> bool {
    matches!(head, [0xFF, second, ..] if second & 0xE0 == 0xE0 && (second >> 1) & 0x03 != 0)
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ogg_page(first_packet: &[u8]) -> Vec<u8> {
        let mut page = b"OggS".to_vec();
        page.extend([0, 0x02]); // version 0, beginning of stream
        page.extend([0; 20]); // granule (8), serial (4), sequence (4), CRC (4)
        page.push(1); // one segment
        page.push(u8::try_from(first_packet.len()).expect("one segment"));
        page.extend(first_packet);
        page
    }

    fn vorbis_id() -> Vec<u8> {
        let mut packet = b"\x01vorbis".to_vec();
        packet.resize(30, 0);
        packet
    }

    /// A `fmt ` body: tag, channels, 44.1 kHz, bits.
    fn fmt(tag: u16, channels: u16, bits: u16) -> Vec<u8> {
        let block = channels * bits.div_ceil(8);
        let mut f = Vec::new();
        f.extend(tag.to_le_bytes());
        f.extend(channels.to_le_bytes());
        f.extend(44_100u32.to_le_bytes());
        f.extend((44_100 * u32::from(block)).to_le_bytes());
        f.extend(block.to_le_bytes());
        f.extend(bits.to_le_bytes());
        f
    }

    /// A 40-byte WAVE_FORMAT_EXTENSIBLE body whose sub-format starts with `sub`.
    fn extensible(sub: u8, bits: u16) -> Vec<u8> {
        let mut f = fmt(0xFFFE, 2, bits);
        f.extend(22u16.to_le_bytes()); // cbSize
        f.extend(bits.to_le_bytes()); // valid bits
        f.extend(3u32.to_le_bytes()); // channel mask
        let mut guid = PCM_GUID;
        guid[0] = sub;
        f.extend(guid);
        f
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut c = id.to_vec();
        c.extend(u32::try_from(body.len()).expect("small").to_le_bytes());
        c.extend(body);
        c
    }

    /// RIFF/WAVE around `chunks`, followed by a two-byte data chunk.
    fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        for c in chunks {
            body.extend(c);
        }
        body.extend(chunk(b"data", &[0, 0]));
        let mut file = b"RIFF".to_vec();
        file.extend(u32::try_from(body.len()).expect("small").to_le_bytes());
        file.extend(body);
        file
    }

    fn pcm16() -> Vec<u8> {
        wav(&[chunk(b"fmt ", &fmt(1, 1, 16))])
    }

    /// An ID3v2.4 tag of `tag_body` bytes, then `after`.
    fn id3(tag_body: usize, after: &[u8]) -> Vec<u8> {
        let size = u32::try_from(tag_body).expect("small");
        let synchsafe = [
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ];
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend(synchsafe);
        bytes.resize(10 + tag_body, 0);
        bytes.extend(after);
        bytes
    }

    const MP3_FRAME: [u8; 4] = [0xFF, 0xFB, 0x90, 0x64];

    #[test]
    fn ogg_vorbis_is_supported() {
        assert_eq!(
            classify(&ogg_page(&vorbis_id())),
            Sniffed::Supported(SoundFormat::OggVorbis)
        );
    }

    #[test]
    fn other_ogg_codecs_are_named() {
        assert_eq!(
            classify(&ogg_page(b"OpusHead\x01\x02")),
            Sniffed::Unsupported("Ogg Opus")
        );
        assert_eq!(
            classify(&ogg_page(b"\x7fFLAC\x01\x00")),
            Sniffed::Unsupported("Ogg FLAC")
        );
        assert_eq!(
            classify(&ogg_page(b"Speex   1.2")),
            Sniffed::Unsupported("Ogg Speex")
        );
        assert_eq!(classify(&ogg_page(b"\x80theora")), Sniffed::Unknown);
    }

    #[test]
    fn a_malformed_ogg_page_is_unknown() {
        let mut not_first = ogg_page(&vorbis_id());
        not_first[5] = 0; // no beginning-of-stream flag
        assert_eq!(classify(&not_first), Sniffed::Unknown);
        let mut version = ogg_page(&vorbis_id());
        version[4] = 1;
        assert_eq!(classify(&version), Sniffed::Unknown);
        let mut table = ogg_page(&vorbis_id());
        table[26] = 255; // a segment table longer than the page
        assert_eq!(classify(&table), Sniffed::Unknown);
    }

    #[test]
    fn pcm_wav_is_supported_in_every_layout_libcanberra_reads() {
        let supported = Sniffed::Supported(SoundFormat::PcmWav);
        assert_eq!(classify(&pcm16()), supported);
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &fmt(1, 2, 8))])),
            supported,
            "8-bit stereo"
        );
        let mut fmt18 = fmt(1, 1, 16);
        fmt18.extend([0, 0]);
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &fmt18)])),
            supported,
            "WAVEFORMATEX"
        );
        let list = chunk(b"LIST", &[b'x'; 100]);
        assert_eq!(
            classify(&wav(&[list, chunk(b"fmt ", &fmt(1, 1, 16))])),
            supported,
            "a chunk before fmt"
        );
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &extensible(0x01, 16))])),
            supported,
            "extensible PCM"
        );
    }

    #[test]
    fn wav_variants_libcanberra_refuses_are_named() {
        let named = |f: Vec<u8>| classify(&wav(&[chunk(b"fmt ", &f)]));
        assert_eq!(
            named(fmt(3, 1, 32)),
            Sniffed::Unsupported("floating-point WAV")
        );
        assert_eq!(
            named(extensible(0x03, 32)),
            Sniffed::Unsupported("floating-point WAV")
        );
        assert_eq!(
            named(fmt(2, 1, 4)),
            Sniffed::Unsupported("compressed WAV"),
            "MS ADPCM"
        );
        assert_eq!(
            named(fmt(0x11, 1, 4)),
            Sniffed::Unsupported("compressed WAV"),
            "IMA ADPCM"
        );
        assert_eq!(
            named(extensible(0x02, 16)),
            Sniffed::Unsupported("compressed WAV")
        );
        assert_eq!(named(fmt(1, 2, 24)), Sniffed::Unsupported("24-bit WAV"));
        assert_eq!(named(fmt(1, 2, 32)), Sniffed::Unsupported("32-bit WAV"));
    }

    #[test]
    fn wav_headers_libcanberra_would_refuse_are_unknown() {
        let mut fmt14 = fmt(1, 1, 16);
        fmt14.truncate(14);
        assert_eq!(classify(&wav(&[chunk(b"fmt ", &fmt14)])), Sniffed::Unknown);
        let empty = chunk(b"JUNK", &[]);
        assert_eq!(
            classify(&wav(&[empty, chunk(b"fmt ", &fmt(1, 1, 16))])),
            Sniffed::Unknown,
            "a zero-size chunk"
        );
        let mut ext18 = fmt(0xFFFE, 1, 16);
        ext18.extend([0, 0]);
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &ext18)])),
            Sniffed::Unknown,
            "extensible tag, short fmt"
        );
        let mut pcm40 = extensible(0x01, 16);
        pcm40[0] = 1;
        pcm40[1] = 0;
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &pcm40)])),
            Sniffed::Unknown,
            "PCM tag, extensible size"
        );
        assert_eq!(
            classify(&wav(&[chunk(b"fmt ", &fmt(1, 0, 16))])),
            Sniffed::Unknown,
            "no channels"
        );
        let far = chunk(b"LIST", &[b'x'; SNIFF_BYTES]);
        let mut head = wav(&[far, chunk(b"fmt ", &fmt(1, 1, 16))]);
        head.truncate(SNIFF_BYTES);
        assert_eq!(
            classify(&head),
            Sniffed::Unknown,
            "fmt beyond the sniffed bytes"
        );
        let mut zero_riff = pcm16();
        zero_riff[4..8].copy_from_slice(&[0; 4]);
        assert_eq!(classify(&zero_riff), Sniffed::Unknown);
    }

    #[test]
    fn mp3_flac_and_m4a_are_named() {
        assert_eq!(
            classify(&id3(10, &MP3_FRAME)),
            Sniffed::Unsupported("MP3"),
            "the ID3v2 file that aborted GStreamer"
        );
        assert_eq!(
            classify(&id3(20, b"fLaC\x00\x00")),
            Sniffed::Unsupported("FLAC"),
            "an ID3-tagged FLAC"
        );
        let mut long_tag = id3(SNIFF_BYTES, &MP3_FRAME);
        long_tag.truncate(SNIFF_BYTES);
        assert_eq!(
            classify(&long_tag),
            Sniffed::Unsupported("MP3"),
            "a tag longer than the sniffed bytes"
        );
        assert_eq!(classify(&MP3_FRAME), Sniffed::Unsupported("MP3"));
        assert_eq!(
            classify(b"fLaC\x00\x00\x00\x22"),
            Sniffed::Unsupported("FLAC")
        );
        assert_eq!(
            classify(b"\x00\x00\x00\x20ftypM4A "),
            Sniffed::Unsupported("AAC/M4A")
        );
        assert_eq!(
            classify(&[0xFF, 0xF1, 0x50, 0x80]),
            Sniffed::Unknown,
            "ADTS AAC is not MP3"
        );
    }

    #[test]
    fn truncated_headers_never_pass() {
        let ogg = ogg_page(&vorbis_id());
        for n in 0..35 {
            assert_ne!(
                classify(&ogg[..n]),
                Sniffed::Supported(SoundFormat::OggVorbis),
                "ogg cut at {n}"
            );
        }
        let wav = pcm16();
        for n in 0..36 {
            assert_ne!(
                classify(&wav[..n]),
                Sniffed::Supported(SoundFormat::PcmWav),
                "wav cut at {n}"
            );
        }
    }

    #[test]
    fn sniff_keeps_only_supported_formats() {
        assert_eq!(sniff(&ogg_page(&vorbis_id())), Some(SoundFormat::OggVorbis));
        assert_eq!(sniff(&pcm16()), Some(SoundFormat::PcmWav));
        assert_eq!(sniff(&id3(10, &MP3_FRAME)), None);
        assert_eq!(sniff(b""), None);
        assert_eq!(sniff(b"just some text\n"), None);
    }
}
