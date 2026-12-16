//! The HTTP face of the peer handshake (`/bots/pair/*`, `/bots/link`) and the machine finder (every two minutes), which only
//! suggests machines. Each route decides its own admission (`own_auth`): a machine code, a signature, or the hub's credential;
//! the body is capped at 256 KB while it is read.
use super::{peering::{PReq, Peering}, peers::PeerTable, tailnet};
use crate::{api::{Fut, HttpHandler, HttpReply}, auth::Req, hub::Hub};
use std::{sync::Arc, time::Duration};

pub struct PeerRoutes(pub Arc<Peering>);
impl PeerRoutes {
    /// Req → PReq (the socket's `trusted` comes from the acceptor; never a credential by itself).
    pub fn preq(r: &Req) -> PReq { PReq { method: r.method.clone(), target: r.target.clone(), headers: r.headers.clone(), body: r.body.clone(), trusted: r.trusted, own_device: super::listener::is_owner_conn(r.peer), peer: super::routes::peer_key(r.peer) } }
}
impl HttpHandler for PeerRoutes {
    fn routes(&self) -> &'static [&'static str] { &["/bots/pair", "/bots/link"] }
    fn own_auth(&self) -> bool { true }
    fn body_max(&self) -> usize { 256 << 10 }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move { self.0.handle(hub, &Self::preq(req)).await.unwrap_or_else(|| HttpReply::text("404 Not Found", "not found")) })
    }
}

