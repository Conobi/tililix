//! Kitty graphics protocol response generation.

/// A Kitty graphics protocol response to be written back to the PTY.
///
/// Encodes the result of processing a graphics command — either a
/// success (`OK`) or an error message — as an APC escape sequence
/// that the client application can parse.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The image ID (`i=` key). Zero means omitted in some contexts,
    /// but we always emit it.
    pub image_id: u32,
    /// The image number (`I=` key). Non-zero only when the client
    /// assigned a number and the response should echo it back.
    pub image_number: u32,
    /// The placement ID (`p=` key). Non-zero only for placement-specific
    /// responses.
    pub placement_id: u32,
    /// The human-readable message: `"OK"` for success, otherwise an
    /// error code such as `"EINVAL"` or `"ENOENT"`.
    pub message: String,
}

impl Response {
    /// Creates a successful response.
    ///
    /// `image_id` identifies the image; `placement_id` is included in
    /// the encoded output only when non-zero.
    pub fn ok(image_id: u32, placement_id: u32) -> Self {
        Self {
            image_id,
            image_number: 0,
            placement_id,
            message: "OK".to_string(),
        }
    }

    /// Creates a successful response that includes the image number.
    ///
    /// Used when the client originally specified an image number (`I=`)
    /// and expects it echoed back.
    pub fn ok_with_number(image_id: u32, image_number: u32) -> Self {
        Self {
            image_id,
            image_number,
            placement_id: 0,
            message: "OK".to_string(),
        }
    }

    /// Creates an error response.
    ///
    /// `message` should be a short error code such as `"EINVAL"`.
    pub fn error(image_id: u32, message: &str) -> Self {
        Self {
            image_id,
            image_number: 0,
            placement_id: 0,
            message: message.to_string(),
        }
    }

    /// Creates an error response with a placement ID.
    ///
    /// Used when the error is specific to a particular placement rather
    /// than the image as a whole.
    pub fn error_with_placement(image_id: u32, placement_id: u32, message: &str) -> Self {
        Self {
            image_id,
            image_number: 0,
            placement_id,
            message: message.to_string(),
        }
    }

    /// Returns `true` if this is a successful response.
    pub fn is_ok(&self) -> bool {
        self.message == "OK"
    }

    /// Encodes the response as bytes for writing to the PTY.
    ///
    /// Format: `\x1b_Gi=<id>[,I=<num>][,p=<pid>];<message>\x1b\\`
    ///
    /// Optional key-value pairs (`I=`, `p=`) are emitted only when
    /// their value is non-zero.
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(32);

        // APC introducer + graphics prefix
        buf.extend_from_slice(b"\x1b_G");

        // Mandatory image ID
        buf.extend_from_slice(b"i=");
        buf.extend_from_slice(self.image_id.to_string().as_bytes());

        // Optional image number
        if self.image_number != 0 {
            buf.extend_from_slice(b",I=");
            buf.extend_from_slice(self.image_number.to_string().as_bytes());
        }

        // Optional placement ID
        if self.placement_id != 0 {
            buf.extend_from_slice(b",p=");
            buf.extend_from_slice(self.placement_id.to_string().as_bytes());
        }

        // Separator + message
        buf.push(b';');
        buf.extend_from_slice(self.message.as_bytes());

        // ST (String Terminator)
        buf.extend_from_slice(b"\x1b\\");

        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_ok_response() {
        let resp = Response::ok(42, 0);
        assert_eq!(resp.encode(), b"\x1b_Gi=42;OK\x1b\\");
    }

    #[test]
    fn encode_ok_with_image_number() {
        let resp = Response::ok_with_number(42, 7);
        assert_eq!(resp.encode(), b"\x1b_Gi=42,I=7;OK\x1b\\");
    }

    #[test]
    fn encode_error_response() {
        let resp = Response::error(5, "EINVAL");
        assert_eq!(resp.encode(), b"\x1b_Gi=5;EINVAL\x1b\\");
    }

    #[test]
    fn encode_error_with_placement() {
        let resp = Response::error_with_placement(5, 3, "ENOENT");
        assert_eq!(resp.encode(), b"\x1b_Gi=5,p=3;ENOENT\x1b\\");
    }

    #[test]
    fn is_ok_true_for_ok() {
        assert!(Response::ok(1, 0).is_ok());
    }

    #[test]
    fn is_ok_false_for_error() {
        assert!(!Response::error(1, "EINVAL").is_ok());
    }
}
