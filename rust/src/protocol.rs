//! Source-derived WebSocket contract constants. The Rust gateway applies the
//! inbound size limit, then tunnels the admin session to the Node hub. Native
//! Rust message handling and widget operations remain a later migration step.

pub const WEBSOCKET_PATH: &str = "/ws";
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
pub const MAX_MESSAGES_PER_SECOND: u16 = 200;
pub const MAX_WIDGET_SUBSCRIPTIONS: usize = 80;
pub const DEVICE_REMOVED_CLOSE_CODE: u16 = 4001;
pub const AUDIO_SAMPLE_RATE_PREFIX_BYTES: usize = 4;

pub const INBOUND_JSON_TYPES: &[&str] = &["sub", "face", "op"];
pub const OUTBOUND_JSON_TYPES: &[&str] = &[
    "layout", "map", "d", "r", "toast", "rev", "page", "paired",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_match_the_node_protocol() {
        assert_eq!(WEBSOCKET_PATH, "/ws");
        assert_eq!(MAX_MESSAGE_BYTES, 262_144);
        assert_eq!(MAX_MESSAGES_PER_SECOND, 200);
        assert_eq!(MAX_WIDGET_SUBSCRIPTIONS, 80);
        assert_eq!(DEVICE_REMOVED_CLOSE_CODE, 4001);
        assert_eq!(AUDIO_SAMPLE_RATE_PREFIX_BYTES, 4);
    }

    #[test]
    fn message_names_cover_the_known_contract() {
        for name in ["sub", "face", "op"] {
            assert!(INBOUND_JSON_TYPES.contains(&name));
        }
        for name in ["layout", "map", "d", "r", "toast", "rev", "page", "paired"] {
            assert!(OUTBOUND_JSON_TYPES.contains(&name));
        }
    }
}
