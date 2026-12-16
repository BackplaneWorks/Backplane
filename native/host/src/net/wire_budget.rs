//! Fixed application-wire replays. Both directions, HTTP/1.1 upgrade and masks included.
//! No wall clock, user logs, live agents or network. See docs/wire-budget.md.
use super::{botnet, far::Item, farprefetch::*, feed, peerpack, peerver, peerws::*, sign};
use crate::{cbor, hub::Hub, wire};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    handshake::{
        client::generate_request,
        server::{create_response, write_response},
    },
    protocol::frame::{
        coding::{Data, OpCode},
        Frame as WsFrame,
    },
};
const HOST: &str = "192.0.2.42:3787";
const VERSION: &str = "0.17.1";
const COMMIT: &str = "0391ecf8c8a34b1e31bbe2f238e8234ef1d24e67";
const START: u64 = 1789000000;

#[derive(Default)]
struct Meter {
    http: usize,
    headers: usize,
    payload: usize,
    count: usize,
}

impl Meter {
    fn bytes(&self) -> usize {
        self.http + self.headers + self.payload
    }
    fn upgrade(&mut self) {
        let mut req = format!("ws://{HOST}/far/ws").into_client_request().unwrap();
        for (k, v) in [
            ("X-Backplane-Peer", "p1234567890abcdef".to_owned()),
            ("X-Backplane-Timestamp", START.to_string()),
            (
                "X-Backplane-Signature",
                sign::header(&"00".repeat(32), START, ""),
            ),
        ] {
            req.headers_mut().insert(k, v.parse().unwrap());
        }
        let mut reply = Vec::new();
        write_response(&mut reply, &create_response(&req).unwrap()).unwrap();
        self.http += generate_request(req).unwrap().0.len() + reply.len();
    }
    fn probe(&mut self) {
        let body = cbor::encode(&json!({"backplane":VERSION,"busy":0,"commit":COMMIT}));
        self.http += format!("GET /hello HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n")
            .len()
            + wire::response("200 OK", "application/cbor", "", &body).len();
    }
    fn frame(&mut self, client: bool, mut f: WsFrame) {
        if client {
            f.header_mut().mask = Some([1, 2, 3, 4])
        }
        let n = f.payload().len();
        let mut wire = Vec::new();
        f.format(&mut wire).unwrap();
        self.headers += wire.len() - n;
        self.payload += n;
        self.count += 1;
    }
    fn binary(&mut self, client: bool, b: Vec<u8>) {
        self.frame(
            client,
            WsFrame::message(b, OpCode::Data(Data::Binary), true),
        );
    }
    fn ping(&mut self) {
        for c in [true, false] {
            self.frame(c, WsFrame::ping(vec![]));
            self.frame(!c, WsFrame::pong(vec![]));
        }
    }
}

