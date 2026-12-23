//! The command line of `backplane cloud`, its wording, and the bytes it puts on the wire.
use super::*;
use protocol::{RelayChannel, RelayFrame, BIN_HEADER_LEN, BIN_VERSION};

/// The relay's binary frame, byte for byte: `[version 0x01][channel][flags][id: 16][payload]`. The server and every hub already in the field
/// speak this, so these bytes never change.
#[test]
fn the_binary_frame_is_the_relays_byte_for_byte() {
    let id = Uuid::parse_str("00112233-4455-6677-8899-aabbccddeeff").unwrap();
    let frame = RelayFrame { id, channel: RelayChannel::BackplaneChat, payload: b"hi".to_vec() };
    let bin = frame.encode_bin().unwrap();
    let mut want = vec![BIN_VERSION, 0, 0];
    want.extend_from_slice(id.as_bytes());
    want.extend_from_slice(b"hi");
    assert_eq!(bin, want);
    assert_eq!((BIN_VERSION, BIN_HEADER_LEN), (1, 19));
    assert_eq!(RelayFrame::decode_bin(&bin).unwrap(), frame);
    // the channel numbers, and the JSON form an older peer sends
    let numbers = [RelayChannel::BackplaneChat, RelayChannel::FileSync, RelayChannel::KicadIpc, RelayChannel::BuildLogs, RelayChannel::HealthPing, RelayChannel::SolidcraftIpc, RelayChannel::HubClient];
    for (n, ch) in numbers.iter().enumerate() {
        assert_eq!(*ch as u8, n as u8);
        assert_eq!(RelayChannel::from_byte(n as u8).unwrap(), *ch);
    }
    assert!(RelayChannel::from_byte(7).is_err());
    assert_eq!(frame.encode_json().unwrap(), r#"{"id":"00112233-4455-6677-8899-aabbccddeeff","channel":"backplane_chat","payload":"aGk="}"#);
    let ping = RelayFrame { id, channel: RelayChannel::HealthPing, payload: b"ping".to_vec() };
    assert_eq!(&ping.encode_bin().unwrap()[..3], &[1, 4, 0]);
}