/// The machines list, kept fresh: tailscale's view of the owner's machines (when tailnet is on) plus BACKPLANE_PEERS, each asked /hello.
async fn find_once(hub: &Arc<Hub>, peering: &Peering, table: &PeerTable) {
    find_once_with(hub, peering, table, tailnet::status_json, std::env::var("BACKPLANE_PEERS").unwrap_or_default()).await
}
async fn find_once_with<F, Fut>(hub: &Arc<Hub>, peering: &Peering, table: &PeerTable, fetch_status: F, extra: String)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = String>,
{
    let status = if peering.tailnet { fetch_status().await } else { String::new() };
    find_with(hub, peering, table, status, extra).await
}
/// (`status`: `tailscale status --json`, "" when there is none; a test passes its own so it never depends on the host)
async fn find_with(hub: &Arc<Hub>, peering: &Peering, table: &PeerTable, status: String, extra: String) {
    // (this machine first, at once, but only while nothing has been published: a later pass would take every peer off the list for the
    // seconds the probes take and bring them back, a flicker in the switcher; publishes only after a probe)
    if peering.routes.machines_value().get("self").is_none() { hub.set_info("machines", &tailnet::machines_json(&status, peering.port, &[]).to_string()).await; }
    let links: Vec<(String, String, String)> = table.with(|p| p.live().into_iter().filter(|x| p.verified(&x.id)).map(|x| (x.id, x.name, x.url)).collect());
    let cached=links.iter().filter_map(|(id,_,url)| {
        let m=super::peerws::memo(&hub.cfg.home,id)?;
        Some((url.trim_end_matches('/').to_string(),m.version.get()?.clone()))
    }).collect();
    let mut j=tailnet::find_cached(&status,peering.port,&extra,&cached).await;
    // an approved link is looked for at its own address too: a hub that listens on loopback behind `tailscale serve` (https, another port) is never at
    // `http://<tailnet ip>:<this hub's port>`, and without this the finder never lists it and its requests are refused as not the owner's
    for (id, name, url) in links {
        let have = j["peers"].as_array().map_or(false, |a| a.iter().any(|m| super::machines::hostport(m["url"].as_str().unwrap_or("")) == super::machines::hostport(&url)));
        if have || (!super::peerws::connected(&hub.cfg.home, &id) && !link_up(&url).await) { continue }
        if let Some(a) = j["peers"].as_array_mut() { a.push(serde_json::json!({"name": name, "url": url, "version": "linked", "named": true, "same_user": true})) }
    }
    let verified: Vec<String> = table.with(|p| p.live().into_iter().filter(|x| p.verified(&x.id)).map(|x| x.url).collect());
    // the machines list clients switch between (info "machines": {"self":{name,url,domain},"peers":[...]}; self.name is "" with no tailnet)
    hub.set_info("machines", &j.to_string()).await;
    peering.routes.machines(j, verified);
    // a machine paired since the last pass is asked what agents it has, for its set-up list (Settings, Machines)
    crate::settings::accounts_there::summarize_new(hub);
}
/// Whether a hub answers GET /hello at `url` (http or https; the link's own address, not a guess)
pub(super) async fn link_up(url: &str) -> bool {
    if !super::botnet::url_ok(url) { return false }
    let a = ["-sS", "--proto", "=http,https", "-m", "4", "-H", "@-", "-w", "\n%{http_code}", "--url"].map(String::from).into_iter().chain([format!("{}/hello", url.trim_end_matches('/'))]).collect();
    super::botnet::curl(a, String::new()).await.code == 200
}
/// Whether an approved link is not among the machines just found (both machines were restarting together, or it is away): the finder asks again sooner.
fn missing_own(peering: &Peering, table: &PeerTable) -> bool {
    let j = peering.routes.machines_value();
    table.with(|p| p.live().into_iter().any(|r| p.verified(&r.id) && !p.sync_off(&r.name) && !super::farsync::own_link(p, &j, &r.id)))
}
/// Whether an approved link that the last pass did not find answers /hello at its own address now.
async fn missing_answers(hub: &Hub, peering: &Peering, table: &PeerTable) -> bool {
    let j = peering.routes.machines_value();
    let urls: Vec<(String, String)> = table.with(|p| p.live().into_iter().filter(|r| p.verified(&r.id) && !p.sync_off(&r.name) && !super::farsync::own_link(p, &j, &r.id)).map(|r| (r.id, r.url)).collect());
    for (id, u) in urls {
        if super::peerws::connected(&hub.cfg.home, &id) || link_up(&u).await {
            return true;
        }
    }
    false
}
/// How long until the next pass of the finder: every two minutes, every 15 seconds while an approved link is not found.
fn next_find(missing: bool) -> Duration { Duration::from_secs(if missing { 15 } else { super::quiet::FIND }) }
pub fn spawn_loops(hub: Arc<Hub>, table: Arc<PeerTable>, peering: Arc<Peering>) {
    let (t2, p2) = (table.clone(), peering.clone());
    tokio::spawn(async move {
        table.start(&hub).await; // the peer table first: the rules read it
        // (only the finder: it suggests machines; nothing here links to one by itself)
        loop {
            find_once(&hub, &p2, &t2).await; super::mesh::announce(&hub, &p2).await;
            // (the next pass: on schedule, or at once when a link has just stopped being found, a pairing approved since this pass: it would otherwise
            // not be the owner's own for up to two minutes)
            let (mut waited, was_missing) = (Duration::ZERO, missing_own(&p2, &t2));
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await; waited += Duration::from_secs(2);
                let missing = missing_own(&p2, &t2);
                if (missing && !was_missing) || waited >= next_find(missing) { break }
                // an approved link that is not found answers again (it restarted): found at once, not at the next 15 s pass, so it is the owner's own
                // again within moments (until then every request to it is refused). Asked every 2 s for the first minute of a pass, then every 6 s.
                if missing && (waited <= Duration::from_secs(60) || waited.as_secs() % 6 == 0) && missing_answers(&hub, &p2, &t2).await { break }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_finder_asks_again_soon_while_an_approved_link_is_not_found() { assert_eq!(next_find(true), Duration::from_secs(15)); assert_eq!(next_find(false), Duration::from_secs(120)); }
    #[test] fn peer_routes_decide_for_themselves_and_cap_their_bodies() {
        let (p, _h) = unsafe_peering();
        let r = PeerRoutes(Arc::new(p));
        assert!(r.own_auth() && r.body_max() == 262144 && r.routes() == ["/bots/pair", "/bots/link"]);
    }
    fn unsafe_peering() -> (Peering, crate::plat::tmp::TempDir) {
        let h = crate::plat::tmp::dir("peerhttp"); std::fs::write(h.join("token"), "t").unwrap();
        let (reg, routes) = super::super::start::open(&h, "127.0.0.1", 1).unwrap();
        (Peering::new(h.to_path_buf(), reg, PeerTable::new(), routes, false, "127.0.0.1", 1), h)
    }
    /// info "machines" is the switcher's JSON, as hub publishes it: self.name "" with no tailnet, its own url, peers named in BACKPLANE_PEERS.
    #[tokio::test] async fn machines_info_is_published_in_the_switchers_shape() {
        let a = super::super::peering::tests::node("minfo", false).await;
        find_with(&a.hub, &a.p, &a.p.table, String::new(), String::new()).await;
        let info = a.hub.info_frame()["info"]["machines"].as_str().expect("info machines is a string").to_string();
        let j: serde_json::Value = serde_json::from_str(&info).unwrap();
        assert_eq!(j["self"], serde_json::json!({"name": "", "url": format!("http://127.0.0.1:{}", a.port), "domain": ""}), "{info}");
        assert_eq!(j["peers"], serde_json::json!([]));
        assert!(info.starts_with(r#"{"self":{"name":"","url":"http://127.0.0.1:"#), "key order as : {info}");
    }
    /// A later pass never shows a list without the peers the first found.
    #[tokio::test] async fn machines_info_never_drops_the_peers_between_passes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let a = super::super::peering::tests::node("minfo2", false).await;
        // a stand-in hub that answers /hello
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let other = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { loop { let Ok((mut c, _)) = l.accept().await else { return }; tokio::spawn(async move { let mut b = [0u8; 512]; let _ = c.read(&mut b).await; let body = crate::cbor::encode(&serde_json::json!({"backplane":"0.14.0"}));
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await; let _ = c.write_all(&body).await; }); } });
        let (conn, _) = a.hub.connect(true); let mut ob = a.hub.attach(conn.client);
        find_with(&a.hub, &a.p, &a.p.table, String::new(), other.clone()).await;       // pass 1: self, then self + the peer
        find_with(&a.hub, &a.p, &a.p.table, String::new(), other.clone()).await;       // pass 2
        let mut seen = vec![];
        while let Ok(f) = ob.try_recv() { if let crate::hub::Out::Value(v) = f { if let Some(m) = v["info"]["machines"].as_str() { seen.push(serde_json::from_str::<serde_json::Value>(m).unwrap()) } } }
        assert_eq!(seen.len(), 2, "self once, then the probed list; pass 2 found the same list (no change, no frame) and published no self-only one in between: {seen:?}");
        assert_eq!(seen[0]["peers"].as_array().unwrap().len(), 0);
        assert!(seen[1..].iter().all(|j| j["peers"].as_array().unwrap().len() == 1), "after the first pass no list is without the peer: {seen:?}");
    }
    #[test] fn peer_preq_carries_the_sockets_trust_and_body() {
        let mut r = Req::new("POST", "/bots/link", vec![("Host".into(), "h".into())]); r.body = b"{}".to_vec(); r.trusted = true; // (loopback-style trust)
        let p = PeerRoutes::preq(&r);
        assert_eq!((p.method.as_str(), p.route(), p.body.as_slice(), p.trusted, p.own_device), ("POST", "/bots/link", &b"{}"[..], true, false), "trusted is not owner trust");
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;
    /// An approved link whose hub is not where the tailnet probe looks (another port, as behind `tailscale serve`) is found at its own address.
    #[tokio::test] async fn an_approved_link_is_found_at_its_own_address() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let a = super::super::peering::tests::node("linkfind", false).await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let other = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { loop { let Ok((mut c, _)) = l.accept().await else { return }; tokio::spawn(async move { let mut b = [0u8; 512]; let _ = c.read(&mut b).await;
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").await; }); } });
        a.hub.commit_many(&[serde_json::json!({"$":"PeerSet","id":"pfar","name":"far","url":other,"revoked":false,"at":1}), serde_json::json!({"$":"SettingSet","key":"peer.own.pfar","value":"approved","at":1})]).await.unwrap();
        super::super::peering::tests::settle().await;
        find_with(&a.hub, &a.p, &a.p.table, String::new(), String::new()).await;
        let own = a.p.table.with(|p| super::super::farsync::own_link(p, &a.p.routes.machines_value(), "pfar"));
        assert!(own, "{}", a.p.routes.machines_value());
        assert!(!link_up("http://127.0.0.1:1").await);
    }

    /// `--no-tailscale` (`peering.tailnet == false`) never invokes Tailscale status discovery while still discovering explicit `BACKPLANE_PEERS` and approved links (#1921).
    #[tokio::test] async fn no_tailscale_skips_status_probe_and_still_discovers_explicit_peers_and_approved_links() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let a = super::super::peering::tests::node("nots", false).await;
        assert!(!a.p.tailnet, "test node has tailnet disabled");
        // explicit BACKPLANE_PEERS hub answering CBOR /hello
        let l_extra = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let extra_url = format!("http://{}", l_extra.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l_extra.accept().await else { return };
                tokio::spawn(async move {
                    let mut b = [0u8; 512]; let _ = c.read(&mut b).await;
                    let body = crate::cbor::encode(&serde_json::json!({"backplane":"0.16.5"}));
                    let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await;
                    let _ = c.write_all(&body).await;
                });
            }
        });
        // approved link hub answering /hello
        let l_link = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let link_url = format!("http://{}", l_link.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l_link.accept().await else { return };
                tokio::spawn(async move {
                    let mut b = [0u8; 512]; let _ = c.read(&mut b).await;
                    let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").await;
                });
            }
        });
        a.hub.commit_many(&[
            serde_json::json!({"$":"PeerSet","id":"pfar","name":"far","url":link_url,"revoked":false,"at":1}),
            serde_json::json!({"$":"SettingSet","key":"peer.own.pfar","value":"approved","at":1}),
        ]).await.unwrap();
        super::super::peering::tests::settle().await;

        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        find_once_with(&a.hub, &a.p, &a.p.table, move || async move {
            c2.fetch_add(1, Ordering::SeqCst);
            r#"{"Self":{"HostName":"should-not-run","DNSName":"bad.ts.net.","UserID":1,"TailscaleIPs":["100.64.0.1"]},"Peer":{}}"#.to_string()
        }, extra_url.clone()).await;

        assert_eq!(calls.load(Ordering::SeqCst), 0, "tailscale status probe must never run when peering.tailnet is false");
        let j = a.p.routes.machines_value();
        assert_eq!(j["self"]["name"], "", "no tailnet self name when --no-tailscale: {j}");
        let peers = j["peers"].as_array().unwrap();
        assert!(peers.iter().any(|m| m["url"] == extra_url && m["named"] == true), "explicit BACKPLANE_PEERS peer discovered: {j}");
        assert!(peers.iter().any(|m| m["url"] == link_url && m["name"] == "far"), "approved link discovered: {j}");
        let own = a.p.table.with(|p| super::super::farsync::own_link(p, &j, "pfar"));
        assert!(own, "approved link recognized as own: {j}");
    }

    #[tokio::test] async fn tailnet_enabled_invokes_status_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let a = super::super::peering::tests::node("yests", false).await;
        let p_on = Peering::new(a.p.home.clone(), a.p.reg.clone(), a.p.table.clone(), a.p.routes.clone(), true, &a.p.host, a.p.port);
        assert!(p_on.tailnet);
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        find_once_with(&a.hub, &p_on, &p_on.table, move || async move {
            c2.fetch_add(1, Ordering::SeqCst);
            r#"{"Self":{"HostName":"mac","DNSName":"mac.tail1.ts.net.","UserID":1,"TailscaleIPs":["100.64.0.1"]},"Peer":{}}"#.to_string()
        }, String::new()).await;

        assert_eq!(calls.load(Ordering::SeqCst), 1, "tailscale status probe runs when peering.tailnet is true");
        let j = p_on.routes.machines_value();
        assert_eq!(j["self"]["name"], "mac", "{j}");
        assert_eq!(j["self"]["domain"], "tail1.ts.net", "{j}");
    }
}