#[derive(Default)]
struct Trace {
    optimized: bool,
    enc: [peerpack::History; 2],
    dec: [peerpack::History; 2],
    burst: Vec<Vec<u8>>,
    meter: Meter,
    id: u64,
    seconds: u64,
}
impl Trace {
    fn features(&self) -> Vec<&'static str> {
        peerver::PEER_FEATURES
            .iter()
            .copied()
            .filter(|f| self.optimized || *f != peerpack::FEATURE)
            .collect()
    }
    fn connect(&mut self) {
        self.enc = Default::default();
        self.dec = Default::default();
        self.meter.upgrade();
        for client in [true, false] {
            self.meter.binary(client,encode_json(&json!({
                "k":"hello","version":VERSION,"commit":COMMIT,"features":self.features(),
                "proto":{"min":1,"max":2},"log":{"read":crate::update::log_level::LOG_READ_MAX,"write":crate::update::log_level::LOG_WRITE_DEFAULT},
                "reclaim_epoch":0,"holds_uber":client,"models":""
            })));
        }
        self.meter.ping();
    }
    fn send(&mut self, client: bool, b: Vec<u8>) {
        self.flush();
        self.deliver(client, vec![b]);
    }
    fn flush(&mut self) {
        let burst = std::mem::take(&mut self.burst);
        if !burst.is_empty() {
            self.deliver(false, burst)
        }
    }
    fn deliver(&mut self, client: bool, mut frames: Vec<Vec<u8>>) {
        let idx = client as usize;
        let mut want = frames
            .iter()
            .map(|b| decode_frame(b).unwrap())
            .collect::<Vec<_>>();
        let mut sent = 0;
        while sent < frames.len() {
            let (wire, n) = if self.optimized {
                self.enc[idx].next(&mut frames[sent..])
            } else {
                (std::mem::take(&mut frames[sent]), 1)
            };
            let mut got = if wire.first() == Some(&peerpack::TAG) {
                self.dec[idx].decode(&wire).unwrap()
            } else {
                vec![decode_frame(&wire).unwrap()]
            };
            // Compression flags describe transport, never an event or an ack.
            for f in want[sent..sent + n].iter_mut().chain(got.iter_mut()) {
                if let Frame::FarDelta(d) = f {
                    d.flags &= !DELTA_FLAG_DEFLATE;
                }
            }
            assert_eq!(got, want[sent..sent + n]);
            self.meter.binary(client, wire);
            sent += n;
        }
    }
    fn rpc(&mut self, client: bool, m: &str, p: Value, answer: Value) {
        self.id += 1;
        let body =
            json!({"n":format!("{}.{}",START+self.seconds,self.id),"id":0,"m":m,"p":p}).to_string();
        self.send(
            client,
            encode_json(&json!({"k":"req","id":self.id,"path":"/far/rpc","body":body})),
        );
        self.send(
            !client,
            encode_json(&json!({"k":"rep","id":self.id,"code":200,"body":answer.to_string()})),
        );
    }
    fn page(&mut self, client: bool, ep: &str, since: u64, events: Vec<Value>) {
        let to = since + events.len() as u64;
        let items = events
            .into_iter()
            .enumerate()
            .map(|(i, v)| Item {
                n: since + i as u64 + 1,
                c: Hub::wire_item(&v.to_string()).unwrap(),
            })
            .collect();
        self.send(
            client,
            encode_delta(&DeltaFrame {
                flags: 0,
                since_seq: since,
                to_seq: to,
                epoch: ep.into(),
                items,
            }),
        );
        self.send(!client, encode_delta_ack(to, ep));
    }
}

fn epoch() -> String {
    feed::epoch_of("project", 1, 1)
}
fn cold(t: &mut Trace) {
    t.connect();
    let mut ev = vec![];
    let mut index = feed::Index::default();
    for p in 0..96 {
        let project = format!("p{p:04}");
        let title = format!(
            "{} controller rev {}",
            ["Servo", "Display", "Thermal", "Panel", "Power", "USB"][p % 6],
            p / 6
        );
        let at = START + p as u64 * 600;
        ev.push(json!({"$":"ProjectCreated","id":project,"title":title,"root":format!("/work/{project}"),"at":at}));
        for i in 0..6 {
            let thread = format!("t{:08x}", p * 6 + i);
            ev.push(json!({"$":"ThreadCreated","id":thread,"project":project,"title":(["Pin assignments","Review layout","BOM audit","Route USB","Update firmware","Build report"][i]),"env":"local","branch":"","worktree":"","provider":"codex","model":"","at":at+i as u64}));
            ev.push(json!({"$":"MessagePosted","thread":thread,"msg":format!("m{p:04}-{i}"),"role":"user","text":format!("Check the {} for {} and report any problems.",["connectors","clearances","stock","pair length","version","test run"][i],title),"at":at+i as u64}));
            ev.push(json!({"$":"ThreadSettled","id":thread,"at":at+i as u64+30}));
        }
    }
    for (i, e) in ev.iter().enumerate() {
        index.fold(i as u32 + 1, e);
    }
    assert_eq!(index.shared_after(0).len(), ev.len());
    assert!(serde_json::to_vec(&ev).unwrap().len() < DELTA_BATCH_CHARS);
    t.send(true, encode_delta_req(0, ""));
    t.page(false, &epoch(), 0, ev);
    t.send(false, encode_delta_req(0, ""));
    t.page(true, "", 0, vec![]);
}

