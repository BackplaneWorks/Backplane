use crate::{delta,presses,wire};
use anyhow::{ensure, Context, Result};
#[cfg(test)] use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{collections::{BTreeMap, BTreeSet, HashMap, VecDeque}, path::PathBuf, time::{Duration, SystemTime, UNIX_EPOCH}};
use tokio::sync::mpsc::{self, Sender};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

#[derive(Debug)] pub enum Command {
    Fold { value: String, blocks: Vec<String>, pages: Vec<String> },
    PdfPage { id: u64, generation: u64, hub: String, params: crate::screens::settings::Secret },
    DockProbe { method: &'static str, params: Value, target: Value }, Rpc(String,crate::screens::settings::Secret,&'static str), Sleep(f64), Select(String), Send(String), Draft(String), DraftAt(String,usize), Action(String,String), /** a press for the thread it was drawn for (whose.rs): thread, action, value */ For(String,String,String), /** these files went with a message on the window's own list */ Went(Vec<String>), Page(String), Ask(String,Value,u64), /** read this history page of the thread, then stand on the newest again */ History(String), /** open this subagent's own view over the thread (its call's id; "" goes back to the thread) */ Sub(String), /** switch to another hub in-process without relaunching the app: (ws_url, token_file, paired) */ SwitchHub(String,PathBuf,bool), /** the window uses the files and addresses of the hub `Event::Moved` named: whatever it sent before this was meant for the other hub */ Moved, /** everything before this is written to the hub (or was refused): the window may go */ Bye(std::sync::mpsc::Sender<()>) }
/// A schematic's sheet hierarchy pushed by the hub (`{"t":"sheets", root, slot, gen, rows, boxes, refs}`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetsFrame {
    pub root: String,
    pub slot: String,
    pub seq: u64,
    pub rows: String,
    pub boxes: String,
    pub refs: String,
}
/// A `kicad.info` pick reply correlated to its originating canvas slot, frame key, chunk, and info index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickReply {
    pub slot: usize,
    pub key: String,
    pub chunk: usize,
    pub info: u32,
    pub text: String,
}
#[derive(Debug)] pub enum Event { /** the hub said it is restarting: its words (`hub.restarting`) */ Restarting(String), /** the hub's system tray asked this window to raise and optionally open a thread or Settings */ TrayAction(String,String), /** the hub's system tray is quitting Backplane cleanly */ TrayQuit, /** the hub put this text in a thread's composer */ Compose(String,String), /** a line that is no error (Intent saved) */ Note(String), /** the hub refused this device's credential: it was revoked */ Unpaired, /** a terminal's output: key, pid (None in a snapshot), bytes, and a snapshot's cols x rows */ Term(String,Option<i32>,Vec<u8>,Option<(usize,usize)>,Option<String>), /** a new connection's greeting: what a terminal printed meanwhile is lost */ Hello, /** the browser helper's tabs of an owner's page (info `browser.tabs.<owner>`, JSON text) */ BrowserTabs(String,String), /** the hub's `hub.offer` (info, a JSON string; "" for none) */ HubOffer(String), /** an embedded KiCad's state (info `editor.kicad.<digest>`, JSON text; "" when gone) */ KicadEditor(String,String), /** an embedded SolidCraft's state (info `editor.solidcraft.<digest>`, JSON text; "" when gone) */ SolidCraftEditor(String,String), /** files KiCad holds back over the person's unsaved edits (info `kicad.reload.<digest>`, JSON text) */ KicadReload(String), /** live KiCad co-editing state and notices (info `kicad.coedit.<digest>`, JSON text) */ KicadCoedit(String), /** a comment sent from KiCad to Backplane (info `kicad.comment.<digest>`, JSON text) */ KicadComment(String), /** KiCad's long jobs (info `kicad.progress.<digest>`, JSON text) */ KicadProgress(String), /** the embedded KiCad's state for the editor interface: info `kicad.shell.<digest>`, JSON text */ KicadShell(String,String), /** the Backplane KiCad update: info `kicad.update` or `kicad.install` (key, JSON text) */ KicadUpdate(String,String), /** a management panel's info (`mgmt.*`): key, JSON text ("" when gone) */ Mgmt(String,String), /** an `editor.kicad.*` RPC's answer: method and full reply */ KicadReply(String,Value), /** an `editor.solidcraft.*` RPC's answer: method and full reply */ SolidCraftReply(String,Value), /** the connection failed over to the home hub (its key), or came back (None) */ Using(Option<String>), /** the same, before anything goes to that hub: its key while it is the home hub, and its (ws_url, token_file, paired). The worker waits for `Command::Moved` */ Moved(Option<String>,String,PathBuf,bool), /** a person's download in the Browser tab: owner, id, name, error */ BrowserDownload(Value),BrowserTeach(String,bool,String), /** a new browser frame is ready for this owner (`{"t":"shot","bot":...,"n":N}`) */ BrowserShot(String,u64), /** who drives an owner's browser (`info` `drive.<owner>`: "" agent, "takeover", "teach") */ BrowserDrive(String,String), PlotTooBig(usize), /** a direct request's result (the accounts snapshot) */ Data(&'static str,Value), /** a `{"t":"voice"}` frame (screens/voice.rs) */ Voice(Value), /** history.steps' answer, after what was asked */ Steps(Value,Value), /** history.refs' answer, after what was asked: git dir, top, refs lines, board, schematic */ Refs(Value,Value), /** a cross-probe's pieces on canvas slot: (chunk, piece) */ Probe(usize,Vec<(usize,usize)>), /** a schematic's sheets hierarchy, boxes, and refs */ Sheets(SheetsFrame), /** an agent's viewer_show: thread, kind, path, and the KiCad frame its embedded pane is to show ("" none) */ ViewShow(String,String,String,String,String,bool), /** what a tapped piece is (kicad.info's answer), correlated to its request */ Pick(PickReply), Rpc(&'static str,bool,String), Answer(u64,Value), Plot(Vec<u8>), NetWake, Picture(Value,Timing), /** a typed letter reached the hub and changed nothing that is drawn: the draft it holds now */ DraftSeen(crate::delta::DraftSeen,Timing), Status(String), Accepted, /** a history page read for this cursor (None: its answer went stale) */ Older(String,Option<Value>), /** the star suggestion the hub shows now (null: none) */ Star(Value), /** the one-time telemetry notice the hub offers now (null: none) */ TmNotice(Value), /** the one-time notice that the hub no longer pushes on its own (#1171; null: none) */ GpNotice(Value), /** the connection is open and nothing has come for so many seconds after something was sent; None: heard again */ Silent(Option<u64>), Error(String), /** the hub answered, and said no: shown, but the connection is fine */ Refused(String) }
impl Event {
    /// What the performance overlay calls it.
    /* i18n-ok: event names for the perf overlay */ pub fn name(&self)->&'static str {match self {Event::Restarting(_)=>"restarting",Event::TrayAction(..)=>"tray action",Event::TrayQuit=>"tray quit",Event::Term(..)=>"term",Event::Hello=>"hello",Event::Star(_)=>"star",Event::TmNotice(_)=>"telemetry notice",Event::GpNotice(_)=>"git push notice",Event::Silent(_)=>"silent",Event::BrowserTabs(..)=>"browser tabs",Event::HubOffer(_)=>"hub offer",Event::KicadEditor(..)=>"kicad editor",Event::SolidCraftEditor(..)=>"solidcraft editor",Event::KicadReload(_)=>"kicad reload",Event::KicadCoedit(_)=>"kicad coedit",Event::KicadComment(_)=>"kicad comment",Event::KicadProgress(_)=>"kicad progress",Event::KicadShell(..)=>"kicad shell",Event::KicadUpdate(..)=>"kicad update",Event::Mgmt(..)=>"mgmt",Event::KicadReply(..)=>"kicad reply",Event::SolidCraftReply(..)=>"solidcraft reply",Event::Using(_)=>"using",Event::Moved(..)=>"moved",Event::BrowserTeach(..)=>"browser teach",Event::BrowserDownload(..)=>"browser download",Event::BrowserShot(..)=>"browser shot",Event::BrowserDrive(..)=>"browser drive",Event::PlotTooBig(_)=>"plot too big",Event::Data(..)=>"data",Event::Voice(_)=>"voice",Event::Steps(..)=>"steps",Event::Refs(..)=>"refs",Event::Probe(..)=>"probe",Event::Sheets(..)=>"sheets",Event::ViewShow(..)=>"view show",Event::Pick(_)=>"pick",Event::Rpc(..)=>"rpc",Event::Answer(..)=>"answer",Event::Plot(_)=>"plot",Event::NetWake=>"net wake",Event::Picture(..)=>"picture",Event::DraftSeen(..)=>"draft seen",Event::Status(_)=>"status",Event::Accepted=>"accepted",Event::Older(..)=>"older",Event::Error(_)=>"error",Event::Refused(_)=>"refused",Event::Unpaired=>"unpaired",Event::Compose(..)=>"compose",Event::Note(_)=>"note"}}
}
/// The connection label an event sets (None: it leaves the label alone). A refusal is a live connection, so it is not "Disconnected".
/// The disconnect banner (the reconnect loop's Event::Error), as the person reads it.
pub fn disconnected_text()->String{crate::i18n::trs("Hub disconnected. Draft kept; reconnecting. If it stays like this, restart Backplane.")}
/// Whether the footer's error goes once the hub says Connected: always the disconnect banner itself (every reconnect path ends in Connected);
/// another error (a refusal setup shows) stays while setup is up, until the person presses something there.
/// `back`: the status was something else before (the connection came back). A view that merely says Connected again leaves a refusal alone: every reply says it,
/// including the one that carries a composer command's refusal (/project, /btw), which was wiped as it arrived; the next Send clears it.
pub fn clears_on_connect(error:&str,setup_up:bool,back:bool)->bool{error==disconnected_text()||(back&&!setup_up)}
/// A request whose refusal the hub draws on the form that sent it (a routine's `routine.error` under its When): the window does not raise it again
/// above the message box, where it stayed after the form was fixed and saved.
pub fn form_shows_refusal(method:&str)->bool{method=="bots.routine"}
pub fn status_for(ev:&Event)->Option<&'static str>{match ev{Event::Error(_)=>Some("Disconnected"),_=>None}}
/// Whether a hub info key changes what the right rail draws (present/rail.rs: the Diff count, the Terminal dot, Review's findings, the Browser's
/// loaded page): the picture is asked for again on it, so a badge shows when its signal changes and not at the next press.
pub(crate) fn rail_info(key: &str) -> bool { key.starts_with("rail.") || key.starts_with("kicad.checks.") || key.starts_with("browser.tabs.") }
/// Whether a hub info key changes Settings rows (Web UI status or Tailscale 401 remediation): refresh the view even against an older hub that does not bump views on `set_info`.
pub(crate) fn settings_info(key: &str) -> bool { matches!(key, "web.status" | "tailscale.serve401") }

#[cfg(test)] mod status_tests{use super::*;use core::prelude::v1::test;
    #[test] fn ws_request_sends_bearer_header_not_query_token(){
        let req=ws_request("wss://remote.ts.net:8451/","0123456789abcdef0123456789abcdef\n",false).unwrap();
        assert!(!req.uri().to_string().contains("token="),"{}",req.uri());
        assert_eq!(req.headers().get("authorization").and_then(|v|v.to_str().ok()),Some("Bearer 0123456789abcdef0123456789abcdef"));
    }
}
/// Where a reply's time went before the UI saw it: send to frame received, decode, delta/merge, the body's size, and when its frame arrived.
#[derive(Debug,Clone,Default)] pub struct Timing { pub rtt_ms:f64, pub decode_ms:f64, pub process_ms:f64, pub bytes:usize, pub delta:bool, pub at:Option<std::time::Instant> }
#[derive(Clone)] pub struct Config { pub hub:String, pub token_file:PathBuf, pub exit_after:Option<f64>, pub script:Option<PathBuf>, pub swatches:bool, pub gallery:bool, pub fonts:bool, pub solid_demo:Option<String>, pub theme:Option<String>, /** a pairing credential is what connects: a 401 means this device was revoked */ pub paired:bool, /** no hub to connect to: the client starts at pairing */ pub unpaired:bool, /** a link from outside, to ask about */ pub pair_link:Option<String>, /** no --url, no pairing: the launcher (launch.rs) finds or starts this machine's hub, or the chooser asks */ pub pending:bool, /** this client started or found its own hub */ pub launched:bool }
impl Config {
    pub fn parse() -> Result<Self> {
        let home=crate::plat::user_home().context("no home folder ($HOME)")?;
        let mut config=Self{hub:"ws://100.64.84.41:3799".into(),token_file:PathBuf::from(&home).join(".backplane-gpui/token"),exit_after:None,swatches:false,gallery:false,fonts:false,solid_demo:None,theme:None,paired:false,unpaired:false,pair_link:None,pending:false,launched:false,script:std::env::var_os("BACKPLANE_GPUI_SCRIPT").map(PathBuf::from)};
        let (mut args,mut named,mut keyed)=(std::env::args().skip(1),false,false);
        while let Some(arg)=args.next() { match arg.as_str() {
            "--hub"|"--url"=>{config.hub=args.next().context("--url needs a URL")?;named=true;},
            "--pair"=>config.pair_link=Some(args.next().context("--pair needs a link")?),
            "--open-thread"=>{let tid=args.next().context("--open-thread needs a thread id")?;if !tid.is_empty(){config.pair_link=Some(format!("backplane://thread/{tid}"));}},
            "--open-settings"=>config.pair_link=Some("backplane://settings/appearance".into()),
            link if crate::pairing::is_link(link)=>config.pair_link=Some(link.to_string()),
            "--exit-after"=>config.exit_after=Some(args.next().context("--exit-after needs seconds")?.parse()?),
            "--swatches"=>config.swatches=true,
            "--gallery"=>config.gallery=true,
            "--fonts"=>config.fonts=true,
            "--solid-demo"=>config.solid_demo=Some(args.next().context("--solid-demo needs TRIS[,STEPS]")?),
            "--theme"=>config.theme=Some(args.next().context("--theme needs light|dark")?),
            "--script"=>config.script=Some(PathBuf::from(args.next().context("--script needs a file")?)),
            "--token-file"=>{config.token_file=PathBuf::from(args.next().context("--token-file needs a path")?);keyed=true;},
            /* i18n-ok: command line usage and start errors on stderr */ _=>anyhow::bail!("usage: backplane-gpui [LINK] [--pair LINK] [--open-thread ID] [--open-settings] [--url http://HOST:PORT] [--token-file FILE] [--exit-after SECONDS] [--script FILE] [--swatches] [--gallery] [--fonts] [--solid-demo TRIS[,STEPS]] [--theme light|dark]")
        }}
        // no hub named: the one this client paired with, or (no hub's token here either) pairing
        let (saved,saved_token)=match crate::hubs::target_saved() {crate::hubs::Target::Remote{key,ws}=>(Some(ws),crate::hubs::credential_saved(&key)),crate::hubs::Target::Local=>(None,None)};
        match unnamed(named,keyed,saved,config.token_file.exists()) {
            Start::Paired(hub)=>{config.hub=hub;config.token_file=saved_token.context("no config folder")?;config.paired=true;return Ok(config);}
            Start::Unpaired if config.pair_link.as_deref().map_or(true,crate::pairing::is_open_link)&&config.script.is_none()&&!(config.swatches||config.gallery||config.fonts||config.solid_demo.is_some())=>{config.pending=true;return Ok(config);} // a first launch or a tray/deep-link open: setup's chooser or local hub (screens/first.rs); a pairing link or a script goes to pairing, where the script runner is
            Start::Unpaired=>{config.hub.clear();config.token_file=crate::hubs::credential_saved("unpaired").context("no config folder")?;config.unpaired=true;return Ok(config);}
            Start::Named=>{ if named&&keyed {crate::hubs::remember_saved(&config.hub,&config.token_file.to_string_lossy());} }
        }
        config.hub=config.hub.trim_end_matches('/').to_string();
        config.hub=crate::pairing::ws_of(&config.hub);
        /* i18n-ok: command line usage and start errors on stderr */ ensure!((config.hub.starts_with("ws://")||config.hub.starts_with("wss://")) && !config.hub.contains(['?','#','@']),"the hub must be an explicit ws:// or wss:// address"); // 3787 is allowed: a 0.14 install updated to 0.15 keeps its port, so paired devices find it
        let token_path=std::fs::canonicalize(&config.token_file).context("experiment token file missing; start its hub first")?;
        /* i18n-ok: command line usage and start errors on stderr */ ensure!(!token_path.starts_with(PathBuf::from(home).join(".backplane-bend")),"live home refused");
        Ok(config)
    }
}
#[derive(Debug,PartialEq)] enum Start {Named,Paired(String),Unpaired}
/// Which hub a start with no --url means. A named hub or token file is that; then the saved pairing; then a hub's own token on this machine; else there is none.
fn unnamed(named:bool,keyed:bool,saved:Option<String>,token_here:bool)->Start {
    if named||keyed {return Start::Named;}
    match saved {Some(hub)=>Start::Paired(hub),None if token_here=>Start::Named,None=>Start::Unpaired}
}
#[cfg(test)] mod start_tests { use super::*;
    #[test] fn only_a_paired_clients_401_means_revoked(){
        let e=|c:u16|anyhow::Error::from(tokio_tungstenite::tungstenite::Error::Http(tokio_tungstenite::tungstenite::http::Response::builder().status(c).body(None).unwrap().into()));
        /* i18n-ok: test */ assert!(refused(true,&e(401)));assert!(!refused(false,&e(401)),"a hub token that fails is a wrong file, not a revoked device");
        /* i18n-ok: test */ assert!(!refused(true,&e(500)));assert!(!refused(true,&anyhow::anyhow!("connection refused")));
    }
    #[test] fn commands_sent_during_backoff_are_queued_and_switch_hub_interrupts_immediately() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (tx, mut rx) = mpsc::channel(512); let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            tx.send(Command::Send("hello".into())).await.unwrap();
            tx.send(Command::Select("t42".into())).await.unwrap();
            assert!(backoff_wait(Duration::from_millis(30), &mut rx, &mut queued, &VecDeque::new(), &ev_tx).await.is_none());
            /* i18n-ok: test */ assert_eq!(queued.len(), 2, "Send and Select queued during backoff are preserved");
            assert!(matches!(queued.pop_front(), Some(Command::Send(s)) if s == "hello"));
            assert!(matches!(queued.pop_front(), Some(Command::Select(s)) if s == "t42"));
            // 300 Drafts around a Send: consecutive Drafts coalesce and Send survives
            tx.send(Command::Send("must-survive".into())).await.unwrap();
            for i in 0..300 { /* i18n-ok: test */ tx.send(Command::Draft(format!("typing {i}"))).await.unwrap(); }
            assert!(backoff_wait(Duration::from_millis(40), &mut rx, &mut queued, &VecDeque::new(), &ev_tx).await.is_none());
            assert_eq!(queued.len(), 2);
            assert!(matches!(queued.pop_front(), Some(Command::Send(s)) if s == "must-survive"));
            /* i18n-ok: test */ assert!(matches!(queued.pop_front(), Some(Command::Draft(s)) if s == "typing 299"));
            // SwitchHub interrupts a long backoff immediately and clears queued old-hub commands
            queued.push_back(Command::Send("old-hub".into()));
            tx.send(Command::SwitchHub("ws://b:3799".into(), PathBuf::from("/tmp/b.token"), true)).await.unwrap();
            let t0 = std::time::Instant::now();
            let end = backoff_wait(Duration::from_secs(10), &mut rx, &mut queued, &VecDeque::new(), &ev_tx).await;
            /* i18n-ok: test */ assert!(t0.elapsed() < Duration::from_secs(1), "SwitchHub wakes backoff immediately");
            assert!(matches!(end, Some(SessionEnd::Switch(ws, _, true)) if ws == "ws://b:3799"));
            /* i18n-ok: test */ assert!(queued.is_empty(), "old-hub queued commands are cleared on SwitchHub");
            assert!(matches!(ev_rx.try_recv(), Ok(Event::Data("press-lost", t)) if t == crate::i18n::t("gpui.press.moved")) && ev_rx.is_empty());
        });
    }
}
/// The hub said no to this device's credential at the door, as it does once it is revoked (a restart or a lost route is only a reconnect).
fn refused(paired:bool,e:&anyhow::Error)->bool {
    paired&&matches!(e.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),Some(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status()==401)
}
fn unqualify(id:&str)->String {id.rsplit_once('|').map_or(id,|(_,id)|id).into()}
fn millis()->u64 {SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64}
fn parse_net_sleep_secs(err: &str) -> Option<f64> {
    err.strip_prefix("net_sleep:")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
}
fn insert_bounded<V>(map: &mut BTreeMap<u64, V>, cap: usize, key: u64, val: V) {
    while map.len() >= cap { map.pop_first(); }
    map.insert(key, val);
}
fn insert_bounded_set(set: &mut BTreeSet<u64>, cap: usize, key: u64) {
    while set.len() >= cap { set.pop_first(); }
    set.insert(key);
}
struct View {
    launcher:bool,
    rpcs:BTreeMap<u64,&'static str>, asks:BTreeMap<u64,u64>,
    hub:String, cid:String, greeting:Value, target:Value, session:Value,
    view_id:String, revision:u64, next:u64, pending:HashMap<u64,(u64,Value,String)>,
    /// The target of the last view this connection drew, and its `sel`: where the window goes back to when the hub refuses the next one (`refused_open`).
    at:Option<(Value,Value)>,
    /// The thread refused, while the way back from it is asked for and not drawn: the window still shows it, so what is typed or sent now is for that one.
    left:Option<String>,
    /// "Not now" for the view wanted: when it is asked for again, and how often it was.
    again:Option<tokio::time::Instant>, asked_again:usize,
    restored:Restore, saved:Option<Value>, drawn:bool, outgoing:HashMap<u64,bool>, rpc_names:BTreeMap<u64,String>, dirty:bool, controls:HashMap<u64,Control>, sent:BTreeMap<u64,std::time::Instant>, req_draft:BTreeMap<u64,String>, offered:BTreeMap<u64,String>, bases:delta::Bases, /** the connection tried beside one gone silent */ second:crate::second::Second,
    /// The history page on its way (request id, cursor), and one waiting for the view's requests to settle: its picture must carry their session.
    paging:Option<(u64,String)>, want_pages:VecDeque<String>,
    /// The hub holds an older page for this view (a view.page with a cursor went out, the one back to the newest not yet): every request sent
    /// meanwhile is answered with that older page (session/actor.rs `page_at`). Those replies are never drawn as the thread's picture: a key typed
    /// while history was read drew the older page as the newest, cut the rows read above it and started the list over (Nov 11).
    older_on:bool, older_reqs:BTreeSet<u64>,
    /// `view.action("send")` request ids in flight so a `STALE_VIEW` refusal never silently drops a send.
    send_reqs:BTreeSet<u64>,
    /// `view.action("draft")` request ids in flight, and the tokens of the bodies that differ from the last picture sent to the window by nothing but
    /// the draft: a draft's reply built on one of them, that itself changes only the draft, is no new picture (`Event::DraftSeen`).
    draft_reqs:BTreeSet<u64>, as_drawn:BTreeSet<u64>,
    /// When the hub greeted this connection; the reconnect loop takes it at the connection's end (reconnect.rs).
    greeted:Option<std::time::Instant>,
    follow:Follow,
    /// The files that wait above the box and the hub has not confirmed on this connection.
    ends:crate::screens::attach_ends::Ends,
    files:Option<Files>,
    /// What needs an open view (a press, a Send) waits here while `view.open` is on its way. A line that breaks meanwhile leaves in it what `presses::keeps`.
    waits:VecDeque<Command>,
}
/// A connection's watch (the board, schematic or 3D page the hub draws for it) ends with it. The hub sends the order to watch again with a
/// connection's first picture, unless the session's mark `@view.at` says that is done: kept over a reconnect it was, and no save showed until the
/// page was opened again. `asked`: when this connection last asked for a watch; `quick`: connections in a row lost within FOLLOW_PROVED of
/// that. From FOLLOW_TRIES on the watch may be what ends them (a hub that drops a client over a model it cannot send), so the first picture's
/// order is `held` until the connection has stood that long. `opened`: this connection had its first picture; what a person opens is not held.
#[derive(Default)] struct Follow { asked:Option<std::time::Instant>, quick:u32, opened:bool, held:Option<Held>, /// the thread on show
    shown:Value }
