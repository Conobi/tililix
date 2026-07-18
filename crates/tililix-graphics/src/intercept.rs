//! APC sequence interception from the terminal byte stream.
//!
//! Scans PTY output and separates Kitty graphics APC sequences from regular
//! terminal data. Non-Kitty APC sequences are passed through untouched.

/// Maximum buffer size for an in-flight APC sequence (50 MB).
const MAX_BUFFER_SIZE: usize = 50 * 1024 * 1024;

/// Escape byte (0x1B).
const ESC: u8 = 0x1B;

/// APC introducer after ESC (underscore, 0x5F).
const APC_INTRO: u8 = b'_';

/// Kitty graphics APC discriminator byte.
const KITTY_G: u8 = b'G';

/// String Terminator second byte (backslash, 0x5C).
const ST_FINAL: u8 = b'\\';

/// Bell character, alternative APC terminator (0x07).
const BEL: u8 = 0x07;

/// Result of feeding bytes into the interceptor.
///
/// Separates passthrough terminal data from extracted Kitty graphics commands.
#[derive(Debug, Clone, Default)]
pub struct InterceptResult {
    /// Bytes that should continue to the terminal emulator.
    pub passthrough: Vec<u8>,
    /// Extracted Kitty graphics command payloads (without APC framing).
    pub commands: Vec<Vec<u8>>,
}

/// Internal states of the APC interceptor state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterceptState {
    /// Normal pass-through of terminal data.
    Passthrough,
    /// An ESC byte was seen; waiting for the next byte to classify.
    EscSeen,
    /// ESC _ was seen; peeking at the next byte to check for 'G' (Kitty).
    ApcPeek,
    /// Inside a Kitty graphics APC; buffering the payload.
    Buffering,
    /// Inside a Kitty APC and an ESC was seen; waiting for ST final byte.
    BufferingEsc,
    /// Inside a non-Kitty APC; passing bytes through.
    NonKittyApc,
    /// Inside a non-Kitty APC and an ESC was seen; waiting for ST final byte.
    NonKittyApcEsc,
    /// Buffer overflow — discarding remaining APC bytes until ST or BEL.
    Discarding,
    /// Discarding state saw ESC — waiting for ST final byte.
    DiscardingEsc,
}

/// State-machine interceptor that scans a byte stream for Kitty graphics APC
/// sequences, extracting their payloads while passing everything else through.
///
/// Maintains state across `feed()` calls so that APC sequences split across
/// read boundaries are handled correctly.
pub struct ApcInterceptor {
    /// Current state machine state.
    state: InterceptState,
    /// Buffer for the in-flight Kitty graphics command payload.
    buffer: Vec<u8>,
    /// Maximum buffer size before discarding (default: 50 MB).
    max_buffer_size: usize,
}

impl ApcInterceptor {
    /// Creates a new interceptor in the passthrough state.
    pub fn new() -> Self {
        Self {
            state: InterceptState::Passthrough,
            buffer: Vec::new(),
            max_buffer_size: MAX_BUFFER_SIZE,
        }
    }

    /// Creates an interceptor with a custom buffer limit (for testing).
    #[cfg(test)]
    fn with_max_buffer(max: usize) -> Self {
        Self {
            state: InterceptState::Passthrough,
            buffer: Vec::new(),
            max_buffer_size: max,
        }
    }

    /// Feeds a chunk of bytes through the interceptor.
    ///
    /// Returns an [`InterceptResult`] containing any passthrough bytes and any
    /// complete Kitty graphics command payloads extracted from this chunk.
    /// The interceptor retains internal state so that sequences split across
    /// multiple `feed()` calls are reassembled correctly.
    pub fn feed(&mut self, data: &[u8]) -> InterceptResult {
        let mut result = InterceptResult::default();

        for &byte in data {
            match self.state {
                InterceptState::Passthrough => {
                    if byte == ESC {
                        self.state = InterceptState::EscSeen;
                    } else {
                        result.passthrough.push(byte);
                    }
                }

                InterceptState::EscSeen => {
                    if byte == APC_INTRO {
                        self.state = InterceptState::ApcPeek;
                    } else {
                        result.passthrough.push(ESC);
                        result.passthrough.push(byte);
                        self.state = InterceptState::Passthrough;
                    }
                }

                InterceptState::ApcPeek => {
                    if byte == KITTY_G {
                        self.buffer.clear();
                        self.state = InterceptState::Buffering;
                    } else {
                        // Not a Kitty APC — emit the ESC _ prefix and this byte
                        result.passthrough.push(ESC);
                        result.passthrough.push(APC_INTRO);
                        result.passthrough.push(byte);
                        self.state = InterceptState::NonKittyApc;
                    }
                }

                InterceptState::Buffering => {
                    if byte == ESC {
                        self.state = InterceptState::BufferingEsc;
                    } else if byte == BEL {
                        // BEL terminates the APC — complete the command
                        result.commands.push(std::mem::take(&mut self.buffer));
                        self.state = InterceptState::Passthrough;
                    } else if self.buffer.len() >= self.max_buffer_size {
                        log::warn!(
                            "Kitty APC sequence exceeded {} byte limit, discarding",
                            MAX_BUFFER_SIZE
                        );
                        self.buffer.clear();
                        self.state = InterceptState::Discarding;
                    } else {
                        self.buffer.push(byte);
                    }
                }

                InterceptState::BufferingEsc => {
                    if byte == ST_FINAL {
                        // ESC \ is the String Terminator — complete the command
                        result.commands.push(std::mem::take(&mut self.buffer));
                        self.state = InterceptState::Passthrough;
                    } else {
                        // Not a terminator — the ESC and this byte are part of payload
                        self.buffer.push(ESC);
                        self.buffer.push(byte);
                        self.state = InterceptState::Buffering;
                    }
                }

                InterceptState::NonKittyApc => {
                    if byte == ESC {
                        self.state = InterceptState::NonKittyApcEsc;
                    } else if byte == BEL {
                        result.passthrough.push(BEL);
                        self.state = InterceptState::Passthrough;
                    } else {
                        result.passthrough.push(byte);
                    }
                }

                InterceptState::NonKittyApcEsc => {
                    result.passthrough.push(ESC);
                    result.passthrough.push(byte);
                    if byte == ST_FINAL {
                        self.state = InterceptState::Passthrough;
                    } else {
                        self.state = InterceptState::NonKittyApc;
                    }
                }

                InterceptState::Discarding => {
                    if byte == ESC {
                        self.state = InterceptState::DiscardingEsc;
                    } else if byte == BEL {
                        self.state = InterceptState::Passthrough;
                    }
                    // All other bytes silently discarded
                }

                InterceptState::DiscardingEsc => {
                    if byte == ST_FINAL {
                        self.state = InterceptState::Passthrough;
                    } else {
                        self.state = InterceptState::Discarding;
                    }
                }
            }
        }

        result
    }
}