fn idle(t: &mut Trace) {
    // Ten minutes on an established link. Both ends run bots/ubsync.rs and mesh_watch.
    let mut entries =
        json!({"ui.lang":{"value":"en","at":START},"ui.theme":{"value":"dark","at":START}});
    for i in 0..32 {
        entries[format!("sidebar.pin.p{i:04}")] = json!({"value":"1","at":START+i});
    }
    assert_eq!(super::settings_sync::parse_entries(&entries).len(), 34);
    let projects=(0..96).map(|i|json!({"id":format!("p{i:04}"),"name":format!("Controller {i}"),"folder":format!("/work/p{i:04}"),"origin":format!("example.org/team/p{i:04}"),"key":format!("git:example.org/team/p{i:04}")})).collect::<Vec<_>>();
    let threads=(0..576).map(|i|json!({"key":format!("git:example.org/team/p{:04}",i/6),"id":format!("t{i:08x}"),"title":format!("Check J{i}"),"status":"settled","activity":START+i,"pinned":false})).collect::<Vec<_>>();
    for sec in 1..=600 {
        t.seconds = sec;
        if sec % 25 == 0 {
            t.meter.ping()
        }
        for c in [false, true] {
            if sec % 120 == 0 {
                t.meter.probe()
            }
            let (me, other) = if c {
                ("m0123456789abcdef", "mfedcba9876543210")
            } else {
                ("mfedcba9876543210", "m0123456789abcdef")
            };
            if sec % 15 == 0 {
                let vv = json!({"m0123456789abcdef":481,"mfedcba9876543210":176});
                t.rpc(c,"uber.sync",json!({"uid":"u0123456789","vv":vv,"ops":[],"mid":me}),json!({"t":"reply","ok":true,"result":{"uid":"u0123456789","vv":vv,"ops":[],"more":false,"mid":other}}));
                t.rpc(
                    c,
                    "settings.sync",
                    json!({"entries":entries}),
                    json!({"t":"reply","ok":true,"result":{"entries":entries}}),
                );
            }
            if sec % 60 == 0 {
                t.rpc(c,"mcp.call",json!({"tool":"machine_list","from":"machine_list","args":{}}),json!({"ok":true,"body":{"version":VERSION,"commit":COMMIT,"features":t.features(),"projects":projects,"models":""}}));
            }
            if sec == 600 {
                t.rpc(c,"registry.put",json!({"rows":{"machine":me,"seen":START+sec,"projects":projects,"threads":threads}}),json!({"ok":true}));
                t.rpc(
                    c,
                    "peer.address",
                    json!({"url":format!("http://{HOST}")}),
                    json!({"ok":true}),
                );
            }
            if sec % 30 == 0 {
                t.rpc(c,"bots.hello",json!({}),json!({"mid":other,"name":"desk","machines":[{"mid":me,"name":"lab","url":"http://192.0.2.1:3787"}],"server":false}));
            }
        }
    }
}
const WORDS:&str="I checked the board against the schematic and found an issue with the USB connector. The data pair passes under the shield near pin four. I will move the pair to the top layer and verify the clearance with the design rules. The new path leaves room for the test points. The build also includes the updated driver and an example for the display.";
fn active(t: &mut Trace) {
    let mut head = 1824;
    let ep = epoch();
    for pass in 0..4 {
        let mut messages = vec![];
        for i in 0..8 {
            messages.push(format!("Review {pass} for connector J{i}. {WORDS}"));
        }
        let tokens: Vec<_> = messages
            .iter()
            .map(|s| s.split_inclusive(' ').collect::<Vec<_>>())
            .collect();
        for n in 0..tokens[0].len() {
            for (i, words) in tokens.iter().enumerate() {
                let th = format!("t{i:08x}");
                t.burst.push(encode_json(
                    &json!({"k":"live","thread":th,"text":words[n]}),
                ));
                if n % 16 == 0 {
                    t.page(false,&ep,head,vec![json!({"$":"ActivityLogged","thread":th,"act":format!("a{head}"),"tone":"info","kind":"tools","summary":format!("Read boards/p{i}/layout.json, lines {}–{}",n+1,n+16),"at":START+head})]);
                    head += 1;
                }
            }
            t.flush(); // one scheduler tick, no waiting across ticks
        }
        for (i, text) in messages.iter().enumerate() {
            let th = format!("t{i:08x}");
            t.send(false, encode_json(&json!({"k":"live_end","thread":th})));
            t.page(false,&ep,head,vec![json!({"$":"MessagePosted","thread":th,"msg":format!("m{head}"),"role":"assistant","text":text,"at":START+head})]);
            head += 1;
        }
    }
}
fn reads(t: &mut Trace) {
    let mut log = String::new();
    for i in 0..32 {
        log.push_str(&format!("assistant: J{i} on sheet {}. {WORDS}\n", i / 4));
    }
    let plane = (0..64)
        .map(|i| format!("t{i:08x} Project {} • Review connector J{i}\n", i % 12))
        .collect::<String>();
    for i in 0..24 {
        t.seconds = i * 30;
        for (tool, args, text) in [
            (
                "thread_read",
                json!({"thread":"t00000001","limit":50}),
                &log,
            ),
            ("plane_read", json!({"idle":true}), &plane),
        ] {
            t.rpc(
                true,
                "mcp.call",
                json!({"tool":tool,"from":"t00000002","args":args}),
                json!({"ok":true,"body":{"text":text}}),
            );
        }
        let post = format!("Verified connector J{i}. Waiting for the layout update.");
        t.rpc(true,"bots.room_post",json!({"room":"r012345","msg":format!("m{i}"),"from":"tester","text":post,"hop":0,"at":START+i}),json!({"ok":true}));
        log.push_str(&format!("tester: {post}\n"));
    }
}
fn transfer(t: &mut Trace) {
    let board = include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
    let image = include_bytes!("../../../../assets/icon/backplane-512.png");
    let mut uploads = peerpack::Uploads::default();
    let mut cache = vec![];
    for (kind, bytes) in [("board", board.as_slice()), ("PNG", image.as_slice())] {
        let start = t.meter.bytes();
        let entry = std::sync::Arc::new(bytes.to_vec());
        let sha: [u8; 32] = Sha256::digest(bytes).into();
        if bytes.len() > 32 << 10 {
            t.rpc(
                true,
                "stage.has",
                json!({"sha256":hex::encode(sha)}),
                json!({"ok":true,"result":{"have":false}}),
            );
        }
        t.id += 1;
        t.send(true, encode_blob(t.id, sha, 0, bytes.len() as u64, bytes));
        t.send(false,encode_json(&json!({"k":"rep","id":t.id,"code":200,"body":json!({"ok":true,"result":{"at":bytes.len(),"done":true}}).to_string()})));
        if t.optimized {
            uploads.completed(super::farblob::sha256_hex(bytes), &entry)
        }
        cache.push(entry);
        println!(
            "stage {kind} including RPCs {} bytes",
            t.meter.bytes() - start
        );
    }
    let start = t.meter.bytes();
    t.id += 1;
    let mut req = json!({"m":"files.get","p":{"thread":"t00000001","path":"board.kicad_pcb","at":0,"len":4<<20}});
    let held = uploads.offer(&mut req);
    t.send(true, encode_blob_rpc(BLOB_RPC_REQ, t.id, &req, &[]));
    let mut meta = json!({"ok":true,"size":board.len(),"etag":format!("\"{:x}-{:x}\"",board.len(),START*1_000_000_000),"at":0});
    let original = meta.clone();
    let data = peerpack::file_reply(&req, &mut meta, board);
    t.send(false, encode_blob_rpc(BLOB_RPC_REP, t.id, &meta, data));
    assert_eq!(
        peerpack::restore_file(&held, &mut meta, data.to_vec()).unwrap(),
        board
    );
    assert_eq!(meta, original);
    println!("board readback {} bytes", t.meter.bytes() - start);
    let start = t.meter.bytes();
    t.connect();
    t.send(true, encode_delta_req(1824, &epoch()));
    t.page(false,&epoch(),1824,(0..12).map(|i|json!({"$":"ThreadRenamed","id":format!("t{i:08x}"),"title":format!("Review J{i}"),"at":START+i})).collect());
    t.send(false, encode_delta_req(0, ""));
    t.page(true, "", 0, vec![]);
    println!("reconnect and catch-up {} bytes", t.meter.bytes() - start);
}
fn clients(t: &mut Trace) {
    // Established view=1 GPUI frames and data=1 JSON mobile/web. Feed both real deflaters in order.
    fn connection() -> impl FnMut(&[u8]) -> Vec<u8> {
        let mut tx = wire::z::Deflater::new();
        let mut rx = flate2::Decompress::new(false);
        move |raw| {
            let bytes = tx.frame(raw);
            let mut restored = vec![0; raw.len() + 1];
            let (n, m) = (rx.total_in(), rx.total_out());
            rx.decompress(&bytes, &mut restored, flate2::FlushDecompress::Sync)
                .unwrap();
            assert_eq!(rx.total_in() - n, bytes.len() as u64);
            assert_eq!(rx.total_out() - m, raw.len() as u64);
            assert_eq!(&restored[..raw.len()], raw);
            bytes
        }
    }
    let mut view = connection();
    let mut phone = connection();
    let fixture: Value =
        serde_json::from_str(include_str!("../../../../test/fixtures/delta_frames.json")).unwrap();
    for (i, f) in fixture["frames"].as_array().unwrap().iter().enumerate() {
        let reply = json!({"t":"reply","id":i,"ok":true,"result":f["delta"]});
        t.meter.binary(false, view(&cbor::encode(&reply)));
    }
    let view_bytes = t.meter.bytes();
    let mut uplink = 0;
    for i in 0..32 {
        let start = t.meter.bytes();
        let req = json!({"id":i,"m":"thread.open","p":{"thread":format!("t{i:08x}")}});
        t.meter.frame(
            true,
            WsFrame::message(req.to_string().into_bytes(), OpCode::Data(Data::Text), true),
        );
        uplink += t.meter.bytes() - start;
        let entries=(0..10).map(|j|json!({"id":format!("m{i}-{j}"),"role":"assistant","text":format!("J{j}. {WORDS}"),"at":START+i*10+j})).collect::<Vec<_>>();
        let reply =
            json!({"t":"reply","id":i,"ok":true,"result":{"sub":i,"entries":entries,"h":i*10}});
        t.meter.binary(false, phone(reply.to_string().as_bytes()));
    }
    let downlink = t.meter.bytes() - view_bytes - uplink;
    println!("view replies {view_bytes} bytes, JSON requests {uplink} bytes, JSON replies {downlink} bytes");
}
fn fallback(t: &mut Trace) {
    // A signed /far/log request from curl 8.18.0, on an HTTP-only link.
    let body = json!({"since":0,"epoch":""}).to_string();
    let headers = super::botnet::headers(
        "p1234567890abcdef",
        START,
        &sign::header(&"00".repeat(32), START, &body),
    )
    .replace('\n', "\r\n");
    let headers = if t.optimized {
        headers + &botnet::encoding_offer().replace('\n', "\r\n")
    } else {
        headers
    };
    let request=format!("POST /far/log HTTP/1.1\r\nHost: {HOST}\r\nUser-Agent: curl/8.18.0\r\nAccept: */*\r\n{headers}Content-Length: {}\r\n\r\n{body}",body.len());
    let items=(1..=96).map(|i|json!({"n":i,"c":{"$":"ProjectCreated","id":format!("p{i:04}"),"title":format!("Controller {i}"),"root":format!("/work/p{i:04}"),"at":START+i}})).collect::<Vec<_>>();
    let answer =
        json!({"since":0,"catalog":[],"epoch":epoch(),"head":96,"items":items,"more":false})
            .to_string();
    let mut reply = crate::api::HttpReply::ok("application/json", answer.as_bytes().to_vec());
    if t.optimized {
        botnet::compress_reply(&mut reply, botnet::ENCODINGS);
        assert!(reply.extra.contains("Content-Encoding: bp-rows1"));
    }
    let response = wire::response_for(reply.status, &reply.ctype, &reply.extra, &reply.body);
    reply.body.extend_from_slice(b"\n200");
    let decoded = botnet::peer_response(&reply.body);
    assert_eq!(decoded.code, 200);
    assert_eq!(decoded.body, answer);
    t.meter.http += request.len() + response.len();
}
#[test]
fn replay_wire_bytes() {
    let cases: [(&str, fn(&mut Trace)); 7] = [
        ("cold", cold),
        ("idle", idle),
        ("active", active),
        ("reads", reads),
        ("transfer", transfer),
        ("clients", clients),
        ("http", fallback),
    ];
    // Preserve the original totals as independent regression oracles. Print
    // the stricter 10x verdict even when a regression budget passes.
    let baseline = [30143, 166718, 189195, 43924, 217143, 10028, 11128];
    let ceilings = [2981, 16431, 13056, 3605, 49940, 10028, 958];
    for optimized in [false, true] {
        println!("optimized={optimized}");
        let mut total = 0;
        for (i, (name, workload)) in cases.into_iter().enumerate() {
            let mut t = Trace {
                optimized,
                ..Default::default()
            };
            workload(&mut t);
            assert!(t.burst.is_empty());
            let m = t.meter;
            total += m.bytes();
            println!(
                "{name}: {} frames {} http {} headers {} payload {} total",
                m.count,
                m.http,
                m.headers,
                m.payload,
                m.bytes()
            );
            if optimized {
                println!("{name} meets 10x: {}", 10 * m.bytes() <= baseline[i]);
                assert!(m.bytes() <= ceilings[i], "{name} wire regression");
            } else {
                assert_eq!(m.bytes(), baseline[i], "{name} baseline drift")
            }
        }
        println!("total {total}");
    }
}