/// A watch that waits: its request, the thread it is of, the session's mark of it (`@view.at`), and of a layout's tiles what they are told when it goes out.
#[derive(Debug,PartialEq)] struct Held { request:Value, thread:Value, mark:Value, tiles:Option<Value> }
const FOLLOW_PROVED:Duration=Duration::from_secs(60);
const FOLLOW_TRIES:u32=3;
impl Follow {
    /// The connection ended.
    fn lost(&mut self,now:std::time::Instant) {
        if let Some(at)=self.asked.take() {self.quick=if now.saturating_duration_since(at)<FOLLOW_PROVED {self.quick+1} else {0};}
        self.opened=false;self.held=None;
    }
    /// A picture came with its orders: whether a watch among them waits.
    fn waits(&mut self,open:bool)->bool {open&&!std::mem::replace(&mut self.opened,true)&&self.quick>=FOLLOW_TRIES}
    /// The watch held back, once the connection has stood since `greeted` and its page is on show. Dropped when the session's mark is of another page or
    /// none. Over the list, or a thread without a page, the mark stays and the hub does not order the page again on the way back: it waits on.
    fn due(&mut self,greeted:Option<std::time::Instant>,now:std::time::Instant,session:&Value)->Option<Held> {
        let (d,shown)=(&session["drafts"],&self.shown);
        if self.held.as_ref().is_some_and(|h|h.mark!=d["@view.at"]) {self.held=None;}
        // (another thread may show the same drawing: one mark, one watch)
        let on_show=self.held.as_ref().is_some_and(|h|h.thread==*shown||shown.as_str().is_some_and(|t|!d[format!("@view:{t}")].as_str().unwrap_or("").is_empty()));
        if !on_show||!greeted.is_some_and(|at|now.saturating_duration_since(at)>=FOLLOW_PROVED) {return None}
        self.asked=Some(now);self.quick=FOLLOW_TRIES-1;self.held.take()
    }
}
fn forget_watch(session:&mut Value) {if let Some(d)=session["drafts"].as_object_mut(){d.remove("@view.on");d.remove("@view.at");}}
/// Whether a request asks the hub to follow a page (a `kicad.watch` of no kind ends one).
fn follows(m:&str,p:&Value)->bool {m=="kicad.watch.set"||(m=="kicad.watch"&&!p["kind"].as_str().unwrap_or("").is_empty())}
/// What this window still holds of the pictures goes with a watch, as it is when the watch is sent.
fn with_kept(m:&str,request:&mut Value) {
    if m!="kicad.watch"||request["p"]["force"]==true {return}
    if request["p"].get("keptChunks").is_none() {
        let hashes=crate::screens::plot::kept_chunk_hashes();
        if let Some(obj)=request["p"].as_object_mut() {obj.insert("keptChunks".into(),json!(hashes));}
    }
    if request["p"].get("keptModels").is_none() {
        let models=crate::screens::kept_models();
        if let Some(obj)=request["p"].as_object_mut() {obj.insert("keptModels".into(),json!(models));}
    }
}
/// This app's client id (`cid`, sent in every view request): one per process and hub, kept across reconnects. The hub maps it to the
/// connection that holds a KiCad pane (`viewer.runtime.holder` is that connection's id; the hub logs "kicad embed: connection N is client
/// <cid>"). For the e2e: the `hub_connected` log line at each (re)connect and the KiCad report's `cid`.
static CID:std::sync::Mutex<String>=std::sync::Mutex::new(String::new());
fn note_cid(c:String)->String{*CID.lock().unwrap_or_else(|e|e.into_inner())=c.clone();c}
pub fn cid()->String{CID.lock().unwrap_or_else(|e|e.into_inner()).clone()}
#[derive(Default)] struct Control { next:u64, bytes:usize, parts:Vec<String>, done:bool }
const MAX_CONTROLS:usize=4;const MAX_CONTROL_BYTES:usize=16*1024*1024;const MAX_CONTROL_PARTS:u64=4096;
impl View {
    fn new(config:&Config)->Self {let mut v=Self::fresh(config);let reopen=crate::local::Local::load().default_view!="list"; let saved_view=crate::screens::place::take_view(); if let (true,Some((target,session)))=(reopen,saved_view){v.target=target;v.session=crate::screens::place::opened_session(&session,millis());v.restored=Restore::First;}v}
    fn fresh(config:&Config)->Self {Self {launcher:config.launched,at:None,left:None,again:None,asked_again:0,restored:Restore::None,saved:None,drawn:false,rpcs:BTreeMap::new(),asks:BTreeMap::new(),hub:crate::pairing::http_of(&config.hub),cid:note_cid(format!("gpui-{}-{}",std::process::id(),millis())),
        greeting:Value::Null,target:json!({"kind":"recent","id":""}),session:json!({"sel":"","rid":millis(),"drafts":{},"open":{},"adding":false,"panel":false,"info":{}}),
        view_id:String::new(),revision:0,next:(1_u64<<47)+millis(),pending:HashMap::new(),outgoing:HashMap::new(),rpc_names:BTreeMap::new(),dirty:false,controls:HashMap::new(),sent:BTreeMap::new(),paging:None,want_pages:VecDeque::new(),older_on:false,older_reqs:Default::default(),send_reqs:Default::default(),draft_reqs:Default::default(),as_drawn:Default::default(),greeted:None,follow:Follow::default(),waits:VecDeque::new(),ends:Default::default(),files:None,req_draft:BTreeMap::new(),offered:BTreeMap::new(),bases:delta::Bases::default(),second:crate::second::Second::new()}}
    /// What the window sent and no hub gets any more, because the connection moves. Files that went with a message still did: they are not above that hub's boxes.
    fn dropped(&mut self,queued:&mut VecDeque<Command>) {for c in queued.drain(..) {if let Command::Went(paths)=c {self.ends.went(&paths);}}}
    /// `left`, kept for the hub at `hub` when this is its view: a third hub picked during a move finds the address of the second already, with the first one's view.
    fn leave(&self,hub:&str,saved:&mut HashMap<String,Value>) {if !hub.is_empty()&&self.hub==crate::pairing::http_of(hub) {saved.insert(hub.into(),self.left());}}
    /// Where this hub is left: what the view shows, and the files that wait above a box (they are on that hub; its texts are in the window's drafts).
    fn left(&self)->Value {
        let waits=|k:&str|k.starts_with("@att:")||k.starts_with("@reply");
        let files:serde_json::Map<String,Value>=self.session["drafts"].as_object().into_iter().flatten().filter(|(k,_)|waits(k))
            .map(|(k,v)|(k.clone(),if k.starts_with("@att:") {json!(self.ends.waiting(v.as_str().unwrap_or("")))} else {v.clone()})).collect();
        json!({"target":self.target,"drafts":files,"ends":self.ends.told()})
    }
    /// Open where this hub was left in this window.
    fn stand_on(&mut self,left:Option<&Value>) {
        let Some(left)=left else {return}; let t=&left["target"];
        self.target=t.clone();
        for (k,v) in left["drafts"].as_object().into_iter().flatten() {self.session["drafts"][k]=v.clone();}
        // the hub keeps the list of files per connection: this new one is told of them, as after a line that dropped
        for end in left["ends"].as_array().into_iter().flatten().filter_map(Value::as_str) {self.ends.waits(end,false);}
        self.ends.lost(&self.session);
        // (a bot's target names the bot; the saved session has the thread of its chat)
        if let Some(id)=t["id"].as_str().filter(|_|t["kind"]!="bot"||self.session["sel"]=="") {self.session["sel"]=json!(id);}
        self.restored=Restore::First;
    }
    /// `stand_on`, for the window's own view: the files above the boxes are kept in `files` from here on. A hub this window was not on yet: as the last
    /// window left them, and the hub, which knows nothing of them, is told.
    fn stand(&mut self,files:PathBuf,left:Option<&Value>) {
        use crate::screens::waiting_files::{above,take,Whose};
        let whose=take(&files);let mut rest=vec![];
        if left.is_some() {self.stand_on(left);if whose==Whose::Taken {rest=above(&files);}}
        // (another window's are above its boxes, and one of them sends each)
        else if whose!=Whose::Theirs {
            for (thread,paths) in above(&files) {self.session["drafts"][format!("@att:{thread}")]=json!(paths.join("\n"));}
            self.ends.lost(&self.session);
        }
        self.files=Some(Files{path:files,rest,told:Value::Null,kept:Value::Null});
    }
    /// What waits above the boxes, when that changed: it is kept, and the window is told.
    fn files_changed(&mut self)->Option<Value> {
        use crate::screens::waiting_files::{above,keep,ours,take,Whose};
        let files=self.files.as_mut()?;let now=self.ends.above(&self.session);
        if files.told==now&&files.kept==now {return None}
        // the window that had the list may have closed since; what it left waits for the next start, with its words. What this one wrote itself is not that.
        if files.told!=now&&!ours(&files.path)&&take(&files.path)==Whose::Taken {
            let had=|t:&str,p:&str|files.kept[t].as_array().is_some_and(|l|l.iter().any(|x|x==p));
            files.rest=above(&files.path).into_iter().map(|(t,mut l)|{l.retain(|p|!had(&t,p));(t,l)}).filter(|(_,l)|!l.is_empty()).collect();
        }
        if ours(&files.path) {keep(&files.path,&now,&files.rest);files.kept=now.clone();}
        if files.told==now {return None}
        files.told=now.clone();Some(now)
    }
    fn reset_connection(&mut self) {
        self.pending.clear();self.outgoing.clear();self.rpc_names.clear();self.rpcs.clear();self.asks.clear();self.controls.clear();self.offered.clear();self.sent.clear();self.req_draft.clear();self.bases.clear();self.view_id.clear();self.left=None;self.again=None;self.asked_again=0;self.greeting=Value::Null;self.paging=None;self.want_pages.clear();self.older_on=false;self.older_reqs.clear();self.send_reqs.clear();self.draft_reqs.clear();self.as_drawn.clear();
        self.follow.lost(std::time::Instant::now());forget_watch(&mut self.session);self.ends.lost(&self.session);
    }
    /// Whether something unanswered is lost with this connection: anything but a message of the unsent list (it goes again under its own id) and a request
    /// for the view or with a draft (made anew on the next one). And a press that waits for the view to open: `presses::broke` gives those up too.
    fn would_lose(&self)->bool {
        use crate::screens::unsent::{is_room_tag,TAG};
        !self.rpcs.is_empty()||!self.outgoing.is_empty()||self.waits.iter().any(|c|!presses::keeps(c))||self.asks.values().any(|t|*t!=TAG&&!is_room_tag(*t))
            ||self.pending.iter().any(|(id,(_,_,m))|m=="view.action"&&!self.draft_reqs.contains(id))
    }
    /// The hub said "not now" (PRESENTER_UNAVAILABLE) for the view wanted: true when it will be asked for again (`again`), with nothing said to the person. The
    /// waits grow, and end; not for the view on show when the hub is one that says "gone" by another word (`kind`), and not for the list, the last thing left.
    fn later(&mut self,error:&Value)->bool {
        const WAITS:[u64;4]=[500,1000,2000,4000];
        if error["code"]!="PRESENTER_UNAVAILABLE" {return false;}
        if self.again.is_some() {return true;}
        let stays=self.target["kind"]=="recent"||error["kind"]=="later"&&self.at.as_ref().is_some_and(|at|at.0==self.target);
        let Some(wait)=WAITS.get(self.asked_again).or(WAITS.last().filter(|_|stays)) else {return false;};
        self.asked_again+=1;self.again=Some(tokio::time::Instant::now()+Duration::from_millis(*wait));true
    }
    /// The hub refused to open `target`. Without a view it tells this window nothing and takes no press but another thread's: the sidebar stood still and
    /// Settings stayed shut until then. So the next one is opened: the view before, or the list where that was the one refused. None: the person is
    /// elsewhere already, or the list itself was refused. Each refusal uses up `at`, so this ends.
    fn refused_open(&mut self,target:&Value)->Option<Value> {
        if *target!=self.target||!self.view_id.is_empty() {return None;}
        let (to,sel)=match self.at.take() {
            Some(at) if at.0!=*target=>at,
            _ if target["kind"]!="recent"=>(json!({"kind":"recent","id":""}),json!("")),
            _=>return None,
        };
        self.left=Some(self.draft_key());self.target=to;self.session["sel"]=sel;self.session["sub"]=json!("");
        Some(self.request("view.open",json!({})))
    }
    /// A press drawn for thread `of`, while the window is on its way back from a refused open: is it for another thread than the one it goes back to?
    /// It is dropped here and said, and not left to the hub: one from before `of` would carry it out on the thread gone back to.
    fn strays(&self,of:&str)->bool {self.left.is_some()&&unqualify(self.session["sel"].as_str().unwrap_or(""))!=of}
    /// A command of the hub's is about to go out: what it does to the watch. False: it waits (`hold`). `thread`: the picture the command came with (None: it
    /// was not drawn); a layout's tiles are bound to their sources from it, when the watch goes out.
    fn follow(&mut self,request:&mut Value,hold:bool,thread:Option<&Value>,dock:&mut Option<(u64,Value)>,announce:&mut bool)->bool {
        let m=request["m"].as_str().unwrap_or("").to_string();
        if !m.starts_with("kicad.watch") {return true}
        self.follow.held=None;
        let tiles=thread.filter(|_|m=="kicad.watch.set").map(|t|dock_watch_request(request,t));
        if hold&&follows(&m,&request["p"]) {self.follow.held=Some(Held{thread:thread.map_or(Value::Null,|t|t["id"].clone()),mark:self.session["drafts"]["@view.at"].clone(),request:request.take(),tiles});return false}
        self.followed(request,tiles,dock,announce);true
    }
    fn followed(&mut self,request:&mut Value,tiles:Option<Value>,dock:&mut Option<(u64,Value)>,announce:&mut bool) {
        let m=request["m"].as_str().unwrap_or("").to_string();
        *announce=tiles.is_some();*dock=tiles.map(|t|(request["id"].as_u64().unwrap_or(0),t));
        if follows(&m,&request["p"]) {self.follow.asked=Some(std::time::Instant::now());}
        with_kept(&m,request);with_places(request);
    }
    /// the session key the composer's text goes under: the thread on show (a bot's target shows its chat thread), else the target
    fn draft_key(&self)->String {self.session["sel"].as_str().filter(|s|!s.is_empty()).or(self.target["id"].as_str()).unwrap_or("").to_string()}
    /// A Send's answer is the finished request: it goes by the window's list of unsent messages (screens/unsent.rs), which sends it under its one id until
    /// the hub has it. `sel`: the thread, where the request names a bot. None: no message, or one the list would not repeat word for word.
    fn listed(&mut self,request:&Value,sel:&Value)->Option<Event> {
        let p=request["p"].as_object()?;let get=|k:&str|p.get(k).and_then(Value::as_str).filter(|s|!s.is_empty());
        if !["turn.start","bots.say"].contains(&request["m"].as_str()?)||p.get("mode").is_some_and(|m|m!="steer")
            ||!p.keys().all(|k|["thread","bot","text","msg","mode","accountBinding"].contains(&k.as_str())) {return None;}
        let (text,msg)=(get("text")?,get("msg")?);
        let thread=get("thread").or(sel.as_str().filter(|s|!s.is_empty())).map_or_else(||self.draft_key(),str::to_string);
        crate::screens::attach_ends::went(&mut self.session,text);
        Some(Event::Data("unsent",json!({"thread":thread,"text":text,"msg":msg,"bot":get("bot")})))
    }
    /// The whole of the message the box answers, for the window: the hub's picture has its first line only.
    fn quote(&self,rv:&mut Value) {
        let id=rv["shown"]["thread"]["replying"]["id"].as_str().unwrap_or("");let sel=self.session["sel"].as_str().unwrap_or("");
        let d=&self.session["drafts"];
        if id.is_empty()||d[format!("@reply:{sel}")]!=id {return;}
        rv["shown"]["thread"]["replying"]["full"]=d[format!("@reply.full:{sel}")].clone();
    }
    /// The session as a request carries it: without the texts of other threads (every other key goes along). The hub reads the draft of the thread on show only
    /// (session/actor.rs `input`), and every thread opened on this connection left its own here, so a few long ones made every request too large.
    fn sent_session(&self)->Value {
        let own=[self.session["sel"].as_str().unwrap_or(""),self.target["id"].as_str().unwrap_or("")];
        let ours=|id:&str|!id.is_empty()&&own.contains(&id);
        let carried=|k:&str,v:&Value|{
            if let Some(id)=k.strip_prefix("@intent.draft:").or_else(||k.strip_prefix("@intent.edit:")) {return ours(id);}
            k.starts_with('@')||ours(k)&&v.as_str().map_or(0,str::len)<=wire::TEXT_MAX
        };
        let Some(s)=self.session.as_object() else {return self.session.clone()};
        Value::Object(s.iter().map(|(k,v)|(k.clone(),match v.as_object() {
            Some(d) if k=="drafts"=>Value::Object(d.iter().filter(|(k,v)|carried(k,v)).map(|(k,v)|(k.clone(),v.clone())).collect()),
            _=>v.clone(),
        })).collect())
    }
    /// The box's text goes to the hub with every key; one too long for that stays in the window (and its drafts file), and the hub is told of none.
    fn told_draft(text:String,caret:usize)->(String,usize) {if text.len()>wire::DRAFT_MAX {(String::new(),0)} else {(text,caret)}}
    fn request(&mut self, method:&str, extra:Value)->Value {
        self.next+=1;self.revision+=1;
        let mut p=json!({"version":1,"hub":self.hub,"generation":self.greeting["generation"],"epoch":self.greeting["epoch"],"requestRevision":self.revision,
            "target":self.target,"viewId":self.view_id,"session":self.sent_session(),"cid":self.cid});
        for(k,v)in extra.as_object().into_iter().flatten(){p[k]=v.clone();}
        // Opt in to the bounded native sidebar (at most 48 rows a page, paged by controls).
        if ["view.open","view.page","view.update","view.action"].contains(&method) {
            p["nativeSidebar"]=json!(1);
            p["tiles"]=json!(true);
            p["paragraphs"]=json!(1); // the finished paragraphs of a reply being written (the hub's paras.rs)
            p["accountProfiles"]=json!(1); // the account page: the hub offers its `accounts` grant only to a view that declares this version
            p["client"]=json!({"kind":"desktop","os":match std::env::consts::OS{"macos"=>"darwin",o=>o},"launcher":self.launcher,"browser":if cfg!(feature="cef"){"cef"}else{"frames"}});
            if let Some(d)=licenses_dir(){p["client"]["licenses"]=json!(d.to_string_lossy());} // Settings > About: where this install's notices are // browser: what Settings > About says this window's Browser tab is // setup's words for keys, and whether another home can be chosen
            // Offer keyed deltas against this target's last held body (else newest so sidebar/chrome still diff).
            let offer = self.bases.offer_for(&self.target).to_string();
            p["viewDelta"]=json!({"version":1,"token":offer});
            insert_bounded(&mut self.offered,64,self.next,offer);
        }
        self.pending.insert(self.next,(self.revision,self.target.clone(),method.into()));
        if method=="view.open" {self.clear_older();}
        if self.older_on {insert_bounded_set(&mut self.older_reqs,256,self.next);}
        insert_bounded(&mut self.sent,64,self.next,std::time::Instant::now());
        // the draft this request carried: a delta's "t" op puts back exactly that text (a later reply may have replaced the session since)
        if let Some(d)=self.session["sel"].as_str().and_then(|s|self.session["drafts"][s].as_str()).filter(|d|!d.is_empty()) {insert_bounded(&mut self.req_draft,64,self.next,d.to_string());}
        json!({"id":self.next,"m":method,"p":p})
    }
    fn draft(&mut self, text: String) -> Value {
        let req = self.request("view.action", json!({"action":"draft","value":text}));
        insert_bounded_set(&mut self.draft_reqs, 64, self.next);
        req
    }
    // Each view request carries a session snapshot. Sending a separate
    // request per block would let the last response undo earlier toggles.
    fn fold(&mut self, value: String, blocks: Vec<String>, pages: Vec<String>) -> Value {
        let state = if value.starts_with('1') { "1" } else { "0" };
        for key in blocks { self.session["info"][key] = json!(state); }
        for page in pages { self.queue_page(page); }
        self.request("view.action", json!({"action":"fold","value":value}))
    }
    // One activity disclosure can refresh several already loaded pages.
    // Read each once after its fold actions have landed.
    fn queue_page(&mut self, cursor: String) {
        if !self.want_pages.contains(&cursor) { self.want_pages.push_back(cursor); }
    }
    fn clear_older(&mut self) {
        self.older_on=false;
        self.want_pages.clear();
        if let Some((page_id,_))=self.paging.take() {self.older_reqs.insert(page_id);}
    }
    /// A draft revision can overtake a page without changing threads.
    /// Retry once pending view updates drain. Keep any queued disclosure refreshes.
    fn requeue_stale_page(&mut self, target: &Value, cursor: &str) -> bool {
        if target != &self.target || self.view_id.is_empty() {
            return false;
        }
        self.queue_page(cursor.to_owned());
        true
    }
    /// Recover from a `view.page` reply that failed, dropped a delta, or went stale before returning to newest.
    /// Always clears `older_on`; returns a follow-up `view.page("")` request only when the same open view is still active.
    fn finish_failed_page(&mut self, target: &Value) -> Option<Value> {
        self.older_on=false;
        (target==&self.target && !self.view_id.is_empty()).then(|| self.page(""))
    }
    /// view.page: a view stays on the page it asked for, so a history page is always followed by this with cursor "", the newest again.
    fn page(&mut self, cursor:&str)->Value {
        if cursor.is_empty() {self.older_on=false;}
        let request=self.request("view.page",json!({"cursor":cursor,"anchor":{"id":"","offset":0}}));
        if !cursor.is_empty() {self.paging=Some((self.next,cursor.to_string()));self.older_on=true;}
        request
    }
}
#[cfg(test)] mod older_tests { use super::*;
    #[test] fn a_hub_that_does_not_answer_is_away_since_it_went_and_not_since_the_last_try() {
        let t0 = tokio::time::Instant::now(); let at = |ms: u64| t0 + Duration::from_millis(ms);
        /* i18n-ok: test */ let gone = down_since(None, Some(t0), at(60_000)); assert_eq!(gone, at(60_000), "it was up for a minute");
        let (mut down, mut now) = (gone, 60_000);
        while now < 90_000 { now += 5_010; down = down_since(Some(down), None, at(now)); } // each try gives up after five seconds
        /* i18n-ok: test */ assert_eq!(down, gone); assert!(at(now) - down >= crate::hubs::FAILOVER_AFTER, "so the home hub takes over");
        /* i18n-ok: test */ assert_eq!(down_since(Some(down), Some(at(now)), at(now + 300)), gone, "greeted and gone at once: still away");
        /* i18n-ok: test */ assert_eq!(down_since(Some(down), Some(at(now)), at(now + 9_000)), at(now + 9_000), "it was back for a while");
        /* i18n-ok: test */ assert_eq!(down_since(None, None, at(7)), at(7), "asleep at the start");
    }
    #[test] fn a_hub_the_window_comes_back_to_opens_where_it_was_left() {
        let cfg = test_config(); let mut a = View::fresh(&cfg);
        a.target = json!({"kind": "thread", "id": "ta"}); a.session["sel"] = json!("ta");
        a.session["drafts"] = json!({"@att:ta": "/a/k1-red.png", "@reply:ta": "m7", "ta": "words", "@view.at": "x"});
        let mut back = View::fresh(&cfg); back.stand_on(Some(&a.left()));
        assert_eq!((&back.target, &back.session["sel"]), (&a.target, &json!("ta")));
        /* i18n-ok: test */ assert_eq!(back.session["drafts"], json!({"@att:ta": "/a/k1-red.png", "@reply:ta": "m7"}), "its files wait above the box again; the words are the window's drafts");
        /* i18n-ok: test */ assert_eq!(back.ends.open(), ["/a/k1-red.png"], "and its hub is told of them");
        // an upload whose end the hub had not answered when the line went; left twice, it is told once
        a.ends.sent(&json!({"attached": "/a/k2-late.png", "thread": "ta"}).to_string(), 7);
        let mut back = View::fresh(&cfg); back.stand_on(Some(&a.left())); let mut again = View::fresh(&cfg); again.stand_on(Some(&back.left()));
        let mut open = again.ends.open(); open.sort(); assert_eq!(open, ["/a/k1-red.png", "/a/k2-late.png"]);
        // one of them went with a message while the hub was away: nobody took that word out of the queue before the window moved
        let mut queued: VecDeque<Command> = [Command::Went(vec!["/a/k1-red.png".into()]), Command::Select("tb".into())].into(); a.dropped(&mut queued);
        let mut back = View::fresh(&cfg); back.stand_on(Some(&a.left()));
        /* i18n-ok: test */ assert!(queued.is_empty()); assert_eq!((back.ends.open(), &back.session["drafts"]["@att:ta"]), (vec!["/a/k2-late.png"], &json!("")), "it is not above the box as well");
        a.target = json!({"kind": "bot", "id": "b1"});
        let mut back = View::fresh(&cfg); back.session["sel"] = json!("tb"); back.stand_on(Some(&a.left()));
        /* i18n-ok: test */ assert_eq!(back.session["sel"], "tb", "a bot's chat keeps its thread");
        let mut new = View::fresh(&cfg); new.stand_on(None); assert_eq!(new.target["kind"], "recent");
    }
    #[test] fn a_press_made_on_one_hub_never_goes_to_the_hub_the_connection_moves_to() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            for home in [Some("b:3799".to_string()), None] { // to the home hub, and back
                let (tx, mut rx) = mpsc::channel(16); let (ev_tx, ev_rx) = async_channel::unbounded();
                let cfg = Config { hub: "ws://b:3799".into(), token_file: PathBuf::from("/x/b.token"), paired: true, ..test_config() };
                let press = |v: &str| Command::Action("setting".into(), v.into());
                /* i18n-ok: test */ let mut queued: VecDeque<Command> = [press("while it was away"), Command::Draft("words for A".into()), Command::Select("ta".into())].into();
                /* i18n-ok: test */ tx.send(press("not taken out yet")).await.unwrap();
                let want = home.clone();
                let window = async {
                    let Ok(Event::Moved(h, ws, token, paired)) = ev_rx.recv().await else { panic!("the window is told first") };
                    assert_eq!((h, ws.as_str(), token, paired), (want, "ws://b:3799", PathBuf::from("/x/b.token"), true));
                    /* i18n-ok: test */ tx.send(press("before the window drew it")).await.unwrap();
                    tx.send(Command::Went(vec!["/late.png".into()])).await.unwrap();
                    /* i18n-ok: test */ tx.send(Command::Moved).await.unwrap(); tx.send(press("on this hub")).await.unwrap();
                };
                let (end, ()) = tokio::join!(change_over(home, &cfg, &mut queued, &mut rx, &ev_tx), window);
                /* i18n-ok: test */ assert!(end.is_none() && matches!(queued.make_contiguous(), [Command::Went(p)] if *p == ["/late.png"]), "only which files went is kept");
                /* i18n-ok: test */ assert!(matches!(rx.try_recv(), Ok(Command::Action(_, v)) if v == "on this hub"), "only what was pressed after the move is left");
                assert!(rx.try_recv().is_err());
                /* i18n-ok: test */ assert!(matches!(ev_rx.try_recv(), Ok(Event::Data("press-lost", t)) if t == crate::i18n::t("gpui.press.moved")) && ev_rx.is_empty(), "said once, after the move");
            }
            // the person chooses a hub while it moves: the choice counts
            let (tx, mut rx) = mpsc::channel(16); let (ev_tx, _ev_rx) = async_channel::unbounded(); let mut queued = VecDeque::new();
            tx.send(Command::SwitchHub("ws://c:3799".into(), PathBuf::from("/x/c.token"), true)).await.unwrap();
            assert!(matches!(change_over(None, &test_config(), &mut queued, &mut rx, &ev_tx).await, Some(SessionEnd::Switch(ws, _, true)) if ws == "ws://c:3799"));
        });
    }
    fn test_config() -> Config {
        Config { hub: "ws://127.0.0.1:0".into(), token_file: PathBuf::new(), exit_after: None, script: None, swatches: false, gallery: false, fonts: false, solid_demo: None, theme: None, paired: false, unpaired: false, pair_link: None, pending: false, launched: false }
    }
    struct TempToken(PathBuf, #[allow(dead_code)] crate::tmp::TempFile);
    impl TempToken {
        fn new(name: &str) -> Self {
            let f = crate::tmp::file(&format!("gpui-{name}"), "token");
            std::fs::write(&f, "test-token").unwrap();
            let p = f.to_path_buf();
            Self(p, f)
        }
    }
    fn view_reply(req: &Value, hub_url: &str, shown: Value) -> Message {
        let p = &req["p"];
        let msg = json!({
            "t": "reply",
            "id": req["id"],
            "ok": true,
            "result": {
                "version": 1,
                "hub": hub_url,
                "generation": "1",
                "epoch": "e1",
                "requestRevision": p["requestRevision"],
                "target": p["target"],
                "viewId": "v1",
                "session": p["session"],
                "shown": shown,
            }
        });
        Message::Text(msg.to_string().into())
    }
    async fn next_req(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Option<Value> {
        while let Some(Ok(frame)) = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("ws read timeout") {
            let v = match frame {
                Message::Binary(b) => wire::decode(&b).unwrap(),
                Message::Text(t) => serde_json::from_str(&t).unwrap(),
                Message::Close(_) => return None,
                _ => continue,
            };
            return Some(v);
        }
        None
    }
    async fn next_picture(rx: &async_channel::Receiver<Event>) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("event timeout").unwrap() {
                Event::Picture(v, _) => return v,
                _ => continue,
            }
        }
    }
    #[test] fn view_open_clears_sticky_older_state_and_tracks_paging_requests() {
        let mut v = View::fresh(&test_config());
        let page_req = v.page("c1");
        let page_id = page_req["id"].as_u64().unwrap();
        assert!(v.older_on);
        assert!(v.paging.is_some());
        assert!(!v.older_reqs.contains(&page_id));
        let during_req = v.request("view.update", json!({}));
        let during_id = during_req["id"].as_u64().unwrap();
        assert!(v.older_reqs.contains(&during_id));
        for page in ["c2", "c3", "c2"] { v.queue_page(page.into()); }
        assert_eq!(v.want_pages, ["c2", "c3"]);
        let open_req = v.request("view.open", json!({}));
        let open_id = open_req["id"].as_u64().unwrap();
        assert!(!v.older_on);
        assert!(v.paging.is_none());
        assert!(v.want_pages.is_empty());
        assert!(v.older_reqs.contains(&page_id));
        assert!(v.older_reqs.contains(&during_id));
        assert!(!v.older_reqs.contains(&open_id));
        let after_req = v.request("view.update", json!({}));
        assert!(!v.older_reqs.contains(&after_req["id"].as_u64().unwrap()));
    }
    #[test] fn stale_page_retries_only_for_the_same_open_thread() {
        let mut v = View::fresh(&test_config());
        let target = v.target.clone();
        assert!(!v.requeue_stale_page(&target, "cursor"));
        v.view_id = "view".into();
        assert!(!v.requeue_stale_page(&json!({"kind":"thread","id":"other"}), "cursor"));
        assert!(v.requeue_stale_page(&target, "cursor"));
        v.queue_page("disclosure".into());
        assert!(v.requeue_stale_page(&target, "cursor"));
        assert!(v.requeue_stale_page(&target, "other"));
        assert_eq!(v.want_pages.iter().map(String::as_str).collect::<Vec<_>>(),
                   ["cursor", "disclosure", "other"]);
        v.clear_older();
        assert!(v.want_pages.is_empty());
    }

    /// The hub makes a studio scene beside the connection: what was asked after it is answered and drawn first, and the scene goes to who asked.
    #[test] fn a_late_answer_goes_to_its_own_asker_and_holds_up_no_view() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("late-answer");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut asked = vec![];
                while let Some(req) = next_req(&mut ws).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => ws.send(view_reply(&req, &srv_hub, json!({"phase":"open"}))).await.unwrap(),
                        "sexcrandr.pane" => asked.push(req),
                        "view.update" => {
                            ws.send(view_reply(&req, &srv_hub, json!({"phase":"after"}))).await.unwrap();
                            // the last asked first
                            for r in asked.drain(..).rev() {
                                ws.send(Message::Text(json!({"t":"reply","id":r["id"],"ok":true,"result":{"of":r["p"]["action"]}}).to_string().into())).await.unwrap();
                            }
                        }
                        _ => {}
                    }
                }
            });
            let mut cfg = test_config();
            cfg.hub = format!("ws://127.0.0.1:{port}");
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });

            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "open");
            cmd_tx.send(Command::Ask("sexcrandr.pane".into(), json!({"action":"scene"}), 11)).await.unwrap();
            cmd_tx.send(Command::Ask("sexcrandr.pane".into(), json!({"action":"revision"}), 12)).await.unwrap();
            cmd_tx.send(Command::Sub("s1".into())).await.unwrap();
            let mut seen = vec![];
            while seen.len() < 3 {
                match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Picture(p, _) => seen.push(p["shown"]["phase"].as_str().unwrap().to_string()),
                    Event::Answer(tag, r) => seen.push(format!("{tag} {}", r["result"]["of"].as_str().unwrap())), // i18n-ok: test
                    _ => {}
                }
            }
            assert_eq!(seen, ["after", "12 revision", "11 scene"]); // i18n-ok: test
            drop(cmd_tx);
            assert!(matches!(sess.await.unwrap().unwrap(), SessionEnd::Quit));
            server.await.unwrap();
        });
    }

    #[test] fn a_request_carries_the_draft_of_the_thread_on_show_and_no_other_threads() {
        let mut v=View::fresh(&test_config());let long="x".repeat(250_000);
        v.target=json!({"kind":"thread","id":"t3"});
        v.session=json!({"sel":"t3","info":{"fold:1":"1"},"drafts":{"t1":long,"t2":long,"t3":"mine","@caret:t3":"4","@lang":"en","@view:t1":"board","@intent.draft:t1":long,"@intent.draft:t3":"goal"}});
        let r=v.request("view.update",json!({}));
        assert_eq!(r["p"]["session"],json!({"sel":"t3","info":{"fold:1":"1"},"drafts":{"t3":"mine","@caret:t3":"4","@lang":"en","@view:t1":"board","@intent.draft:t3":"goal"}}));
        assert_eq!(v.session["drafts"]["t1"].as_str().unwrap().len(),250_000,"the window's own session is as it was"); // i18n-ok: test
        // the list, with a thread on show
        v.target=json!({"kind":"recent","id":""});assert_eq!(v.request("view.update",json!({}))["p"]["session"]["drafts"]["t3"],"mine");
    }
    #[test] fn every_key_the_hub_reads_from_a_request_is_in_it() {
        // the hub's own source says which: every "@" key named in `input`, and the lists it goes through
        let hub=include_str!("../../host/src/session/actor.rs");
        let part=|from:&str,to:&str|{let s=&hub[hub.find(from).unwrap()..];&s[..s.find(to).unwrap()]};
        let read=[part("const LOCAL_KEYS","];"),part("pub fn input(","\n    }\n")].concat();
        let (mut fixed,mut threads)=(vec![],vec![]);
        for lit in read.split('"').skip(1).step_by(2).filter(|l|l.starts_with('@')) {
            match lit.split_once(":{") {Some((k,_))=>threads.push(format!("{k}:")),None if !lit.contains('{')=>fixed.push(lit.to_string()),None=>{}}
        }
        for k in ["@lang","@desktop.browser","@draft.bound","@view.at"] {assert!(fixed.iter().any(|f|f==k),"{k}: {fixed:?}");} // i18n-ok: test
        for k in ["@caret:","@sch:","@split.sheet:","@intent.edit:","@intent.draft:","@view:","@view.layout:","@view.mem:","@mech.part:"] {assert!(threads.iter().any(|f|f==k),"{k}: {threads:?}");} // i18n-ok: test
        let mut v=View::fresh(&test_config());v.target=json!({"kind":"thread","id":"t3"});
        let mut d=serde_json::Map::new();
        for k in &fixed {d.insert(k.clone(),json!("v"));}
        for k in &threads {d.insert(format!("{k}t3"),json!("v".repeat(4096)));}
        d.insert("t3".into(),json!("mine"));
        let all=d.clone();
        // another thread's: its texts stay behind, where it stands goes along
        for k in &threads {d.insert(format!("{k}t1"),json!("w"));}
        d.insert("t1".into(),json!("theirs"));
        v.session["sel"]=json!("t3");v.session["drafts"]=Value::Object(d.clone());
        let r=v.request("view.open",json!({}));let sent=r["p"]["session"]["drafts"].as_object().unwrap();
        for (k,x) in &all {assert_eq!(sent.get(k),Some(x),"{k}");}
        let mut left:Vec<_>=d.keys().filter(|k|!sent.contains_key(*k)).cloned().collect();left.sort();
        assert_eq!(left,["@intent.draft:t1","@intent.edit:t1","t1"]);
    }
    #[test] fn a_text_too_large_for_one_request_never_ends_the_connection() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = listener.local_addr().unwrap().port();
            let tok = TempToken::new("large");
            let hub_url = format!("http://127.0.0.1:{port}"); let url = hub_url.clone();
            let server = tokio::spawn(async move {
                let (s, _) = listener.accept().await.unwrap();
                // the hub's own limits (host wire/mod.rs)
                let mut cfg = WebSocketConfig::default(); cfg.max_message_size = Some(524288); cfg.max_frame_size = Some(524288);
                let mut ws = tokio_tungstenite::accept_async_with_config(s, Some(cfg)).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut drafts = vec![];
                while let Some(req) = next_req(&mut ws).await {
                    let m = req["m"].as_str().unwrap_or("");
                    if req["p"]["action"] == "draft" { drafts.push(req["p"]["value"].as_str().unwrap().len()); }
                    if m.starts_with("view.") { ws.send(view_reply(&req, &url, json!({"phase": req["p"]["value"].as_str().map_or(0, str::len)}))).await.unwrap(); }
                    else if m == "turn.start" { ws.send(Message::Text(json!({"t":"reply","id":req["id"],"ok":true,"result":{}}).to_string().into())).await.unwrap(); }
                }
                drafts
            });
            let mut cfg = test_config(); cfg.hub = format!("ws://127.0.0.1:{port}"); cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg); v.target = json!({"kind":"thread","id":"t1"}); v.session["sel"] = json!("t1");
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32); let (ev_tx, ev_rx) = async_channel::unbounded(); let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });
            next_picture(&ev_rx).await;
            let mb = "a pasted log line\n".repeat(60_000); // i18n-ok: test
            cmd_tx.send(Command::DraftAt(mb.clone(), 5)).await.unwrap();
            cmd_tx.send(Command::Ask("turn.start".into(), json!({"thread":"t1","text":mb}), 21)).await.unwrap();
            cmd_tx.send(Command::Send(mb.clone())).await.unwrap();
            cmd_tx.send(Command::Ask("turn.start".into(), json!({"thread":"t1","text":"x".repeat(wire::TEXT_MAX)}), 22)).await.unwrap();
            cmd_tx.send(Command::DraftAt("x".repeat(wire::DRAFT_MAX), 5)).await.unwrap();
            let (mut large, mut refused, mut taken) = (false, false, false);
            while !(large && refused && taken) {
                match tokio::time::timeout(Duration::from_secs(20), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Answer(21, r) => { assert_eq!((r["ok"].as_bool(), r["error"]["code"].as_str()), (Some(false), Some("TOO_LARGE"))); large = true; }
                    Event::Answer(22, r) => { assert_eq!(r["ok"], true, "a text within the limit arrives"); taken = true; } // i18n-ok: test
                    Event::Refused(_) => refused = true,
                    _ => {}
                }
            }
            drop(cmd_tx);
            assert!(matches!(sess.await.unwrap().unwrap(), SessionEnd::Quit), "still the first connection"); // i18n-ok: test
            assert_eq!(server.await.unwrap(), [0, wire::DRAFT_MAX], "the hub hears of no text it could not take"); // i18n-ok: test
        });
    }
    #[test] fn session_delta_error_on_view_page_recovers_older_on_and_draws_subsequent_updates() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("delta-err");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut saw_sub = false;
                while let Some(req) = next_req(&mut ws).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => ws.send(view_reply(&req, &srv_hub, json!({"phase":"open"}))).await.unwrap(),
                        "view.page" if req["p"]["cursor"] == "c1" => {
                            ws.send(Message::Text(json!({"t":"reply","id":req["id"],"ok":true,"result":{"viewDelta":{"version":1,"token":"1","base":"missing-token","ops":[]}}}).to_string().into())).await.unwrap();
                        }
                        "view.page" => ws.send(view_reply(&req, &srv_hub, json!({"phase":"recovered"}))).await.unwrap(),
                        "view.update" => {
                            let phase = if req["p"]["session"]["sub"] == "s1" { saw_sub = true; "after_sub" } else { "after_dirty" };
                            ws.send(view_reply(&req, &srv_hub, json!({"phase":phase}))).await.unwrap();
                            if saw_sub { break; }
                        }
                        _ => {}
                    }
                }
                while let Some(Ok(_)) = ws.next().await {}
            });
            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });

            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "open");
            cmd_tx.send(Command::History("c1".into())).await.unwrap();
            loop {
                match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Older(c, None) if c == "c1" => break,
                    _ => continue,
                }
            }
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "recovered");
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "after_dirty");
            cmd_tx.send(Command::Sub("s1".into())).await.unwrap();
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "after_sub");
            drop(cmd_tx);
            assert!(matches!(sess.await.unwrap().unwrap(), SessionEnd::Quit));
            server.await.unwrap();
        });
    }
    #[test] fn session_stale_view_page_after_view_open_does_not_flash_old_picture() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("stale-page");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut opens = 0usize;
                let mut held_page: Option<Value> = None;
                while let Some(req) = next_req(&mut ws).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => {
                            opens += 1;
                            if opens == 1 {
                                ws.send(view_reply(&req, &srv_hub, json!({"phase":"init"}))).await.unwrap();
                            } else if opens == 2 {
                                ws.send(view_reply(&req, &srv_hub, json!({"phase":"t1_open"}))).await.unwrap();
                            } else {
                                if let Some(page_req) = held_page.take() {
                                    ws.send(view_reply(&page_req, &srv_hub, json!({"phase":"stale_old_page"}))).await.unwrap();
                                }
                                ws.send(view_reply(&req, &srv_hub, json!({"phase":"fresh_open"}))).await.unwrap();
                            }
                        }
                        "view.page" if req["p"]["cursor"] == "c1" => { held_page = Some(req); }
                        "view.update" => {
                            let phase = if req["p"]["session"]["sub"] == "s2" { "after_sub" } else { "after_dirty" };
                            ws.send(view_reply(&req, &srv_hub, json!({"phase":phase}))).await.unwrap();
                            if phase == "after_sub" { break; }
                        }
                        _ => {}
                    }
                }
                while let Some(Ok(_)) = ws.next().await {}
            });
            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });

            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "init");
            cmd_tx.send(Command::Select("t1".into())).await.unwrap();
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "t1_open");
            cmd_tx.send(Command::History("c1".into())).await.unwrap();
            tokio::task::yield_now().await;
            cmd_tx.send(Command::Select("t1".into())).await.unwrap();
            let p1 = next_picture(&ev_rx).await;
            assert_ne!(p1["shown"]["phase"], "stale_old_page");
            assert_eq!(p1["shown"]["phase"], "fresh_open");
            // the stale page asks for no view of its own: the open after it was answered after it and is drawn (no `after_dirty` update, a whole view
            // the hub built for nothing each time the window moved on)
            cmd_tx.send(Command::Sub("s2".into())).await.unwrap();
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "after_sub");
            drop(cmd_tx);
            assert!(matches!(sess.await.unwrap().unwrap(), SessionEnd::Quit));
            server.await.unwrap();
        });
    }
    /// A letter whose answer changes only the draft is told as `DraftSeen`; anything else in the answer, or an answer built on a body the window never
    /// drew, is a picture, and that picture holds all of it.
    #[test] fn a_draft_reply_is_a_picture_only_when_something_drawn_changed() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("quiet-draft");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut held: Option<Value> = None;
                while let Some(req) = next_req(&mut ws).await {
                    let p = &req["p"];
                    let id = p["target"]["id"].clone();
                    let reply = |req: &Value, delta: Value, body: Value| {
                        let p = &req["p"];
                        let mut r = json!({"version":1,"hub":srv_hub,"generation":"1","epoch":"e1","requestRevision":p["requestRevision"],"target":p["target"],"viewId":"v1","viewDelta":delta});
                        for (k, v) in body.as_object().unwrap() { r[k] = v.clone(); }
                        Message::Text(json!({"t":"reply","id":req["id"],"ok":true,"result":r}).to_string().into())
                    };
                    let ops = |req: &Value, more: Value| {
                        let p = &req["p"];
                        let mut ops = json!([["t",["shown","thread","draft"]],["s",["session"],p["session"]]]);
                        ops.as_array_mut().unwrap().extend(more.as_array().unwrap().iter().cloned());
                        reply(req, json!({"version":1,"base":p["viewDelta"]["token"],"token":p["requestRevision"].to_string(),"ops":ops}), json!({}))
                    };
                    match (req["m"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or("")) {
                        ("view.open", _) => ws.send(reply(&req, json!({"version":1,"base":"","token":p["requestRevision"].to_string()}),
                            json!({"shown":{"thread":{"id":id,"draft":"","send":"s1","n":0}},"session":p["session"],"window":{},"overlay":null}))).await.unwrap(),
                        ("view.action", "ab") => ws.send(ops(&req, json!([["s",["shown","thread","send"],"s2"]]))).await.unwrap(),
                        // answered only once the next letter is on its way: late, so it is not drawn, and it carried a streamed word
                        ("view.action", "abcd") => { held = Some(req.clone()); }
                        ("view.action", "abcde") => {
                            let late = held.take().unwrap();
                            ws.send(ops(&late, json!([["s",["shown","thread","n"],1]]))).await.unwrap();
                            ws.send(ops(&req, json!([["s",["shown","thread","n"],1]]))).await.unwrap();
                        }
                        ("view.action", _) => ws.send(ops(&req, json!([]))).await.unwrap(),
                        _ => {}
                    }
                }
            });
            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { let end = session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await; (end, v.follow.shown.clone()) });
            async fn told(rx: &async_channel::Receiver<Event>) -> (bool, Value) {
                loop {
                    match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("event timeout").unwrap() {
                        Event::Picture(v, _) => return (true, v["shown"]["thread"].clone()),
                        Event::DraftSeen(s, _) => return (false, json!([s.thread, s.draft])),
                        _ => {}
                    }
                }
            }
            told(&ev_rx).await;
            cmd_tx.send(Command::Select("t1".into())).await.unwrap();
            assert!(told(&ev_rx).await.0);
            let key = |t: &str| cmd_tx.send(Command::DraftAt(t.into(), t.len()));
            key("a").await.unwrap();
            assert_eq!(told(&ev_rx).await, (false, json!(["t1", "a"])));
            key("ab").await.unwrap();
            assert_eq!(told(&ev_rx).await, (true, json!({"id":"t1","draft":"ab","send":"s2","n":0})));
            key("abc").await.unwrap();
            assert_eq!(told(&ev_rx).await, (false, json!(["t1", "abc"])));
            key("abcd").await.unwrap();
            key("abcde").await.unwrap();
            assert_eq!(told(&ev_rx).await, (true, json!({"id":"t1","draft":"abcde","send":"s2","n":1})));
            key("abcdef").await.unwrap();
            assert_eq!(told(&ev_rx).await, (false, json!(["t1", "abcdef"])));
            // another thread and back: its first reply is the whole view again
            cmd_tx.send(Command::Select("t2".into())).await.unwrap();
            assert_eq!(told(&ev_rx).await.1["id"], "t2");
            key("x").await.unwrap();
            assert_eq!(told(&ev_rx).await, (false, json!(["t2", "x"])));
            drop(cmd_tx);
            let (end, shown) = sess.await.unwrap(); assert!(matches!(end.unwrap(), SessionEnd::Quit));
            assert_eq!(shown, "t2", "the thread on show is still known after a quiet reply: a board watch that waits is for it"); // i18n-ok: test
            server.await.unwrap();
        });
    }
    /// What a window did with the refusals of a stand-in hub: what it asked for (method, target), the drafts of its last request, and what it told the person.
    struct Refusals { asked: Vec<(String, String)>, /** action, value and thread named of each press */ pressed: Vec<Value>, drafts: Value, said: Vec<String> }
    /// The window shows t1, then come `presses`; `no(method, thread, how often that was asked)` is the hub's refusal from there on, given after 100 ms, so that
    /// every press is in before it. After each view it opens the hub says `view.changed` once, as when anything in the sidebar moves. Ends after `n` requests.
    fn refusals(presses: Vec<Command>, n: usize, no: fn(&str, &str, usize) -> Option<Value>) -> Refusals {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("refused-open");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv_hub = format!("http://127.0.0.1:{port}");
            let watching = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let on = watching.clone();
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let (mut asked, mut pressed, mut drafts) = (Vec::<(String, String)>::new(), vec![], Value::Null);
                while asked.len() < n {
                    let Some(req) = next_req(&mut ws).await else { break };
                    let (m, id) = (req["m"].as_str().unwrap_or("").to_string(), req["p"]["target"]["id"].as_str().unwrap_or("").to_string());
                    if !m.starts_with("view.") { continue }
                    let on = on.load(std::sync::atomic::Ordering::Relaxed);
                    if on && req["p"]["action"] != "draft" {
                        drafts = req["p"]["session"]["drafts"].clone();
                        let nth = asked.iter().filter(|a| a.0 == m && a.1 == id).count();
                        asked.push((m.clone(), id.clone()));
                        if m == "view.action" { pressed.push(json!([req["p"]["action"], req["p"]["value"], req["p"]["of"]])); }
                        if let Some(error) = no(&m, &id, nth) {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            ws.send(Message::Text(json!({"t":"reply","id":req["id"],"ok":false,"error":error}).to_string().into())).await.unwrap();
                            continue
                        }
                    }
                    ws.send(view_reply(&req, &srv_hub, json!({"thread":{"id":id}}))).await.unwrap();
                    if on && m == "view.open" { ws.send(Message::Text(json!({"t":"view.changed","generation":"1","epoch":"e1","viewId":"v1","target":req["p"]["target"]}).to_string().into())).await.unwrap(); }
                }
                (asked, pressed, drafts)
            });
            let mut cfg = test_config();
            cfg.hub = format!("ws://127.0.0.1:{port}");
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { let _ = session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await; });
            next_picture(&ev_rx).await;
            cmd_tx.send(Command::Select("t1".into())).await.unwrap();
            assert_eq!(next_picture(&ev_rx).await["shown"]["thread"]["id"], "t1");
            watching.store(true, std::sync::atomic::Ordering::Relaxed);
            for c in presses { cmd_tx.send(c).await.unwrap(); }
            let (asked, pressed, drafts) = tokio::time::timeout(Duration::from_secs(20), server).await.expect("the window asked for no more").unwrap();
            drop(cmd_tx); let _ = sess.await;
            let mut said = Vec::new();
            while let Ok(e) = ev_rx.try_recv() { match e { Event::Refused(_) => said.push("refused".into()), Event::Note(n) => said.push(n), Event::Compose(th, text) => said.push(format!("{th}: {text}")), Event::Data("to-list", left) => said.push(format!("list, not {left}")), _ => {} } } // i18n-ok: test
            Refusals { asked, pressed, drafts, said }
        })
    }
    fn ask(m: &str, id: &str) -> (String, String) { (m.into(), id.into()) }
    fn is_gone(id: &str, gone: &str) -> Option<Value> { (id == gone).then(|| json!({"code":"STALE_VIEW","retryable":false})) } // i18n-ok: test
    fn not_now() -> Value { json!({"code":"PRESENTER_UNAVAILABLE","retryable":true,"kind":"later"}) } // i18n-ok: test
    /// Without a view the hub tells a window nothing and takes no press: the sidebar stood still and Settings stayed shut after "Not ready yet".
    #[test] fn after_a_refused_open_the_window_is_back_where_it_was_and_lives() {
        let r = refusals(vec![Command::Select("gone".into())], 3, |_, id, _| is_gone(id, "gone"));
        assert_eq!(r.asked, [ask("view.open", "gone"), ask("view.open", "t1"), ask("view.update", "t1")]);
        assert_eq!(r.said, ["refused"]);
    }
    /// Messages that waited for the refused thread come back to its box, in order, with what was typed since; none goes to the thread the window goes back to.
    #[test] fn what_was_sent_and_typed_for_a_refused_thread_stays_with_it() {
        let r = refusals(vec![Command::Select("gone".into()), Command::Send("one".into()), Command::Send("two".into()), Command::Draft("three".into())], 3, |_, id, _| is_gone(id, "gone"));
        assert_eq!(r.asked, [ask("view.open", "gone"), ask("view.open", "t1"), ask("view.update", "t1")]);
        assert_eq!(r.said, ["refused", "gone: one\n\ntwo\n\nthree"]); // i18n-ok: test
        // not in what t1 is asked with: a request carries the text of its own thread only (`sent_session`), and the reply's session takes the place of the
        // window's. The words are kept by the window's drafts, under "gone", where the line above (`Event::Compose`) puts them.
        assert_eq!((&r.drafts["gone"], &r.drafts["t1"]), (&Value::Null, &Value::Null));
    }
    /// An answer to a question names the question, not the thread on show: it goes out over the next view, whatever that shows.
    #[test] fn an_answer_that_waited_for_a_refused_thread_goes_out() {
        let r = refusals(vec![Command::Select("gone".into()), Command::Action("answer".into(), "q1|yes".into())], 4, |_, id, _| is_gone(id, "gone"));
        assert_eq!(r.asked[..2], [ask("view.open", "gone"), ask("view.open", "t1")]);
        assert!(r.asked[2..].contains(&ask("view.action", "t1")), "{:?}", r.asked);
    }
    /// The command the window makes of a press on a button drawn for thread `of`.
    fn press(of: &str, action: &str, value: &str) -> Command { crate::whose::press(of, action, value) }
    /// Pressed on the thread that the hub then refuses to open: it goes to no other, and the person is told.
    #[test] fn a_press_for_a_refused_thread_goes_to_no_other_and_is_said() {
        let r = refusals(vec![Command::Select("gone".into()), press("gone", "revert", "confirm"), press("gone", "git", "commit_push")], 3, |_, id, _| is_gone(id, "gone"));
        assert_eq!(r.asked, [ask("view.open", "gone"), ask("view.open", "t1"), ask("view.update", "t1")]);
        assert_eq!(r.said, ["refused", "Nothing was changed: that button was for a thread that is no longer open here. Open it and press again."]); // i18n-ok: test
    }
    /// Pressed on t1, still drawn while the refused thread was asked for: the window goes back to t1, and the press goes through there, by its name.
    #[test] fn a_press_for_the_thread_gone_back_to_goes_out_there() {
        let r = refusals(vec![Command::Select("gone".into()), press("t1", "revert", "confirm"), Command::Action("answer".into(), "q1|yes".into())], 4, |_, id, _| is_gone(id, "gone"));
        assert_eq!(r.asked[..2], [ask("view.open", "gone"), ask("view.open", "t1")]);
        assert_eq!(r.pressed[0], json!(["revert", "confirm", "t1"]));
        assert_eq!(r.said, ["refused"]);
    }
    /// Pressed after the refusal, before the view gone back to is there: for that one it waits, for any other it is dropped. No refusal: the hub decides.
    #[test] fn on_the_way_back_only_a_press_for_the_thread_gone_back_to_waits() {
        let mut v = View::fresh(&test_config()); v.session["sel"] = json!("t1");
        assert!(!v.strays("gone") && !v.strays("t1"));
        v.left = Some("gone".into()); assert!(v.strays("gone") && !v.strays("t1"));
        v.session["sel"] = json!(""); assert!(v.strays("gone") && v.strays("t1"), "the list has no thread"); // i18n-ok: test
    }
    /// The thread on show deleted elsewhere: the window asks for it once more and then goes to the list, and lives there.
    #[test] fn a_shown_thread_that_is_deleted_gives_way_to_the_list() {
        let r = refusals(vec![Command::Sub(String::new())], 4, |_, id, _| is_gone(id, "t1"));
        assert_eq!(r.asked, [ask("view.update", "t1"), ask("view.open", "t1"), ask("view.open", ""), ask("view.update", "")]);
        assert_eq!(r.said, ["refused", "list, not \"t1\""]); // i18n-ok: test
    }
    /// A hub that says "not now" three times and then answers: the thread being read stays, what was typed is kept, and nothing is said.
    #[test] fn a_hub_that_cannot_just_now_moves_nobody() {
        let r = refusals(vec![Command::Draft("half a word".into()), Command::Sub(String::new())], 4, |m, _, nth| (m == "view.update" && nth < 3).then(not_now)); // i18n-ok: test
        assert_eq!(r.asked, vec![ask("view.update", "t1"); 4]);
        assert_eq!(r.drafts["t1"], "half a word"); assert!(r.said.is_empty(), "{:?}", r.said); // i18n-ok: test
    }
    /// A thread pressed before the hub has it: opened as soon as it is there, by one press, and a message sent meanwhile goes to it then.
    #[test] fn a_thread_that_comes_later_opens_by_the_one_press() {
        let r = refusals(vec![Command::Select("late".into()), Command::Send("hello".into())], 4, |m, id, nth| (m == "view.open" && id == "late" && nth < 2).then(not_now));
        assert_eq!(r.asked[..3], vec![ask("view.open", "late"); 3]); assert_eq!(r.asked[3].1, "late");
        assert!(r.said.is_empty(), "{:?}", r.said);
    }
    /// How long "not now" is believed: for the thread being read without end from a hub that says "gone" by another word, else four times.
    #[test] fn not_now_ends_except_for_the_thread_being_read() {
        let times = |error: Value, shown: &str| { let mut v = View::fresh(&test_config()); v.target = json!({"kind":"thread","id":"t1"}); v.at = Some((json!({"kind":"thread","id":shown}), json!(shown)));
            (0..20).take_while(|_| { v.again = None; v.later(&error) }).count() };
        let old = json!({"code":"PRESENTER_UNAVAILABLE","retryable":true}); // i18n-ok: test
        assert_eq!((times(not_now(), "t1"), times(not_now(), "t2"), times(old.clone(), "t1"), times(old, "t2")), (20, 4, 4, 4));
        assert_eq!(times(is_gone("t1", "t1").unwrap(), "t1"), 0);
    }
    #[test] fn view_action_send_dispatches_cmds_even_when_delta_fails_with_unknown_base() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("delta-send-cmd");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut saw_bots_say = false;
                while let Some(req) = next_req(&mut ws).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => ws.send(view_reply(&req, &srv_hub, json!({"phase":"open"}))).await.unwrap(),
                        "view.action" if req["p"]["action"] == "send" => {
                            // Reply carries an unresolvable delta base AND a `bots.say` command in `cmds`
                            let p = &req["p"];
                            let cmd_text = json!({"id": 42, "m": "bots.say", "p": {"bot": "b1", "text": "hello after delta err", "msg": "m-42"}}).to_string(); // i18n-ok: test
                            let msg = json!({
                                "t": "reply",
                                "id": req["id"],
                                "ok": true,
                                "result": {
                                    "version": 1,
                                    "hub": srv_hub,
                                    "generation": "1",
                                    "epoch": "e1",
                                    "requestRevision": p["requestRevision"],
                                    "target": p["target"],
                                    "viewId": "v1",
                                    "cmds": [{"type": "send", "hub": srv_hub, "text": cmd_text}],
                                    "viewDelta": {"version": 1, "token": p["requestRevision"].to_string(), "base": "evicted-base", "ops": []}
                                }
                            });
                            ws.send(Message::Text(msg.to_string().into())).await.unwrap();
                        }
                        "bots.say" => {
                            saw_bots_say = true;
                            assert_eq!(req["p"]["msg"], "m-42");
                            ws.send(Message::Text(json!({"t":"reply","id":req["id"],"ok":true}).to_string().into())).await.unwrap();
                        }
                        "view.update" => {
                            ws.send(view_reply(&req, &srv_hub, json!({"phase":"recovered"}))).await.unwrap();
                            if saw_bots_say { break; }
                        }
                        _ => {}
                    }
                }
                assert!(saw_bots_say, "bots.say must be dispatched even when viewDelta fails with unknown base"); // i18n-ok: test
                while let Some(Ok(_)) = ws.next().await {}
            });
            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });

            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "open");
            cmd_tx.send(Command::Send("hello after delta err".into())).await.unwrap(); // i18n-ok: test
            use crate::screens::unsent::{Item, Unsent, TAG};
            let mut saw_accepted = false;
            let mut saw_recovered = false;
            while !(saw_accepted && saw_recovered) {
                match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.unwrap().unwrap() {
                    // the window's part, as in main.rs: its list of unsent messages sends the finished request, under its id
                    Event::Data("unsent", v) => { let i: Item = serde_json::from_value(v).unwrap(); cmd_tx.send(Command::Ask(Unsent::method(&i).into(), Unsent::request(&i), TAG)).await.unwrap(); }
                    Event::Answer(TAG, r) => { assert_eq!(r["ok"], true); saw_accepted = true; }
                    Event::Picture(p, _) if p["shown"]["phase"] == "recovered" => { saw_recovered = true; }
                    _ => {}
                }
            }
            drop(cmd_tx);
            assert!(matches!(sess.await.unwrap().unwrap(), SessionEnd::Quit));
            server.await.unwrap();
        });
    }
    /// Fork thread: the press answers with the hub's request (`cmds`), whose reply names the fork. The window is told that id (`created`), or that none was made.
    #[test] fn a_forks_reply_tells_the_window_the_new_thread() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (reply, tag, want) in [(json!({"ok":true,"result":{"thread":"t9"}}), "created", json!("t9")), (json!({"ok":true,"thread":"t9"}), "created", json!("t9")), (json!({"ok":false,"error":"no such thread"}), "make-refused", Value::Null)] { // i18n-ok: test
            rt.block_on(async {
                let tok = TempToken::new("fork-made");
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let at = listener.local_addr().unwrap(); let srv_hub = format!("http://{at}");
                let server = tokio::spawn(async move {
                    let (tcp, _) = listener.accept().await.unwrap();
                    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                    ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                    while let Some(req) = next_req(&mut ws).await {
                        let out = match req["m"].as_str().unwrap_or("") {
                            "view.action" if req["p"]["action"] == "fork" => {
                                let p = &req["p"]; let text = json!({"id":42,"m":"thread.fork","p":{"thread":"t1"}}).to_string();
                                Message::Text(json!({"t":"reply","id":req["id"],"ok":true,"result":{"version":1,"hub":srv_hub,"generation":"1","epoch":"e1","requestRevision":p["requestRevision"],"target":p["target"],"viewId":"v1","session":p["session"],"shown":{"phase":"open"},"cmds":[{"type":"send","hub":srv_hub,"text":text}]}}).to_string().into())
                            }
                            "thread.fork" => { let mut r = reply.clone(); r["t"] = json!("reply"); r["id"] = req["id"].clone(); Message::Text(r.to_string().into()) }
                            "view.open" | "view.update" => view_reply(&req, &srv_hub, json!({"phase":"open"})),
                            _ => continue,
                        };
                        if ws.send(out).await.is_err() { break }
                    }
                });
                let mut cfg = test_config(); cfg.hub = format!("ws://{at}"); cfg.token_file = tok.0.clone();
                let mut v = View::fresh(&cfg);
                let (cmd_tx, mut cmd_rx) = mpsc::channel(32); let (ev_tx, ev_rx) = async_channel::unbounded(); let mut queued = VecDeque::new();
                let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });
                next_picture(&ev_rx).await;
                cmd_tx.send(Command::Action("fork".into(), "t1".into())).await.unwrap();
                let mut got = None;
                while got.is_none() { match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.expect(tag) { Ok(Event::Data(t, v)) if t == "created" || t == "make-refused" => got = Some((t, v)), Ok(_) => {}, Err(_) => break } }
                drop(cmd_tx); let end = sess.await.unwrap(); server.abort();
                assert_eq!(got, Some((tag, want)), "{:?}", end.err());
            });
        }
    }
    /// A hub that greets and then says nothing is said to be silent after five seconds, counted, and its next word takes that back.
    #[test] fn a_hub_gone_silent_is_said_and_taken_back_with_its_next_word() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("gone-silent"); let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut cfg = test_config(); cfg.hub = format!("ws://{}", listener.local_addr().unwrap()); cfg.token_file = tok.0.clone();
            let (_tx, rx) = connect(cfg);
            let mut ws = loop { let (tcp, _) = listener.accept().await.unwrap(); if let Ok(ws) = tokio_tungstenite::accept_async(tcp).await { break ws } };
            ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
            // (not read from here on: the first heartbeat and the view asked for stay unanswered)
            let next = || async { loop { if let Event::Silent(s) = rx.recv().await.unwrap() { break s } } };
            let began = std::time::Instant::now();
            for secs in [5, 6] { assert_eq!(tokio::time::timeout(Duration::from_secs(9), next()).await.unwrap(), Some(secs)); }
            assert!(began.elapsed() >= Duration::from_secs(5), "{:?}", began.elapsed());
            ws.send(Message::Text(json!({"t":"hb"}).to_string().into())).await.unwrap();
            loop { match tokio::time::timeout(Duration::from_secs(3), next()).await.unwrap() { None => break, Some(s) => assert!(s < 9) } }
        });
    }
    /// Beside a connection gone silent a second one is opened. The old one speaks before that is through the door: it goes on and the second is dropped. It
    /// stays silent: the session goes on with the second, and only then the old one is closed.
    type Ws = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
    fn hello() -> Message { Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1","busy":1}).to_string().into()) }
    /// Answers all the window asks, until it asks for nothing more.
    async fn settle(ws: &mut Ws, srv_hub: &str) {
        while let Ok(Some(req)) = tokio::time::timeout(Duration::from_millis(800), next_req(ws)).await {
            let view = req["m"].as_str().is_some_and(|m| m.starts_with("view."));
            let r = if view { view_reply(&req, srv_hub, json!({})) } else { Message::Text(json!({"t":"reply","id":req["id"],"ok":true,"result":{}}).to_string().into()) };
            ws.send(r).await.unwrap();
        }
    }
    /// A window on a stand-in hub that looks far away, with nothing unanswered.
    async fn far_window(name: &str) -> (TempToken, tokio::net::TcpListener, String, mpsc::Sender<Command>, Ws) {
        // (this computer by a name the window takes for another machine's: beside its own hub it opens none. Windows does not resolve 127.1; a Mac has no 127.0.0.2)
        let (own, far) = if cfg!(windows) { ("127.0.0.2:0", "127.0.0.2") } else { ("127.0.0.1:0", "127.1") };
        let tok = TempToken::new(name); let listener = tokio::net::TcpListener::bind(own).await.unwrap(); // i18n-ok: test
        let mut cfg = test_config(); cfg.hub = format!("ws://{far}:{}", listener.local_addr().unwrap().port()); cfg.token_file = tok.0.clone(); // i18n-ok: test
        let srv_hub = cfg.hub.replacen("ws", "http", 1); let (tx, rx) = connect(cfg); tokio::spawn(async move { while rx.recv().await.is_ok() {} });
        let (tcp, _) = tokio::time::timeout(Duration::from_secs(20), listener.accept()).await.expect("the window does not connect").unwrap(); let mut old = tokio_tungstenite::accept_async(tcp).await.unwrap();
        old.send(hello()).await.unwrap(); settle(&mut old, &srv_hub).await;
        (tok, listener, srv_hub, tx, old)
    }
    async fn second_try(l: &tokio::net::TcpListener) -> tokio::net::TcpStream { tokio::time::timeout(Duration::from_secs(25), l.accept()).await.expect("no second connection").unwrap().0 }
    /// The window ends this connection within `secs`.
    async fn ends(ws: &mut Ws, secs: u64) { tokio::time::timeout(Duration::from_secs(secs), async { while let Some(Ok(_)) = ws.next().await {} }).await.expect("not closed"); }
    fn message() -> Command { Command::Ask("turn.start".into(), json!({}), crate::screens::unsent::TAG) }
    #[test] fn a_second_connection_takes_over_only_from_one_that_stays_silent() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let (_tok, listener, srv_hub, tx, mut old) = far_window("second").await; // i18n-ok: test
            // the hub is heard on the old one while the second is opened: that one is dropped
            tx.send(message()).await.unwrap(); let mut tcp = second_try(&listener).await;
            old.send(Message::Text(json!({"t":"hb"}).to_string().into())).await.unwrap();
            use tokio::io::AsyncReadExt; let mut all = vec![];
            let _ = tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut all)).await.expect("the second one is not dropped"); // i18n-ok: test
            settle(&mut old, &srv_hub).await;
            // it stays silent, and the second is greeted: the session goes on there
            tx.send(message()).await.unwrap(); let mut new = tokio_tungstenite::accept_async(second_try(&listener).await).await.unwrap(); new.send(hello()).await.unwrap();
            assert_eq!(next_req(&mut new).await.unwrap()["m"], "view.open", "the session goes on with the second"); // i18n-ok: test
            ends(&mut old, 3).await;
        });
    }
    #[test] fn a_second_connection_without_a_hubs_greeting_takes_nothing_over() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let (_tok, listener, srv_hub, tx, mut old) = far_window("ungreeted").await; // i18n-ok: test
            tx.send(message()).await.unwrap();
            // a proxy with no hub behind it: the socket opens and nothing is said
            let mut mute = tokio_tungstenite::accept_async(second_try(&listener).await).await.unwrap(); let opened = std::time::Instant::now();
            ends(&mut mute, 8).await; assert!(opened.elapsed() >= Duration::from_secs(4), "given up after its five seconds: {:?}", opened.elapsed()); // i18n-ok: test
            // something that is no view's greeting
            let mut wrong = tokio_tungstenite::accept_async(second_try(&listener).await).await.unwrap();
            wrong.send(Message::Text(json!({"t":"view","version":2,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap(); ends(&mut wrong, 3).await;
            // the first is still the session's: the message is on it, and what is asked next goes there
            assert_eq!(next_req(&mut old).await.unwrap()["m"], "turn.start");
            settle(&mut old, &srv_hub).await; tx.send(Command::Select("t2".into())).await.unwrap();
            let req = next_req(&mut old).await.unwrap(); assert_eq!((&req["m"], &req["p"]["target"]["id"]), (&json!("view.open"), &json!("t2")));
        });
    }
    #[test] fn a_press_is_never_given_up_for_a_second_connection() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        // None: no try within 24 s (longer than the wait for an older hub, shorter than the 35 s after which the old one is given up)
        async fn tried(name: &str, presses: Vec<Command>, first: bool) -> Option<f64> {
            use tokio::io::AsyncReadExt;
            let (_tok, listener, _, tx, _old) = far_window(name).await; let asked = tokio::time::Instant::now();
            if first {
                tx.send(message()).await.unwrap(); let mut tcp = second_try(&listener).await; let mut all = vec![];
                for p in presses { tx.send(p).await.unwrap(); }
                let _ = tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut all)).await.expect("the try that ran is not dropped"); // i18n-ok: test
            } else { for p in presses { tx.send(p).await.unwrap(); } }
            tokio::time::timeout_at(asked + Duration::from_secs(24), listener.accept()).await.ok().map(|_| asked.elapsed().as_secs_f64())
        }
        rt.block_on(async {
            let allow = || Command::Rpc("approval.cards.act".into(), crate::screens::settings::Secret(json!({})), "tag"); // i18n-ok: test
            let stop = || Command::Action("stop".into(), String::new());
            let (word, action, rpc, meanwhile, unopened) = tokio::join!(tried("w-message", vec![message()], false), tried("w-action", vec![stop()], false), // i18n-ok: test
                tried("w-rpc", vec![allow()], false), tried("w-meanwhile", vec![allow()], true), // i18n-ok: test
                tried("w-unopened", vec![Command::Select("t2".into()), stop()], false)); // i18n-ok: test
            assert!(word.is_some_and(|s| (7.5..12.0).contains(&s)), "{word:?}");
            assert_eq!((action, rpc, meanwhile, unopened), (None, None, None, None));
        });
    }
    /// How a line of the stand-in hub ends: before its greeting (503, still starting), before it answered the view, after so many presses were read, or once all is still.
    #[derive(Clone, Copy)] enum Ends { Starting, Early, After(usize), Quiet }
    /// The hub goes away with t1 open, `presses` are made, then it comes back for these `lines`. What it was asked on each, and what the person was told.
    fn pressed_away(presses: Vec<Command>, lines: Vec<Ends>) -> (Vec<Vec<Value>>, Vec<String>) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("pressed-away");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let at = listener.local_addr().unwrap(); let srv_hub = format!("http://{at}");
            async fn greet(l: &tokio::net::TcpListener) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
                let mut ws = loop { let (tcp, _) = l.accept().await.unwrap(); if let Ok(ws) = tokio_tungstenite::accept_async(tcp).await { break ws } }; // (else another program's look at the port)
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap(); ws
            }
            let mut cfg = test_config(); cfg.hub = format!("ws://{at}"); cfg.token_file = tok.0.clone();
            let (tx, rx) = connect(cfg);
            let (down_tx, down_rx) = async_channel::bounded(1);
            let told = tokio::spawn(async move {
                let mut said = vec![];
                while let Ok(e) = rx.recv().await {
                    match e {
                        Event::Error(_) => { let _ = down_tx.try_send(()); }
                        Event::Refused(t) | Event::Note(t) => said.push(t),
                        Event::Data("press-lost", t) => said.push(t.as_str().unwrap().into()),
                        _ => {}
                    }
                }
                said
            });
            tx.send(Command::Select("t1".into())).await.unwrap();
            let mut ws = greet(&listener).await;
            loop {
                let req = next_req(&mut ws).await.unwrap(); if req["m"] != "view.open" { continue }
                ws.send(view_reply(&req, &srv_hub, json!({"thread": {"id": req["p"]["target"]["id"]}}))).await.unwrap();
                if req["p"]["target"]["id"] == "t1" { break }
            }
            drop(ws); drop(listener);
            // The client can still be sending on the old socket after the server
            // has dropped it. Issue the offline presses only once it reports the break.
            tokio::time::timeout(Duration::from_secs(5), down_rx.recv()).await.unwrap().unwrap();
            for p in presses { tx.try_send(p).expect("the window's own channel is full"); tokio::time::sleep(Duration::from_millis(1)).await; } // i18n-ok: test
            let listener = tokio::net::TcpListener::bind(at).await.unwrap(); let mut all = vec![];
            for end in lines {
                if let Ends::Starting = end {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let (mut tcp, _) = listener.accept().await.unwrap(); let _ = tcp.read(&mut [0u8; 4096]).await;
                    tcp.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n").await.unwrap(); continue // i18n-ok: test
                }
                let mut ws = greet(&listener).await; let mut got: Vec<Value> = vec![];
                while let Ok(Some(req)) = tokio::time::timeout(Duration::from_millis(1500), next_req(&mut ws)).await {
                    if !req["m"].as_str().is_some_and(|m| m.starts_with("view.")) { continue }
                    got.push(req.clone());
                    // (every press is in the window's hands before the first view is answered, or the line breaks)
                    if got.len() == 1 { tokio::time::sleep(Duration::from_millis(300)).await; if let Ends::Early = end { break } }
                    if matches!(end, Ends::After(n) if actions(&got).len() >= n) { break }
                    if ws.send(view_reply(&req, &srv_hub, json!({"thread": {"id": req["p"]["target"]["id"]}}))).await.is_err() { break }
                }
                all.push(got);
            }
            drop(tx); (all, told.await.unwrap())
        })
    }
    /// The presses among `got`: the thread of the view each went to, and its value.
    fn actions(got: &[Value]) -> Vec<String> {
        got.iter().filter(|r| r["m"] == "view.action").map(|r| format!("{} {}", r["p"]["target"]["id"].as_str().unwrap_or(""), r["p"]["value"].as_str().unwrap_or(""))).collect()
    }
    fn act(action: &str, value: &str) -> Command { Command::Action(action.into(), value.into()) }
    fn settings(n: usize) -> Vec<Command> { (0..n).map(|i| act("setting", &format!("k{i}=1"))).collect() }
    fn mixed() -> Vec<Command> {
        vec![act("setting", "a=1"), Command::Draft("one".into()), press("t1", "revert", "confirm"), act("interrupt", "t1"), Command::Draft("two".into()), Command::Select("t2".into()), act("row-delete", "t3"),
            Command::Draft("three".into()), act("row-pin", "t4"), act("todo-check", "5"), Command::Select("t1".into()), Command::Draft("four".into()), act("setting", "b=1")]
    }
    #[test] fn of_300_presses_with_the_hub_away_each_is_done_once_or_said() {
        let (got, said) = pressed_away(settings(300), vec![Ends::Quiet]);
        assert_eq!(actions(&got[0]), (0..256).map(|i| format!("t1 k{i}=1")).collect::<Vec<_>>()); assert_eq!(said, vec![crate::i18n::t("gpui.press.away"); 44]); // i18n-ok: test
    }
    /// A hub that restarts, and two lines that break before the view is there: every setting is done, once, in order, and there is nothing to say.
    #[test] fn presses_outlive_a_hub_that_restarts_and_lines_that_break_before_the_view() {
        let (got, said) = pressed_away(settings(100), vec![Ends::Starting, Ends::Early, Ends::Early, Ends::Quiet]);
        assert_eq!(actions(&got.concat()), (0..100).map(|i| format!("t1 k{i}=1")).collect::<Vec<_>>()); assert_eq!(said, [""; 0]); // i18n-ok: test
    }
    /// What the hub has read is never sent again, answered or not.
    #[test] fn a_line_that_breaks_while_presses_go_repeats_none() {
        let (got, _) = pressed_away(settings(100), vec![Ends::After(20), Ends::Quiet]);
        let all = actions(&got.concat()); assert!(all.len() >= 20 && all.iter().collect::<BTreeSet<_>>().len() == all.len(), "{all:?}");
    }
    /// One ordinary break: the hub is asked the same, in the same order, as before `presses.rs` was there (this list was taken from that window). A Stop, a
    /// revert and a delete pressed while it was away still go.
    #[test] fn after_one_break_the_hub_is_asked_what_it_always_was() {
        let (got, said) = pressed_away(mixed(), vec![Ends::Quiet]);
        let asked: Vec<String> = got[0].iter().map(|r| { let p = &r["p"]; format!("{} {} {} {} of={} draft={}", r["m"].as_str().unwrap(), p["target"]["id"].as_str().unwrap(), p["action"].as_str().unwrap_or("-"), p["value"].as_str().unwrap_or("-"), p["of"].as_str().unwrap_or("-"), p["session"]["drafts"][p["target"]["id"].as_str().unwrap()].as_str().unwrap_or("-")) }).collect(); // i18n-ok: test
        assert_eq!(asked, ["view.open t1 - - of=- draft=-", "view.open t2 - - of=- draft=-", "view.open t1 - - of=- draft=two", "view.action t1 setting a=1 of=- draft=two", "view.action t1 revert confirm of=t1 draft=two", "view.action t1 interrupt t1 of=- draft=two", "view.action t1 row-delete t3 of=- draft=two", "view.action t1 row-pin t4 of=- draft=two", "view.action t1 todo-check 5 of=- draft=two", "view.action t1 setting b=1 of=- draft=two"]); // i18n-ok: test
        assert_eq!(said, [""; 0]);
    }
    /// A second break before the view: what names its own thread is done once, on that one; what was for that moment or for the thread on show is not done, and that is said.
    #[test] fn after_a_second_break_only_what_names_its_own_thread_is_done_and_the_rest_is_said() {
        let (got, said) = pressed_away(mixed(), vec![Ends::Early, Ends::Quiet]);
        assert_eq!(actions(&got.concat()), ["t1 a=1", "t1 t4", "t1 b=1"]); assert_eq!(said, [crate::i18n::t("gpui.press.away")]);
    }
    /// Revert pressed on A while its view is not open, then B opened: the press goes out in B's view and still says it was for A, which the hub
    /// refuses (present/screen.rs `a_press_for_another_thread_changes_nothing_and_says_so`).
    #[test] fn a_press_that_waited_still_names_its_thread() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("press-thread");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap(); let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut pressed = vec![];
                while pressed.len() < 2 {
                    let Some(req) = next_req(&mut ws).await else { break };
                    let p = &req["p"];
                    // A's view never opens: only the one the person went to does
                    if p["target"]["id"] != "b" { continue }
                    if req["m"] == "view.action" { pressed.push(json!([p["action"], p["value"], p["of"]])); }
                    if req["m"].as_str().is_some_and(|m| m.starts_with("view.")) { ws.send(view_reply(&req, &srv_hub, json!({"thread": {"id": "b"}}))).await.unwrap(); }
                }
                pressed
            });
            let mut cfg = test_config(); cfg.hub = format!("ws://127.0.0.1:{port}"); cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg); v.target = json!({"kind":"thread","id":"a"}); let mut queued = VecDeque::new();
            let (cmd_tx, mut cmd_rx) = mpsc::channel(8); let (ev_tx, _ev_rx) = async_channel::unbounded();
            for c in [press("a", "revert", "confirm"), Command::Select("b".into()), Command::Action("view".into(), "diff".into())] { cmd_tx.send(c).await.unwrap(); }
            let _ = session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await;
            assert_eq!(server.await.unwrap(), [json!(["revert", "confirm", "a"]), json!(["view", "diff", null])]); // i18n-ok: test
            drop(cmd_tx);
        });
    }
    /// A picture above the box when the line drops: the next connection, which knows of none, is told of it before the message that waited goes out,
    /// again when it refuses the first time, and the window is told which one stays drawn meanwhile. The same when the window was on another hub
    /// in between (`Back::Moved`), and has a new view of this one, and when it was closed and started again (`Back::Started`).
    #[test] fn a_picture_above_the_box_outlives_the_connection() { picture_outlives(Back::Line) }
    #[test] fn a_picture_above_the_box_is_there_again_when_the_window_comes_back_to_its_hub() { picture_outlives(Back::Moved) }
    #[test] fn a_picture_above_the_box_is_there_again_after_a_restart() { picture_outlives(Back::Started) }
    #[derive(PartialEq)] enum Back { Line, Moved, Started }
    fn picture_outlives(back: Back) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("attach-again");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let reply = |req: &Value, listed: &str| {
                    let Message::Text(t) = view_reply(req, &srv_hub, json!({"thread": {"id": "t1"}})) else { panic!() };
                    let mut v: Value = serde_json::from_str(&t).unwrap(); v["result"]["session"]["drafts"] = json!({"@att:t1": listed});
                    Message::Text(v.to_string().into())
                };
                let greet = || Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into());
                let (tcp, _) = listener.accept().await.unwrap(); let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap(); ws.send(greet()).await.unwrap();
                loop {
                    let req = next_req(&mut ws).await.unwrap(); let end = req["p"]["action"] == "attach-end";
                    if req["m"].as_str().is_some_and(|m| m.starts_with("view.")) { ws.send(reply(&req, if end { "/a.png" } else { "" })).await.unwrap(); }
                    if end { break }
                }
                drop(ws);
                let (tcp, _) = listener.accept().await.unwrap(); let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap(); ws.send(greet()).await.unwrap();
                let mut asked = Vec::new();
                while asked.last().is_none_or(|a| a != "send") {
                    let req = next_req(&mut ws).await.unwrap();
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => { asked.push("open".to_string()); ws.send(reply(&req, "")).await.unwrap() }
                        "view.action" => {
                            let action = req["p"]["action"].as_str().unwrap().to_string();
                            if action == "attach-end" { assert_eq!(serde_json::from_str::<Value>(req["p"]["value"].as_str().unwrap()).unwrap(), json!({"attached":"/a.png","thread":"t1"})); }
                            let first = action == "attach-end" && !asked.contains(&action); asked.push(action);
                            ws.send(if first { Message::Text(json!({"t":"reply","id":req["id"],"ok":false,"error":{"code":"STALE_VIEW"}}).to_string().into()) } else { reply(&req, "/a.png") }).await.unwrap(); // i18n-ok: test
                        }
                        "view.update" => ws.send(reply(&req, "/a.png")).await.unwrap(),
                        _ => {}
                    }
                }
                assert_eq!(asked, ["open", "attach-end", "open", "attach-end", "send"]);
            });
            let mut cfg = test_config(); cfg.hub = format!("ws://127.0.0.1:{port}"); cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg); let mut queued = VecDeque::new();
            let dir = crate::tmp::dir("files-again"); let kept = dir.join(crate::screens::waiting_files::NAME);
            if back == Back::Started { v.stand(kept.clone(), None); }
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32); let (ev_tx, ev_rx) = async_channel::unbounded();
            cmd_tx.send(Command::Action("attach-end".into(), json!({"attached":"/a.png","thread":"t1"}).to_string())).await.unwrap();
            assert!(session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await.is_err(), "the hub hung up"); // i18n-ok: test
            while ev_rx.try_recv().is_ok() {}
            match back {
                Back::Line => v.reset_connection(),
                Back::Moved => { let left = v.left(); v = View::fresh(&cfg); v.stand_on(Some(&left)); }
                // all the window knows is on the disk
                Back::Started => { drop(v); crate::screens::waiting_files::release(&kept); v = View::fresh(&cfg); v.stand(kept.clone(), None); assert_eq!(v.files_changed(), Some(json!({"t1": ["/a.png"]})), "the window has it before the hub answers"); } // i18n-ok: test
            }
            queued.push_back(Command::Send("look".into())); // i18n-ok: test
            let _ = session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await;
            server.await.unwrap(); drop(cmd_tx);
            let pictures: Vec<Value> = std::iter::from_fn(|| ev_rx.try_recv().ok()).filter_map(|e| if let Event::Picture(p, _) = e { Some(p["attachAgain"].clone()) } else { None }).collect();
            assert_eq!(pictures[0], json!(["/a.png"]), "stays drawn until it is listed"); // i18n-ok: test
            assert_eq!(pictures[2], Value::Null, "listed: the hub's word counts again"); // i18n-ok: test
        });
    }
    /// A restart that did not come about (another window is open, the program could not be started): the window lives on, and its list with it.
    #[test] fn a_window_that_did_not_end_after_all_goes_on_keeping_its_list() {
        use crate::screens::waiting_files as files;
        let dir = crate::tmp::dir("files-stay"); let f = dir.join(files::NAME); let mut v = View::fresh(&test_config()); v.stand(f.clone(), None);
        let put = |v: &mut View, l: &str| { v.session["drafts"]["@att:t1"] = json!(l); v.files_changed() };
        let on_disk = || { let now = files::read(&f); json!(now) }; // (close has waited for the disk)
        put(&mut v, "/sent.png"); files::close_one(&f); assert_eq!(on_disk(), json!([["t1", ["/sent.png"]]]));
        // ending: the list is the next window's, and this one says what it draws but writes nothing
        assert_eq!(put(&mut v, "/later.png"), Some(json!({"t1": ["/later.png"]}))); files::close_one(&f); assert_eq!(on_disk(), json!([["t1", ["/sent.png"]]]));
        files::stay_one(&f); assert_eq!(v.files_changed(), None, "the window knows already"); files::close_one(&f); // i18n-ok: test
        assert_eq!(on_disk(), json!([["t1", ["/later.png"]]]), "what stands now, without another change"); // i18n-ok: test
        // another window took it in between: it stays that one's, until it closes; what this one wrote before is not left over from it
        let other = std::fs::File::create(f.with_extension("lock")).unwrap(); other.try_lock().unwrap(); files::stay_one(&f); // the other process
        put(&mut v, "/third.png"); files::close_one(&f); assert_eq!(on_disk(), json!([["t1", ["/later.png"]]]));
        std::fs::write(&f, r#"{"t1":["/later.png"],"t2":["/theirs.png"]}"#).unwrap(); other.unlock().unwrap(); // i18n-ok: test
        put(&mut v, "/fourth.png"); assert!(files::ours(&f), "it has the list again"); files::release(&f); // i18n-ok: test
        let mut all = files::read(&f); all.sort(); assert_eq!(json!(all), json!([["t1", ["/fourth.png"]], ["t2", ["/theirs.png"]]])); // i18n-ok: test
    }
    /// A move from A to B is on, and the person picks C: what waits on A is not kept as B's.
    #[test] fn a_hub_picked_during_a_move_leaves_nothing_of_the_first_with_the_second() {
        let mut cfg = test_config(); cfg.hub = "ws://10.0.0.1:3799".into(); let mut a = View::fresh(&cfg);
        a.session["drafts"]["@att:ta"] = json!("/a.png");
        let b = json!({"target": {"kind": "thread", "id": "tb"}}); let mut saved: HashMap<String, Value> = [("ws://10.0.0.2:3799".to_string(), b.clone())].into();
        a.leave("ws://10.0.0.2:3799", &mut saved); a.leave("", &mut saved);
        assert_eq!((saved.len(), &saved["ws://10.0.0.2:3799"]), (1, &b));
        a.leave("ws://10.0.0.1:3799", &mut saved); assert_eq!(saved["ws://10.0.0.1:3799"], a.left());
    }
    /// Two windows on one home: a picture stands above the box of the one it was put in, and the other's list, empty or not, leaves it on the disk.
    #[test] fn a_second_window_neither_draws_nor_drops_what_waits_in_the_first() {
        use crate::screens::waiting_files as files;
        let dir = crate::tmp::dir("files-two"); let f = dir.join(files::NAME); let cfg = test_config();
        let first = std::fs::File::create(f.with_extension("lock")).unwrap(); first.try_lock().unwrap(); // the other process
        std::fs::write(&f, r#"{"t1":["/a.png"]}"#).unwrap(); // i18n-ok: test
        let on_disk = || { let mut all = files::read(&f); all.sort(); json!(all) };
        let mut v = View::fresh(&cfg); v.stand(f.clone(), None);
        assert_eq!(v.files_changed(), Some(json!({}))); assert!(v.ends.open().is_empty(), "no hub is told of it from here"); // i18n-ok: test
        v.session["drafts"]["@att:t2"] = json!("/b.png"); assert_eq!(v.files_changed(), Some(json!({"t2": ["/b.png"]})));
        assert_eq!(on_disk(), json!([["t1", ["/a.png"]]]));
        first.unlock().unwrap(); assert_eq!(v.files_changed(), None);
        v.session["drafts"]["@att:t2"] = json!("/b.png\n/c.png"); assert_eq!(v.files_changed(), Some(json!({"t2": ["/b.png", "/c.png"]})), "the first one's is not drawn here"); // i18n-ok: test
        files::release(&f); assert_eq!(on_disk(), json!([["t1", ["/a.png"]], ["t2", ["/b.png", "/c.png"]]])); // i18n-ok: test
        let mut next = View::fresh(&cfg); next.stand(f.clone(), None); assert_eq!(next.ends.open().len(), 3); files::release(&f);
    }
    /// The page's own watch (a Mech part's), one in a view's reply, and one in a reply whose picture cannot be read: all ask for places.
    #[test] fn every_watch_asks_for_equal_parts_once() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("watch-places");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");
            let server = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                ws.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let cmd = |id: u64, m: &str| json!([{"type":"send","hub":srv_hub,"text":json!({"id":id,"m":m,"p":{"kind":"3d","path":"a.step"}}).to_string()}]);
                let mut asked = vec![];
                while asked.len() < 3 {
                    let Some(req) = next_req(&mut ws).await else { break };
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => ws.send(view_reply(&req, &srv_hub, json!({"phase":"open"}))).await.unwrap(),
                        "view.action" => {
                            let p = &req["p"];
                            let msg = json!({"t":"reply","id":req["id"],"ok":true,"result":{"version":1,"hub":srv_hub,"generation":"1","epoch":"e1","requestRevision":p["requestRevision"],"target":p["target"],"viewId":"v1",
                                "cmds":cmd(42, "kicad.watch"),"viewDelta":{"version":1,"token":p["requestRevision"].to_string(),"base":"evicted-base","ops":[]}}});
                            ws.send(Message::Text(msg.to_string().into())).await.unwrap();
                        }
                        "view.update" => {
                            let Message::Text(t) = view_reply(&req, &srv_hub, json!({"phase":"after"})) else { panic!() };
                            let mut r: Value = serde_json::from_str(&t).unwrap(); r["result"]["cmds"] = cmd(43, "kicad.watch.set");
                            ws.send(Message::Text(r.to_string().into())).await.unwrap();
                        }
                        m if m.starts_with("kicad.watch") => asked.push((m.to_string(), req["p"]["places"].clone())),
                        _ => assert!(req["p"].get("places").is_none(), "{req}"),
                    }
                }
                asked
            });
            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let mut v = View::fresh(&cfg);
            let (cmd_tx, mut cmd_rx) = mpsc::channel(32);
            let (ev_tx, ev_rx) = async_channel::unbounded();
            let mut queued = VecDeque::new();
            let sess = tokio::spawn(async move { session(&cfg, &mut cmd_rx, &mut queued, &ev_tx, &mut v, None).await });
            assert_eq!(next_picture(&ev_rx).await["shown"]["phase"], "open");
            cmd_tx.send(Command::Rpc("kicad.watch".into(), crate::screens::settings::Secret(json!({"kind":"3d","path":"a.step"})), "watch")).await.unwrap();
            // a window that closes waits for this: what it said before is written by then
            let (done, written) = std::sync::mpsc::channel(); cmd_tx.send(Command::Bye(done)).await.unwrap();
            tokio::task::spawn_blocking(move || written.recv_timeout(Duration::from_secs(5))).await.unwrap().unwrap();
            cmd_tx.send(Command::Send("go".into())).await.unwrap(); // i18n-ok: test
            let asked = tokio::time::timeout(Duration::from_secs(10), server).await.unwrap().unwrap();
            assert_eq!(asked, [("kicad.watch".to_string(), json!(true)), ("kicad.watch".to_string(), json!(true)), ("kicad.watch.set".to_string(), json!(true))]);
            drop(cmd_tx); let _ = sess.await.unwrap();
        });
    }
    /// The page on show is followed again on every new connection: the session goes out without the marks of the one that ended (@view.at is what the hub goes by).
    #[test] fn a_new_connection_does_not_say_it_follows_what_the_last_one_did() {
        let mut v = View::fresh(&test_config());
        v.session["sel"] = json!("t1"); v.session["drafts"] = json!({"@view:t1":"board","@view.on":"t1","@view.at":"0|/p|","t1":"typed"}); // i18n-ok: test
        let sent = |v: &mut View| v.request("view.open", json!({}))["p"]["session"]["drafts"].clone(); // i18n-ok: test
        assert_eq!(sent(&mut v)["@view.on"], "t1"); // i18n-ok: test
        v.reset_connection();
        assert_eq!(sent(&mut v), json!({"@view:t1":"board","t1":"typed"}), "what is open and what was typed stay"); // i18n-ok: test
    }
    /// A watch that ends its connection each time is asked for three times, then once a minute; what a person opens is asked for at once.
    #[test] fn a_watch_that_ends_every_connection_is_not_a_loop() {
        let t0 = std::time::Instant::now(); let at = |s: u64| t0 + Duration::from_secs(s);
        let mark = json!({"drafts":{"@view.at":"0|/p|"}}); // i18n-ok: test
        let held = |n: u64| Some(Held { request: json!(n), thread: json!("t1"), mark: json!("0|/p|"), tiles: None }); // i18n-ok: test
        let mut f = Follow { shown: json!("t1"), ..Default::default() }; // i18n-ok: test
        assert!(!f.waits(true)); f.lost(at(0)); assert_eq!(f.quick, 0, "nothing was asked for: a plain reconnect"); // i18n-ok: test
        for k in 0..FOLLOW_TRIES as u64 { assert!(!f.waits(true), "try {k}"); f.asked = Some(at(10 * k)); f.lost(at(10 * k + 5)); } // i18n-ok: test
        assert!(f.waits(true)); f.held = held(1);
        assert!(!f.waits(true) && !f.waits(false), "a page opened after the first picture"); // i18n-ok: test
        assert_eq!(f.due(Some(at(30)), at(89), &mark), None); f.lost(at(89));
        assert!(f.waits(true), "lost without having asked: still not"); f.held = held(2); // i18n-ok: test
        assert_eq!(f.due(Some(at(90)), at(150), &mark), held(2), "a connection that stood a minute asks"); assert_eq!(f.due(Some(at(90)), at(300), &mark), None, "once"); // i18n-ok: test
        f.lost(at(155)); assert!(f.waits(true), "that ended it too: not at once"); f.held = held(3); // i18n-ok: test
        assert!(f.due(Some(at(160)), at(220), &mark).is_some()); f.lost(at(280)); assert!(!f.waits(true), "it held: from here on as always"); // i18n-ok: test
    }
    /// A watch that waits says nothing of itself: a layout's tiles are bound to it when it goes out. A page left meanwhile, by whatever way, is not asked for;
    /// one the person opens goes out at once and ends the wait, also when the picture it came with was not drawn.
    #[test] fn a_watch_that_waits_is_told_when_it_goes_out_and_dropped_with_its_page() {
        let (mut dock, mut announce) = (None, false); let mut v = View::fresh(&test_config()); let old = std::time::Instant::now().checked_sub(FOLLOW_PROVED).unwrap(); let now = std::time::Instant::now;
        let set = || json!({"id":7,"m":"kicad.watch.set","p":{"root":"/p","sources":[{"tile":"a","kind":"board","path":""}]}}); // i18n-ok: test
        let one = || json!({"id":8,"m":"kicad.watch","p":{"kind":"board","root":"/q","path":""}}); // i18n-ok: test
        let thread = json!({"id":"t1","viewer":{"tiles":{"a":{"kind":"board"}}}});
        let at = |at: &str| json!({"drafts":{"@view:t1":"board","@view.at":at}}); let here = at("0|/p|\u{0}set"); v.session = here.clone(); v.follow.shown = json!("t1"); // i18n-ok: test
        assert!(!v.follow(&mut set(), true, Some(&thread), &mut dock, &mut announce));
        assert!(dock.is_none() && !announce && v.follow.asked.is_none(), "nothing is said to be on its way"); // i18n-ok: test
        let Held { mut request, tiles, .. } = v.follow.due(Some(old), now(), &here).unwrap(); v.followed(&mut request, tiles, &mut dock, &mut announce);
        assert_eq!(request["p"]["places"], true, "one that waited asks for equal parts once too"); // i18n-ok: test
        assert_eq!(request["p"]["pack"], true);
        assert!(announce && v.follow.asked.is_some()); let (id, told) = dock.clone().unwrap(); assert_eq!((id, &told["thread"], &told["tiles"]), (7, &json!("t1"), &json!({"a":["0|/p|"]})));
        for page in ["", "0|/q|"] { v.follow(&mut set(), true, Some(&thread), &mut dock, &mut announce); assert_eq!(v.follow.due(Some(now()), now(), &at(page)), None); assert!(v.follow.held.is_none(), "another page or none: for good"); } // i18n-ok: test
        // the list or a thread without a page over it: nobody looks, nothing is asked; back on it, or on a thread that shows the same drawing, it is
        for (over, back) in [(Value::Null, "t1"), (json!("t2"), "t1"), (json!("t2"), "t3")] { // i18n-ok: test
            v.follow(&mut set(), true, Some(&thread), &mut dock, &mut announce); v.follow.shown = over; let mut s = here.clone(); s["drafts"]["@view:t3"] = json!("board"); // i18n-ok: test
            assert_eq!(v.follow.due(Some(old), now(), &s), None); v.follow.shown = json!(back); assert!(v.follow.due(Some(old), now(), &s).is_some());
        }
        v.follow.shown = json!("t1"); // i18n-ok: test
        for drawn in [Some(&thread), None] {
            v.follow(&mut set(), true, Some(&thread), &mut dock, &mut announce); v.follow.asked = None; let mut r = one();
            assert!(v.follow(&mut r, false, drawn, &mut dock, &mut announce)); assert!(v.follow.held.is_none() && v.follow.asked.is_some() && dock.is_none()); assert!(r["p"]["keptChunks"].is_array());
        }
        v.follow(&mut set(), true, Some(&thread), &mut dock, &mut announce); v.follow.asked = None;
        assert!(v.follow(&mut json!({"id":9,"m":"kicad.watch","p":{"kind":""}}), true, None, &mut dock, &mut announce)); assert!(v.follow.held.is_none() && v.follow.asked.is_none(), "a stop is no watch and never waits"); // i18n-ok: test
        assert!(v.follow(&mut json!({"id":9,"m":"chat.send","p":{}}), true, None, &mut dock, &mut announce)); // i18n-ok: test
    }
    /// Where the line drops while a message with a picture is on its way.
    #[derive(Clone, Copy, PartialEq)]
    enum Cut { /** before the hub's first answer, the finished request */ Before, /** after it, the request itself unanswered */ After, /** that answer's view could not be read, and the message is taken */ Unread,
        /** the message is on the window's own list from the press on; the hub's answers go on listing the picture, and the message itself is not answered */ Listed }
    /// The window sends `text` with /a.png, the line drops at `cut`: the message as the first connection got it, and what the second one was asked.
    fn picture_sent_and_cut(text: &'static str, cut: Cut) -> (Value, Vec<Value>) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("picture-cut"); let dir = crate::tmp::dir("hub-picture-cut");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv_hub = format!("http://127.0.0.1:{port}");
            let mut server = tokio::spawn(async move {
                let reply = |req: &Value, listed: &str| {
                    let Message::Text(t) = view_reply(req, &srv_hub, json!({"thread": {"id": "t1"}})) else { panic!() };
                    let mut v: Value = serde_json::from_str(&t).unwrap(); v["result"]["session"]["drafts"] = json!({"@att:t1": listed}); v["result"]["shown"]["thread"]["attaching"] = json!(listed); v
                };
                let frame = |v: Value| Message::Text(v.to_string().into());
                let greet = || frame(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}));
                let mut ws = loop { let (tcp, _) = listener.accept().await.unwrap(); if let Ok(ws) = tokio_tungstenite::accept_async(tcp).await { break ws } }; ws.send(greet()).await.unwrap(); // (else another program's look at the port)
                let (mut listed, mut sent, mut answered) = ("", Value::Null, false);
                while let Some(req) = next_req(&mut ws).await {
                    let action = req["p"]["action"].as_str().unwrap_or("");
                    if action == "send" {
                        if cut == Cut::Before { break }
                        let full = format!("{text}\n\n[attachment: /a.png]"); let full = full.trim_start(); // i18n-ok: test
                        let post = json!({"id": 5, "m": "turn.start", "p": {"thread": "t1", "text": full, "msg": "c1-5", "mode": "steer"}});
                        let mut r = reply(&req, ""); r["result"]["cmds"] = json!([{"type": "send", "hub": srv_hub, "text": post.to_string()}]);
                        if cut == Cut::Unread {
                            let o = r["result"].as_object_mut().unwrap(); o.remove("shown"); o.remove("session");
                            o.insert("viewDelta".into(), json!({"version": 1, "base": "999", "token": "1000", "ops": []}));
                        }
                        ws.send(frame(r)).await.unwrap(); (listed, answered) = ("", true);
                    } else if req["m"] == "turn.start" {
                        sent = req["p"].clone();
                        if cut == Cut::Listed { while let Ok(Some(late)) = tokio::time::timeout(Duration::from_millis(300), next_req(&mut ws)).await { if late["m"] == "view.action" { assert_eq!(late["p"]["action"], "detach"); ws.send(frame(reply(&late, "/a.png"))).await.unwrap(); } } }
                        if cut == Cut::Unread { ws.send(frame(json!({"t":"reply","id":req["id"],"ok":true}))).await.unwrap(); }
                        break;
                    } else if req["m"].as_str().is_some_and(|m| m.starts_with("view.")) && !answered {
                        if action == "attach-end" { listed = "/a.png"; }
                        ws.send(frame(reply(&req, listed))).await.unwrap();
                    }
                }
                drop(ws);
                let mut ws = loop { let (tcp, _) = listener.accept().await.unwrap(); if let Ok(ws) = tokio_tungstenite::accept_async(tcp).await { break ws } }; ws.send(greet()).await.unwrap(); // (else another program's look at the port)
                let (mut asked, mut listed) = (Vec::new(), "");
                loop {
                    let req = next_req(&mut ws).await.unwrap(); let action = req["p"]["action"].as_str().unwrap_or("");
                    if action == "over" { return (sent, asked) }
                    if req["m"] == "turn.start" { asked.push(req["p"].clone()); ws.send(frame(json!({"t":"reply","id":req["id"],"ok":true}))).await.unwrap(); continue }
                    if action == "attach-end" { listed = "/a.png"; asked.push(json!({"told": req["p"]["value"]})); }
                    if req["m"].as_str().is_some_and(|m| m.starts_with("view.")) { ws.send(frame(reply(&req, listed))).await.unwrap(); }
                }
            });
            let mut cfg = test_config(); cfg.hub = format!("ws://127.0.0.1:{port}"); cfg.token_file = tok.0.clone();
            let (tx, rx) = connect(cfg);
            // the window's part, as in main.rs
            use crate::screens::unsent::{Item, Unsent, TAG};
            let mut unsent = Unsent::open(dir.join("gpui-unsent.json")); let mut hellos = 0;
            let next = |u: &mut Unsent| if u.live && let Some(i) = u.next() { tx.try_send(Command::Ask(Unsent::method(&i).into(), Unsent::request(&i), TAG)).unwrap(); };
            let out = loop {
                tokio::select! {
                    r = &mut server => break r.unwrap(),
                    e = rx.recv() => match e.unwrap() {
                        Event::Hello => {
                            hellos += 1; unsent.live = true; next(&mut unsent);
                            if hellos == 1 {
                                tx.try_send(Command::Select("t1".into())).unwrap();
                                tx.try_send(Command::Action("attach-end".into(), json!({"attached":"/a.png","thread":"t1"}).to_string())).unwrap();
                                if cut != Cut::Listed { tx.try_send(Command::Send(text.into())).unwrap(); }
                            } else { tx.try_send(Command::Action("over".into(), String::new())).unwrap(); }
                        }
                        // the press, once the hub lists the picture
                        Event::Picture(p, _) if cut == Cut::Listed && hellos == 1 && unsent.items.is_empty() && p["shown"]["thread"]["attaching"] == "/a.png" => {
                            unsent.push("t1", &crate::screens::unsent::compose(text, &["/a.png".into()], None), 1);
                            tx.try_send(Command::Went(vec!["/a.png".into()])).unwrap(); next(&mut unsent);
                        }
                        Event::Data("unsent", v) => { unsent.items.push(serde_json::from_value::<Item>(v).unwrap()); next(&mut unsent); }
                        Event::Answer(TAG, r) => { unsent.answered_out(r["ok"] == true, ""); next(&mut unsent); }
                        Event::Error(_) => unsent.lost(),
                        _ => {}
                    }
                }
            };
            let _ = std::fs::remove_dir_all(&dir); out
        })
    }
    #[test] fn a_message_with_a_picture_cut_off_on_its_way_goes_again_under_its_id() {
        let (sent, asked) = picture_sent_and_cut("look", Cut::After);
        assert_eq!((&sent["text"], &sent["msg"]), (&json!("look\n\n[attachment: /a.png]"), &json!("c1-5"))); // i18n-ok: test
        assert_eq!(asked, [sent], "once more, word for word, and its picture is not above the box as well"); // i18n-ok: test
    }
    #[test] fn a_message_of_a_picture_only_cut_off_on_its_way_goes_again() {
        let (sent, asked) = picture_sent_and_cut("", Cut::After);
        assert_eq!(sent["text"], "[attachment: /a.png]"); assert_eq!(asked, [sent]); // i18n-ok: test
    }
    #[test] fn a_picture_that_went_is_not_above_the_box_again_after_an_answer_that_could_not_be_read() {
        let (sent, asked) = picture_sent_and_cut("look", Cut::Unread);
        assert_eq!(sent["msg"], "c1-5"); assert!(asked.iter().all(|a| a["told"].is_null() && *a == sent), "{asked:?}");
    }
    #[test] fn a_listed_message_goes_again_and_its_picture_is_not_above_the_box_as_well() {
        for (text, whole) in [("look", "look\n\n[attachment: /a.png]"), ("", "[attachment: /a.png]")] { // i18n-ok: test
            let (sent, asked) = picture_sent_and_cut(text, Cut::Listed);
            assert_eq!((&sent["text"], &sent["msg"]), (&json!(whole), &json!("u1-1"))); assert_eq!(asked, [sent], "the same once more, and no picture told"); // i18n-ok: test
        }
    }
    #[test] fn a_message_with_a_picture_cut_off_before_the_hubs_answer_is_back_with_it() {
        for text in ["look", ""] {
            let (sent, asked) = picture_sent_and_cut(text, Cut::Before);
            assert_eq!(sent, Value::Null); assert_eq!(asked.len(), 1, "nothing was sent, so nothing goes again: {asked:?}"); assert!(asked[0]["told"].as_str().unwrap().contains("/a.png")); // i18n-ok: test
        }
    }
    #[test] fn outbox_send_retries_with_same_msg_id_across_hub_restart() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let tok = TempToken::new("restart-outbox");
            let dir = crate::tmp::dir("hub-restart-outbox");
            let outbox_path = dir.join("gpui-unsent.json");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let ws_url = format!("ws://127.0.0.1:{port}");
            let srv_hub = format!("http://127.0.0.1:{port}");

            let server = tokio::spawn(async move {
                // Connection 1: accepts view.open, receives bots.say, then abruptly drops before replying (hub restart!)
                let (tcp1, _) = listener.accept().await.unwrap();
                let mut ws1 = tokio_tungstenite::accept_async(tcp1).await.unwrap();
                ws1.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e1"}).to_string().into())).await.unwrap();
                let mut first_msg = String::new();
                while let Some(req) = next_req(&mut ws1).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => ws1.send(view_reply(&req, &srv_hub, json!({"phase":"c1"}))).await.unwrap(),
                        "bots.say" => {
                            first_msg = req["p"]["msg"].as_str().unwrap().to_string();
                            // Simulate hub restart mid-send: close socket without replying!
                            drop(ws1);
                            break;
                        }
                        _ => {}
                    }
                }
                assert!(!first_msg.is_empty(), "first connection must receive initial bots.say"); // i18n-ok: test

                // Connection 2 (after restart): greets with new epoch, receives retried bots.say with identical msg id, replies ok
                let (tcp2, _) = listener.accept().await.unwrap();
                let mut ws2 = tokio_tungstenite::accept_async(tcp2).await.unwrap();
                ws2.send(Message::Text(json!({"t":"view","version":1,"renderer":"mobile","generation":"1","epoch":"e2"}).to_string().into())).await.unwrap();
                let mut second_msg = String::new();
                while let Some(req) = next_req(&mut ws2).await {
                    match req["m"].as_str().unwrap_or("") {
                        "view.open" => {
                            let p = &req["p"];
                            let reply = json!({
                                "t": "reply", "id": req["id"], "ok": true,
                                "result": {
                                    "version": 1, "hub": srv_hub, "generation": "1", "epoch": "e2",
                                    "requestRevision": p["requestRevision"], "target": p["target"],
                                    "viewId": "v2", "session": p["session"], "shown": {"phase": "c2"},
                                }
                            });
                            ws2.send(Message::Text(reply.to_string().into())).await.unwrap();
                        }
                        "bots.say" => {
                            second_msg = req["p"]["msg"].as_str().unwrap().to_string();
                            ws2.send(Message::Text(json!({"t":"reply","id":req["id"],"ok":true}).to_string().into())).await.unwrap();
                            break;
                        }
                        _ => {}
                    }
                }
                assert_eq!(second_msg, first_msg, "retry after hub restart must carry the exact same msg idempotency key"); // i18n-ok: test
                while let Some(Ok(_)) = ws2.next().await {}
            });

            let mut cfg = test_config();
            cfg.hub = ws_url;
            cfg.token_file = tok.0.clone();
            let (cmd_tx, ev_rx) = connect(cfg);

            let mut unsent = crate::screens::unsent::Unsent::open(outbox_path.clone());
            // Wait for initial Hello
            loop {
                match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Hello => { unsent.live = true; break; }
                    _ => {}
                }
            }
            let msg_id = unsent.push_bot("http://127.0.0.1|t1", Some("b1"), "fix it", 100); // i18n-ok: test
            let item = unsent.next().unwrap();
            cmd_tx.send(Command::Ask(
                crate::screens::unsent::Unsent::method(&item).into(),
                crate::screens::unsent::Unsent::request(&item),
                crate::screens::unsent::TAG,
            )).await.unwrap();

            // Hub drops connection before replying -> Event::Error -> unsent.lost() -> bubble flips to "queued"
            loop {
                match tokio::time::timeout(Duration::from_secs(5), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Error(_) => {
                        unsent.lost();
                        let b = unsent.bubble_entries("t1", &std::collections::HashSet::new());
                        assert_eq!(b.len(), 1);
                        assert_eq!(b[0]["localState"], "queued");
                        break;
                    }
                    _ => {}
                }
            }

            // Hub comes back -> Event::Hello -> outbox automatically resends with same msg_id -> Event::Answer(ok=true)
            let mut delivered = false;
            while !delivered {
                match tokio::time::timeout(Duration::from_secs(8), ev_rx.recv()).await.unwrap().unwrap() {
                    Event::Hello => {
                        unsent.live = true;
                        if let Some(next) = unsent.next() {
                            assert_eq!(next.msg, msg_id);
                            cmd_tx.send(Command::Ask(
                                crate::screens::unsent::Unsent::method(&next).into(),
                                crate::screens::unsent::Unsent::request(&next),
                                crate::screens::unsent::TAG,
                            )).await.unwrap();
                        }
                    }
                    Event::Answer(tag, reply) if tag == crate::screens::unsent::TAG => {
                        assert_eq!(reply["ok"], true);
                        unsent.answered_out(true, "");
                        delivered = true;
                    }
                    _ => {}
                }
            }
            assert!(unsent.items.is_empty(), "outbox is empty after hub confirms delivery"); // i18n-ok: test
            assert!(unsent.bubble_entries("t1", &std::collections::HashSet::new()).is_empty());
            drop(cmd_tx);
            server.await.unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
