//! The command line of `backplane cloud`, its wording, and the bytes it puts on the wire.
use super::*;
use protocol::{RelayChannel, RelayFrame, BIN_HEADER_LEN, BIN_VERSION};

fn args(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

#[test]
fn every_command_parses_with_its_flags() {
    let p = parse(&args("login --url https://ent.example --org acme --provider oidc --device-name Desk --no-browser --home /h")).unwrap();
    assert_eq!(p.verb, "login");
    assert_eq!((p.get("url"), p.get("org"), p.get("provider"), p.get("home")), (Some("https://ent.example"), Some("acme"), Some("oidc"), Some("/h")));
    assert!(p.has("no-browser"));
    for line in ["status", "status --home /h", "logout --home /h", "connect", "connect --vm work --pair --peer-listen 127.0.0.1:41000 --home /h", "link --name Desk --relink --json", "unlink --json --home /h"] {
        assert!(parse(&args(line)).is_ok(), "{line}");
    }
    // as the hub runs them
    let c = parse(&args("connect --api-url https://ent.example --vm 6f0c2a52-58a5-4b7b-9a51-2f6d9a3f1f10 --token-file /h/secrets/enterprise.json --local-hub http://127.0.0.1:3800 --peer-listen 127.0.0.1:41001 --ca-cert /ca.pem")).unwrap();
    assert_eq!(c.get("token-file"), Some("/h/secrets/enterprise.json"));
    let l = parse(&args("link --json --api-url https://ent.example --token-file /t --state-dir /s --name Desk --local-hub http://127.0.0.1:3800 --peer-listen 127.0.0.1:0 --ca-cert /ca.pem --relay-url wss://r.example/x --relink")).unwrap();
    assert!(l.has("json") && l.has("relink"));
    assert!(parse(&args("unlink --json --api-url https://ent.example --token-file /t --state-dir /s --ca-cert /ca.pem")).is_ok());
}

#[test]
fn an_unknown_command_or_flag_is_a_usage_error_never_ignored() {
    for line in ["", "serve", "desktop-link", "vm-pairing", "login extra", "status --vm x", "logout --pair", "connect --relink", "unlink --name x", "login --url"] {
        let err = parse(&args(line)).unwrap_err();
        assert!(err.contains("usage: backplane cloud login"), "{line}: {err}");
    }
}

#[test]
fn the_usage_names_every_command_and_only_this_program() {
    for verb in ["login", "status", "logout", "connect", "link", "unlink"] {
        assert!(USAGE.contains(&format!("backplane cloud {verb}")), "{verb}");
        assert!(!known(verb).is_empty(), "{verb}");
    }
    for flag in ["--url", "--org", "--home", "--provider", "--pair", "--vm", "--peer-listen", "--relink", "--json"] {
        assert!(USAGE.contains(flag), "{flag}");
    }
    assert!(USAGE.contains(login::DEFAULT_URL));
}

/// What a person can read (help, output, errors, logs) never names the old relay program or the internal name of the cloud machines. The
/// wire keeps its paths: the server's mTLS route is spelled as the server spells it, and that is the one place the word may stand.
#[test]
fn no_old_names_in_anything_this_module_says() {
    let (old_machine, old_program) = (["bo", "at"].concat(), ["bp-ent", "-relay"].concat());
    let wire = format!("/v1/relay/{old_machine}/");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir.join("cloud")).unwrap().map(|e| e.unwrap().path()).collect();
    files.push(dir.join("main.rs"));
    assert!(files.len() >= 9);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let low = line.to_ascii_lowercase().replace(&wire, "");
            assert!(!low.contains(&old_machine), "{}:{}: {line}", f.display(), n + 1);
            assert!(!low.contains(&old_program), "{}:{}: {line}", f.display(), n + 1);
        }
    }
}

#[test]
fn link_events_are_said_in_words_for_a_person() {
    use serde_json::json;
    let said = [
        link::in_words(&json!({"event": "linking"})),
        link::in_words(&json!({"event": "linked", "machineId": "m", "machineName": "Desk", "certExpiresAt": "2027-01-01T00:00:00Z"})),
        link::in_words(&json!({"event": "connected", "machineId": "m"})),
        link::in_words(&json!({"event": "disconnected", "reason": "relay_closed"})),
        link::in_words(&json!({"event": "error", "reason": "the server answered 503", "retrySecs": 4})),
        link::in_words(&json!({"event": "stopped", "reason": "disabled_on_server", "message": "this server does not link desktop hubs"})),
        link::in_words(&json!({"event": "unlinked", "machineId": "m", "server": true})),
        link::in_words(&json!({"event": "unlinked", "machineId": "", "server": false})),
    ];
    assert!(said[1].contains("Desk") && said[4].contains("503") && said[4].contains("4 s") && said[5].contains("does not link desktop hubs"));
    for s in &said {
        assert!(!s.starts_with('{') && s.ends_with('.'), "{s}");
    }
}

#[test]
fn the_link_state_is_where_the_hub_keeps_it() {
    // native/host/src/net/enterprise_autolink.rs `state_dir`: a person's `backplane cloud unlink` acts on the hub's own link
    assert_eq!(link_state_dir(std::path::Path::new("/h")), std::path::Path::new("/h/secrets/enterprise-autolink"));
    assert_eq!(login::secret_file(std::path::Path::new("/h")), std::path::Path::new("/h/secrets/enterprise.json"));
}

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

#[test]
fn each_remote_hub_keeps_one_local_address() {
    let id = Uuid::parse_str("6f0c2a52-58a5-4b7b-9a51-2f6d9a3f1f10").unwrap();
    let door = login::default_door(id);
    assert!(door.ip().is_loopback() && (41000..50000).contains(&door.port()));
    assert_eq!(door, login::default_door(id));
}