#[test]
fn http_encoding_is_opt_in_and_bounded() {
    let clear = json!({"entries":"q".repeat(2048)}).to_string();
    let mut reply = crate::api::HttpReply::ok("application/json", clear.clone().into_bytes());
    for offer in ["", "br", "gzip;q=0"] {
        botnet::compress_reply(&mut reply, offer);
        assert!(reply.extra.is_empty());
        assert_eq!(reply.body, clear.as_bytes());
    }
    botnet::compress_reply(&mut reply, "gzip");
    assert!(reply.extra.contains("Content-Encoding: gzip"));
    reply.body.pop();
    reply.body.extend_from_slice(b"\n200");
    assert_eq!(botnet::peer_response(&reply.body).code, 0);
    assert_eq!(botnet::peer_response(b"{}\n200").body, "{}");
    let mut rows = peerpack::http_rows(br#"[{"k":1},{"k":2}]"#).unwrap();
    rows.pop();
    rows.extend_from_slice(b"\n200");
    assert_eq!(botnet::peer_response(&rows).code, 0);
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    z.write_all(&vec![0; (1 << 20) + 1]).unwrap();
    let mut bad = z.finish().unwrap();
    bad.extend_from_slice(b"\n200");
    assert_eq!(botnet::peer_response(&bad).code, 0);
}