impl Default for ApcInterceptor {
    /// Creates a new interceptor in the passthrough state.
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_no_escape() {
        let mut interceptor = ApcInterceptor::new();
        let result = interceptor.feed(b"hello world");
        assert_eq!(result.passthrough, b"hello world");
        assert!(result.commands.is_empty());
    }

    #[test]
    fn extract_single_kitty_apc_with_st() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b_Ga=T,f=100;iVBOR\x1b\\";
        let result = interceptor.feed(input);
        assert!(result.passthrough.is_empty());
        assert_eq!(result.commands.len(), 1);
        assert_eq!(result.commands[0], b"a=T,f=100;iVBOR");
    }

    #[test]
    fn extract_single_kitty_apc_with_bel() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b_Ga=q,i=1;payload\x07";
        let result = interceptor.feed(input);
        assert!(result.passthrough.is_empty());
        assert_eq!(result.commands.len(), 1);
        assert_eq!(result.commands[0], b"a=q,i=1;payload");
    }

    #[test]
    fn mixed_text_and_apc() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"before\x1b_Ga=T;data\x1b\\after";
        let result = interceptor.feed(input);
        assert_eq!(result.passthrough, b"beforeafter");
        assert_eq!(result.commands.len(), 1);
        assert_eq!(result.commands[0], b"a=T;data");
    }

    #[test]
    fn non_kitty_apc_passes_through() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b_Xsomething\x1b\\";
        let result = interceptor.feed(input);
        assert_eq!(result.passthrough, b"\x1b_Xsomething\x1b\\");
        assert!(result.commands.is_empty());
    }

    #[test]
    fn split_across_reads() {
        let mut interceptor = ApcInterceptor::new();
        let r1 = interceptor.feed(b"\x1b_Ga=T;chu");
        assert!(r1.passthrough.is_empty());
        assert!(r1.commands.is_empty());
        let r2 = interceptor.feed(b"nk\x1b\\done");
        assert_eq!(r2.passthrough, b"done");
        assert_eq!(r2.commands.len(), 1);
        assert_eq!(r2.commands[0], b"a=T;chunk");
    }

    #[test]
    fn esc_split_at_boundary() {
        let mut interceptor = ApcInterceptor::new();
        let r1 = interceptor.feed(b"text\x1b");
        assert_eq!(r1.passthrough, b"text");
        assert!(r1.commands.is_empty());
        let r2 = interceptor.feed(b"_Gdata\x1b\\");
        assert!(r2.passthrough.is_empty());
        assert_eq!(r2.commands.len(), 1);
        assert_eq!(r2.commands[0], b"data");
    }

    #[test]
    fn multiple_apc_in_one_read() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b_Gfirst\x1b\\\x1b_Gsecond\x07";
        let result = interceptor.feed(input);
        assert!(result.passthrough.is_empty());
        assert_eq!(result.commands.len(), 2);
        assert_eq!(result.commands[0], b"first");
        assert_eq!(result.commands[1], b"second");
    }

    #[test]
    fn esc_inside_apc_not_followed_by_backslash() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b_Gbe\x1bXfore\x1b\\";
        let result = interceptor.feed(input);
        assert!(result.passthrough.is_empty());
        assert_eq!(result.commands.len(), 1);
        assert_eq!(result.commands[0], b"be\x1bXfore");
    }

    #[test]
    fn regular_escape_sequence_passes_through() {
        let mut interceptor = ApcInterceptor::new();
        let input = b"\x1b[31mhello\x1b[0m";
        let result = interceptor.feed(input);
        assert_eq!(result.passthrough, b"\x1b[31mhello\x1b[0m");
        assert!(result.commands.is_empty());
    }

    #[test]
    fn buffer_overflow_discards_without_leaking() {
        // Use a tiny 10-byte limit to test overflow behavior
        let mut interceptor = ApcInterceptor::with_max_buffer(10);
        // Start a Kitty APC, exceed the limit, then terminate and continue
        let input = b"\x1b_G0123456789OVERFLOW\x1b\\after";
        let result = interceptor.feed(input);
        // "after" should pass through; the overflow bytes must NOT leak
        assert_eq!(result.passthrough, b"after");
        assert!(result.commands.is_empty());
    }

    #[test]
    fn buffer_overflow_discards_with_bel_terminator() {
        let mut interceptor = ApcInterceptor::with_max_buffer(5);
        let input = b"\x1b_G12345OVERFLOW\x07next";
        let result = interceptor.feed(input);
        assert_eq!(result.passthrough, b"next");
        assert!(result.commands.is_empty());
    }
}