/// The id of a direct request (not a view's): from 2^30, apart from the views' own.
/// The notices of the third-party software in this install (`licenses/` beside the program, as every release archive has it): Settings > About names
/// the folder, and its Open folder button opens this one only, whatever the hub sends. None when this build has none beside it (a dev build).
pub fn licenses_dir()->Option<PathBuf> {
    static DIR:std::sync::OnceLock<Option<PathBuf>>=std::sync::OnceLock::new();
    /* i18n-ok: a file name */ DIR.get_or_init(||{let me=std::env::current_exe().ok()?;let me=std::fs::canonicalize(&me).unwrap_or(me);let d=me.parent()?.join("licenses");d.join("README.md").is_file().then_some(d)}).clone()
}
pub(crate) fn rpc_id()->u64 {static RPC:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1<<30);RPC.fetch_add(1,std::sync::atomic::Ordering::Relaxed)}
enum SessionEnd { Quit, Switch(String,PathBuf,bool) }
/// Wait out a reconnect backoff while listening for commands: `SwitchHub` interrupts the wait
/// immediately (discarding queued commands from the old hub), while all other commands are held
/// in `queued` so they execute once the next session connects.
async fn backoff_wait(
    delay: Duration,
    commands: &mut mpsc::Receiver<Command>,
    queued: &mut VecDeque<Command>,
    waits: &VecDeque<Command>,
    events: &async_channel::Sender<Event>,
) -> Option<SessionEnd> {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return None,
            cmd = commands.recv() => match cmd {
                Some(Command::SwitchHub(ws, token_file, paired)) => {
                    if queued.iter().chain(waits).any(presses::counts) { presses::say(events, "gpui.press.moved").await; }
                    queued.retain(|c| matches!(c, Command::Went(_))); // whose files they were is known until the switch
                    return Some(SessionEnd::Switch(ws, token_file, paired));
                }
                Some(c) => presses::away(queued, events, c).await,
                None => return Some(SessionEnd::Quit),
            }
        }
    }
}
/// The connection goes to another hub by itself (`cfg`; `home`: its key while it is the home hub). Whatever waits was pressed on the other hub's
/// things, so none of it goes to this one: neither what is queued, nor what the window still sends before it has changed over (`Command::Moved`).
/// Which files went with a message is left in `queued`, for the hub they are on.
/// None: it has changed over. Some: the person chose a hub meanwhile, or the window closed.
async fn change_over(home:Option<String>,cfg:&Config,queued:&mut VecDeque<Command>,commands:&mut mpsc::Receiver<Command>,events:&async_channel::Sender<Event>)->Option<SessionEnd> {
    let mut left=queued.iter().any(presses::counts);queued.retain(|c|matches!(c,Command::Went(_)));
    let _=events.send(Event::Moved(home,cfg.hub.clone(),cfg.token_file.clone(),cfg.paired)).await;
    let end=loop {
        match commands.recv().await {
            Some(Command::Moved)=>break None,
            Some(Command::SwitchHub(ws,token_file,paired))=>break Some(SessionEnd::Switch(ws,token_file,paired)),
            Some(c @ Command::Went(_))=>queued.push_back(c),
            Some(c)=>left|=presses::counts(&c),
            None=>return Some(SessionEnd::Quit),
        }
    };
    if left {presses::say(events,"gpui.press.moved").await;}
    end
}
pub fn connect(mut config:Config)->(Sender<Command>,async_channel::Receiver<Event>) {
    crate::screens::place::open(&config);
    let (tx,mut commands)=mpsc::channel(256);let (events,rx)=async_channel::bounded(64);
    std::thread::Builder::new().name("hub".into()).spawn(move || {
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async move {
            let mut saved_targets:HashMap<String,Value>=HashMap::new();
            let mut queued:VecDeque<Command>=VecDeque::new();
            if config.unpaired {
                loop {
                    match commands.recv().await {
                        Some(Command::SwitchHub(ws,token_file,paired))=>{
                            config.hub=ws;config.token_file=token_file;config.paired=paired;config.unpaired=false;config.pending=false;break;
                        }
                        Some(_)=>{}
                        None=>return,
                    }
                }
            }
            let mut view=View::new(&config);view.stand(files_of(&config),None);let mut waits=crate::reconnect::Waits::new();
            // the home failover (docs/pairing.md, Home hub): `cfg` is the hub connected to, `on_home` the home's key while it is not the one chosen
            let mut cfg=config.clone();let mut on_home:Option<String>=None;let mut down:Option<tokio::time::Instant>=None;
            let apply_switch=|config:&mut Config,cfg:&mut Config,view:&mut View,on_home:&mut Option<String>,down:&mut Option<tokio::time::Instant>,waits:&mut crate::reconnect::Waits,saved_targets:&mut HashMap<String,Value>,queued:&mut VecDeque<Command>,ws:String,token_file:PathBuf,paired:bool|{
                view.dropped(queued);
                view.leave(&cfg.hub,saved_targets);
                config.hub=ws;config.token_file=token_file;config.paired=paired;config.unpaired=false;config.pending=false;
                *cfg=config.clone();*on_home=None;*down=None;waits.reset();
                *view=View::fresh(cfg);
                view.stand(files_of(cfg),saved_targets.get(&config.hub));
            };
            loop {
                if let Some(files)=view.files_changed() {let _=events.send(Event::Data("files",files)).await;}
                /* i18n-ok: connection status, compared with Connected; drawn through trs */ let _=events.send(Event::Status("Connecting…".into())).await;
                let began=tokio::time::Instant::now();
                let back=on_home.as_ref().map(|_|crate::pairing::http_of(&config.hub));
                let r=session(&cfg,&mut commands,&mut queued,&events,&mut view,back).await;
                view.second.stop();let greeted=view.greeted.take();waits.ended(greeted,std::time::Instant::now());
                if r.is_err() {down=Some(down_since(down,greeted.map(|_|began),tokio::time::Instant::now()));}
                if let Err(error)=&r { if let Some(next)=failover(&config,&cfg,on_home.as_deref(),down.map_or(Duration::ZERO,|d|d.elapsed()),format!("{error:#}")=="home:back"||(on_home.is_some()&&refused(true,error))).await {
                    let from=cfg.hub.clone();
                    match next {Some((key,ws,cred))=>{cfg.hub=ws;cfg.token_file=cred;cfg.paired=true;on_home=Some(key);}None=>{cfg=config.clone();on_home=None;}}
                    waits.reset();down=None;queued.append(&mut view.waits); // (given up with the rest, and said)
                    let end=change_over(on_home.clone(),&cfg,&mut queued,&mut commands,&events).await;
                    view.dropped(&mut queued);saved_targets.insert(from,view.left());
                    match end {
                        None=>{}
                        Some(SessionEnd::Quit)=>break,
                        Some(SessionEnd::Switch(ws,token_file,paired))=>{
                            apply_switch(&mut config,&mut cfg,&mut view,&mut on_home,&mut down,&mut waits,&mut saved_targets,&mut queued,ws,token_file,paired);
                            // the window may have taken the home hub's files after the person chose this one: it is told again
                            let _=events.send(Event::Moved(None,cfg.hub.clone(),cfg.token_file.clone(),cfg.paired)).await;continue;
                        }
                    }
                    view=View::new(&cfg); // (after the window's answer: that hub's saved place is known now)
                    view.stand(files_of(&cfg),saved_targets.get(&cfg.hub));
                    continue;
                }}
                match r {
                    Ok(SessionEnd::Quit)=>break,
                    Ok(SessionEnd::Switch(ws,token_file,paired))=>{
                        apply_switch(&mut config,&mut cfg,&mut view,&mut on_home,&mut down,&mut waits,&mut saved_targets,&mut queued,ws,token_file,paired);
                        let _=events.send(Event::Using(None)).await;continue;
                    }
                    Err(error) if refused(cfg.paired,&error)=>{let _=events.send(Event::Unpaired).await;break;}
                    Err(error)=>{ // Never log the handshake URL or its credential.
                        let lost=presses::broke(&mut view.waits);
                        if let Some(secs)=parse_net_sleep_secs(&format!("{error:#}")) {
                            // the e2e harness's net_sleep: the socket is gone for `secs`, then the normal reconnect runs
                            /* i18n-ok: connection status, compared with Connected; drawn through trs */ let _=events.send(Event::Status("Disconnected (net_sleep)".into())).await;
                            view.reset_connection();
                            tokio::time::sleep(Duration::from_secs_f64(secs)).await;let _=events.send(Event::NetWake).await;if lost {presses::say(&events,"gpui.press.away").await;}waits.reset();continue;
                        }
                        let token=std::fs::read_to_string(&cfg.token_file).unwrap_or_default();let mut text=format!("{error:#}");if !token.trim().is_empty(){text=text.replace(token.trim(),"<token>");}eprintln!("GPUI_LOG {{\"disconnect\":{}}}",serde_json::Value::String(text));
                        view.reset_connection();
                        // The early listener explicitly answers 503 + Retry-After. Poll it
                        // promptly instead of sleeping ten seconds past a completed boot.
                        let starting = matches!(error.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
                            Some(tokio_tungstenite::tungstenite::Error::Http(r)) if r.status() == 503 && r.headers().contains_key("retry-after"));
                        let wait = if view.second.next.is_some() { Duration::ZERO } else if starting { waits.starting() } else { waits.next(crate::reconnect::chance()) };
                        if starting {
                            let _ = events.send(Event::Status("Hub is opening its log…".into())).await; // i18n-ok: protocol status
                        } else {
                            let _ = events.send(Event::Error(disconnected_text())).await;
                        }
                        if lost {presses::say(&events,"gpui.press.away").await;}
                        match backoff_wait(wait, &mut commands, &mut queued, &view.waits, &events).await {
                            Some(SessionEnd::Quit) => return,
                            Some(SessionEnd::Switch(ws, token_file, paired)) => {
                                apply_switch(&mut config,&mut cfg,&mut view,&mut on_home,&mut down,&mut waits,&mut saved_targets,&mut queued,ws,token_file,paired);
                                let _=events.send(Event::Using(None)).await;
                            }
                            None => {}
                        }
                    }
                }
            }
        });
    }).expect("hub worker");(tx,rx)
}
/// When the hub went away, for a connection that ended `now`. `up`: when it began, if the hub greeted it. One that stood a while was up, so the hub is
/// away from now. Anything else keeps the first time: also a try that ended after its five seconds without an answer (a hub asleep or switched off).
fn down_since(down:Option<tokio::time::Instant>,up:Option<tokio::time::Instant>,now:tokio::time::Instant)->tokio::time::Instant {
    match down {Some(first) if !up.is_some_and(|began|now-began>Duration::from_secs(5))=>first,_=>now}
}
/// Where the connection goes next when a session ended: Some(Some(home)) to the home hub, Some(None) back to the chosen hub, None to try the same again.
/// `main_back`: on the home, the chosen hub answered (the heartbeat's probe) or the home refused this device. The rule is `hubs::on_home`'s.
async fn failover(config:&Config,cfg:&Config,on_home:Option<&str>,down:Duration,main_back:bool)->Option<Option<(String,String,PathBuf)>> {
    if config.unpaired||config.pending {return None;}
    let main=crate::pairing::host_port(&crate::pairing::http_of(&config.hub)).0;
    if on_home.is_some() {
        let up=main_back||{let o=crate::pairing::http_of(&config.hub);tokio::task::spawn_blocking(move||crate::pairing::answers(&o)).await.unwrap_or(false)};
        return (!crate::hubs::on_home(&main,on_home.unwrap_or(""),true,down,true,up)).then_some(None);
    }
    let (key,ws,cred)=tokio::task::spawn_blocking(crate::hubs::home_target).await.ok().flatten()?;
    if down<crate::hubs::FAILOVER_AFTER||crate::pairing::host_port(&crate::pairing::http_of(&cfg.hub)).0==key {return None;}
    let o=crate::pairing::http_of(&ws);let up=tokio::task::spawn_blocking(move||crate::pairing::answers(&o)).await.unwrap_or(false);
    crate::hubs::on_home(&main,&key,false,down,up,false).then(||Some((key,ws,cred)))
}
/// Every watch this window sends, its own or the hub's to pass on, says that the window puts a 3D model's equal parts at their places
/// itself and reads packed meshes (viewers/solid.rs unfolds and unpacks them), and shows a STEP roughly first (`levels`: the most
/// triangles of that picture): each watch says it anew.
const ROUGH_MOST: u32 = 260_000;
fn with_places(request: &mut Value) {
    if matches!(request["m"].as_str(), Some("kicad.watch" | "kicad.watch.set")) && let Some(p) = request["p"].as_object_mut() { p.insert("places".into(), json!(true)); p.insert("pack".into(), json!(true)); p.insert("levels".into(), json!(ROUGH_MOST)); }
}
/// A watch set can stream its initial frames before its RPC reply. Announce the
/// requested source keys after the picture and replace them with the hub's table
/// on acknowledgment. Only the latest watch on this connection owns that reply.
fn dock_watch_request(request: &Value, thread: &Value) -> Value {
    let params = &request["p"];
    let root = params["root"].as_str().unwrap_or("");
    let mut tiles = serde_json::Map::new();
    for source in params["sources"].as_array().into_iter().flatten() {
        let (Some(tile), Some(path)) = (source["tile"].as_str(), source["path"].as_str()) else { continue };
        let kind = match source["kind"].as_str() {
            Some("board") => 0, Some("schematic") => 1, Some("3d") => 2, _ => continue,
        };
        let Some(keys) = tiles.entry(tile).or_insert_with(|| json!([])).as_array_mut() else { continue };
        let key = json!(format!("{kind}|{root}|{path}"));
        if !keys.contains(&key) { keys.push(key); }
    }
    json!({"thread":thread["id"], "picture":thread["viewer"]["tiles"], "tiles":tiles, "pending":true})
}
/// A `term` frame's output: `s`, a string with one character for each byte (asked for with `tb=1`), or `b`, numbers (a hub that does not know `tb`, and a
/// terminal another machine's hub forwards).
fn term_output(x:&Value)->Vec<u8> {
    if let Some(s)=x["s"].as_str() {return s.chars().map(|c|c as u32 as u8).collect();}
    x["b"].as_array().map(|a|a.iter().map(|n|n.as_u64().unwrap_or(0) as u8).collect()).unwrap_or_default()
}
/// Whether the hub at this address runs on this computer: a loopback address, and the hub that holds the token's own home (`<home>/hub.lock`: pid and port)
/// is alive and serves that port. A loopback address alone does not say so: it can be a tunnel to a far hub (`ssh -L`, a proxy). Not sure is no.
fn beside(hub:&str,token_file:&std::path::Path)->bool {
    if !crate::hubs::is_loopback(hub) {return false;}
    let Some(lock)=crate::launch::home_of_token(token_file).and_then(|home|std::fs::read_to_string(home.join("hub.lock")).ok()) /* i18n-ok: lock file path */ else {return false};
    let port=crate::launch::lock_port(&lock);
    port.is_some()&&port==crate::launch::url_port(hub)
        &&lock.split_whitespace().next().and_then(|pid|pid.parse().ok()).is_some_and(bp_plat::plat::proc::alive)
}
/// `plain`: frames as they are. Between a window and a hub on one computer, packing and unpacking them only costs time.
fn ws_request(hub:&str,token:&str,plain:bool)->Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest,http::header::{AUTHORIZATION,HeaderValue}};
    let url=format!("{}/ws?view=1&mobile=1{}&up=1&upv=2&tb=1&late=1&dict={}",hub.trim_end_matches('/'),if plain {""} else {"&z=deflate"},wire::view_keys::version());
    let mut req=url.into_client_request()?;
    /* i18n-ok: HTTP auth header */ req.headers_mut().insert(AUTHORIZATION,HeaderValue::from_str(&format!("Bearer {}",token.trim()))?);
    Ok(req)
}
/// Where what waits above the boxes is kept. `rest`: left there by another window that closed; `told`: as this window was last told; `kept`: as it was last
/// written by this one.
struct Files {path:PathBuf,rest:Vec<(String,Vec<String>)>,told:Value,kept:Value}
fn files_of(config:&Config)->PathBuf {crate::screens::place::beside_credential(&config.token_file,crate::screens::waiting_files::NAME)}
/// Connect to the hub: at most five seconds, its answer at the door included.
async fn open(hub:String,token_file:PathBuf)->Result<crate::second::Open> {
    let token=std::fs::read_to_string(&token_file)?;
    /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ ensure!(token.trim().chars().all(|c|c.is_ascii_alphanumeric()||c=='-'||c=='_'),"invalid token file");
    let req=ws_request(&hub,&token,beside(&hub,&token_file))?;
    let limits=WebSocketConfig::default().max_message_size(Some(64<<20)).max_frame_size(Some(64<<20));
    let (socket,heard)=tokio::time::timeout(Duration::from_secs(5),crate::silence::connect(req,limits)).await??;
    Ok(crate::second::Open{hub,socket,heard,greeting:None})
}
/// Whether this is a hub's greeting to a view.
fn greets(x:&Value)->bool {x["version"]==1&&x["renderer"]=="mobile"&&x["generation"].is_string()&&x["epoch"].is_string()}
/// `open`, and the hub's greeting read and found good, all in the same five seconds: what the connection there is may be given up for.
async fn open_greeted(hub:String,token_file:PathBuf)->Result<crate::second::Open> {
    tokio::time::timeout(Duration::from_secs(5),async {
        let mut new=open(hub,token_file).await?;
        loop {
            /* i18n-ok: connection errors, logged */ let frame=new.socket.next().await.context("hub closed")??;
            /* i18n-ok: connection errors, logged */ let x:Value=match &frame {Message::Ping(_)|Message::Pong(_)=>continue,Message::Binary(b)=>wire::decode(b)?,Message::Text(t)=>serde_json::from_str(t)?,_=>anyhow::bail!("closed")};
            /* i18n-ok: connection errors, logged */ ensure!(x["t"]=="view"&&greets(&x),"unsupported hub greeting");
            new.greeting=Some(frame);return Ok(new);
        }
    }).await?
}
/// It begins on the connection opened beside the last one (`second.next`), when that one took over.
async fn session(config:&Config,commands:&mut mpsc::Receiver<Command>,queued:&mut VecDeque<Command>,events:&async_channel::Sender<Event>,v:&mut View,back:Option<String>)->Result<SessionEnd> {
    let crate::second::Open{socket,heard,greeting,..}=match v.second.next.take() {Some(o) if o.hub==config.hub=>o,_=>open(config.hub.clone(),config.token_file.clone()).await?};
    let far=!crate::hubs::is_loopback(&config.hub);
    let (sink,source)=socket.split();let mut source=futures_util::stream::iter(greeting.map(Ok)).chain(source);let mut sink=wire::Requests::new(sink);sink.heard=Some(heard.clone());let mut last=tokio::time::Instant::now();let mut inflater:Option<wire::Inflater>=None;
    let mut heartbeat=tokio::time::interval(Duration::from_secs(10));
    let mut dock_watch: Option<(u64, Value)> = None;
    let mut announce = false;
    let mut dock_probes = std::collections::BTreeMap::new();
    let mut pick_reqs: BTreeMap<u64, (usize, String, usize, u32)> = BTreeMap::new();
    let mut asked: BTreeMap<u64, Value> = BTreeMap::new();
    // Multiple PDF pages can be in flight concurrently for smooth scrolling fallback.
    // A queued command must not take its document path along to a replacement connection.
    let pdf_generation = rpc_id();
    let mut pdf_pages: std::collections::HashSet<u64> = std::collections::HashSet::new();
    loop {
        if let Some(files)=v.files_changed() {let _=events.send(Event::Data("files",files)).await;}
        if announce {
            if let Some((_, watch)) = &dock_watch {
                let _ = events.send(Event::Data("dock-watch", watch.clone())).await;
            }
            announce = false;
        }
        let again = v.again;
        if let Some(silent)=sink.silence.news(tokio::time::Instant::now(),heard.at()) {let _=events.send(Event::Silent(silent)).await;}
        let look=sink.silence.look(heard.at());
        let owed=sink.silence.owed(heard.at()).filter(|_|far);
        let lost=v.would_lose()||!pdf_pages.is_empty()||!dock_probes.is_empty();
        let after=if v.greeting["busy"]==1 {crate::second::TICKS} else {crate::second::OLDER};
        let due=v.second.due(owed,(!lost).then_some(after));
        tokio::select! {
        _=tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some()=>{eprintln!("GPUI_LOG {{\"second\":\"tried\"}}");v.second.trying=Some(tokio::spawn(open_greeted(config.hub.clone(),config.token_file.clone())));},
        r=async {v.second.trying.as_mut().unwrap().await}, if v.second.trying.is_some()=>{
            let now=tokio::time::Instant::now();
            match r {
                Ok(Ok(_)) if !v.second.wanted(sink.silence.owed(heard.at()))=>v.second.stop(), // the old one spoke in the same moment
                /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ Ok(Ok(o))=>{v.second.takes_over(now,o);anyhow::bail!("silent: going on with a second connection");}
                _=>v.second.failed(now),
            }
        },
        _=tokio::time::sleep_until(look.unwrap_or_else(tokio::time::Instant::now)), if look.is_some()=>{}, // (said at the top of the loop)
        command=async {
            if !v.view_id.is_empty() {
                if let Some(path) = v.ends.stale(&v.session) { return Some(Command::Action("detach".into(), path)); }
                if let Some(end) = v.ends.due() { return Some(Command::Action("attach-end".into(), end)); }
                if !v.ends.telling() { if let Some(c) = v.waits.pop_front() { return Some(c); } }
            }
            if let Some(c)=queued.pop_front() { Some(c) } else { commands.recv().await }
        }, if !v.greeting.is_null()=>{
            let Some(command)=command else{return Ok(SessionEnd::Quit)};
            if let Command::Sleep(s)=&command {anyhow::bail!("net_sleep:{s}");}
            if let Command::SwitchHub(ws,token_file,paired)=command {if queued.iter().chain(&v.waits).any(presses::counts) {presses::say(events,"gpui.press.moved").await;}return Ok(SessionEnd::Switch(ws,token_file,paired));}
            prof_only!{if let Some((name,awaits))=crate::devprof::interaction_of(&command){crate::devprof::sent(name,awaits);}}
            if matches!(command,Command::Moved) {continue} // the answer to a move that a choice of the person overtook
            let mut request=match command {
                Command::Sleep(_)|Command::SwitchHub(..)|Command::Moved=>unreachable!(),
                Command::Bye(done)=>{let _=done.send(());continue;}
                Command::PdfPage { id, generation, hub, params } => {
                    if generation != pdf_generation || hub != v.hub { continue }
                    if pdf_pages.len() >= 32 { pdf_pages.clear(); }
                    pdf_pages.insert(id);
                    json!({"id":id, "m":"pdf.page", "p":params.0})
                }
                Command::DockProbe { method, params, target } => {
                    let id = rpc_id();
                    if dock_probes.len() >= 256 { dock_probes.pop_first(); }
                    dock_probes.insert(id, target);
                    json!({"id": id, "m": method, "p": params})
                }
                Command::Rpc(m,p,tag)=>{let id=rpc_id();insert_bounded(&mut v.rpcs,64,id,tag);if let Some(a)=asked_for(&m,&p.0){insert_bounded(&mut asked,64,id,a);}if tag=="pick"||tag.starts_with("pick:"){let slot=tag.strip_prefix("pick:").and_then(|s|s.parse().ok()).unwrap_or(0);let key=p.0["key"].as_str().unwrap_or("").to_string();let chunk=p.0["at"].as_u64().unwrap_or(0) as usize;let info=p.0["idx"].as_u64().unwrap_or(0) as u32;if pick_reqs.len()>=64{pick_reqs.pop_first();}pick_reqs.insert(id,(slot,key,chunk,info));}if tag=="kicad"{insert_bounded(&mut v.rpc_names,64,id,m.clone());eprintln!("GPUI_LOG {}",json!({"kicad_rpc_sent":m,"id":id,"at_ms":crate::screens::kcomment::epoch_ms() as u64,"project":p.0["project"],"frame":p.0["frame"],"container":p.0["container"],"wait":p.0["wait"]}));}else if tag=="solidcraft"{insert_bounded(&mut v.rpc_names,64,id,m.clone());eprintln!("GPUI_LOG {}",json!({"solidcraft_rpc_sent":m,"id":id,"project":p.0["project"],"file":p.0["file"]}));}json!({"id":id,"m":m,"p":p.0})},
                Command::Ask(m,p,tag)=>{static ASK:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1<<31);let id=ASK.fetch_add(1,std::sync::atomic::Ordering::Relaxed);insert_bounded(&mut v.asks,64,id,tag);json!({"id":id,"m":m,"p":p})},
                Command::Sub(key)=>{v.session["sub"]=json!(key);if v.view_id.is_empty(){continue;}v.request("view.update",json!({}))},
                Command::Select(id)=>{let id=unqualify(&id);v.left=None;v.again=None;v.asked_again=0;v.want_pages.clear();v.target=json!({"kind":"thread","id":id});v.session["sel"]=json!(id);v.session["sub"]=json!("");if let Some(m)=v.session["drafts"].as_object_mut(){m.remove(&format!("@caret:{id}"));}v.view_id.clear();v.request("view.open",json!({}))},
                Command::Went(paths)=>{use crate::screens::attach_ends::named;v.ends.went(&paths);v.waits.retain(|c|!matches!(c,Command::Action(a,end) if a=="attach-end"&&named(end).is_some_and(|(_,p)|paths.contains(&p))));continue;},
                Command::Send(text)=>{if v.left.is_some() {let _=events.send(Event::Refused(crate::i18n::t("gpui.hub.view.notready"))).await;continue;}if v.view_id.is_empty()||v.ends.telling(){presses::wait(&mut v.waits,events,Command::Send(text)).await;continue;}if text.len()>wire::TEXT_MAX {let _=events.send(Event::Refused(crate::i18n::t("gpui.hub.text.long"))).await;continue;}let id=v.draft_key();v.session["drafts"][id]=json!(text);let req=v.request("view.action",json!({"action":"send","value":""}));if let Some(rid)=req["id"].as_u64(){insert_bounded_set(&mut v.send_reqs,64,rid);}req},
                // typed while the view is not open (reconnecting): kept in the session the next view.open carries; a view.action now would name no view (STALE_VIEW)
                Command::Draft(text)=>{if let Some(id)=&v.left {v.session["drafts"][id]=json!(text);continue;}let caret=text.len();let (text,caret)=View::told_draft(text,caret);let id=v.draft_key();if !id.is_empty(){v.session["drafts"][format!("@caret:{id}")]=json!(caret.to_string());}v.session["drafts"][id]=json!(text);if v.view_id.is_empty(){continue;}v.draft(text)},
                Command::DraftAt(text,caret)=>{if let Some(id)=&v.left {v.session["drafts"][id]=json!(text);continue;}let (text,caret)=View::told_draft(text,caret);let id=v.draft_key();if !id.is_empty(){v.session["drafts"][format!("@caret:{id}")]=json!(caret.to_string());}v.session["drafts"][id]=json!(text);if v.view_id.is_empty(){continue;}v.draft(text)},
                Command::Fold { value, blocks, pages } => {
                    if v.view_id.is_empty() {
                        presses::wait(&mut v.waits, events, Command::Fold { value, blocks, pages }).await;
                        continue;
                    }
                    v.fold(value, blocks, pages)
                },
                Command::History(cursor)=>{if v.view_id.is_empty()||!v.pending.is_empty()||v.paging.is_some(){v.queue_page(cursor);continue;}v.page(&cursor)},
                Command::Page(value)=>{if v.view_id.is_empty(){presses::wait(&mut v.waits,events,Command::Page(value)).await;continue;}v.request("view.action",json!({"action":"native-sidebar-page","value":value}))},
                Command::For(of,action,value)=>{if v.strays(&of){let _=events.send(Event::Note(crate::i18n::t("gpui.press.elsewhere"))).await;continue;}if v.view_id.is_empty(){presses::wait(&mut v.waits,events,Command::For(of,action,value)).await;continue;}v.request("view.action",json!({"action":action,"value":value,"of":of}))},
                Command::Action(action,value)=>{let end=action=="attach-end";if end&&crate::screens::attach_ends::named(&value).is_none(){let _=events.send(Event::Data("attach-failed",Value::Null)).await;}if v.view_id.is_empty(){if end {v.ends.waits(&value,v.waits.len()<presses::MOST);}presses::wait(&mut v.waits,events,Command::Action(action,value)).await;continue;}if end {v.ends.sent(&value,v.next+1);}if action.starts_with("row-")||action.starts_with("delete")||action.starts_with("rename")||action=="link-open"{eprintln!("GPUI_LOG {{\"action\":{},\"value\":{}}}",Value::String(action.clone()),Value::String(value.chars().take(80).collect()));}let detach=action=="detach";let req=v.request("view.action",json!({"action":action,"value":&value}));if detach {let was=crate::screens::attach_ends::taken_off(&mut v.session,&value);v.ends.detached(value,was);}req},
            };
            with_places(&mut request);
            sink.send(Message::Binary(wire::encode(&request).into())).await?;
        },
        _=tokio::time::sleep_until(again.unwrap_or_else(tokio::time::Instant::now)), if again.is_some()=>{
            v.again=None;let request=v.request(if v.view_id.is_empty() {"view.open"} else {"view.update"},json!({}));
            sink.send(Message::Binary(wire::encode(&request).into())).await?;
        },
        frame=async {
            // (a request that was not sent for its size is answered here, before what the hub says next)
            match sink.refusal() {Some(r)=>Some(Ok(Message::Text(r.to_string().into()))),None=>source.next().await}
        }=>{
            let frame=frame.context("hub closed")??;last=tokio::time::Instant::now();crate::perf::wire(frame.len());
            let recv=std::time::Instant::now();let mut size=0usize;
            let mut x=match frame {
                Message::Binary(bytes)=>{
                    size=bytes.len();
                    let raw=if let Some(inf)=inflater.as_mut() { std::borrow::Cow::Owned(inf.feed(&bytes)?) } else { std::borrow::Cow::Borrowed(&bytes[..]) };
                    if crate::screens::plot::is_plot(&raw) {
                        if raw.len()<=(32<<20) {let _=events.send(Event::Plot(raw.into_owned())).await;}else{let _=events.send(Event::PlotTooBig(raw.len())).await;}
                        continue;
                    }
                    if sink.extended() { wire::decode_view(&raw)? } else { wire::decode(&raw)? }
                },
                Message::Text(text)=>serde_json::from_str(&text)?,
                Message::Ping(bytes)=>{sink.send(Message::Pong(bytes)).await?;continue},
                Message::Close(_)=>anyhow::bail!("closed"),
                _=>continue
            };
            let decoded=std::time::Instant::now();
            match x["t"].as_str().unwrap_or("") {
                "voice"=>{let _=events.send(Event::Voice(x)).await;continue;}
                "google"=>{let _=events.send(Event::Data("google-changed",Value::Null)).await;continue;}
                // an agent opened a link for the person (the hub's files/openlink.rs)
                "link.open"=>{let _=events.send(Event::Data("link-open",x)).await;continue;}
                "enterprise"=>{let _=events.send(Event::Data("enterprise-changed",Value::Null)).await;continue;}
                /* i18n-ok: connection errors, logged */ "view"=>{if x.get("version").is_none()&&x["thread"].is_string()&&x["kind"].is_string() {let g=|k:&str|x[k].as_str().unwrap_or("").to_string();let _=events.send(Event::ViewShow(g("thread"),g("kind"),g("path"),g("frame"),g("token"),x["asked"]==true)).await;continue;}ensure!(greets(&x),"unsupported hub greeting");if !sink.negotiate(&x) { continue; } inflater=(x["z"].as_str()==Some("deflate")).then(wire::Inflater::new);eprintln!("GPUI_LOG {}",json!({"hub_connected":{"cid":v.cid,"generation":x["generation"],"epoch":x["epoch"],"at_ms":millis()}}));v.greeting=x;v.greeted=Some(std::time::Instant::now());let _=events.send(Event::Hello).await;v.drawn=false;if v.target["kind"]!="recent"&&v.restored==Restore::None&&v.saved.is_none(){v.restored=Restore::First;}let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;
                    let _ = events.send(Event::Data("pdf-session", json!({"hub":v.hub, "generation":pdf_generation}))).await;
                    // the star suggestion, if it is still out (a reconnect shows it again until it is decided)
                    let id=rpc_id();v.rpcs.insert(id,"star");sink.send(Message::Binary(wire::encode(&json!({"id":id,"m":"star.offer","p":{}})).into())).await?;
                    // the one-time telemetry notice, if the hub offers it (screens/tmnotice.rs)
                    let id=rpc_id();v.rpcs.insert(id,"tmnotice");sink.send(Message::Binary(wire::encode(&json!({"id":id,"m":"telemetry.notice","p":{}})).into())).await?;
                    // the one-time notice that the hub no longer pushes on its own (#1171), if it offers it
                    let id=rpc_id();v.rpcs.insert(id,"gpnotice");sink.send(Message::Binary(wire::encode(&json!({"id":id,"m":"gitpush.notice","p":{}})).into())).await?;},
                "reply"=>{
                    let id=x["id"].as_u64().unwrap_or(0);
                    if pdf_pages.remove(&id) {
                        // Stamp both refusals and successes locally, outside the hub's result.
                        x["generation"] = json!(pdf_generation);
                        x["hub"] = json!(v.hub);
                        let _ = events.send(Event::Data("files-pdf", x)).await;
                        continue;
                    }
                    if let Some(mut target) = dock_probes.remove(&id) {
                        if x["ok"] == true {
                            target["result"] = x["result"].take();
                            let _ = events.send(Event::Data("dock-probe", target)).await;
                        }
                        continue;
                    }
                    if let Some(tag)=v.asks.remove(&id) {let _=events.send(Event::Answer(tag,x)).await;continue;}
                    if let Some(tag)=v.rpcs.remove(&id) {if let Some(a)=asked.remove(&id) {x["asked"]=a;}if tag.starts_with("keybinds"){let _=events.send(Event::Data("keybinds",x)).await;continue;}if tag=="home-move-dismiss" {if x["ok"]==true {if !v.view_id.is_empty()&&v.pending.is_empty(){let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}else{v.dirty=true;}}continue;}if tag=="hubupd" {if x["ok"]==true {let _=events.send(Event::Data("hubupd",x["result"].take())).await;}continue;}if tag=="browser-clip" {if x["ok"]==true {let _=events.send(Event::Data("browser-clip",x["result"].take())).await;}continue;}if tag=="composer-launch"{/* its files went with it: they wait above the box they came from no longer */ let took:Vec<String>=x["result"]["took"].as_array().into_iter().flatten().filter_map(|p|p.as_str().map(str::to_string)).collect();if !took.is_empty(){v.ends.went(&took);}let _=events.send(Event::Data(tag,x)).await;continue;}if tag=="composer-popup" {if x["ok"]==true {let _=events.send(Event::Data("composer-popup",x["result"].take())).await;}continue;}#[cfg(feature="dev-profile")] if tag=="dev-profile" {let _=events.send(Event::Data("dev-profile",if x["ok"]==true {x["result"].take()} else {json!({"error":rpc_error(&x)})})).await;continue;}if tag=="thread-context" {let _=events.send(Event::Data("thread-context",x)).await;continue;}if tag=="export10" {let _=events.send(Event::Data("export10",x)).await;continue;}if matches!(tag, "approval-grants" | "approval-grant-revoke" | "bot-tasks" | "bot-task-act" | "approval-cards" | "approval-decide" | "push-status" | "push-act" | "push-test" | "focus-get" | "focus-act") {if x["ok"]==true {let _=events.send(Event::Data(tag,x["result"].take())).await;} else if !matches!(tag, "bot-tasks" | "approval-cards") {let _=events.send(Event::Data(tag,refusal_of(&x))).await;}continue;}if tag=="kicad" {let m=v.rpc_names.remove(&id).unwrap_or_default();let why=if x["ok"]==true {String::new()} else {rpc_error(&x)};eprintln!("GPUI_LOG {}",json!({"kicad_rpc_reply":m,"id":id,"at_ms":crate::screens::kcomment::epoch_ms() as u64,"ok":x["ok"]==true,"state":x["state"],"mode":x["mode"],"pid":x["pid"],"warm":x["warm"],"started":x["started"],"why":x["why"],"prewarming":x["prewarming"],"error":why.chars().take(160).collect::<String>()}));let _=events.send(Event::KicadReply(m,x)).await;continue;}if tag=="solidcraft" {let m=v.rpc_names.remove(&id).unwrap_or_default();let why=if x["ok"]==true {String::new()} else {rpc_error(&x)};eprintln!("GPUI_LOG {}",json!({"solidcraft_rpc_reply":m,"id":id,"ok":x["ok"]==true,"error":why.chars().take(160).collect::<String>()}));let _=events.send(Event::SolidCraftReply(m,x)).await;continue;}if tag=="star" {let _=events.send(Event::Star(if x["ok"]==true {x["result"]["offer"].take()} else {Value::Null})).await;continue;}if tag=="tmnotice" {let _=events.send(Event::TmNotice(if x["ok"]==true {x["result"]["notice"].take()} else {Value::Null})).await;continue;}if tag=="gpnotice" {let _=events.send(Event::GpNotice(if x["ok"]==true {x["result"]["notice"].take()} else {Value::Null})).await;continue;}if tag==crate::streamer::TAG {if x["ok"]==true {let _=events.send(Event::Data(crate::streamer::TAG,x["result"].take())).await;}continue;}if tag=="google" && x["ok"]==true {let _=events.send(Event::Data(tag,x["result"].clone())).await;}if tag=="enterprise" && x["ok"]==true {let _=events.send(Event::Data(tag,x["result"].clone())).await;}if tag=="acct" || tag==crate::screens::accounts::GATEWAY_TAG || ((tag=="acct-moveall" || tag=="acct-usage") && x["ok"]==true) {let _=events.send(Event::Data(tag,x["result"].clone())).await;}if tag=="steps" {let _=events.send(Event::Steps(x["asked"].take(),if x["ok"]==true {x["result"].take()} else {history_refused(&x)})).await;continue;}if let Some(rest)=tag.strip_prefix("probe") {let slot:usize=rest.parse().unwrap_or(0);let m=x["result"]["matches"].as_array().map(|a|a.iter().filter_map(|p|Some((p[0].as_u64()? as usize,p[1].as_u64()? as usize))).collect()).unwrap_or_default();let _=events.send(Event::Probe(slot,m)).await;continue;}if tag=="resolve" {let _=events.send(Event::Refs(x["asked"].take(),serde_json::json!({"resolved":x["result"]["resolved"].take(),"error":x["result"]["error"].take()}))).await;continue;}if tag=="refs" {let _=events.send(Event::Refs(x["asked"].take(),if x["ok"]==true {x["result"].take()} else {history_refused(&x)})).await;continue;}if tag=="names"||tag=="xsel"||tag=="xsel-tap" {let _=events.send(Event::Data(if tag=="names" {"names"} else if tag=="xsel" {"xsel"} else {"xsel-tap"},x)).await;continue;}if tag=="pick"||tag.starts_with("pick:") {let (slot,key,chunk,info)=pick_reqs.remove(&id).unwrap_or((0,String::new(),0,0));let text=if x["ok"]==true {x["result"]["info"].as_str().unwrap_or("").to_string()} else {String::new()};let _=events.send(Event::Pick(PickReply{slot,key,chunk,info,text})).await;continue;}let ok=x["ok"]==true;let why=if tag.starts_with("hook"){crate::screens::bots::hook_answer(&x).to_string()}else if matches!(tag,"files-git"|"files-op"|"first-message"|"botedit"|"msg-delete"){answer_text(&x)}else if ok&&tag.starts_with("files"){x["result"].to_string()}else if tag=="files-tree"{json!({"error":crate::screens::settings::reply_error(&x),"path":x["result"]["path"]}).to_string()}else{crate::screens::settings::reply_error(&x)};let _=events.send(Event::Rpc(tag,ok,why)).await;continue;}
                    if let Some((_, mut watch)) = dock_watch.take_if(|(rid, _)| *rid == id) {
                        watch["tiles"] = x["result"]["tiles"].take();
                        watch["pending"] = json!(false);
                        let _ = events.send(Event::Data("dock-watch", watch)).await;
                    }
                    if let Some(is_post)=v.outgoing.remove(&id) {let name=v.rpc_names.remove(&id).unwrap_or_default();if !is_post {v.dirty=true;} /* a job's answer (mech.list, boards.list, fab.look...) is folded by the hub into this view: ask for it */
                        // every product RPC's answer is logged, so a refused send is never silent (the reply's error may be a plain string, a code or a message)
                        let why=if x["ok"]==true {String::new()} else {rpc_error(&x)};
                        eprintln!("GPUI_LOG {}",json!({"rpc_reply":name,"ok":x["ok"]==true,"error":why.chars().take(160).collect::<String>()}));
                        if x["ok"]==true {if is_post {let _=events.send(Event::Accepted).await;} if crate::screens::tools::made_by(&name) {let th=x["thread"].as_str().or(x["result"]["thread"].as_str()).unwrap_or("").to_string(); eprintln!("GPUI_LOG {}",json!({"made":th,"by":name})); if !th.is_empty() {if name=="project.new" {let _=events.send(Event::Data("project-made",x["note"].clone())).await;} let _=events.send(Event::Data("created",json!(th))).await;}}}else{if crate::screens::tools::made_by(&name) {let _=events.send(Event::Data("make-refused",Value::Null)).await;} if name=="thread.create"{let _=events.send(Event::Data("create-refused",json!(why))).await;} if let Some(d)=x["result"]["exists"].as_str().filter(|_|name=="project.new") {let _=events.send(Event::Data("project-exists",json!(d))).await;}if !form_shows_refusal(&name) {if name=="boards.list" {let _=events.send(Event::Data("page-refused",Value::Null)).await;}let _=events.send(Event::Refused(crate::i18n::tf("gpui.hub.refused.it", &[("why", crate::i18n::trs(&why).into())]))).await;}}if v.dirty&&v.pending.is_empty()&&!v.view_id.is_empty(){v.dirty=false;let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}continue;}
                    let Some((revision,target,method))=v.pending.remove(&id) else{continue};
                    let was_send_action=v.send_reqs.remove(&id);let was_draft=v.draft_reqs.remove(&id);
                    let paged=v.paging.take_if(|(page,_)|*page==id).map(|(_,cursor)|cursor);
                    let on_older=v.older_reqs.remove(&id);
                    // an upload's end the hub did not take is told once more: at once, or when the view that is no longer there is open again
                    match v.ends.answered(id,x["ok"]==true) {
                        Some(None) if x["error"]["code"]!="STALE_VIEW"=>{v.controls.remove(&id);continue;}
                        Some(Some(path))=>{let _=events.send(Event::Data("attach-lost",json!(path))).await;}
                        _=>{}
                    }
                    // A hub still opening its log says "not yet", and says the same of a thread it cannot show, for as long as it likes. So: the list first, asked for
                    // until the first view of this connection, which proves the hub is up; then the saved place once. Refused then, it is gone.
                    match view_refusal(&x,&method,v.drawn,v.restored) {
                        Refusal::Show=>{}
                        /* i18n-ok: connection status, compared with Connected; drawn through trs */ Refusal::Again=>{let _=events.send(Event::Status("Hub is opening its log…".into())).await;tokio::time::sleep(Duration::from_secs(1)).await;let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;continue;}
                        Refusal::ListFirst=>{v.saved=Some(v.target.clone());v.restored=Restore::None;v.target=json!({"kind":"recent","id":""});v.session["sel"]=json!("");v.view_id.clear();let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;continue;}
                        Refusal::Gone=>{v.restored=Restore::None;v.target=json!({"kind":"recent","id":""});v.session["sel"]=json!("");v.view_id.clear();let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;continue;}
                    }
                    if x["ok"]==true {if let Some(target)=v.saved.take(){v.drawn=true;v.session["sel"]=target["id"].clone();v.target=target;v.restored=Restore::AfterList;v.view_id.clear();let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;continue;}}
                    // an update for a view the hub no longer holds (it restarted, or opened another for this connection): opened again; a dropped send is surfaced so nothing is silently lost
                    if x["ok"]!=true&&x["error"]["code"]=="STALE_VIEW"&&method!="view.open" {v.controls.remove(&id);if let Some(cursor)=paged {let _=events.send(Event::Older(cursor,None)).await;}if was_send_action {let _=events.send(Event::Refused(crate::i18n::t("gpui.hub.view.notready"))).await;}v.view_id.clear();let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;continue;}
                    // the view wanted, refused: "not now" is asked for again and the thread stays on show; anything else is said, and the window goes back
                    let ours=x["ok"]!=true&&target==v.target&&(method=="view.open"&&v.view_id.is_empty()||method=="view.update");
                    if ours&&paged.is_none()&&v.later(&x["error"]) {v.controls.remove(&id);eprintln!("GPUI_LOG {}",json!({"view_later":method,"asked":v.asked_again}));continue;}
                    if x["ok"]!=true {v.controls.remove(&id);eprintln!("GPUI_LOG {}",json!({"view_refused":method,"code":x["error"]["code"],"retryable":x["error"]["retryable"]}));if let Some(cursor)=paged {let _=events.send(Event::Older(cursor,None)).await;if let Some(request)=v.finish_failed_page(&target){sink.send(Message::Binary(wire::encode(&request).into())).await?;}}let _=events.send(Event::Refused(refused_view_text(&x["error"]))).await;
                        if ours {v.view_id.clear();if let Some(request)=v.refused_open(&target) {
                            // what waited for that view was for its thread, and goes to no other (an answer names its own question, and goes; a press that names the thread gone back to goes, any other is said): messages come back to its box, in order, before what was typed since
                            let id=v.left.clone().unwrap_or_default();let typed=v.session["drafts"][&id].as_str().unwrap_or("").to_string();
                            let mut texts=Vec::new();let mut strayed=false;
                            let mut waits=std::mem::take(&mut v.waits);waits.retain(|c|match c {Command::Send(t)=>{texts.push(t.clone());false},Command::For(of,..)=>{let no=v.strays(of);strayed|=no;!no},Command::Page(_)=>true,Command::Action(a,_)=>["attach-end","answer","flag","link-open"].contains(&a.as_str())||{strayed|=presses::counts(c);false},_=>false});v.waits=waits;
                            if !texts.is_empty() {if !texts.contains(&typed) {texts.push(typed);}texts.retain(|t|!t.trim().is_empty());let text=texts.join("\n\n");
                                if !text.is_empty() {v.session["drafts"][&id]=json!(text);let _=events.send(Event::Compose(id,text)).await;}}
                            if strayed {let _=events.send(Event::Note(crate::i18n::t("gpui.press.elsewhere"))).await;}
                            // the list: no thread is open there (a Send with the refused one still selected emptied the box and went nowhere)
                            if v.target["kind"]=="recent" {let left=if target["kind"]=="thread" {target["id"].clone()} else {json!("")};let _=events.send(Event::Data("to-list",left)).await;}
                            sink.send(Message::Binary(wire::encode(&request).into())).await?;}}
                        continue;}
                    let mut r:Value=x["result"].take();
                    if let Some(control)=r["controlId"].as_u64() {
                        let c=v.controls.remove(&control).filter(|c|c.done);
                        /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ let Some(c)=c else{anyhow::bail!("segmented reply incomplete")};
                        let values:Value=serde_json::from_str(&c.parts.concat())?;
                        merge_control_values(&mut r, values)?;
                    }
                    let offered=v.offered.remove(&id).unwrap_or_default();
                    let rtt_ms=v.sent.remove(&id).map_or(0.0,|t|recv.duration_since(t).as_secs_f64()*1000.0);
                    let is_delta=r.get("viewDelta").map_or(false,|d|d.get("ops").is_some());
                    // a plain letter: the hub's answer changes only the draft it was sent, of a body the window has drawn
                    let quiet=was_draft&&is_delta&&paged.is_none()&&!on_older&&r["viewDelta"]["base"].as_str().and_then(|b|b.parse().ok()).is_some_and(|b|v.as_drawn.contains(&b))&&delta::draft_only(&r)
                        &&!r["cmds"].as_array().into_iter().flatten().any(|c|c["type"]=="send"); // a command is sent with the thread of the picture it came with
                    let (mut seen,mut body_token)=(None,None);
                    if r.get("viewDelta").is_some() {
                        let draft=v.req_draft.remove(&id);
                        // Preserve `view.action` commands (`turn.start`, `bots.say`, `client_cmd`) before `delta::picture` consumes `r`:
                        // a delta decode error (e.g., evicted base during rapid typing) must never drop the person's send command.
                        let action_cmds=(method=="view.action"&&r["version"]==1&&r["hub"]==v.hub&&r["generation"]==v.greeting["generation"]&&r["epoch"]==v.greeting["epoch"])
                            .then(||r["cmds"].as_array().cloned()).flatten();
                        let pinned:std::collections::HashSet<&str>=v.offered.values().map(String::as_str).collect();
                        let whole=if quiet {
                            delta::draft_seen(r,&offered,revision,|base| v.bases.for_update(&target,base,&pinned),draft.as_deref()).map(|(full,token,body,s)|{seen=Some(s);(full,token,body)})
                        } else {
                            delta::picture_for(v.bases.revisiting(&target),r,&offered,revision,|base| v.bases.for_update(&target,base,&pinned),draft.as_deref())
                        };
                        match whole {
                            Ok((full,token,body))=>{
                                body_token=token.parse().ok();
                                if let (true,Some(t))=(quiet,body_token) {insert_bounded_set(&mut v.as_drawn,64,t);}
                                v.bases.keep_for_pinned(&target,token,body,&pinned);
                                r=full;
                            },
                            Err(error)=>{ // fail this reply and ask for the whole view next time, but still dispatch any action commands
                                let err_str=format!("{error:#}");
                                eprintln!("GPUI_LOG {{\"delta\":{}}}",Value::String(err_str.clone()));
                                if let Some(cmds)=action_cmds {
                                    for command in &cmds {
                                        if let Some(e)=client_cmd(command) {let _=events.send(e).await;continue;}
                                        if command["type"]!="send" || !(command["hub"].is_null()||command["hub"]==v.hub) {continue;}
                                        let Some(mut request)=command["text"].as_str().and_then(|t|serde_json::from_str::<Value>(t).ok()) else {continue};
                                        let (Some(rpc_id),m)=(request["id"].as_u64(),request["m"].as_str().unwrap_or("").to_string()) else {continue};
                                        if m.starts_with("view.")||rpc_id>=(1<<47) {continue;}
                                        if let Some(e)=was_send_action.then(||v.listed(&request,&Value::Null)).flatten() {let _=events.send(e).await;continue;}
                                        eprintln!("GPUI_LOG {{\"rpc_sent\":\"{m}\",\"thread\":{},\"delta_fallback\":true}}",request["p"]["thread"]);
                                        v.follow(&mut request,false,None,&mut dock_watch,&mut announce);
                                        v.outgoing.insert(rpc_id,is_post(&m)||m=="chat.send");insert_bounded(&mut v.rpc_names,64,rpc_id,m);
                                        sink.send(Message::Binary(wire::encode(&request).into())).await?;
                                    }
                                }
                                // Only wipe all bases on structural/corrupt delta failures; an "unknown base" only means this reply's base was missing,
                                // and clearing `v.bases` would poison every other in-flight reply that still references a valid cached base.
                                if !err_str.contains("unknown base") { v.bases.clear(); }
                                v.dirty=true;
                                if let Some(cursor)=paged {
                                    let _=events.send(Event::Older(cursor,None)).await;
                                    if let Some(request)=v.finish_failed_page(&target){sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                                }
                                if v.dirty&&v.pending.is_empty()&&!v.view_id.is_empty(){v.dirty=false;let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                                continue;
                            }
                        }
                    }
                    let process_ms=decoded.elapsed().as_secs_f64()*1000.0;
                    let decode_ms=decoded.duration_since(recv).as_secs_f64()*1000.0;
                    let timing=Timing{rtt_ms,decode_ms,process_ms,bytes:size,delta:is_delta,at:Some(recv)};
                    let rv=r;let r=&rv;
                    if target!=v.target||revision!=v.revision {
                        // The reply is stale for drawing (the hub moved on while it was in flight) but its commands are what the person's press asked for: they still go out, once.
                        if method=="view.action" && r["version"]==1 && r["hub"]==v.hub && r["generation"]==v.greeting["generation"] && r["epoch"]==v.greeting["epoch"] {
                            crate::screens::attach_ends::take_lists(&mut v.session,&r["session"]);
                            for command in r["cmds"].as_array().into_iter().flatten() {
                                if let Some(e)=client_cmd(command) {let _=events.send(e).await;continue;}
                                if command["type"]!="send" || !(command["hub"].is_null()||command["hub"]==v.hub) {continue;}
                                let Some(mut request)=command["text"].as_str().and_then(|t|serde_json::from_str::<Value>(t).ok()) else {continue};
                                let (Some(rpc_id),m)=(request["id"].as_u64(),request["m"].as_str().unwrap_or("").to_string()) else {continue};
                                if m.starts_with("view.")||rpc_id>=(1<<47) {continue;}
                                if let Some(e)=was_send_action.then(||v.listed(&request,&r["session"]["sel"])).flatten() {let _=events.send(e).await;continue;}
                                eprintln!("GPUI_LOG {{\"rpc_sent\":\"{m}\",\"thread\":{},\"stale\":true}}",request["p"]["thread"]);
                                v.follow(&mut request,false,None,&mut dock_watch,&mut announce);
                                v.outgoing.insert(rpc_id,is_post(&m)||m=="chat.send");insert_bounded(&mut v.rpc_names,64,rpc_id,m);
                                sink.send(Message::Binary(wire::encode(&request).into())).await?;
                            }
                        }
                        // asked again only when nothing newer is on its way: a newer view request's reply is drawn instead (it was answered after this one), and
                        // asking anyway made every stale reply cost the hub one more whole view while agents kept the log moving (a history page's failed page is
                        // finished below all the same)
                        if stale_wants_update(v.pending.values().map(|(_,_,m)|m.as_str())) {v.dirty=true;}
                        if let Some(cursor)=paged {
                            if !v.requeue_stale_page(&target, &cursor) {
                                let _=events.send(Event::Older(cursor,None)).await;
                            }
                            if let Some(request)=v.finish_failed_page(&target){sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                        }
                        if v.dirty&&v.pending.is_empty()&&!v.view_id.is_empty(){v.dirty=false;let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                        continue;
                    }
                    /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ ensure!(r["version"]==1&&r["hub"]==v.hub&&r["generation"]==v.greeting["generation"]&&r["epoch"]==v.greeting["epoch"]&&r["requestRevision"]==revision&&r["target"]==target,"view identity mismatch");
                    v.view_id=r["viewId"].as_str().context("missing view id")?.to_string();
                    /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ ensure!(r["session"].is_object(),"missing session");v.session=r["session"].clone();v.restored=Restore::None;v.drawn=true;v.left=None;v.again=None;v.asked_again=0;v.at=Some((target.clone(),v.session["sel"].clone()));crate::screens::place::note_view(&v.target,&v.session);
                    let wait=v.follow.waits(method=="view.open");v.follow.shown=seen.as_ref().map_or_else(||r["shown"]["thread"]["id"].clone(),|s|s.thread.clone());
                    for command in r["cmds"].as_array().into_iter().flatten(){
                        if let Some(e)=client_cmd(command) {let _=events.send(e).await;continue;}
                        if command["type"]=="send" {
                            /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ ensure!(command["hub"].is_null()||command["hub"]==v.hub,"cross-hub command refused");
                            let mut request:Value=serde_json::from_str(command["text"].as_str().context("missing command text")?)?;
                            let rpc_id=request["id"].as_u64().context("missing RPC id")?;
                            let m=request["m"].as_str().unwrap_or("").to_string();ensure!(!m.starts_with("view.")&&rpc_id<(1<<47),"invalid product RPC");if let Some(e)=was_send_action.then(||v.listed(&request,&r["session"]["sel"])).flatten() {let _=events.send(e).await;continue;}let hold=wait&&follows(&m,&request["p"]);eprintln!("GPUI_LOG {{\"{}\":\"{m}\",\"thread\":{}}}",if hold {"rpc_held"} else {"rpc_sent"},request["p"]["thread"]);
                            if !v.follow(&mut request,wait,Some(&r["shown"]["thread"]),&mut dock_watch,&mut announce) {continue;}
                            v.outgoing.insert(rpc_id,method=="view.action"&&is_post(&m));insert_bounded(&mut v.rpc_names,64,rpc_id,m.clone());
                            // The send action's canonical command is named by the hub; ACK all sends from this action.
                            if method=="view.action" && m=="chat.send" {v.outgoing.insert(rpc_id,true);}
                            sink.send(Message::Binary(wire::encode(&request).into())).await?;
                        }
                    }
                    // a home move (or a link) sends the window elsewhere; what each open then drew, for the logs: its target, thread and how many messages
                    if method=="view.open" {eprintln!("GPUI_LOG {{\"view_open\":{},\"thread\":{},\"messages\":{}}}",r["target"],r["shown"]["thread"]["id"],r["window"]["messageIds"].as_array().map_or(-1,|a|a.len() as i64));}
                    if r["nextTarget"].is_object(){eprintln!("GPUI_LOG {{\"next_target\":{}}}",r["nextTarget"]);v.target=r["nextTarget"].clone();v.view_id.clear();let request=v.request("view.open",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                    else if let Some(cursor)=paged {
                        let _=events.send(Event::Older(cursor,Some(rv))).await;
                        let request=v.page("");sink.send(Message::Binary(wire::encode(&request).into())).await?;
                    }
                    else if on_older {v.dirty=true;}
                    else if let Some(seen)=seen {let _=events.send(Event::DraftSeen(seen,timing)).await;}
                    else if r["shown"].is_object(){
                        v.as_drawn.clear();v.as_drawn.extend(body_token);
                        let (mut rv,open)=(rv,v.ends.open());if !open.is_empty() {rv["attachAgain"]=json!(open);}v.quote(&mut rv);
                        let _=events.send(Event::Picture(rv,timing)).await;
                    }
                },
                "view.control"=>{
                    let id=x["id"].as_u64().unwrap_or(0);let part=x["part"].as_u64().unwrap_or(u64::MAX);let text=x["text"].as_str().unwrap_or("");
                    if !v.pending.contains_key(&id)||text.len()>32768 {continue;}
                    if !v.controls.contains_key(&id) {if part!=0||v.controls.len()>=MAX_CONTROLS{continue;}v.controls.insert(id,Control::default());}
                    let c=v.controls.get_mut(&id).unwrap();
                    if c.done||part!=c.next||part>=MAX_CONTROL_PARTS||c.bytes+text.len()>MAX_CONTROL_BYTES {v.controls.remove(&id);continue;}
                    c.bytes+=text.len();c.parts.push(text.to_string());c.next+=1;c.done=x["last"]==true;
                },
                "view.changed"=>{
                    if log::log_enabled!(log::Level::Trace) {eprintln!("GPUI_LOG {{\"view_changed\":true}}");}
                    if x["generation"]==v.greeting["generation"]&&x["epoch"]==v.greeting["epoch"]&&x["viewId"]==v.view_id&&x["target"]==v.target {v.dirty=true;}
                },
                "term"=>{let key=x["thread"].as_str().unwrap_or("").to_string();let pid=x["pid"].as_i64().map(|p|p as i32);
                    let b=term_output(&x);
                    let reset=x["reset"].as_array().and_then(|r|Some((r.first()?.as_u64()? as usize,r.get(1)?.as_u64()? as usize)));
                    let state=x["state"].as_str().map(str::to_string);
                    if !key.is_empty() {let _=events.send(Event::Term(key,pid,b,reset,state)).await;}},
                "star"=>{let _=events.send(Event::Star(x["offer"].take())).await;},
                // the hub is going (native/host/src/restarting.rs): the window says why while it is away
                "hub.restarting"=>{let t=x["text"].as_str().unwrap_or("").to_string();if !t.is_empty(){let _=events.send(Event::Restarting(t)).await;}},
                // the hub's system tray asked this window to raise and optionally open a thread or Settings
                "tray.action"=>{let action=x["action"].as_str().unwrap_or("").to_string();let thread=x["thread"].as_str().unwrap_or("").to_string();if !action.is_empty(){let _=events.send(Event::TrayAction(action,thread)).await;}},
                // the hub's system tray is quitting Backplane cleanly: flush drafts and exit the window
                "tray.quit"=>{let _=events.send(Event::TrayQuit).await;},
                "telemetry.notice"=>{let _=events.send(Event::TmNotice(x["notice"].take())).await;},
                "gitpush.notice"=>{let _=events.send(Event::GpNotice(x["notice"].take())).await;},
                "browser.download"=>{let _=events.send(Event::BrowserDownload(x)).await;},
                "shot"=>{let bot=x["bot"].as_str().unwrap_or("").to_string();if !bot.is_empty(){let _=events.send(Event::BrowserShot(bot,x["n"].as_u64().unwrap_or(0))).await;}},
                "info"=>{
                    if x["info"].get("keybinds.changed").is_some(){let _=events.send(Event::Data("keybinds-changed",Value::Null)).await;}
                    if x["info"].get("home.move").is_some() || x["info"].as_object().is_some_and(|m| m.keys().any(|k| rail_info(k) || settings_info(k))) { v.dirty = true; }
                    // the merged project rows moved with no log line (a machine's origins learned, it away or back): the view is asked for again
                    if x["info"].get("mirrors.gen").is_some()&&!v.view_id.is_empty()&&v.pending.is_empty(){let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}
                    if let Some(m)=x["info"].as_object(){for(k,val) in m{
                        if k=="hub.back"{if let Some(t)=val.as_str().and_then(|v|serde_json::from_str::<Value>(v).ok()).and_then(|v|v["text"].as_str().map(str::to_string)).filter(|t|!t.is_empty()){let _=events.send(Event::Note(crate::i18n::trs(&t))).await;}}
                        else if k=="hub.offer"{let _=events.send(Event::HubOffer(val.as_str().unwrap_or("").to_string())).await;}
                        else if k=="kicad.update"||k=="kicad.install"{let _=events.send(Event::KicadUpdate(k.clone(),val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("kicad.progress."){let _=events.send(Event::KicadProgress(val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("kicad.shell."){let _=events.send(Event::KicadShell(k.clone(),val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("mgmt.")||k.starts_with("review.clicked."){let _=events.send(Event::Mgmt(k.clone(),val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("kicad.comment."){let _=events.send(Event::KicadComment(val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("kicad.reload."){let _=events.send(Event::KicadReload(val.as_str().unwrap_or("").to_string())).await;}
                        else if k.starts_with("kicad.coedit."){let _=events.send(Event::KicadCoedit(val.as_str().unwrap_or("").to_string())).await;}
                        else if let Some(d)=k.strip_prefix("editor.kicad."){let _=events.send(Event::KicadEditor(d.to_string(),val.as_str().unwrap_or("").to_string())).await;}
                        else if let Some(d)=k.strip_prefix("editor.solidcraft."){let _=events.send(Event::SolidCraftEditor(d.to_string(),val.as_str().unwrap_or("").to_string())).await;}
                        else if k=="solidcraft.runtime"||k=="solidcraft.install"{let _=events.send(Event::SolidCraftEditor(k.clone(),val.as_str().unwrap_or("").to_string())).await;}
                        else if let Some(owner)=k.strip_prefix("browser.tabs."){let _=events.send(Event::BrowserTabs(owner.to_string(),val.as_str().unwrap_or("").to_string())).await;}
                        else if let Some(key)=k.strip_prefix("teach.") {
                            let owner=key.strip_prefix("draft.").unwrap_or(key);
                            let _=events.send(Event::BrowserTeach(owner.into(),owner!=key,val.as_str().unwrap_or("").into())).await;
                        }
                        else if let Some(owner)=k.strip_prefix("drive."){let _=events.send(Event::BrowserDrive(owner.to_string(),val.as_str().unwrap_or("").to_string())).await;}
                    }}},
                "notify"=>{crate::screens::desk::show(&x);},"notify.clear"=>{crate::screens::desk::clear(&x);},
                "sheets"=>{
                    let seq = x["gen"].as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| x["gen"].as_u64()).unwrap_or(0);
                    let _=events.send(Event::Sheets(SheetsFrame {
                        root: x["root"].as_str().unwrap_or("").to_string(),
                        slot: x["slot"].as_str().unwrap_or("").to_string(),
                        seq,
                        rows: x["rows"].as_str().unwrap_or("").to_string(),
                        boxes: x["boxes"].as_str().unwrap_or("").to_string(),
                        refs: x["refs"].as_str().unwrap_or("").to_string(),
                    })).await;
                },
                // a press waits because the project's folder does not answer, or no longer does (screens/folder_waits.rs)
                "folder.waits"=>{let _=events.send(Event::Data("folder-waits",x)).await;},
                "hb"=>{sink.send(Message::Binary(wire::encode(&json!({"id":0,"m":"ping","p":{}})).into())).await?;},
                _=>{}
            }
            if v.dirty&&v.pending.is_empty()&&!v.view_id.is_empty(){v.dirty=false;let request=v.request("view.update",json!({}));sink.send(Message::Binary(wire::encode(&request).into())).await?;}
            else if !v.want_pages.is_empty()&&v.pending.is_empty()&&v.paging.is_none()&&!v.view_id.is_empty(){let cursor=v.want_pages.pop_front().unwrap_or_default();let request=v.page(&cursor);sink.send(Message::Binary(wire::encode(&request).into())).await?;}
        },
        /* i18n-ok: connection errors, logged as GPUI_LOG disconnect */ _=heartbeat.tick()=>{ensure!(last.elapsed()<Duration::from_secs(35),"hub heartbeat timeout");
            if let Some(Held{mut request,tiles,..})=v.follow.due(v.greeted,std::time::Instant::now(),&v.session) {
                v.followed(&mut request,tiles,&mut dock_watch,&mut announce);
                let (m,id)=(request["m"].as_str().unwrap_or("").to_string(),request["id"].as_u64().unwrap_or(0));
                eprintln!("GPUI_LOG {{\"rpc_sent\":\"{m}\",\"held\":true}}");v.outgoing.insert(id,false);insert_bounded(&mut v.rpc_names,64,id,m);
                sink.send(Message::Binary(wire::encode(&request).into())).await?;
            }
            // on the home hub: the chosen hub answering again ends this session, and the loop goes back to it
            if let Some(o)=back.clone(){if tokio::task::spawn_blocking(move||crate::pairing::answers(&o)).await.unwrap_or(false){anyhow::bail!("home:back");}}sink.send(Message::Ping(Vec::new().into())).await?;}
    }}
}

fn merge_control_values(result: &mut Value, values: Value) -> Result<()> {
    const INVALID: &str = "invalid control values"; // i18n-ok: protocol error logged on disconnect
    let Value::Object(v_map) = values else { anyhow::bail!(INVALID) };
    ensure!(!v_map.contains_key("shown"), INVALID);
    let Some(r_obj) = result.as_object_mut() else { anyhow::bail!(INVALID) };
    r_obj.remove("controlId");
    for (k, val) in v_map {
        r_obj.entry(k).or_insert(val);
    }
    Ok(())
}
/// A stale view reply (the window moved on while it was in flight): ask for the view again only when no newer request is pending that will
/// draw it (a view.open, view.update or view.action sent after it; a history page draws no view, so it does not count).
pub fn stale_wants_update<'a>(mut pending: impl Iterator<Item=&'a str>) -> bool { !pending.any(|m| m!="view.page") }
#[cfg(test)] mod stale_tests { use super::*; use core::prelude::v1::test;
    /// A stale reply asks for the view again only when no newer view request will draw it (a history page draws none)
    #[test] fn a_stale_reply_asks_again_only_when_nothing_newer_will_draw() {
        // nothing pending: ask again; only a page pending: it draws no view; a newer update or action draws the view
        assert!(stale_wants_update(std::iter::empty()));
        assert!(stale_wants_update(["view.page"].into_iter()));
        assert!(!stale_wants_update(["view.update"].into_iter()));
        assert!(!stale_wants_update(["view.page", "view.action"].into_iter()));
    }
}
/// A saved place on its way back/// A saved place on its way back: not asked yet / refused before the hub was known to be up / asked again now it is.
#[derive(Clone,Copy,Debug,PartialEq)] pub enum Restore { None, First, AfterList }
#[derive(Debug,PartialEq)] pub enum Refusal { /** nothing to do here: the reply goes on as it did */ Show, Again, ListFirst, Gone }
/// What a view reply means for the open in progress. Only a view.open is ever repeated; an action is not repeated behind the person's back. Once this
/// connection has drawn a view the hub is up, so a refusal is the hub's real answer, and the person sees it.
pub fn view_refusal(x:&Value,method:&str,drawn:bool,restored:Restore)->Refusal {
    if x["ok"]==true||method!="view.open" {return Refusal::Show;}
    match restored {
        Restore::AfterList=>Refusal::Gone,
        Restore::First if x["error"]["retryable"]==true=>Refusal::ListFirst,
        Restore::First=>Refusal::Gone,
        Restore::None if x["error"]["retryable"]==true&&!drawn=>Refusal::Again,
        Restore::None=>Refusal::Show,
    }
}

/// What a refused view request says in plain words (never a raw wire code). Accepts either the reply's `error` object (`{code, retryable}`)
/// or a bare code string. STALE_VIEW of an opening is a thing this hub does not have (a thread, bot or room of another machine, or one
/// deleted); PRESENTER_UNAVAILABLE is retryable (session/mod.rs).
pub fn refused_view_text(err:&Value)->String {
    let code=err["code"].as_str().or_else(||err.as_str()).unwrap_or("");
    let retryable=err["retryable"].as_bool().unwrap_or(false);
    match code {
        "STALE_VIEW"=>crate::i18n::trs("This thread, bot or room is not on this hub: it was deleted, or it is on another machine."),
        "PRESENTER_UNAVAILABLE"=>crate::i18n::t("gpui.hub.view.notready"),
        "STALE_CONNECTION"=>crate::i18n::t("gpui.hub.view.staleconn"),
        "INVALID_REQUEST"=>crate::i18n::t("gpui.hub.view.unavailable"),
        _ if retryable=>crate::i18n::t("gpui.hub.view.notready"),
        _=>crate::i18n::t("gpui.hub.view.unavailable"),
    }
}
/// What the history's bar and its versions menu show for a refused read: why, when the project's folder does not answer (its drive is gone); else Null,
/// and they have their own words (a far machine's hub without these requests, a thread gone).
pub fn history_refused(x:&Value)->Value { if x["code"]=="folder-silent" {serde_json::json!({"refused":rpc_error(x)})} else {Value::Null} }
/// What a request was about, kept until its answer comes, which carries it as `asked`: most of the hub's refusals name nothing, and by then
/// the window may show something else.
pub fn asked_for(method:&str,p:&Value)->Option<Value> {
    let keys:&[&str]=match method {
        "approval.cards.act"|"approval.grants.revoke"=>&["id"],
        "bot.tasks.act"=>&["action_id"],
        "message.delete"=>&["thread","msg"],
        "bots.edit"|"bots.hook"|"bots.hook_token"=>&["bot"],
        "notify.page.act"=>&["action"],
        "kicad.redline"=>&["key","sent"],
        "files.git"|"files.op"=>&["thread","path"],
        "history.refs"|"history.resolve"|"turn.start"=>&["thread"],
        "history.steps"=>&["thread","kind","file"],
        _=>return None,
    };
    Some(keys.iter().map(|k|(k.to_string(),p[*k].clone())).collect::<serde_json::Map<_,_>>().into())
}
/// A refusal for the place that asked: the hub's words, and what the request was about.
pub fn refusal_of(x:&Value)->Value {json!({"ok":false,"error":rpc_error(x),"asked":x["asked"]})}
/// An answer as text (`Event::Rpc` holds no more) with what its request was about: `{asked, result, error}`.
pub fn answer_text(x:&Value)->String {json!({"asked":x["asked"],"result":x["result"],"error":crate::screens::settings::reply_error(x)}).to_string()}
/// The words for a failed product RPC's answer: the hub's error may be a plain string, an object with a message or a code, or something else.
pub fn rpc_error(x:&Value)->String {
    let e=&x["error"];
    e.as_str().map(String::from).or_else(||e["message"].as_str().map(String::from)).or_else(||e["code"].as_str().map(String::from)).unwrap_or_else(||if e.is_null(){/* i18n-ok: logged; drawn through trs in the refusal */ "no reason given".into()}else{e.to_string()})
}
/// The product RPCs that post a message: their acceptance is the client's "sent" (chat.send comes through `view.action` by name too).
/// The product RPCs whose ok answer is a message the hub took (the window then empties its box). A bot's chat sends `bots.say`, not `turn.start`.
pub fn is_post(m:&str)->bool { ["message.send","thread.send","send","turn.start","bots.say","bots.give"].contains(&m) }
/// A view command that is for this client, not the hub: `compose` sets a thread's composer, `say` is one line for the person (a refusal, unless its `tone` is "note").
pub fn client_cmd(c:&Value)->Option<Event>{let text=c["text"].as_str().unwrap_or("").to_string();match c["type"].as_str()?{"compose"=>Some(Event::Compose(c["thread"].as_str()?.to_string(),text)),"say" if c["key"].as_str().is_some_and(|k| k.starts_with("viewer.layout.refusal."))=>Some(Event::Data("layout-refusal", c.clone())),"say" if c["tone"]=="note"=>Some(Event::Note(text)),"say" if c["of"]=="new-thread"=>Some(Event::Data("create-refused",serde_json::Value::String(text))),"say"=>Some(Event::Refused(text)),_=>None}}

#[cfg(test)]
mod rpc_tests {
    
    use serde_json::json;
    #[test] fn a_hub_saying_not_yet_is_waited_for_and_a_thread_it_cannot_show_is_not() {
        use super::{view_refusal as f, Refusal::*, Restore};
        let no = json!({"ok":false,"error":{"code":"PRESENTER_UNAVAILABLE","retryable":true}}); let hard = json!({"ok":false,"error":{"code":"nope"}});
        assert_eq!(f(&no, "view.open", false, Restore::None), Again, "booting: ask again");
        assert_eq!(f(&no, "view.open", true, Restore::None), Show, "this connection has drawn: the hub is up, so a click on a thread it cannot show says so at once");
        assert_eq!(f(&no, "view.action", false, Restore::None), Show, "an action is not repeated");
        assert_eq!(f(&no, "view.open", false, Restore::First), ListFirst, "a saved place: booting or gone? the list says which");
        assert_eq!(f(&no, "view.open", true, Restore::AfterList), Gone, "refused with the hub up: it is gone, and never asked again");
        assert_eq!(f(&hard, "view.open", false, Restore::First), Gone);
        assert_eq!(f(&hard, "view.open", false, Restore::None), Show);
        assert_eq!(f(&json!({"ok":true}), "view.open", false, Restore::First), Show);
    }
    #[test] fn parse_net_sleep_secs_rejects_non_finite_and_negative_values() {
        assert_eq!(super::parse_net_sleep_secs("net_sleep:0.5"), Some(0.5));
        assert_eq!(super::parse_net_sleep_secs("net_sleep:0"), Some(0.0));
        assert_eq!(super::parse_net_sleep_secs("net_sleep:-1"), None);
        assert_eq!(super::parse_net_sleep_secs("net_sleep:NaN"), None);
        assert_eq!(super::parse_net_sleep_secs("net_sleep:inf"), None);
        assert_eq!(super::parse_net_sleep_secs("other:1.0"), None);
    }
}

#[cfg(test)] mod term_output_tests { use super::*; use core::prelude::v1::test;
    /// Every byte comes back from the string and from the numbers an older hub sends, through the window's own decoder.
    #[test] fn a_terminals_output_reads_the_same_as_a_string_and_as_numbers() {
        let all:Vec<u8>=(0..=255).collect(); let s:String=all.iter().map(|&b|b as char).collect();
        let text=wire::decode_view(&wire::encode(&json!({"t":"term","thread":"t1","s":s}))); let numbers=wire::decode_view(&wire::encode(&json!({"t":"term","thread":"t1","b":all})));
        assert_eq!(term_output(&text.unwrap()),all); assert_eq!(term_output(&numbers.unwrap()),all); assert!(term_output(&json!({"t":"term","state":"stopped"})).is_empty());
    }
    /// The window says it reads the string; a hub that does not know `tb` sends numbers.
    #[test] fn the_window_asks_for_the_string() { let r=ws_request("ws://127.0.0.1:1","t",true).unwrap(); assert!(r.uri().query().unwrap().split('&').any(|p|p=="tb=1")); }
    /// A window beside its hub asks for no compression. Every other window does, also one whose hub has a local address but is not proven to run here: a tunnel.
    #[test] fn only_a_window_beside_its_hub_leaves_compression_out() {
        let packed=|plain:bool|ws_request("ws://127.0.0.1:3797","t",plain).unwrap().uri().query().unwrap().split('&').any(|p|p=="z=deflate");
        assert!(!packed(true)&&packed(false));
        let home=crate::tmp::uncreated("hub-beside");std::fs::create_dir_all(&home).unwrap();let token=home.join("token");
        let lock=|text:String|std::fs::write(home.join("hub.lock"),text).unwrap();let me=std::process::id();
        assert!(!beside("ws://127.0.0.1:3797",&token),"a token alone: nothing says a hub runs here");
        lock(format!("{me} 3797 flock\n"));
        for hub in ["ws://127.0.0.1:3797","ws://localhost:3797/","http://[::1]:3797"] {assert!(beside(hub,&token),"{hub}");}
        for hub in ["ws://127.0.0.1:3798","wss://desk.example.ts.net:3797","ws://192.168.1.5:3797","ws://127.0.0.1",""] {assert!(!beside(hub,&token),"{hub}");}
        assert!(!beside("ws://127.0.0.1:3797",std::path::Path::new("token")));
        for bad in ["","3797","x 3797 flock","0 3797 flock","2147483647 3797 flock"] {lock(bad.into());assert!(!beside("ws://127.0.0.1:3797",&token),"{bad:?}");}
        let _=std::fs::remove_dir_all(&home);
    }
    /// The question is asked at every connect, not once: a hub started again on its port gets plain frames; a tunnel that took the port after the hub ended
    /// (its lock file stays, naming a process that is gone) gets compressed ones, and the hub plain ones again when it is back.
    #[test] fn whether_the_hub_is_beside_is_asked_at_every_connect() {
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let home=crate::tmp::uncreated("hub-beside-again");std::fs::create_dir_all(&home).unwrap();
            let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let port=listener.local_addr().unwrap().port();
            std::fs::write(home.join("token"),"test-token").unwrap();
            let me=std::process::id();let gone=i32::MAX;
            let config=Config{hub:format!("ws://127.0.0.1:{port}"),token_file:home.join("token"),exit_after:None,script:Some(PathBuf::new())/* a scripted window keeps no place on disk */,swatches:false,gallery:false,fonts:false,solid_demo:None,theme:None,paired:false,unpaired:false,pair_link:None,pending:false,launched:false};
            let mut client=None;
            for (what,lock,packed) in [("the hub",format!("{me} {port} flock\n"),false),("started again as another version",format!("{me} {port} flock 9.9.9\n"),false),
                ("a tunnel on the port it had",format!("{gone} {port} flock\n"),true),("the hub on another port, a tunnel here",format!("{me} {} flock\n",port.wrapping_add(1)),true),("the hub is back",format!("{me} {port} flock\n"),false)] {
                std::fs::write(home.join("hub.lock"),lock).unwrap();
                // (a program on this computer that looks for a hub on a port it had, as this test's port may be: it is no window)
                let mut other=tokio::net::TcpStream::connect(("127.0.0.1",port)).await.unwrap();tokio::io::AsyncWriteExt::write_all(&mut other,b"GET /hello HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap(); // i18n-ok: test
                if client.is_none() {client=Some(connect(config.clone()));}
                let mut asked=None;
                // refused before any greeting: the window tries again after its usual wait
                tokio::time::timeout(Duration::from_secs(20),async {while asked.is_none() {let (tcp,_)=listener.accept().await.unwrap();
                    let _=tokio_tungstenite::accept_hdr_async(tcp,|r:&tokio_tungstenite::tungstenite::handshake::server::Request,a|{asked=Some(r.uri().query().unwrap_or("").split('&').any(|p|p=="z=deflate"));Ok(a)}).await;}}).await.expect(what);
                assert_eq!(asked,Some(packed),"{what}");
            }
            drop(client);let _=std::fs::remove_dir_all(&home);
        });
    }
}
