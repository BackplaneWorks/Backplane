#![recursion_limit = "256"]
// Windows: a window program, not a console one, so starting it (Explorer, the Start menu, the guard) opens no console window beside it.
// What it prints still reaches a file or pipe it is given (the tests, `--exit-after` runs).
#![cfg_attr(windows, windows_subsystem = "windows")]
#[macro_use] #[path = "../../logline.rs"] mod logline;
#[macro_use] mod devprof_macros; #[cfg(feature = "dev-profile")] mod devprof;
#[path = "../../build_version.rs"] mod build_version;
mod art;
mod closing;
mod delta;
#[path = "../../json_budget.rs"]
mod json_budget;
mod hub;
mod reconnect;
mod silence;
mod second;
mod presses;
mod i18n;
#[cfg(test)]
mod i18n_scan;
#[cfg(all(test, target_os = "linux"))]
mod shape_plans;
#[cfg(all(test, target_os = "linux"))]
mod list_wheel;
#[cfg(all(test, target_os = "linux"))]
mod paragraphs;
#[cfg(test)]
mod tmp;
mod input;
/// The viewers' mouse and trackpad bindings, one pure table shared by path with the hub (which draws their Settings page).
#[allow(dead_code)]
#[path = "../../host/src/mouse.rs"]
mod mouse;
mod mousecfg;
mod keys;
mod plat;
mod keepfile;
mod launch;
mod install;
mod local;
mod pairing;
mod hubs;
mod perf;
mod scale;
mod part;
mod screens;
mod script;
mod swatch;
mod streamer;
mod pane_tool;
mod appicon;
mod ui;
mod bot_tasks_view;
mod approval_cards_view;
mod viewers;
mod theme;
mod wire;
mod whose;
/// The bots' cats (which look a name gives, Different cat, the fur's tint), shared by path with the hub, so a name gives one cat on both.
#[allow(dead_code)]
#[path = "../../host/src/bots/cat.rs"]
mod cat;
/// The hub's terminal emulator, shared by path: the floating terminal draws the shell with it (screens/term.rs).
#[allow(dead_code)]
#[path = "../../host/src/term/vt.rs"]
mod vt;
/// What `systemd-run --user --scope` takes here, shared by path with the hub (the hub's own scope, launch.rs).
#[path = "../../host/src/scopeprobe.rs"]
mod scopeprobe;
// this device's app's own updates where no guard runs (a hub on another machine): the rules, shared with the guard's `backplane builds keep`
#[path = "../../guard/src/appkeep.rs"]
#[allow(dead_code)]
mod appkeep;
mod selfupdate;
use gpui::{prelude::*, *, actions};
use serde_json::Value;
use std::{collections::{HashMap,VecDeque},time::{Duration,Instant}};
use script::{Pending,Step};
use hub::{Command,Event};
actions!(backplane,[Send,ClosePopup,CopySelection,SelectAllKey,ToggleSidebarKey,FocusSearchKey,OpenPaletteKey,FindInThreadKey]);
pub struct Backplane { pub pair:Option<screens::pair::Ui>, pub paired:bool, /** the hubs this device knows (the first is in use) */ pub hubs:Vec<hubs::Hub>, /** the sidebar picker's menu is open */ pub hub_menu:bool, /** this window has a hub to go back to from the pairing form */ pub has_hub:bool,
    pub input:Entity<screens::composer::Composer>, data:Value, status:String, /** when a connection that was up was lost, until it is back: drawn once it lasts (reconnect.rs `quiet`) */ lost:Option<Instant>, /** the connection is open and the hub has not said a word for so many seconds after it was asked something (silence.rs) */ silent:Option<u64>, error:String, note:String,
    tx:tokio::sync::mpsc::Sender<Command>, selected:String,
    /// Set on the list after a refusal, while what is typed there still belongs to the thread left.
    refused_list:Option<screens::drafts::RefusedList>,
    drafts:HashMap<String,String>, started:Instant, usable:bool,
    /** a message sent via `Command::Send` and not yet answered by the hub: `(thread, text, echo_id)` */ sent_wait:Option<(String,String,Option<String>)>,
    first_frame:bool, script_done:bool, pub timeline:ListState, pub cats:art::Cats, pub links_sent:bool, pub links_last:String, pub sidebar_open:bool, pub models_pending:bool, pub local:local::Local, pub project_page:Option<String>, pub arm_new:Option<(Instant,std::collections::HashSet<String>)>, pub echo_seq:u64, thread_cache:ThreadCache, pub thread_source:&'static str, pub confirm:Option<(String,Instant)>, pub ack_pending:Option<(String,Instant)>, pub recording:Option<(String,Vec<f64>)>, pub ui_epoch:u64, pub controls:Vec<script::CtlEntry>, pub ctl_last:String, pub probes_last:String, pub last_layout:String, /** a script step that needs the window: "model" opens the model menu, "escape" closes the top popup (script.rs frame_marks) */ pub win_op:Option<&'static str>, pub wake_at:Option<Instant>, pub reconnected:bool, pub had_hello:bool, pub hub_update_timer:bool, pub app_update_timer:bool, pub hub_upd_ready:bool, pub click_info:Option<(String,String)>, pub timing:Option<hub::Timing>, pub applied_at:Option<Instant>, pub apply_ms:f64, pub render_us:u64, swatches:bool, gallery:bool, fonts:bool, theme_override:Option<bool>,  script_window:AnyWindowHandle, steps:VecDeque<Step>, pending:Option<Pending>, seq:u64, want_focus:bool, script_total:usize, screens:screens::Screens,
}
pub fn string(v:&Value,key:&str)->String {v[key].as_str().unwrap_or("").to_string()}
impl Backplane {
    /// An agent's viewer_show (or the script's `viewshow` step): open the page its kind or file names on the thread on screen, and a model's part on it.
    pub(crate) fn view_show(&mut self,thread:&str,kind:&str,path:&str,token:&str,cx:&mut Context<Self>){
        if !(self.selected==thread||self.selected.ends_with(&format!("|{thread}"))||thread.is_empty()) {return}
        let Some(cmd)=screens::viewer::show_command(&self.data["thread"]["viewer"],kind,path,token) else {return};
        // a Browser the person left in this thread stays shut (screens/browser_reveal.rs)
        if kind=="browser" {if self.screens.browser_reveal.left(&screens::browser_owner(&self.data,&self.selected)) || !self.browser_ask() {return}} else {self.screens.browser_reveal.agent_moved();}
        let _=self.tx.try_send(cmd); cx.notify();
    }
    /// An agent's viewer_show named the KiCad frame the embedded pane is to show (the hub saw it show another: the person's strip tab;
    /// issue 1355): the pane shows it as a tab press would (show_kind_as), so it publishes the change itself, but as Automatic: the keyboard
    /// stays where it is (the person typing in the composer keeps it; KiCad keeps it if it had it). Only the window whose page
    /// holds the embedded KiCad for that thread.
    pub(crate) fn kicad_bring(&mut self,thread:&str,frame:&str,cx:&mut Context<Self>){
        if frame.is_empty()||!(self.selected==thread||self.selected.ends_with(&format!("|{thread}"))) {return}
        let Some(p)=self.screens.kicad.clone() else {return};
        // an editor in a window of its own is on show there
        if !p.read(cx).in_page||p.read(cx).tab()==frame||p.read(cx).is_apart(frame) {return}
        eprintln!("GPUI_LOG {}",serde_json::json!({"kicad_bring":frame,"from":p.read(cx).tab()}));
        let f=frame.to_string(); p.update(cx,|p,cx|p.show_kind_as(&f,"an agent's viewer_show (issue 1355)",crate::viewers::kicad_pane::ShowBy::Automatic,cx)); cx.notify(); // i18n-ok: a debug log cause
    }
    pub(crate) fn new(window:&mut Window,cx:&mut Context<Self>,config:hub::Config,started:Instant)->Self {
        let (swatches,gallery,fonts,theme)=(config.swatches,config.gallery,config.fonts,config.theme.clone());let steps:VecDeque<Step>=config.script.as_ref().map(|p|script::load(p)).unwrap_or_default();let script_total=steps.len();
        // a client that never gets projects says so (a hub with a canned presenter, a refused token ...) instead of leaving a script waiting silently
        cx.spawn(async move |weak,cx|{cx.background_executor().timer(Duration::from_secs(10)).await;let _=weak.update(cx,|this,_|{if !this.usable {this.m("not_usable",serde_json::json!({"after_s":10,"status":this.status,"error":this.error,"projects":this.data["projects"].as_array().map_or(0,|p|p.len())}));}});}).detach();
        let input=cx.new(screens::composer::Composer::new);input.focus_handle(cx).focus(window);
        let local=local::Local::load();
        theme::rescan();local.dress();local.apply_icon();
        // a theme file of the person's own shows as it is saved
        cx.spawn(async move |weak,cx|{loop{cx.background_executor().timer(Duration::from_millis(1500)).await;if !cx.background_executor().spawn(async{theme::rescan()}).await{continue}if weak.update(cx,|this,cx|{this.local.dress();cx.refresh_windows();}).is_err(){break}}}).detach();
        // a device left in streamer mode masks from its first frame (the hub's identifiers follow once it answers)
        if local.streamer {streamer::set(Some(streamer::Masker::new(&streamer::Ids::local())));}
        let target=screens::attach::Target::from(&config.hub,&config.token_file);let drafts_path=screens::place::beside_credential(&config.token_file,"gpui-drafts.json");let saved=screens::drafts::load(&drafts_path);
        eprintln!("GPUI_LOG {}",serde_json::json!({"hub_in_use":pairing::host_port(&config.hub).0}));let open_link=config.pair_link.clone().filter(|l|pairing::is_open_link(l));let pair=screens::pair::start(config.unpaired,config.pair_link.as_deref().filter(|l|!pairing::is_open_link(l)),cx);let paired=config.paired;let has_hub=!config.unpaired;let no_splash=!steps.is_empty()||open_link.is_some();
        cx.spawn(async move |weak,cx|{while let Ok(link)=OPENED.1.recv().await {if weak.update(cx,|this,cx|screens::pair::incoming(this,&link,cx)).is_err(){break;}}}).detach();
        let(hub_at,token_file)=(screens::attach::Target::from(&config.hub,&config.token_file),config.token_file.clone());
        let elsewhere=hubs::elsewhere(&config.hub);screens::hubpick::at_start(&config.hub,&config.token_file);let(tx,events)=hub::connect(config);
        // started with a thread's link (the system's handler for backplane://, notification toast click, or tray --open-thread / --open-settings): the hub opens it once the window is up
        if let Some(l)=open_link {
            eprintln!("GPUI_LOG {}",serde_json::json!({"cold_open_link":l}));
            window.activate_window();
            cx.spawn(async move |weak,cx|{let _=weak.update(cx,|this,cx|this.open_deep_link(&l,cx));}).detach();
        }
        screens::place::watch(cx);screens::devbar::watch(cx);screens::hubbar::watch(cx,hub_at,&token_file);
        cx.spawn(async move |weak,cx|{
            while let Ok(first)=events.recv().await {
                let mut batch=vec![first];
                while let Ok(more)=events.try_recv() {
                    batch.push(more);
                    if batch.len()>=64 { break; }
                }
                prof_only!{devprof::queue(batch.len()+events.len());}
                for event in coalesce_events(batch) {
                    if weak.update(cx,|this,cx|this.receive(event,cx)).is_err(){return;}
                }
            }
        }).detach();
        // the keys held show their hints only in the window in use (keys::hint_mode): its focus coming or going draws them again
        cx.observe_window_activation(window,|this,window,cx|{
            // the window's active state as GPUI keeps it, for the KiCad tests (the Linux focus proxy must leave it right: embed_pointer_keys_e2e P4)
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some(){eprintln!("GPUI_LOG {}",serde_json::json!({"window_active":window.is_window_active()}));}
            if window.is_window_active(){screens::blink::window_front();this.solidcraft_reclaim_if_popped(window,cx);
                // back from a terminal or a browser while setup shows its agents: what was installed or signed in there is found now
                crate::screens::onboard::window_active(this);}
            cx.notify()}).detach();
        // streamer mode as this device left it (on, or watching for a capture), before anything identifying is drawn twice
        cx.spawn(async move |weak,cx|{let _=weak.update(cx,|this,cx|this.streamer_apply(cx));}).detach();
        cx.on_focus(&input.focus_handle(cx), window, |this, _, cx| { this.selection_escape(cx); }).detach();
        cx.observe(&input,|this,_,cx|{
            let (text, caret) = { let r = this.input.read(cx); (r.content.to_string(), r.editor().head()) };
            let changed = this.draft_changed(&text);
            if changed { this.selection_escape(cx); }
            let caret_moved = caret != this.screens.last_caret;
            this.screens.last_caret = caret;
            // no notify: the composer is a child of this view, so its own repaints (a key typed, the caret's blink) re-render this view's shell
            // anyway, and the cached parts (part.rs: sidebar, messages, viewer) show nothing of the draft, so typing does not redraw them
            if changed || (caret_moved && text.contains(['@', '>', '%', '#', '&', '~', '$', '/'])) { this.send_draft_at(text, caret, cx); }
        }).detach();
        cx.subscribe(&input,|this,_,event:&screens::composer::ComposerEvent,cx|this.attach_event(event,cx)).detach();
        cx.on_app_quit(|this,cx|{let told=this.remote_leave();this.studio_close();crate::viewers::kicad_pane::release_all();crate::viewers::solidcraft_pane::release_all();this.texts_put_away(cx);this.screens.imp.settle();crate::screens::small_files::flush();crate::screens::waiting_files::close();told();async{}}).detach();
        // Closing the window ends the program at once (the window manager's close, Alt+F4): what must not be lost is put away first (the drafts
        // on disk, a screen recording stopped), then the process exits without gpui's teardown, which drew nothing and took a second or two
        // (the renderer's destroy before the window went, every entity's drop). The hub runs on; it sees the socket close.
        // Cmd+W (keys::CloseWindow, #1198) takes the same path: `close_window`.
        // an installed release: the guard moves CURRENT once an update's hub has run cleanly for a while, after this window reconnected, so it is looked at every 20 s
        if std::env::current_exe().ok().and_then(|me|launch::guarded_install(&me)).is_some(){cx.spawn(async move|this,cx|loop{cx.background_executor().timer(Duration::from_secs(20)).await;if this.update(cx,|this,cx|this.to_moved_build(cx)).is_err(){break}}).detach();}
        // keep focused desk.look fresh without waking any UI repaint while an agent thinks silently past WINDOW_S
        {let tx_beat=tx.clone();let bg=cx.background_executor().clone();cx.background_executor().spawn(async move{loop{bg.timer(Duration::from_secs(screens::desk::BEAT_S)).await;if tx_beat.is_closed(){break}screens::desk::heartbeat(&tx_beat);}}).detach();}
        {closing::asks_in(window,cx.entity().downgrade());let weak=cx.entity().downgrade();window.on_window_should_close(cx,move|_,cx|{if weak.update(cx,|this,cx|this.close_window(cx)).is_err(){std::process::exit(0)}false});}
        Self{pair,paired,hubs:hubs::load(),hub_menu:false,has_hub,input,data:Value::Null,status:"Connecting…".into(),lost:None,silent:None,note:String::new(),error:art::assets_missing().unwrap_or_default(),tx,selected:String::new(),refused_list:None,drafts:saved,sent_wait:None,started,usable:false,first_frame:false,script_done:false,timeline:ListState::new(0,ListAlignment::Bottom,px(screens::timeline::LIST_OVERDRAW)),cats:art::Cats::new(),links_sent:false,links_last:String::new(),sidebar_open:local.sidebar_open,models_pending:false,local,project_page:None,arm_new:None,echo_seq:0,thread_cache:ThreadCache::default(),thread_source:"hub",confirm:None,ack_pending:None,recording:None,ui_epoch:0,controls:Vec::new(),ctl_last:String::new(),probes_last:String::new(),last_layout:String::new(),win_op:None,wake_at:None,reconnected:false,had_hello:false,hub_update_timer:false,app_update_timer:false,hub_upd_ready:false,click_info:None,timing:None,applied_at:None,apply_ms:0.0,render_us:0,swatches,gallery,fonts,theme_override:theme.as_deref().map(|t|t=="light"),script_window:window.window_handle(),steps,pending:None,seq:0,want_focus:false,script_total,screens:{let mut s=screens::Screens::new(cx,target,drafts_path);s.elsewhere=elsewhere;s.splash.had=no_splash;s}}
    }
    /// What the window's close keeps before the process exits: the drafts written (bounded, normally a few ms) and a screen recording ended.
    /// (KiCad's holders first: out of every container before the process ends, kicad_pane::release_all)
    /// The window's close (its red button, the window manager's close, Cmd+W): `before_exit`, its time measured, then the process ends.
    /// Unsaved KiCad work is asked about first (closing.rs): the window then stays until the answer.
    pub fn close_window(&mut self,cx:&mut Context<Self>) {
        let me=cx.entity().downgrade();if !closing::free(cx,move|cx|{let _=me.update(cx,|this,cx|this.close_window(cx));}){return}
        let t=Instant::now();self.before_exit(cx);
        script::metric(self.started,"close",serde_json::json!({"put_away_ms":(t.elapsed().as_secs_f64()*1e6).round()/1e3}));std::process::exit(0)}
    /// The hub answered (at start, and after each restart): when an update moved the install to another build (launch::moved_build), this window is
    /// the old build's program, so it puts its drafts away and starts the new one with the same arguments, as closing and opening it would.
    /// It asks nothing and drops nothing: with unsaved KiCad work it waits for the next look.
    fn to_moved_build(&mut self,cx:&mut Context<Self>)->bool{
        if selfupdate::on_trial(){return false} // a trial (selfupdate.rs) is not CURRENT until its window is up
        let Some(app)=std::env::current_exe().ok().and_then(|me|launch::moved_build(&me)) else {return false};
        if closing::asking()||!closing::unsaved(cx).is_empty(){return false}
        /* i18n-ok: a log line */ eprintln!("GPUI_LOG {}",serde_json::json!({"moved_build":app.display().to_string()}));
        self.put_away(cx);
        let args:Vec<String>=std::env::args().skip(1).collect();
        /* i18n-ok: an env name */ let mut c=std::process::Command::new(&app);c.args(crate::hubs::relaunch_with(&args,&crate::hubs::load())).env_remove("BACKPLANE_GPUI_SCRIPT");
        match c.spawn(){Ok(_)=>{self.remote_leave()();std::process::exit(0)}Err(e)=>{screens::waiting_files::stay();self.list_words_stay(cx);self.status=crate::i18n::tf("gpui.could.not.restart",&[("why",e.to_string().into())]);false}}
    }
    fn before_exit(&mut self,cx:&App) {let told=self.remote_leave();self.put_away(cx);told();}
    /// `before_exit` without the word to another machine: for a restart, which may fail and leave this window as it is.
    fn put_away(&mut self,cx:&App) {self.studio_close();prof_only!{let _=bp_prof::flush_now();}screens::desk::stop_instance_server();if self.screens.detach.window.is_some(){self.local.save();}crate::viewers::kicad_pane::release_all();crate::viewers::solidcraft_pane::release_all();self.texts_put_away(cx);self.screens.imp.settle();crate::screens::small_files::flush();crate::screens::waiting_files::close();/* after the drafts: it may wait for a slow desktop */#[cfg(target_os="linux")]screens::waiters::stop();drop(self.screens.imp.take_recording());}
    fn connection_status(&mut self, s: String) {
        if s!="Connected" {self.screens.projects.launching=None;}
        if s == "Hub is opening its log…" { self.screens.hubbar.snapshot = false; } // i18n-ok: protocol status
        if s != "Connected" {
            screens::notify_diag::interrupted();
            self.remote_disconnected();
            screens::accounts::gateway_lost(self);
            // the uploads' ends are told to the next connection (attach_ends.rs), so their batches stay
            self.screens.attacher.removing.clear();
        }
        // connected again, or a hub opening its log: said at once
        if s != "Connecting…" { self.lost = None; } // i18n-ok: protocol status
        let back = s != self.status;
        if back {
            eprintln!("GPUI_LOG {}",serde_json::json!({"status":s}));
            if s == "Connected" {
                let _ = self.tx.try_send(Command::Rpc("bots.voice".into(),screens::settings::Secret(serde_json::json!({"op":"always"})),"voice"));
            }
            self.status = s;
        }
        if self.status == "Connected" {
            if hub::clears_on_connect(&self.error,self.data["tour"].is_object(),back) { self.error.clear(); }
            screens::hubbar::connected(&mut self.screens.hubbar);
            self.send_unsent();
            self.sync_unsent_bubbles();
            self.send_room_posts();
        }
    }
    fn receive(&mut self,event:Event,cx:&mut Context<Self>) {
        // the same words from another press are that press's: the line is no longer the refused push's (screens::projects::pushed)
        let same_words=self.screens.projects.push_refused.as_ref().is_some_and(|(_,why)|matches!(&event,Event::Refused(e)|Event::Error(e)|Event::Rpc(_,false,e) if e==why));
        // told to every window up to 30 times a second while any page moves: it only wakes the fetcher, and the picture that comes draws its own pane
        let quiet=matches!(event,Event::BrowserShot(..));
        let timed=perf::hooked().then(||(event.name(),Instant::now()));
        if matches!(&event,Event::Error(_))||matches!(&event,Event::Status(s) if s!="Connected"){self.voice_mic_down(cx);if let Some(k)=self.screens.kcomment.as_mut(){k.posting=None;}self.screens.folder_waits.lost();self.screens.popup_fast=None;self.screens.mgmt.plan_ui.note_pending = None;screens::codeedit::cut(self);self.screens.plots.mounted().for_each(|p|p.markup.cut());self.first_cut();} // i18n-ok: protocol status
        if matches!(&event,Event::Status(_)|Event::Error(_)) {self.silent=None;}
        if let Some(s)=hub::status_for(&event){
            if self.status=="Connected" { // i18n-ok: protocol status
                self.lost=Some(Instant::now());self.studio_lost();
                cx.spawn(async move |weak,cx|{cx.background_executor().timer(reconnect::QUIET).await;let _=weak.update(cx,|this,cx|if this.lost.is_some(){cx.notify();});}).detach();
            }
            self.status=s.into();
        }
        #[cfg(all(any(unix, windows), feature = "kicad-blood"))]
        if matches!(&event, Event::Restarting(_) | Event::Error(_))
            || matches!(&event, Event::Status(status) if status != "Connected")
        {
            viewers::kicad_blood_embed::set_hub(None, cx);
        }
        match event {
            Event::NetWake=>{self.wake_at=Some(Instant::now());self.m("net",serde_json::json!({"event":"hub_reachable_again"}));},
            Event::Picture(r,timing)=>{
                self.screens.hubbar.snapshot = r["shown"].is_object();
                self.screens.parts.project_fold.picture(&mut self.data, &r["shown"]);
                let t_apply=Instant::now();self.ui_epoch+=1;
                if let Some(w)=self.wake_at.take(){self.reconnected=true;self.m("net",serde_json::json!({"event":"reconnected","ms":(w.elapsed().as_secs_f64()*1e6).round()/1e3}));}
                let mut r=r;let prev=self.data["thread"].take();let prev_bot=self.data["bot"].take();self.data=r["shown"].take();self.sync_room_posts();{use screens::attach_ends::keep;let open:Vec<&str>=r["attachAgain"].as_array().into_iter().flatten().filter_map(|p|p.as_str()).collect();keep(&prev,&mut self.data["thread"],&open);keep(&prev_bot,&mut self.data["bot"],&open);}screens::sound::on_data(&self.data);if self.screens.streamer.why.is_some(){self.streamer_apply(cx);}mousecfg::apply(&self.data["mouse"]);crate::viewers::kicad_pane::test_hold_key(&mut self.data);screens::picker::reconcile_fav_pending(&self.data["thread"],&mut self.screens.pick.fav_pending);self.screens.settings_ui.in_flight.reconcile(&self.data["settings"]);self.picker_migrate_local_favs();self.picture_applied(cx);self.kicad_warm();screens::histbar::picture(self);
                #[cfg(all(any(unix, windows), feature = "kicad-blood"))]
                {
                    let addr = self.screens.attacher.target.as_ref().map(|target| target.addr.as_str());
                    let pid = viewers::kicad_blood_embed::local_hub(addr, &self.data["thread"]);
                    viewers::kicad_blood_embed::set_hub(pid, cx);
                }
                self.timeline_picture(prev,&r["window"]);
                if self.data["deleting"].is_object(){eprintln!("GPUI_LOG {{\"deleting\":{}}}",self.data["deleting"]["id"]);}let selected=string(&self.data["thread"],"id");
                screens::accounts::thread_changed(self,&selected);if !selected.is_empty() {let selected=screens::attach::raw_id(&selected).to_string();self.picture_arrived(&selected,cx);self.selected=selected;self.say_lost();screens::asks::sync(self,cx);let open:Vec<String>=r["attachAgain"].as_array().into_iter().flatten().filter_map(|p|p.as_str().map(str::to_string)).collect();self.look_for_files(&open,cx);} else {self.room_arrived(cx);}
                self.thread_source="hub";
                if let Some((label,t0))=self.confirm.take(){self.m("input",serde_json::json!({"step":label,"ok":true,"latency_ms":(t0.elapsed().as_secs_f64()*1e6).round()/1e3,"source":"hub"}));}
                self.apply_ms=t_apply.elapsed().as_secs_f64()*1000.0;self.timing=Some(timing);self.applied_at=Some(Instant::now());self.adopt_new(cx);self.edit_due(cx);self.edit_pending_due(cx);crate::viewers::boards::edit_due(self,cx);
                // A shown view also acknowledges the connection. Handle both with one notification.
                self.connection_status("Connected".into()); // i18n-ok: protocol status translated by trs when drawn
            },
            // A typed letter the hub now holds. The key itself was drawn when it was pressed; the sidebar, the messages and the viewer are as they were.
            Event::DraftSeen(seen,timing)=>{
                let drawn=self.draft_seen(seen,cx);
                if let Some((label,t0))=self.confirm.take(){self.m("input",serde_json::json!({"step":label,"ok":true,"latency_ms":(t0.elapsed().as_secs_f64()*1e6).round()/1e3,"source":"hub"}));}
                self.timing=Some(timing);self.applied_at=Some(Instant::now());
                if let Some((name,t0))=timed {perf::event(name,t0);}
                if drawn {cx.notify();}
                return;
            },
            Event::Plot(b)=>self.plot_received(b,cx),
            #[cfg(feature="cef")]
            Event::Answer(id,reply) if id>>48==0x6273=>{
                for (_,page) in self.screens.browser.iter().chain(&self.screens.browser_kept) {
                    page.update(cx,|p,cx|p.first_answer(id,&reply,cx));
                }
            },
            Event::Answer(id,reply) if id>>48==0x6272=>{
                if let Some((_,page))=&self.screens.browser { page.update(cx,|p,cx|p.context_answer(id,&reply,cx)); }
            },
            Event::Answer(id,reply) if id==screens::unsent::TAG=>{let ok=reply["ok"]==true;let why=if ok {String::new()} else {hub::rpc_error(&reply)};if let Some(done)=self.screens.unsent.answered_out_item(ok,&why){if ok {let open=self.data["thread"]["id"].as_str().unwrap_or("");if screens::unsent::thread_matches(&done.thread,open)&&!self.data["thread"]["entries"].as_array().is_some_and(|rows|rows.iter().any(|r|r["id"].as_str()==Some(done.msg.as_str()))){self.echo_sent_msg(&done.text,Some(&done.msg));}self.voice_sent(cx);}}self.send_unsent();self.sync_unsent_bubbles();cx.notify();},
            Event::Answer(tag,reply) if screens::unsent::is_room_tag(tag)=>{let ok=reply["ok"]==true;let why=if ok {String::new()} else {hub::rpc_error(&reply)};self.screens.unsent_rooms.answered_asked(tag,ok,&why);self.room_posts_changed(cx);},
            Event::HubOffer(text)=>screens::hubpick::offered(self,&text,cx),
            Event::KicadEditor(digest,text)=>self.kicad_info(digest,&text,cx),
            Event::SolidCraftEditor(digest,text)=>self.solidcraft_info(digest,&text,cx),
            Event::KicadUpdate(k,v)=>screens::kicad_update::seen(self,&k,&v,cx),
            Event::KicadReply(m,reply) if m=="kicad.install"=>screens::kicad_update::replied(self,&reply,cx),
            Event::KicadReply(m,reply) if m=="kicad.redline"=>screens::redline::reply(self,reply,cx),
            Event::KicadReply(m,reply) if m=="editor.kicad.capture"||m=="kicad.comment.post"=>self.kcomment_reply(&m,reply,cx),
            Event::KicadReply(m,reply) if m=="kicad.shell"=>screens::shell::replied(self,&reply,cx),
            Event::KicadShell(key,text)=>{if self.screens.shell.info(&key,&text){cx.notify();}},
            Event::KicadReply(m,reply)=>self.kicad_reply(m,reply,cx),
            Event::SolidCraftReply(m,reply)=>self.solidcraft_reply(m,reply,cx),
            Event::KicadComment(text)=>self.kicad_comment(&text,cx),
            Event::KicadProgress(text)=>{let v:serde_json::Value=serde_json::from_str(&text).unwrap_or_default();for p in self.kicad_panes(){p.update(cx,|p,cx|p.set_progress(v.clone(),cx));}},
            Event::Mgmt(key,text)=>{{let viewer=&self.data["thread"]["viewer"];let open=if viewer["open"]=="review" {viewer["review"]["tabs"].as_array().is_some_and(|tabs|tabs.iter().any(|t|t["page"]=="checks" && t["on"]==true))}else{screens::mgmt::shows(viewer["open"].as_str().unwrap_or("")) && self.screens.mgmt.peek()["open"]=="checks"};if !key.starts_with("review.clicked.") || key.strip_prefix("review.clicked.")==Some(self.screens.mgmt.digest.as_str()){screens::mgmt_checks::seen(&self.screens.mgmt.checks,&key,&text,open);}}if self.screens.mgmt.info(&key,&text){self.ui_epoch+=1;cx.notify();}},
            Event::KicadReload(text)=>{let v:serde_json::Value=serde_json::from_str(&text).unwrap_or_default();for p in self.kicad_panes(){p.update(cx,|p,cx|p.set_reload(v.clone(),cx));}},
            Event::KicadCoedit(text)=>{let v:serde_json::Value=serde_json::from_str(&text).unwrap_or_default();for p in self.kicad_panes(){p.update(cx,|p,cx|p.set_coedit(v.clone(),cx));}},
            Event::Moved(home,ws,token_file,paired)=>{self.studio_close();
                self.screens.attacher.batches.clear();self.screens.attacher.removing.clear();
                eprintln!("GPUI_LOG {}",serde_json::json!({"hub":"using","text":home.clone().unwrap_or_default()}));
                selfupdate::set_using(home.as_deref());screens::hubpick::moved(self,home,ws,token_file,paired,cx);},
            Event::Using(home)=>{self.studio_close();
                // another hub: it has none of this one's files
                self.screens.attacher.batches.clear();self.screens.attacher.removing.clear();
                self.screens.files.pdf.disconnect();
                eprintln!("GPUI_LOG {}",serde_json::json!({"hub":"using","text":home.clone().unwrap_or_default()}));self.hub_upd_ready=false;selfupdate::set_using(home.as_deref());self.screens.offers.on_home=home;cx.notify();},
            Event::Answer(id,reply) if id >> 48 == 0x6b63 => {
                if self.screens.kcomment.as_ref().and_then(|k| k.posting.as_ref()).is_some_and(|p| p.0 == id) {
                    self.kcomment_reply("kicad.comment.post", reply, cx);
                }
            }
            Event::Answer(id,reply) if screens::asks::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if self.studio_answer(id,&reply,cx)=>{},
            Event::Answer(id,reply) if self.remote_answer(id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::codeedit::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::queue::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::settings::todo_answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::enterprise_libs::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::team::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::order::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::hubpick::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::mgmt::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply) if screens::mgmt_checks::answered(self,id,&reply,cx)=>{},
            Event::Answer(id,reply)=>if !screens::projects::answered(self,id,&reply,cx) {screens::improvements::answered(self,id,reply,cx)},
            // the refusal that comes next is the board page's own question, not a press: `page_says` below
            Event::Data(tag,_) if tag=="page-refused" => {self.screens.page_refused=Some(String::new());},
            Event::Data(tag,x) if tag=="folder-waits" => { if self.screens.folder_waits.told(&x) { self.ui_epoch+=1;cx.notify(); } }
            Event::Data(tag,left) if tag=="to-list" => self.to_list(left.as_str().unwrap_or(""),cx),
            // the hub twice did not take an upload's end: the box is free again, and the person is told
            Event::Data(tag,files) if tag=="files" => { self.screens.attacher.waiting=files;self.files_while_loading(cx); }
            Event::Data(tag,path) if tag=="attach-lost" => { self.screens.attacher.give_up(path.as_str().unwrap_or(""));self.error=crate::i18n::t("upload.failed");self.ui_epoch+=1;cx.notify(); }
            Event::Data(tag,_) if tag=="attach-failed" => { if self.say_lost() { cx.notify(); } }
            // a page's Send whose thread the hub would not make (its machine away...): the text goes back in the box, the error is shown (Refused, next)
            // a message the hub has put together (with files, or an answer to another): from here on it goes like plain text, under its one id
            Event::Data(tag,v) if tag=="unsent" => { if let Ok(item)=serde_json::from_value::<screens::unsent::Item>(v) {
                if let Some((_,_,echo))=self.sent_wait.take() {if let Some(id)=echo {self.drop_row(&id,cx);}}
                else if self.input.read(cx).content.trim()==item.text {self.empty_box(cx);} // a command kept its text in the box until now
                self.screens.unsent.adopt(item);self.send_unsent();self.sync_unsent_bubbles();self.timeline_to_end();cx.notify(); } }
            // no thread was made (a refused fork, New thread, Buy it...): the window waits for none, so another one that appears does not take it there
            Event::Data("make-refused",_) => { self.arm_new=None; self.end_new_words(cx); }
            Event::Data(tag,why) if tag=="create-refused" => { if let Some(text)=screens::projects::take_back(&mut self.screens.projects.first_send) { self.arm_new=None; self.screens.projects.refused=crate::i18n::tf("gpui.hub.refused.it", &[("why", crate::i18n::trs(why.as_str().unwrap_or("")).into())]);
                let now=self.input.read(cx).content.to_string(); if let Some(t)=screens::projects::give_back(text,&now,&mut self.screens.projects.restore) { self.input.update(cx,|i,cx|i.set(t,cx)); } } cx.notify(); }
            // the hub made the thread a New thread asked for (here or on a linked machine): it is opened by the id the reply carries, not looked for in the lists
            // the hub made the thread a New thread asked for (its id in the reply). A page's Send: its text goes to that thread at once, by id (on a linked
            // machine the thread shows here once that machine sends it, which the message makes it do); the window opens it as soon as its lists hold it
            Event::Data(tag,v) if tag=="created" => { eprintln!("GPUI_LOG {}",serde_json::json!({"created":v,"armed":self.arm_new.is_some(),"first":self.screens.projects.first_send.is_some()})); if let (Some(_),Some(id))=(self.arm_new.clone(),v.as_str().filter(|s|!s.is_empty())) {
                if let Some(text)=screens::projects::take_back(&mut self.screens.projects.first_send) { let first=screens::projects::first_item(id,&text);let _=self.tx.try_send(screens::projects::first_message(&first)); self.screens.projects.sending.push(first);
                    // made: the text has gone as its first message, so the box empties now (unless the person has typed on since)
                    if self.input.read(cx).content.to_string()==text { self.input.update(cx,|i,cx|i.set(String::new(),cx)); } }
                self.error.clear();
                if id.contains('~') { self.note=crate::i18n::trs("Sent. The thread opens here as soon as that machine has it."); }
                self.screens.projects.made=Some((id.to_string(),None)); self.adopt_new(cx); } cx.notify(); }
            // /project: the hub made the project (its thread is opened as a New thread's is, `created` next); the command leaves the box. A folder that
            // holds something: the Add project dialog opens on it, where Add takes it as it is
            Event::Data(tag,v) if tag=="project-made" => { let now=self.input.read(cx).content.to_string(); if screens::sidebox::makes_project(&now) { self.input.update(cx,|i,cx|i.set(String::new(),cx)); self.drafts.remove(&self.selected); self.screens.drafts.set(&self.selected,""); let _=self.tx.try_send(Command::Draft(String::new())); } if let Some(n)=v.as_str().filter(|n|!n.is_empty()) { self.note=crate::i18n::trs(n); } cx.notify(); }
            Event::Data(tag,v) if tag=="project-exists" => { self.arm_new=None; self.end_new_words(cx); if let Some(d)=v.as_str() { let _=self.tx.try_send(Command::Action("proj-exists".into(),d.to_string())); } cx.notify(); }
            Event::Data("keybinds-changed",_)=>screens::settings::keybinds::fetch(self),
            Event::Data("keybinds", v)=>screens::settings::keybinds::receive(self,v,cx),
            Event::Data("pdf-session", v) => screens::filesui::pdf_session(self, &v),
            Event::Data("files-pdf", v) => screens::filesui::pdf_done(self, &v, cx),
            Event::Data(tag, v) if tag == "dock-probe" => screens::plotview::dock_probe_reply(self, &v, cx),
            Event::Data(tag, v) if tag == "dock-watch" => self.dock_watch(&v, cx),
            Event::Data(tag,v) if tag==streamer::TAG => self.streamer_ids(&v,cx),
            Event::Data(tag,v) if tag=="hubupd" => { if self.hub_upd_ready && selfupdate::hub_said(&v) { self.app_check(cx); } cx.notify(); }
            // a press that was given up (presses.rs): in Settings where the person looks, else over the message box
            Event::Data(tag,text) if tag=="press-lost" =>{let text=text.as_str().unwrap_or("").to_string();eprintln!("GPUI_LOG {}",serde_json::json!({"press_lost":text}));if screens::settings::is_open(self){self.screens.settings_ui.in_flight.on_refused();self.screens.settings_ui.refused=Some(text);}else{self.note=text;}self.ui_epoch+=1;cx.notify();},
            Event::Data(tag,v) if tag=="names" => { screens::xprobe::got_names(self,&v); cx.notify(); }
            Event::Data(tag,v) if tag=="xsel" => { screens::xprobe::got_select(self,&v); cx.notify(); }
            Event::Data(tag,v) if tag=="xsel-tap" => { eprintln!("GPUI_LOG {}",serde_json::json!({"event":"xprobe_tap","ok":v["ok"],"kicad":v["kicad"],"found":v["found"],"error":v["error"]})); }
            #[cfg(feature = "dev-profile")] Event::Data("dev-profile", v) => devprof::hub_report(v),
            Event::Data("composer-launch", v) => {
                let pending = self.screens.projects.launching.take();
                if let Some((source,page,sent))=pending {
                    if v["ok"]!=true {
                        self.error=screens::settings::reply_error(&v);
                    } else if let Some(id)=v["result"]["thread"].as_str() {
                        let here = page == self.project_page && (page.is_some() || source == self.selected);
                        if !here && page.is_none() && self.drafts.get(&source) == Some(&sent) {
                            self.drafts.remove(&source);
                            self.screens.drafts.set(&source,"");
                        }
                        if here && self.input.read(cx).content.as_ref()==sent {
                            self.screens.pending_draft=None;
                            self.screens.popup_fast=None;
                            self.input.update(cx,|i,cx|i.set(String::new(),cx));
                            if page.is_none() {
                                self.drafts.remove(&source);
                                self.screens.drafts.set(&source,"");
                                let _=self.tx.try_send(Command::Draft(String::new()));
                            }
                        }
                        if let Some(prompt)=v["result"]["unsent"].as_str() {
                            self.screens.drafts.set(id,prompt);
                            self.drafts.insert(id.to_owned(),prompt.to_owned());
                            self.error=string(&v["result"],"note");
                            for path in v["result"]["files"].as_array().into_iter().flatten() {
                                let _=self.tx.try_send(Command::Action("attach-end".into(),serde_json::json!({"attached":path,"thread":id}).to_string()));
                            }
                        }
                        if here {
                            self.screens.projects.made=Some((id.to_string(),Some((source,page))));
                            if id.contains('~') && v["result"]["unsent"].is_null() {self.note=crate::i18n::trs("Sent. The thread opens here as soon as that machine has it.");}
                            self.adopt_new(cx);
                        }
                    }
                    cx.notify();
                }
            }
            Event::Data("composer-popup", v) => {
                prof_only! { devprof::arrived(devprof::Await::Data("composer-popup"), None); }
                let seq = v["seq"].as_u64().unwrap_or(0);
                let th = v["thread"].as_str().unwrap_or("");
                let box_th = screens::box_thread(&self.selected, self.project_page.is_some());
                let cur_seq = self.screens.popup_fast.as_ref().map_or(0, |f| f.seq);
                if th == box_th && seq >= cur_seq {
                    let draft = v["draft"].as_str().unwrap_or("").to_string();
                    let caret = v["caret"].as_u64().map_or(draft.len(), |n| n as usize);
                    let rows = v["skills"].as_array().cloned().unwrap_or_default();
                    self.screens.popup_fast = Some(screens::PopupFast {
                        thread: th.to_string(),
                        draft,
                        caret,
                        seq,
                        position: v["position"].clone(),
                        rows,
                    });
                    cx.notify();
                }
            }
            Event::Data("export10", v) => screens::export10::got(self, &v, cx),
            Event::Data("thread-context", v) => screens::thread_context::got(self, v, cx),
            Event::Data("approval-grants" | "approval-grant-revoke", v) => { approval_cards_view::set_grants_data(&v); cx.notify(); }
            Event::Data("push-status", v) => { screens::notify_diag::on_status(&v); cx.notify(); }
            Event::Data("push-act", v) => { approval_cards_view::keep_refusal("push", "action", &v); screens::notify_diag::request_status(&self.tx); cx.notify(); }
            Event::Data("push-test", v) => { screens::notify_diag::on_test(&v); screens::notify_diag::request_status(&self.tx); cx.notify(); }
            Event::Data("bot-tasks", v) => { bot_tasks_view::set_tasks_data(&v); cx.notify(); }
            Event::Data("bot-task-act", v) => { bot_tasks_view::apply_task_act_reply(&v); cx.notify(); }
            Event::Data("focus-get" | "focus-act", v) => { screens::focus::apply_reply(self, v, cx); }
            Event::Data("browser-clip", v) => { if let Some(t) = v["text"].as_str().filter(|s| !s.is_empty()) { cx.write_to_clipboard(ClipboardItem::new_string(t.to_string())); } }
            Event::Data("approval-cards", v) => { approval_cards_view::set_cards_data(&v); cx.notify(); }
            Event::Data("approval-decide", v) => { if approval_cards_view::apply_decide_reply(&v) { screens::asks::not_granted(); } cx.notify(); }
            Event::Data("layout-refusal", v) => screens::tile_menu::refused(self, &v, cx),
            Event::Data(tag,v)=>if tag=="enterprise-changed" {screens::enterprise::changed(self);screens::team::changed(self)} else if tag=="enterprise" {screens::enterprise::got(self,v,cx);screens::team::session(self)} else if tag=="google-changed" {screens::google::changed(self)} else if tag=="link-open" {self.agent_link(v["url"].as_str().unwrap_or(""),cx)} else if tag=="google" {screens::google::got(self,v,cx)} else if tag=="acct-moveall" {screens::accounts::moved(self,&v)} else if tag==screens::accounts::GATEWAY_TAG {screens::accounts::gateway_got(self,v,cx)} else if tag==screens::usage_chart::TAG {screens::usage_chart::got(self,v,cx)} else {screens::accounts::got(self,v,cx)},
            Event::Voice(f)=>self.voice_frame(f,cx),
            Event::Rpc("voice",ok,why)=>{if !ok{self.error=why;}},
            // the first message of a thread a page's Send made: refused, the text goes back to that thread and the error shows; taken, it is done.
            // While that thread is not open yet (a linked machine's may never be) the text is in the empty box too, which is no thread's
            Event::Rpc("first-message",ok,why)=>{ if let Some((thread,text,why))=screens::projects::first_answered(&mut self.screens.projects.sending,&why).filter(|_|!ok) {
                    let page=self.project_page.is_some();
                    let waits=self.screens.projects.made.as_ref().is_some_and(|m|m.0==thread)&&(page||self.selected.is_empty());
                    if waits&&self.input.read(cx).content.trim().is_empty() {self.input.update(cx,|i,cx|i.set(text.clone(),cx));}
                    screens::queue::words_back(self,thread,&text,cx);
                    if page {self.screens.projects.refused=why;} else {self.error=why;} } cx.notify(); },
            Event::Term(key,pid,b,reset,state)=>self.term_frame(&key,pid,&b,reset,state,cx),
            Event::Hello=>{if self.to_moved_build(cx){return}self.history_lost();screens::projects::reconnected(&mut self.screens.projects);self.screens.plot.reset_sheet_gens();screens::desk::reset();self.hub_upd_ready=true;self.ask_hub_update(cx);self.streamer_hello(cx);screens::enterprise::refresh_status(self);let was=std::mem::replace(&mut self.had_hello,true);self.term_rejoin(cx);if was{self.kicad_rejoin(cx);self.solidcraft_rejoin(cx);/* the viewer's state again on the new connection (whose page holds KiCad: Follow agent, kicad/follow.rs) */self.screens.last_state.clear();screens::plotview::report_state(self);}{let key=self.screens.offers.on_home.clone().or_else(||self.hubs.first().map(|h|h.key.clone())).unwrap_or_default();let others=hubs::others(&self.hubs,&key);self.screens.unsent_rooms.others=others.clone();self.screens.unsent.others=others;}self.screens.unsent.live=true;self.send_unsent();self.sync_unsent_bubbles();self.screens.unsent_rooms.live=true;self.room_posts_changed(cx);},
            Event::Star(v)=>self.star_offer(&v,cx),
            Event::TmNotice(v)=>self.tm_notice(&v,cx),
            Event::GpNotice(v)=>self.gp_notice(&v,cx),
            Event::Rpc("hubchk",_,_)=>{cx.spawn(async move|this,cx|{for secs in [3,17] {cx.background_executor().timer(Duration::from_secs(secs)).await;if this.update(cx,|this,cx|this.ask_hub_update(cx)).is_err(){break}}}).detach();},
            // Delete message (screens/msgdel.rs): the hub's refusal is shown; what it deleted leaves with the view's next picture
            Event::Rpc("msg-delete",ok,why)=>{
                if let Some(id)=screens::msgdel::replied(&mut self.error,&self.selected,ok,&why) {self.drop_row(&id,cx);}
                cx.notify();},
            Event::Rpc("browser-teach",ok,why)=>if !ok {
                if let Some((_,page))=&self.screens.browser { page.read(cx).tools.clone().update(cx,|t,cx|t.error(why,cx)); }
            },
            Event::Rpc("ctx-rpc"|"planmode",ok,why)=>{if !ok {self.error=why;cx.notify();}},
            Event::Rpc("mgmt",ok,why)=>{self.screens.mgmt.error=if ok{String::new()}else{why};cx.notify();},
            Event::Rpc("models-fav",ok,why)=>self.picker_fav_replied(ok,&why,cx),
            Event::Rpc("models-fav-migrate",ok,why)=>self.picker_fav_migrate_replied(ok,&why,cx),
            Event::Rpc(tag,ok,why)=>if tag=="term"{if !ok{self.error=format!("Terminal: {why}");}}else if tag=="enterprise"{screens::enterprise::done(self,ok,&why)}else if tag=="google"{screens::google::done(self,ok,&why)}else if tag.starts_with("acct"){screens::accounts::done(self,tag,ok,&why,cx)}else if tag=="fileopen" {if !ok {self.error=why;}} else if tag=="plan" {screens::mgmt_plan::answered(self,ok,&why,cx)} else if tag.starts_with("files") {screens::filesui::rpc_done(self,tag,ok,&why,cx)} else {screens::settings::rpc_done(self,tag,ok,&why,cx)},
            Event::PlotTooBig(n)=>self.screens.plot.too_big(n),
            Event::Refs(a,_)|Event::Steps(a,_) if !screens::histbar::ours(&self.selected,&self.screens.plots[0].hist.asked,&a)=>{},
            Event::Refs(_,r)=>{ if r.get("resolved").is_some() { screens::histbar::resolved(self,&r,cx); } else { let hist=&mut self.screens.plots[0].hist; hist.refs_why=screens::histbar::refs_why(&r); hist.refs=if hist.refs_why.is_empty() {screens::plot::refs_of(&r)} else {None}; } cx.notify(); }
            Event::Steps(_,r)=>{ self.screens.plots[0].hist.steps=screens::histbar::steps_of(&r); screens::histbar::arrived(self); cx.notify(); }
            Event::Sheets(sf)=>{ self.screens.plot.receive_sheets(sf.root, sf.slot, sf.seq, &sf.rows, &sf.boxes, &sf.refs); cx.notify(); }
            Event::BrowserDownload(event)=>{
                if let Some((_,page))=self.screens.browser.iter().chain(&self.screens.browser_kept).find(|(o,_)| event["bot"]==*o) {
                    page.update(cx,|p,cx|p.take_download(&event,cx));
                }
            },
            Event::BrowserTeach(owner,draft,text)=>{
                let key=(owner.clone(),draft);
                if text.is_empty(){ self.screens.browser_teach.remove(&key); }
                else if self.screens.browser_teach.len()<512 || self.screens.browser_teach.contains_key(&key) { self.screens.browser_teach.insert(key,text.clone()); }
                if let Some((_,page))=self.screens.browser.iter().chain(&self.screens.browser_kept).find(|(o,_)| *o==owner) {
                    page.read(cx).tools.clone().update(cx,|t,cx|t.info(draft,&text,cx));
                }
            },
            Event::BrowserTabs(owner,text)=>{
                let offered=self.browser_offered();
                if text.is_empty() { self.screens.browser_tabs.remove(&owner); }
                else if self.screens.browser_tabs.contains_key(&owner) || self.screens.browser_tabs.len() < 256 { self.screens.browser_tabs.insert(owner.clone(), text.clone()); }
                if let Some((o,page))=&self.screens.browser {if *o==owner {let page=page.clone();page.update(cx,|p,cx|p.set_tabs(&text,cx));}}
                self.browser_follow();
                // a waiting question's card has Open Browser from now, or no more
                if self.browser_offered()!=offered {self.ui_epoch+=1;cx.notify();}
            },
            Event::BrowserShot(owner,_n)=>{if let Some((o,page))=&self.screens.browser {if *o==owner {page.read(cx).shot_arrived();}}},
            Event::BrowserDrive(owner,mode)=>{
                if mode.is_empty() { self.screens.browser_drive.remove(&owner); }
                else if self.screens.browser_drive.contains_key(&owner) || self.screens.browser_drive.len() < 256 { self.screens.browser_drive.insert(owner.clone(), mode.clone()); }
                if let Some((o,page))=&self.screens.browser {if *o==owner {let page=page.clone();let taken=!mode.is_empty();page.update(cx,|p,cx|p.set_taken(taken,cx));}}
            },
            Event::TrayAction(action,thread)=>{
                eprintln!("GPUI_LOG {}",serde_json::json!({"tray_action":action,"thread":thread}));
                // On X11/Xwayland, activate_window() sends EWMH _NET_ACTIVE_WINDOW (unminimizing and raising
                // the window); on Wayland compositors that decline focus stealing without an xdg_activation_v1
                // token, the window manager surfaces it via the demands-attention/urgent hint.
                self.focus_window(cx);
                match action.as_str() {
                    "thread" if !thread.is_empty()=>{ self.open_deep_link(&format!("backplane://thread/{thread}"), cx); }
                    "settings"=>{ self.open_deep_link("backplane://settings/appearance", cx); }
                    _=>{}
                }
                cx.notify();
            },
            Event::TrayQuit=>{
                eprintln!("GPUI_LOG {}",serde_json::json!({"tray_quit":true}));
                // The hub stops all of Backplane after this, so it is told to wait before anything here takes time: until this window has gone, or the person stays.
                let tx=self.tx.clone();
                let say=move|asking:bool|{let _=tx.try_send(Command::Rpc("tray.quit".into(),screens::settings::Secret(serde_json::json!({"asking":asking})),"desk"));};
                say(true);
                self.close_window(cx);
                closing::if_they_stay(move||say(false));
            },
            Event::ViewShow(thread,kind,path,frame,token,asked)=>{if asked&&!thread.is_empty()&&!screens::viewer::on_screen(&self.selected,&thread)&&screens::viewer::shows_model(&kind,&path){self.screens.asked_shows.insert(thread.clone(),(kind.clone(),path.clone()));}self.view_show(&thread,&kind,&path,&token,cx);self.kicad_bring(&thread,&frame,cx);self.solidcraft_follow(&thread,&path,cx);},
            Event::Pick(reply)=>{ let cur_key = screens::plotview::slot_key(self, reply.slot).unwrap_or_default(); let matched = screens::plotview::pick_reply_matches(self.screens.pick_slot, &cur_key, self.screens.pv(reply.slot).picked.as_ref(), reply.slot, &reply.key, reply.chunk, reply.info); if !matched { return; } let slot = reply.slot; let card = screens::plot::card(&reply.text); let dbl_target = { let pv = self.screens.pv(slot); pv.card = card.clone(); pv.pending_dbl_sheet.take().filter(|(k, ch, inf)| *k == reply.key && *ch == reply.chunk && *inf == reply.info).map(|(k, _, _)| (k, pv.sheet_ordinal)) }; if let Some(c) = card { if let Some((fkey, ord)) = dbl_target { let nav = { let (sheets, _) = screens::sheets::for_slot(self, slot, &fkey); let here = screens::sheets::active(sheets, &fkey, ord); screens::sheets::card_target(&c, sheets, here, &fkey).map(|(idx, file, _)| (idx, file)) }; if let Some((idx, file)) = nav { screens::sheets::open_sheet(self, slot, idx, file, &fkey, cx); return; } } screens::plotview::cross_probe(self, slot, &c); } screens::plotview::flush_pending_ctx(self, slot, cx); screens::plotview::report_state(self); cx.notify(); }
            Event::Probe(slot,m) if slot>=3=>{ screens::plotview::frame_on(self,slot-3,&m); cx.notify(); }
            Event::Probe(slot,m)=>{ eprintln!("GPUI_LOG {}",serde_json::json!({"event":"probe_lit","slot":slot,"n":m.len()})); let pv=self.screens.pv(slot); if (pv.picked.is_some() || !pv.probe_at.ends_with('\u{1}')) && pv.lit.len()<20000 { pv.lit.extend(m); } cx.notify(); }
            Event::Status(s)=>self.connection_status(s),
            Event::Silent(secs)=>self.silent=secs,
            Event::Accepted if self.sent_wait.take().is_some()=>{self.voice_sent(cx);self.timeline_to_end();},
            Event::Accepted=>{self.empty_box(cx);self.voice_sent(cx);self.timeline_to_end();}, // (the file too: the box's own change comes after the map entry is gone, and would not clear it)
            Event::Older(cursor,page)=>self.older_landed(cursor,page,cx),
            // a hub that said it is restarting: the strip says so, calmly, in place of the red disconnect line, and any in-flight send queues for reconnect
            Event::Restarting(t)=>{eprintln!("GPUI_LOG {}",serde_json::json!({"restarting":t}));screens::hubbar::restarting(&mut self.screens.hubbar,&t);self.first_cut();self.screens.unsent.lost();self.screens.unsent_rooms.lost();self.room_posts_changed(cx);self.sync_unsent_bubbles();},
            Event::Error(e)=>{screens::asks::may_send_again();if self.workspace() == screens::hubbar::Workspace::Loaded{self.error=e;}self.screens.unsent.lost();self.screens.settings_ui.in_flight.clear();screens::accounts::gateway_lost(self);self.sent_back(cx);self.screens.unsent_rooms.lost();self.room_posts_changed(cx);self.sync_unsent_bubbles();},
            Event::Unpaired=>screens::pair::revoked(self,cx),
            // a refused view leaves no page to wait for: the pressed tab gives way at once, and the window says why
            // while Settings is open the refusal is a press of its own (a Pair, a Save): said there, not left on the thread's line for after it shuts
            Event::Refused(e)=>{self.screens.nav.refused();screens::asks::may_send_again();let of_page=self.screens.page_refused.take().is_some_and(|p|p.is_empty());eprintln!("GPUI_LOG {}",serde_json::json!({"refused":e.chars().take(160).collect::<String>()}));if self.screens.proposals.refuse(&e){}else if screens::settings::is_open(self){self.screens.settings_ui.refused=Some(e);self.screens.settings_ui.in_flight.on_refused();}else{self.screens.page_refused=of_page.then(||e.clone());self.error=e;}self.sent_back(cx);screens::viewer::forget_press();self.screens.rail_pending=None;self.screens.rail_at=None;self.ui_epoch+=1;cx.notify();}, // drawn now: a composer command's refusal (/project, /btw) came with no picture to repaint it
            Event::Note(n)=>{eprintln!("GPUI_LOG {}",serde_json::json!({"note":n}));self.note=n;self.ui_epoch+=1;cx.notify();},
            // the hub moved the composer on: a command left it, or the conversation's draft came back after an intent was saved. Another thread's is kept for when it opens
            Event::Compose(th,text)=>{let (text,own)=screens::projects::intent_text(&mut self.screens.projects.intent_edit,&th,text);if own&&th==self.selected {let _=self.tx.try_send(Command::Draft(text.clone()));}if th==self.selected {self.input.update(cx,|input,cx|input.set_while_composing(&text,cx));}if text.is_empty(){self.drafts.remove(&th);}else{self.drafts.insert(th.clone(),text.clone());}self.screens.drafts.set(&th,&text);},
        }
        // the board page's refusal goes from the thread's line as soon as the page gives the same reason itself; a press's refusal never does
        if let Some(e)=self.screens.page_refused.as_ref().filter(|e|!e.is_empty()) {
            if *e!=self.error {self.screens.page_refused=None;}
            else if screens::viewer::page_says(&self.data["thread"],&self.screens.plot,e) {self.error.clear();self.screens.page_refused=None;cx.notify();}
        }
        if same_words||self.screens.projects.push_refused.as_ref().is_some_and(|(_,why)|*why!=self.error) {self.screens.projects.push_refused=None;}
        if let Some((name,t0))=timed {if name=="picture" {if let Some(t)=&self.timing {perf::picture(t,self.apply_ms);}prof_only!{devprof::set_scale(&self.data);}}perf::event(name,t0);}
        if !quiet {cx.notify();}
    }
    /// The header's search: show the sidebar and give its search box the keys.
    /// The sidebar folded or unfolded (a click, a key or a script step): this device remembers it.
    pub fn sidebar_toggle(&mut self,cx:&mut Context<Self>){self.sidebar_open=!self.sidebar_open;self.local.sidebar_open=self.sidebar_open;self.local.save();self.ui_epoch+=1;cx.notify();}
    /// Whether the picture is light: the command line's choice, else this device's, else the hub's.
    pub fn light(&self)->bool{self.theme_override.unwrap_or_else(||self.local.light(self.data["theme"]=="light"))}
    /// A press of a `local:<name>` button in the settings dialog: this device's own setting, applied here and kept in the local file; the hub hears nothing.
    pub fn local_press(&mut self,name:&str,value:&str,cx:&mut Context<Self>){
        if name=="app-check"{self.app_check(cx);return;}
        if name=="app-check-stop"{selfupdate::stop_check();cx.notify();return;}
        if name=="app-restart"{
            if !selfupdate::can_restart_now() {
                self.note=crate::i18n::trs("Close other Backplane windows first to update.");
                cx.notify();
                return;
            }
            let me=cx.entity().downgrade();if !closing::free(cx,move|cx|{let _=me.update(cx,|this,cx|this.local_press("app-restart","",cx));}){return}
            self.put_away(cx);
            let end=selfupdate::restart(||self.remote_leave()());if end.is_err(){screens::waiting_files::stay();self.list_words_stay(cx);}
            match end{
                Ok(())=>std::process::exit(0),
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{self.note=crate::i18n::trs("Close other Backplane windows first to update.");cx.notify();}
                Err(e)=>{self.status=crate::i18n::tf("gpui.could.not.restart",&[("why",e.to_string().into())]);cx.notify();}
            }
            return;
        }
        if name=="hub-check"{let _=self.tx.try_send(hub::Command::Rpc("update.check".into(),screens::settings::Secret(serde_json::json!({})),"hubchk"));return;}
        if !self.local.set(name,value){return;}
        if matches!(name,"theme"|"accent"|"font"|"editor-shell"|"tweak"|"theme-reset"){self.local.dress();cx.refresh_windows();}
        if matches!(name,"app-icon"|"accent"|"theme"|"editor-shell"|"tweak"|"theme-reset"){self.local.apply_icon();}
        if name=="sidebar-open"{self.sidebar_open=self.local.sidebar_open;}
        if name=="notifications"{screens::desk::set_enabled(self.local.notifications);}
        if name=="lang"{crate::i18n::set_choice(&self.local.lang);cx.defer(keys::install_menus);}
        if name.starts_with("shortcut"){
            let id=value.split('\u{1f}').next().unwrap_or("");
            let edit=match name{
                "shortcuts-reset"=>serde_json::json!({"reset":"Backplane"}),
                "shortcut-reset"=>serde_json::json!({"id":id}),
                _=>serde_json::json!({"id":id,"key":self.local.key(id)}),
            };
            screens::settings::keybinds::save(self,edit);
            let l=self.local.clone();cx.defer(move|cx|keys::bind_all(cx,&l));
        }
        if name=="app-channel" || name.starts_with("streamer"){
            local::save_before_effect(self, |app| app.local.try_save(), |app| {
                if name=="app-channel"{app.app_check(cx);}else{app.streamer_apply(cx);}
            });
        }else{self.local.save();}
        self.ui_epoch+=1;cx.notify();
    }
    /// Ensure remote-hub update checks and periodic timer are active once this app switches to or opens on a remote hub.
    pub fn ensure_app_updates(&mut self,cx:&mut Context<Self>){
        if !self.app_update_timer {
            self.app_update_timer=true;
            self.app_check(cx);
            cx.spawn(async move|this,cx|{loop{cx.background_executor().timer(selfupdate::EVERY).await;if this.update(cx,|this,cx|this.app_check(cx)).is_err(){break}}}).detach();
        } else {
            self.app_check(cx);
        }
    }
    /// First window frame opened after draw + present: promote any pending trial build to CURRENT and start periodic remote-app update checks.
    pub fn app_opened(&mut self,cx:&mut Context<Self>){
        if selfupdate::opened() {
            self.ensure_app_updates(cx);
        }
    }
    /// This device's app looks for a newer build now (selfupdate.rs: Check now in its row, or the hub's Check now beside it), serialized so a
    /// channel update or click while one check runs queues a single follow-up pass and repaints only on state transitions.
    pub fn app_check(&mut self,cx:&mut Context<Self>){
        if !selfupdate::request_check(){return;}
        let Some(mut child)=selfupdate::check() else {
            selfupdate::mark_helper_failed();
            let again=selfupdate::finish_check();
            if again{cx.spawn(async move|this,cx|{let _=this.update(cx,|this,cx|this.app_check(cx));}).detach();}
            cx.notify();
            return;
        };
        let mut last_state=selfupdate::moved();
        cx.spawn(async move|this,cx|{
            let mut exit_ok=true;
            loop{
                cx.background_executor().timer(Duration::from_millis(500)).await;
                match child.try_wait(){
                    Ok(Some(st))=>{exit_ok=st.success();break;}
                    Ok(None)=>{}
                    Err(_)=>{exit_ok=false;break;}
                }
                let state_now=selfupdate::moved();
                if state_now!=last_state{
                    last_state=state_now;
                    if this.update(cx,|_,cx|cx.notify()).is_err(){break;}
                }
            }
            if !exit_ok{selfupdate::mark_helper_failed();}
            let again=selfupdate::finish_check();
            let _=this.update(cx,|this,cx|{cx.notify();if again{this.app_check(cx);}});
        }).detach();
        cx.notify();
    }
    /// The hub's `update.status` (its version and channel: selfupdate.rs follows its channel and compares its version), asked at each connection and
    /// hourly while the window is open.
    pub fn ask_hub_update(&mut self,cx:&mut Context<Self>){
        let _=self.tx.try_send(hub::Command::Rpc("update.status".into(),screens::settings::Secret(serde_json::json!({})),"hubupd"));
        screens::settings::keybinds::fetch(self);
        if !self.hub_update_timer{
            self.hub_update_timer=true;
            cx.spawn(async move|this,cx|{loop{cx.background_executor().timer(Duration::from_secs(3600)).await;if this.update(cx,|this,_|{let _=this.tx.try_send(hub::Command::Rpc("update.status".into(),screens::settings::Secret(serde_json::json!({})),"hubupd"));}).is_err(){break}}}).detach();
        }
    }
    /// The gear: Settings opens at once on the page it was left on while the app runs, Appearance the first time, with this device's rows
    /// (no round trip), and the hub is asked for its pages beside it.
    pub fn open_settings(&mut self,cx:&mut Context<Self>){
        let hub_open=self.data["settings"].is_object();
        let ui=&mut self.screens.settings_ui;
        let opening=!(ui.open_local||hub_open);
        // shut: the page it was on is kept, and the gear opens it again (`settings::reopen`; the first time, Appearance)
        if !opening{let left=screens::settings::current(self);self.screens.settings_ui.left=left;}
        let ui=&mut self.screens.settings_ui; ui.refused=None;
        if !opening{self.want_focus=true;ui.open_local=false;ui.keys=false;ui.hubs=false;ui.accounts=false;} else {let (page,keys,hubs,accounts)=screens::settings::reopen(&ui.left);ui.open_local=true;ui.keys=keys;ui.hubs=hubs;ui.accounts=accounts;ui.page=page;self.screens.focus_settings=true;if accounts{screens::accounts::open_page(self,cx);}}
        if opening{self.solidcraft_lend(cx);}
        let _=self.tx.try_send(Command::Action("flag".into(),"settings".into()));cx.notify();
    }
    /// Bring this Backplane window to the foreground and unminimize it (for notification clicks, protocol links, and tray actions).
    pub(crate) fn focus_window(&mut self, cx: &mut Context<Self>) {
        let _ = self.script_window.update(cx, |_, window, cx| {
            cx.activate(true);
            window.activate_window();
        });
    }
    /// Focus the window, dismiss blocking overlays, and navigate straight to a `backplane://` deep link
    /// (thread, sub-chat/subagent view, pending approval/ask card, secret box, swarm room, account, or settings).
    pub(crate) fn open_deep_link(&mut self, link: &str, cx: &mut Context<Self>) {
        self.focus_window(cx);
        let Some(target) = screens::desk::parse_target_url(link) else {
            let _ = self.tx.try_send(Command::Action("link-open".into(), link.to_string()));
            cx.notify();
            return;
        };
        self.screens.pending_notify_sub = None;
        self.screens.pending_notify_ask = None;
        self.hub_menu = false;
        self.screens.ctx = None;
        self.screens.keysheet = false;
        self.screens.splash.open = false; self.screens.splash.had = true;
        if target.account.is_empty() && target.settings.is_empty() {
            if screens::settings::is_open(self) {
                screens::settings::close(self, cx);
            }
            self.project_page = None;
        }
        if !target.account.is_empty() || target.settings == "accounts" {
            self.open_accounts(cx);
            return;
        }
        if !target.settings.is_empty() {
            let _ = self.tx.try_send(Command::Action("link-open".into(), format!("backplane://settings/{}", target.settings))); // i18n-ok: protocol scheme
            cx.notify();
            return;
        }
        if !target.room.is_empty() {
            self.screens.pending_notify_sub = None;
            self.screens.pending_notify_ask = None;
            let _ = self.tx.try_send(Command::Action("link-open".into(), format!("backplane://room/{}", target.room))); // i18n-ok: protocol scheme
            cx.notify();
            return;
        }
        if !target.thread.is_empty() {
            let cur_raw = screens::attach::raw_id(&self.selected);
            let same_thread = !cur_raw.is_empty() && (cur_raw == target.thread || self.selected == target.thread);
            let to_sub = !target.sub.is_empty();
            if to_sub {
                if same_thread {
                    self.screens.pending_notify_sub = None;
                    self.sub_open(target.sub, cx);
                } else {
                    self.screens.pending_notify_sub = Some((target.thread.clone(), target.sub));
                }
            } else {
                self.screens.pending_notify_sub = None;
                if same_thread && self.screens.panels.sub_view.is_some() {
                    self.sub_back(cx);
                }
            }
            if !target.ask.is_empty() || target.secret {
                if same_thread {
                    self.screens.pending_notify_ask = None;
                    self.screens.seeking = None;
                    self.timeline_to_end();
                } else {
                    self.screens.pending_notify_ask = Some((target.thread.clone(), target.ask));
                }
            } else {
                self.screens.pending_notify_ask = None;
                // the thread on screen, perhaps scrolled up: a notification shows its newest message
                if same_thread && !to_sub {
                    self.screens.seeking = None;
                    self.timeline_to_end();
                }
            }
            if !same_thread {
                let _ = self.tx.try_send(Command::Action("link-open".into(), format!("backplane://thread/{}", target.thread))); // i18n-ok: protocol scheme
            }
            cx.notify();
            return;
        }
        let _ = self.tx.try_send(Command::Action("link-open".into(), link.to_string()));
        cx.notify();
    }
    /// Apply any pending sub-chat or approval/ask focus once the target thread's picture arrives.
    pub(crate) fn apply_pending_notify_target(&mut self, selected: &str, cx: &mut Context<Self>) {
        if self.data["thread"]["loading"] == true { return }
        let raw = screens::attach::raw_id(selected);
        if let Some((want_th, sub_key)) = self.screens.pending_notify_sub.clone() {
            if raw == want_th || selected == want_th {
                self.screens.pending_notify_sub = None;
                self.sub_open(sub_key, cx);
            }
        }
        if let Some((want_th, _)) = self.screens.pending_notify_ask.clone() {
            if raw == want_th || selected == want_th {
                self.screens.pending_notify_ask = None;
                self.screens.seeking = None;
                self.timeline_to_end();
            }
        }
    }
    /// Open Settings directly on the client-rendered Accounts tab.
    pub fn open_accounts(&mut self,cx:&mut Context<Self>){
        self.want_focus=true;
        if !screens::settings::is_open(self){self.open_settings(cx);}
        self.screens.settings_ui.keys=false;
        self.screens.settings_ui.hubs=false;
        self.screens.settings_ui.accounts=true;
        screens::accounts::open_page(self,cx);
        cx.notify();
    }
    /// Search threads (the top bar's button; Ctrl+Shift+F is Find across threads, palette.rs): the sidebar's box takes the keys; a sidebar folded to its strip, by hand or for want of room, unfolds first
    /// (the box is not drawn there: `sidebar_open` alone missed the fold for room, and the press did nothing)
    pub fn focus_search(&mut self,cx:&mut Context<Self>){if !self.sidebar_open{self.screens.side_force=false;self.sidebar_toggle(cx);}else if !self.screens.side_shown{self.screens.side_force=true;}self.ui_epoch+=1;self.screens.projects.focus=Some("search");cx.notify();}
    fn select(&mut self,id:String,window:&mut Window,cx:&mut Context<Self>) {self.select_id(id,cx);self.solidcraft_reclaim_to(window,cx);self.input.focus_handle(cx).focus(window);}
    /// A project's name was clicked: its page (its threads, a New thread button) opens in the main area, at once, from what the sidebar holds; the folder's goal and notes,
    /// parts and boards follow when the hub answers (screens::projects::ask_home).
    /// A viewer open beside it follows: it shows this project's page of the same kind, not the last thread's (projects::page_view).
    pub fn open_project(&mut self,pid:String,cx:&mut Context<Self>){if self.screens.shell.on && !screens::shell::on_show(self, "thread") { screens::shell::show(self, "thread", cx); } screens::projects::ask_home(self,&pid);
        let key=screens::projects::nav_key(&self.data,&pid);
        if !key.is_empty(){self.go("project-page",key,cx);}
        let follow=screens::viewer::is_open(&self.data["thread"]).then(||screens::viewer::active_kind(&self.data["thread"]["viewer"],None)).and_then(|k|screens::projects::page_view(&self.data,Some(&pid),&self.selected,&k));
        // the page's box is its own: empty when the page opens over a thread (that thread's draft stays saved and comes back with it)
        if self.project_page.is_none() {self.leave_list(cx);} else {self.leave_refused_list(cx);}let prev=self.project_page.replace(pid.clone());if prev.is_none(){self.input.update(cx,|i,cx|i.set(String::new(),cx));}
        if prev.as_deref()!=Some(pid.as_str()){self.screens.projects.refused.clear();self.clear_transient_error();} // another page: the last one's refusal is not this one's
        // the page's box has the keys, as a thread's does on open (its blue border said so; typed letters went to the window's keys: "b" opened Board)
        self.want_focus=true;self.ui_epoch+=1;cx.notify();
        if let Some((t,k))=follow {self.page_viewer(t,k,cx);}}
    /// The viewer of the project whose page is on show: the project's thread `id` becomes the one selected (its viewer is the project's) with the page left up,
    /// and the page of `kind` opens once that thread is here (projects::sync).
    pub(crate) fn page_viewer(&mut self,id:String,kind:&'static str,cx:&mut Context<Self>){
        self.screens.projects.view_edit=Some((id.rsplit('|').next().unwrap_or("").to_string(),kind));self.page_under(id,cx);}
    /// The project's thread `id` goes under the page on show (selected, the page and its box left as they are).
    fn page_under(&mut self,id:String,cx:&mut Context<Self>){
        let (page,keep)=(self.project_page.clone(),self.input.read(cx).content.to_string());self.select_id(id,cx);self.project_page=page;self.input.update(cx,|i,cx|i.set(keep,cx));}
    /// A rail press (`id`; `add`: its + or Shift) while a project's page is on show over a thread that is not the project's: it is done on the
    /// project (screens::projects::page_do), on the thread that carries the page's panes. A project with no thread gets its first one here, once,
    /// with no message and the page left up. False when the press is not the page's to take (no page, or the project's own thread is under it).
    pub(crate) fn page_press(&mut self,id:&str,add:bool,cx:&mut Context<Self>)->bool{
        let Some(pid)=self.project_page.clone().filter(|p|screens::projects::page_foreign(&self.data,Some(p),&self.selected)) else {return false};
        let Some(what)=screens::projects::page_do(id,add) else {return id!="commands"};
        let host=screens::projects::page_host(&self.data,&pid);
        if !host.is_empty(){self.page_act(host,what,cx);return true}
        if self.screens.projects.host_wait.is_none()&&self.status=="Connected" {let _=self.tx.try_send(Command::Action("new-thread".into(),pid.clone()));}
        self.screens.projects.host_wait=Some((pid,what,Instant::now()));cx.notify();true}
    /// `what` done on the page's host thread `id`, which goes under the page.
    pub(crate) fn page_act(&mut self,id:String,what:screens::projects::PageDo,cx:&mut Context<Self>){
        use screens::projects::PageDo;
        let raw=id.rsplit('|').next().unwrap_or("").to_string();
        match what {
            PageDo::View(kind)=>self.page_viewer(id,kind,cx),
            PageDo::Add(kind)=>{self.screens.projects.add_edit=Some((raw,kind));self.page_under(id,cx);}
            // (the hub takes them in order: the thread selected, then its Diff)
            PageDo::Diff=>{self.page_under(id,cx);let _=self.tx.try_send(Command::Action("diff".into(),String::new()));}
            PageDo::Terminal=>{self.page_under(id,cx);self.screens.projects.term_want=true;}
        }
        cx.notify();}
    /// An action for the hub from a click or key; one that goes somewhere (projects::leaves_page) closes the project's page first.
    pub fn go(&mut self,action:&str,value:String,cx:&mut Context<Self>){
        if action == "project-fold" { self.press_project_fold(value, cx); return }
        if action=="open-thread" {if !value.is_empty() {self.select_id(value,cx);} return} if action=="room" {self.clear_transient_error();} if screens::projects::leaves_page(action)&&self.project_page.take().is_some(){self.ui_epoch+=1;let restored=self.drafts.get(&self.selected).cloned().unwrap_or_default();self.screens.last_caret=restored.len();self.input.update(cx,|i,cx|i.set(restored,cx));}let _=self.tx.try_send(whose::now(action,&value));cx.notify();}
    /// Clear a thread- or project-scoped refusal/error banner on navigation, keeping connection loss
    /// and tracked project-push refusal notices visible (the dismiss button can still clear them).
    fn clear_transient_error(&mut self) {
        if self.screens.projects.push_refused.as_ref().is_some_and(|(_, why)| *why == self.error) {
            return;
        }
        if ui::is_dismissible_error(&self.error) {
            self.error.clear();
            self.screens.page_refused = None;
        }
    }
    pub(crate) fn select_id(&mut self,id:String,cx:&mut Context<Self>) {self.end_new_words(cx);let page_open=self.project_page.take().is_some();self.ui_epoch+=1;self.screens.panels.sub_view=None;
        if self.screens.shell.on && !screens::shell::on_show(self, "thread") { screens::shell::show(self, "thread", cx); }
        let raw=id.rsplit_once('|').map_or(id.as_str(),|(_,id)|id).to_string();
        if raw!=self.selected || page_open {self.clear_transient_error();}
        if !page_open&&!raw.is_empty() {self.leave_list(cx);} else {self.leave_refused_list(cx);}
        // over a project's page the box held the page's text, not the thread's draft: the thread keeps its own
        let current=screens::drafts::leaving(&self.drafts,&self.selected,&self.input.read(cx).content,page_open);
        let text=screens::drafts::switch(&mut self.drafts,&self.selected,&raw,&current);
        self.thread_switch(&raw);
        let left=self.selected.clone();self.voice_leave(&left,&raw,cx);
        // a room or a bot's page is drawn over the thread for as long as the data names it: the thread pressed is on the screen from the press on, as its box is
        self.data["bot"]=Value::Null;
        self.selected=raw.clone();
        self.input.update(cx,|input,cx|input.set(text,cx));
        // Stale-while-revalidate: the thread on screen goes into a small cache; a thread seen before is drawn from it at once and the hub's picture
        // replaces it; one never seen shows its title (from the sidebar row) and "Loading…". Bounded at THREAD_CACHE_CAP threads.
        let cur=string(&self.data["thread"],"id");let cur=cur.rsplit_once('|').map_or(cur.as_str(),|(_,i)|i).to_string();
        if !cur.is_empty()&&self.data["thread"]["loading"]!=true {self.thread_cache.keep(cur,self.data["thread"].take());}
        if let Some(t)=self.thread_cache.take(&raw) {self.data["thread"]=t;self.thread_source="cache";screens::filesui::doc_follows(self,cx);}
        else {let title=self.thread_title(&raw);self.data["thread"]=serde_json::json!({"id":raw,"title":title,"entries":[],"loading":true});self.thread_source="placeholder";self.files_while_loading(cx);}
        let count = screens::attach::pictures(&self.data["thread"]).len();
        self.input.update(cx, |i,cx| i.set_images(count, cx));
        self.timeline_show(&raw);
        self.screens.images.leave_thread();
        trim_allocator();
        let _=self.tx.try_send(Command::Select(id));self.want_focus=true;cx.notify();
    }
    /// The hub refused the thread `left` for good and the window goes to the list ("" : what was refused is no thread): nothing is selected there, so Send starts
    /// a chat, as on the list always. The words stay in the box, and under the thread left; its pictures are the thread's, so their marks leave the box.
    /// Another thread pressed meanwhile stays selected.
    fn to_list(&mut self,left:&str,cx:&mut Context<Self>) {
        if self.selected.is_empty()||!left.is_empty()&&self.selected!=left {return;}
        let old=self.selected.clone();
        let words=screens::drafts::leaving(&self.drafts,&old,&self.input.read(cx).content,self.project_page.is_some());
        screens::drafts::switch(&mut self.drafts,&old,"",&words);self.screens.drafts.set(&old,&words);
        self.thread_switch("");self.voice_leave(&old,"",cx);self.selected.clear();
        let pictures=screens::attach::pictures(&self.data["thread"]).len();
        if self.project_page.is_some() {return;} // the box holds the page's text, no words of the thread
        if pictures>0 {self.input.update(cx,|i,cx|i.discard_images(pictures,&(1..=pictures).collect::<Vec<_>>(),cx));}
        self.refused_list=Some(screens::drafts::RefusedList::new(&old,&self.input.read(cx).content));
    }
    /// Another hub comes into use (`hubpick::use_hub`: the picker, a failover, a return), before the drafts change files. The refused thread has its
    /// original draft again. Words the person edited are the list's now and stay in the box for `keep_list_words`; untouched ones leave it.
    fn leave_refused_list_on_hub_change(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).content.to_string();
        let Some(edited) = self.refused_list.as_ref().map(|l| l.edited(&text)) else { return };
        self.keep_list_edit(""); // (no edit: the original comes back, with its image marks)
        self.refused_list = None;
        if edited { return; }
        self.screens.pending_draft = None;
        self.screens.await_draft = None;
        self.screens.popup_fast = None;
        self.screens.last_caret = 0;
        self.input.update(cx, |i, cx| i.set(String::new(), cx));
    }
    fn thread_title(&self,raw:&str)->String {
        for project in self.data["projects"].as_array().into_iter().flatten() {
            for t in project["threads"].as_array().into_iter().flatten().chain(project["settled"].as_array().into_iter().flatten()) {
                let id=string(t,"id");if id.rsplit_once('|').map_or(id.as_str(),|(_,i)|i)==raw {return string(t,"title");}
            }
        }
        String::new()
    }
    fn send(&mut self,_:&Send,_:&mut Window,cx:&mut Context<Self>) {self.do_send(cx);}
    fn do_send(&mut self,cx:&mut Context<Self>) {if screens::export10::visible(self){return;}if self.keys_go()!=screens::shown::Keys::Message{return;}if self.popup_enter(cx){return;}self.ui_epoch+=1;
        let text=self.input.read(cx).content.to_string();
        // more than one request can carry: said, and the text stays where it is
        if text.len()>wire::TEXT_MAX {self.error=crate::i18n::t("gpui.hub.text.long");cx.notify();return;}
        // a file of this message did not get to the hub, and the person has not read it yet: the message stays
        if self.say_lost() {cx.notify();return;}
        // New thread was pressed and the hub is still making it: this text is that thread's, not the one's on show
        if self.hold_for_new(&text) {cx.notify();return;}
        if let Some(method) = screens::sidebox::registry::lookup(&text).and_then(|s|s.launch) {
            if self.status!="Connected" {
                self.error=crate::i18n::trs("Not connected");
            } else if self.screens.projects.launching.is_some() {
                self.note=crate::i18n::trs("Sending…");
            } else if self.project_page.is_none() && self.screens.attacher.batches.iter().any(|b| b.thread == screens::attach::raw_id(&self.selected) && b.pending()) {
                // a file still going up: as with a message, Send waits for it
            } else {
                // the files above the box go with the new thread's first message
                let files=if self.project_page.is_none() {screens::attach::paths(&self.data["thread"])} else {vec![]};
                let request=Command::Rpc(method.into(),screens::settings::Secret(serde_json::json!({"thread":screens::attach::raw_id(&self.selected),"text":screens::attach::with_files(&text,&files)})),"composer-launch");
                if self.tx.try_send(request).is_ok() {
                    self.screens.projects.launching=Some((self.selected.clone(),self.project_page.clone(),text));
                    self.error.clear();
                } else {
                    self.error=crate::i18n::trs("Not connected");
                }
            }
            cx.notify();
            return;
        }
        // a project's page on show: Send starts a thread in that project with this first message (0.14's home composer), never the thread
        // that was open before the page (it is not on screen)
        if let Some(pid)=self.project_page.clone().filter(|p|screens::projects::find(&self.data,p).is_some()) {
            if text.trim().is_empty()||self.status!="Connected"||self.screens.projects.first_send.is_some() {return;}
            // (it goes where the page's "runs on" line says: the picker's choice; a refusal puts the text back, `create-refused`)
            let picked=self.screens.projects.picked.get(&pid).cloned();
            let (cmd,text)=match screens::projects::page_send(&self.data,&pid,&text,picked.as_deref()) { None=>return, Some(Ok(x))=>x, Some(Err(why))=>{ self.screens.projects.refused=why; cx.notify(); return } };
            // (the text stays in the box until the hub has made the thread: a refusal leaves it where it is, never emptied and put back)
            self.screens.projects.first_send=Some((self.selected.rsplit('|').next().unwrap_or("").to_string(),text,Instant::now()));
            self.error.clear(); self.screens.projects.refused.clear(); self.arm_new(cx);let _=self.tx.try_send(cmd);cx.notify();return;
        }
        // no thread open and no page: the text starts a chat with it (as New chat and Send would), the page's way: the box keeps it until the hub made the chat
        if let Some(cmd)=screens::projects::no_thread_send(&self.selected,self.project_page.is_some(),&text) {
            if self.status!="Connected"||self.screens.projects.first_send.is_some() {return;}
            self.screens.projects.first_send=Some((String::new(),text,Instant::now()));
            self.error.clear(); self.arm_new(cx);let _=self.tx.try_send(cmd);cx.notify();return;
        }
        // Do not send a text-only draft ahead of a pending upload or accepted attachment.
        if self.screens.attacher.batches.iter().any(|b| b.thread == screens::attach::raw_id(&self.selected) && b.active()) { return; }
        // a picture or file alone is a message too: the hub sends the attachments with whatever text there is (none: just them)
        let has_att=self.data["thread"]["attaching"].as_array().map_or(false,|a|!a.is_empty());
        let replying=self.data["thread"]["replying"].is_object();
        let command=screens::sidebox::is_command(&self.data["thread"]["commands"],&text);
        let th=self.data["thread"]["id"].as_str().unwrap_or("").to_string();
        // a dictated draft (no picture, no command): it goes as a spoken message through the durable outbox, the agent told so
        if !has_att&&!replying&&!text.trim().is_empty()&&self.status=="Connected"&&!command&&self.voice_send_dictated(&text,cx) {
            self.drafts.remove(&self.selected);self.screens.drafts.set(&self.selected,"");self.screens.pending_draft=None;self.screens.popup_fast=None;self.screens.last_caret=0;
            self.input.update(cx,|i,cx|i.set(String::new(),cx));
            let _=self.tx.try_send(Command::Draft(String::new()));cx.notify();return;
        }
        // A message in an open thread (online, restarting, or offline), with the files above the box and the message it answers: always through the
        // durable outbox (`gpui-unsent.json`) with a client-generated `msg` idempotency key, so a hub restart, a silent line or a closed window
        // never drops it or leaves a fake-sent bubble. A command goes to the hub's composer (below).
        if (!text.trim().is_empty()||has_att)&&!command&&!th.is_empty() {
            if !self.post_message(&text,cx) {return;}
            self.voice_cut(self.status=="Connected");
            self.input.update(cx,|i,cx|i.set(String::new(),cx));
            if self.status=="Connected" { let _=self.tx.try_send(Command::Draft(String::new())); }
            self.send_unsent();
            self.sync_unsent_bubbles();
            self.timeline_to_end();
            self.error.clear();self.note.clear();
            cx.notify();return;
        }
        if (!text.trim().is_empty()||has_att)&&self.status=="Connected" {self.voice_cut(true);let echo_id=if !text.trim().is_empty()&&!command{self.echo_sent(&text)}else{None}; if command&&screens::sidebox::makes_project(&text) {self.arm_new(cx);}
            // a message leaves the box at the press (the hub can take a while to answer, and a box still holding it was sent again); a command keeps the
            // hub's own handling (it may leave text in the box). Clear the local draft state BEFORE emptying the input so the input observer does not fire
            // a redundant `view.action("draft", "")` right after `Command::Send`. The hub's yes then leaves the box alone: the person may be typing the next one.
            if !command&&!text.trim().is_empty() {self.sent_wait=Some((self.selected.clone(),text.clone(),echo_id));self.drafts.remove(&self.selected);self.screens.drafts.set(&self.selected,"");self.screens.pending_draft=None;self.screens.popup_fast=None;self.screens.last_caret=0;self.input.update(cx,|i,cx|i.set(String::new(),cx));}
            let _=self.tx.try_send(Command::Send(text));self.error.clear();self.note.clear();}cx.notify();
    }
    /// The box's text has gone, and so do its copies. (A /give keeps its text in the hub until it took it.)
    fn empty_box(&mut self,cx:&mut Context<Self>){self.input.update(cx,|input,cx|input.set(String::new(),cx));let _=self.tx.try_send(Command::Draft(String::new()));self.drafts.remove(&self.selected);self.screens.drafts.set(&self.selected,"");}
    /// The message is drawn at the end of the open thread the moment it is sent; the hub's picture, which has the real entry, replaces it (history::merge
    /// keeps the rows up to the first one the hub also has, so an echo past it is dropped, not doubled).
    /// Edit on an unsent message: its text after what is in the box, and the keyboard there.
    pub fn unsent_to_draft(&mut self,text:&str,cx:&mut Context<Self>){let d=self.input.read(cx).content.to_string();let merged=if d.trim().is_empty(){text.to_string()}else{format!("{d}\n\n{text}")};self.input.update(cx,|i,cx|i.set(merged.clone(),cx));self.screens.drafts.set(&self.selected,&merged);self.drafts.insert(self.selected.clone(),merged);self.want_focus=true;}
    /// Retry a refused outbox message with its original idempotency key.
    pub fn retry_unsent(&mut self,msg:&str,cx:&mut Context<Self>){if self.screens.unsent.retry(msg){self.send_unsent();self.sync_unsent_bubbles();cx.notify();}else if self.screens.unsent_rooms.retry(msg){self.room_posts_changed(cx);}}
    /// Move an unsent or refused outbox message back into the composer draft.
    pub fn edit_unsent(&mut self,msg:&str,cx:&mut Context<Self>){if let Some(post)=self.screens.unsent_rooms.take(msg){return screens::bots::post_to_box(self,post,cx);}if let Some(text)=self.screens.unsent.remove(msg){
        let (text,files)=screens::unsent::split(&text);if !text.is_empty() {self.unsent_to_draft(text,cx);}
        let thread=string(&self.data["thread"],"id"); // its files wait above the box again
        for path in files {let _=self.tx.try_send(Command::Action("attach-end".into(),serde_json::json!({"attached":path,"thread":screens::attach::raw_id(&thread)}).to_string()));}
        self.sync_unsent_bubbles();cx.notify();}}
    /// Dismiss an unsent or refused outbox message permanently.
    pub fn dismiss_unsent(&mut self,msg:&str,cx:&mut Context<Self>){if self.screens.unsent.remove(msg).is_some(){self.sync_unsent_bubbles();cx.notify();}else if self.screens.unsent_rooms.take(msg).is_some(){self.room_posts_changed(cx);}}
    /// The line dropped: first messages with no answer yet go to the outbox.
    pub(crate) fn first_cut(&mut self){screens::projects::first_cut(&mut self.screens.projects.sending,&mut self.screens.unsent);}
    /// The window's unsent messages go, one at a time, while it is connected (each answer sends the next).
    fn send_unsent(&mut self){if !self.screens.unsent.live{return;}if let Some(i)=self.screens.unsent.next(){let method=screens::unsent::Unsent::method(&i);if self.tx.try_send(hub::Command::Ask(method.into(),screens::unsent::Unsent::request(&i),screens::unsent::TAG)).is_err(){self.screens.unsent.lost();}}}
    /// A message sent via `Command::Send` that the hub did not take (refused, or the connection dropped before its answer): drop its optimistic echo
    /// bubble so it never lingers as "sent", and put its text back in the box when empty (else into that thread's draft).
    fn sent_back(&mut self,cx:&mut Context<Self>){let Some((th,text,echo_id))=self.sent_wait.take() else {return};
        if let Some(eid)=echo_id { self.drop_row(&eid,cx); }
        if th==self.selected {if self.input.read(cx).content.trim().is_empty(){self.input.update(cx,|i,cx|i.set(text.clone(),cx));self.drafts.insert(th.clone(),text.clone());self.screens.drafts.set(&th,&text);}}
        else if self.drafts.get(&th).map_or(true,|d|d.trim().is_empty()) {self.drafts.insert(th.clone(),text.clone());self.screens.drafts.set(&th,&text);}}
    fn echo_sent(&mut self,text:&str)->Option<String>{ self.echo_sent_msg(text,None) }
    fn echo_sent_msg(&mut self,text:&str,msg:Option<&str>)->Option<String>{
        if self.data["thread"]["id"].as_str().map_or(true,str::is_empty)||self.data["thread"]["loading"]==true{return None;}
        let Some(rows)=self.data["thread"]["entries"].as_array_mut() else {return None};
        let n=rows.len();self.echo_seq+=1;
        let eid=format!("local-echo-{}",self.echo_seq);
        let (text,files)=screens::unsent::shown(text);
        let mut entry=serde_json::json!({"id":eid,"kind":"user","text":text,"stamp":"","blocks":[],"attachments":files,"localState":"sending"});
        if let Some(m)=msg { entry["localMsg"]=serde_json::json!(m); }
        rows.push(entry);
        self.timeline.splice(n..n,1);self.screens.born.insert(eid.clone(),Instant::now());
        self.timeline_to_end();
        Some(eid)
    }
    fn adopt_new(&mut self,cx:&mut Context<Self>){
        // A thread of this hub opens at once by that id: the sidebar lists a project's pins and one other thread (the one that runs, if any), so a new
        // idle thread beside a running one is never in the lists and waiting for it there left the window where it was. One on a linked machine waits
        // until that machine has sent it.
        if let Some((_,Some((source,page)))) = &self.screens.projects.made {
            if page != &self.project_page || (page.is_none() && source != &self.selected) {
                self.screens.projects.made = None;
            }
        }
        if let Some((id,_))=self.screens.projects.made.clone() { if let Some(q)=screens::projects::open_made(&id,&self.thread_ids()) { self.screens.projects.made=None;self.note.clear();self.open_new(q,cx);self.want_focus=true;return } }
        let Some((at,known))=self.arm_new.as_ref() else {return};
        // (a thread made on a linked machine shows once that machine has pushed it: a few seconds, more while it sets up a worktree)
        if at.elapsed()>Duration::from_secs(30){self.arm_new=None;self.end_new_words(cx);return;}
        if self.new_words_sent() {return;}
        let fresh=self.thread_ids().into_iter().find(|t|!known.contains(t));
        if let Some(id)=fresh{self.open_new(id,cx);self.want_focus=true;}
    }
    fn thread_ids(&self)->Vec<String> {
        let mut ids=Vec::new();
        for project in self.data["projects"].as_array().into_iter().flatten() {
            for thread in project["threads"].as_array().into_iter().flatten().chain(project["settled"].as_array().into_iter().flatten()) {ids.push(string(thread,"id"));}
        }
        ids
    }
    fn user_entries(&self)->usize {self.data["thread"]["entries"].as_array().map_or(0,|e|e.iter().filter(|e|e["kind"]=="user").count())}
    /// Ctrl/Cmd-C with no text field focused (a click in the timeline leaves none): copy what is selected there.
    fn copy_selection(&mut self,_:&CopySelection,_:&mut Window,cx:&mut Context<Self>){self.timeline_copy(cx);}
    fn select_all_keyed(&mut self,_:&SelectAllKey,window:&mut Window,cx:&mut Context<Self>){self.select_all_key(Some(window),cx);}
    fn close_popup(&mut self,_:&ClosePopup,window:&mut Window,cx:&mut Context<Self>){if self.screens.dock.cancel_drag(){cx.notify();return;}if self.screens.shell.on&&screens::shell::let_go(self){cx.notify();return;}if self.screens.shell.menu.is_some()&&screens::shell::escape(self,cx){return;}if screens::export10::visible(self){screens::export10::on_key(self,"escape",cx);return;}if screens::migrate::is_up(&self.data){return;}if self.kcomment_escape(cx){return;}if screens::asks::escape_revise(self,cx)||screens::asks::escape_box(self,window,cx){return;}if self.screens.plots[0].part_search.is_some() && self.screens.plots[0].part_search.take().is_some(){cx.notify();return;}if viewers::boards::escape(self,cx){return;}if screens::sheets::escape(self,cx){return;}if viewers::layers::escape(self,cx){return;}if self.pad_escape(window,cx){return;}if self.ctx_close(cx){return;}if screens::machines::escape(self,cx){return;}if screens::thread_context::close(self,cx){return;}if self.screens.acct.menu{self.combo_account(window,cx);return;}if self.picker_keys(){self.picker_close(cx);return;}if screens::filesui::escape(self,window,cx){return;}if self.palette_close(cx){return;}if self.keysheet_close(cx){return;}if screens::splash::close(self,cx){return;}if self.find_close(cx){return;}if screens::histbar::escape(self){cx.notify();return;}if self.lightbox_close(window,cx){return;}if self.screens.picker_open{self.picker_close(cx);return;}if screens::dropdown::escape(self,cx){return;}if screens::settings::escape_search(self,cx){return;}if screens::settings::is_open(self){screens::settings::close(self,cx);return;}if self.data["tour"].is_object(){screens::settings::flush_fields(self);/* Esc backs out of Enterprise sign-in form, otherwise Finish later (keeps current step) */let a=if self.data["tour"]["enterprise_form"]["mode"]=="idle"{"ob-back"}else{"ob-skip"};let _=self.tx.try_send(Command::Action(a.into(),String::new()));cx.notify();return;}if screens::improvements::escape(self,cx){return;}if screens::catlounge::escape(self,cx){return;}if screens::focus::escape(self,cx){return;}if screens::projects::search_escape(self,window,cx){return;}if screens::term::esc_hides(&self.data)&&self.term_hide(cx){return;}if self.screens.panels.sub_view.is_some(){self.sub_back(cx);return;}if let Some(a)=screens::projects::close_on_escape(&self.data){let _=self.tx.try_send(a);cx.notify();return;}if let Some(a)=screens::tools::close_question(&self.data) {let _=self.tx.try_send(a);}else if self.data["settings"].is_object() {let _=self.tx.try_send(Command::Action("flag".into(),"settings".into()));}else if let Some(a)=screens::bots::close_form(&self.data) {let _=self.tx.try_send(a);}else if self.input.read(cx).popup_open {let (draft, caret) = { let r = self.input.read(cx); (r.content.to_string(), r.editor().head()) }; self.screens.popup_off=Some((draft, caret));}else if self.suggest_away(cx) {}else if self.screens.ctx_open || !self.selection_escape(cx) {if !self.screens.ctx_open&&screens::shell::escape(self,cx){return;}if !self.escape_rest(window,cx)&&keys::escape_is_the_pages(window){cx.propagate();return;}}cx.notify();}
}
/// Every key binding, from the defaults and this device's shortcut choices (called again when one changes).
static OPENED:std::sync::LazyLock<(async_channel::Sender<String>,async_channel::Receiver<String>)>=std::sync::LazyLock::new(||async_channel::bounded(8));
/// Push a `backplane://` deep-link URL into the running window's activation channel
/// (called by macOS `UNUserNotificationCenter`, Linux `notify-send --action`, and the single-instance IPC listener).
pub(crate) fn push_opened(url: String) {
    if pairing::is_open_link(&url) {
        let _ = OPENED.0.try_send(url);
    }
}
/// The window could not be made (no display, a surface the compositor refuses): say so and leave with an error code, instead of a panic that aborts into a core dump.
fn window_failed<T>(e: anyhow::Error) -> T { eprintln!("Backplane: cannot open its window: {e:#}"); std::process::exit(1) }
/// Quit from the next executor turn: the platform may still be inside its own handler for the close (X11 holds its client borrowed there, and `quit` borrows it again: "already borrowed").
fn quit_later(cx: &mut App) { cx.spawn(async move |cx| { let _ = cx.update(|cx| cx.quit()); }).detach(); }

/// X11 WM_CLASS and Wayland app_id for every Backplane window; matches `StartupWMClass=backplane` in `deploy/backplane.desktop`.
pub(crate) const APP_ID: &str = "backplane";

/// A new window's place: centred in the part of the screen a window may use (no menu bar, Dock or taskbar under it, F3), and with `fit`
/// shrunk to fit there; never above or left of it, so the title bar stays in reach. An asked size (`BACKPLANE_GPUI_SIZE`) is not shrunk.
pub(crate) fn place_in(visible: Bounds<Pixels>, want: Size<Pixels>, fit: bool) -> Bounds<Pixels> {
    let sz = if fit { size(want.width.min(visible.size.width), want.height.min(visible.size.height)) } else { want };
    let mut b = Bounds::centered_at(visible.center(), sz);
    b.origin.x = b.origin.x.max(visible.origin.x);
    b.origin.y = b.origin.y.max(visible.origin.y);
    b
}
/// `place_in` on the primary display (the whole screen when the platform does not say what is free of its bars).
pub(crate) fn centered_window(want: Size<Pixels>, fit: bool, cx: &App) -> Bounds<Pixels> {
    cx.primary_display().map_or_else(|| Bounds::centered(None, want, cx), |d| place_in(d.visible_bounds(), want, fit))
}
/// Build `WindowOptions` with Backplane's `app_id`, windowed bounds, and titlebar title.
pub(crate) fn window_options(bounds: Bounds<Pixels>, title: impl Into<SharedString>) -> WindowOptions {
    WindowOptions {
        app_id: Some(APP_ID.into()),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}
/// `window_options` for Backplane's own window. On macOS its top bar is the title bar (screens/shell.rs `top`, ui.rs): the system's is see-through
/// over it and its three buttons stand in the bar, in the room `screens::shell::lights` keeps. A window with KiCad, SolidCraft or a page of its own
/// keeps the system's title bar: their content starts at the window's top edge.
pub(crate) fn main_window_options(bounds: Bounds<Pixels>, title: impl Into<SharedString>) -> WindowOptions {
    let mut o = window_options(bounds, title);
    if cfg!(target_os = "macos") { if let Some(t) = o.titlebar.as_mut() { t.appears_transparent = true; t.traffic_light_position = Some(LIGHTS_AT); } }
    o
}
/// Where macOS puts the window's buttons (their frames' corner, 16 px tall): the middle of the 36 px bar, and within a pixel of it in Studio's of 34.
pub(crate) const LIGHTS_AT: Point<Pixels> = point(px(12.), px(10.));

#[derive(Default)]
struct ThreadCache(Vec<(String, Value, usize)>);
impl ThreadCache {
    fn keep(&mut self, id: String, mut thread: Value) {
        // A tool-heavy tail can occupy just a few visible rows. Keep a
        // small, already-filled viewport across switches so the first paint
        // need not wait for its history page a second time. Long or heavy
        // threads still drop reloadable pages before entering the cache.
        let small = thread["entries"].as_array().is_some_and(|rows| rows.len() <= 48)
            && json_budget::weight(&thread) <= THREAD_CACHE_BYTES / THREAD_CACHE_CAP;
        if !small { screens::history::release_pages(&mut thread); }
        self.keep_snapshot(id, thread, THREAD_CACHE_BYTES);
    }

    fn keep_snapshot(&mut self, id: String, thread: Value, budget: usize) {
        self.0.retain(|(k, _, _)| *k != id);
        let cost = json_budget::weight(&thread) + id.capacity();
        if cost > budget { return; }
        self.0.insert(0, (id, thread, cost));
        let mut total = 0;
        let count = self.0.iter().take(THREAD_CACHE_CAP).take_while(|(_, _, n)| {
            total += n;
            total <= budget
        }).count();
        self.0.truncate(count);
    }
    fn take(&mut self, id: &str) -> Option<Value> {
        let i = self.0.iter().position(|(k, _, _)| k == id)?;
        Some(self.0.remove(i).1)
    }
}

/// Max retained off-screen thread snapshots for stale-while-revalidate switching.
pub(crate) const THREAD_CACHE_CAP: usize = 4;
const THREAD_CACHE_BYTES: usize = 1 << 20;

/// Return unused glibc heap pages to the OS (no-op outside Linux glibc).
pub(crate) fn trim_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Whether an ICD manifest filename architecture tag (e.g. `x86_64`, `i686`, `aarch64`) matches `target_arch`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vulkan_icd_arch_matches(tag: &str, target_arch: &str) -> bool {
    match target_arch {
        "x86_64" => tag.eq_ignore_ascii_case("x86_64") || tag.eq_ignore_ascii_case("amd64"),
        "aarch64" => tag.eq_ignore_ascii_case("aarch64") || tag.eq_ignore_ascii_case("arm64"),
        "x86" => {
            tag.eq_ignore_ascii_case("x86")
                || tag.eq_ignore_ascii_case("i686")
                || tag.eq_ignore_ascii_case("i586")
                || tag.eq_ignore_ascii_case("i486")
                || tag.eq_ignore_ascii_case("i386")
        }
        "arm" => {
            tag.eq_ignore_ascii_case("arm")
                || tag.eq_ignore_ascii_case("armv6l")
                || tag.eq_ignore_ascii_case("armv7")
                || tag.eq_ignore_ascii_case("armv7l")
                || tag.eq_ignore_ascii_case("armv7h")
                || tag.eq_ignore_ascii_case("armv7hl")
                || tag.eq_ignore_ascii_case("armhf")
                || tag.eq_ignore_ascii_case("armel")
        }
        "powerpc64" => {
            tag.eq_ignore_ascii_case("powerpc64")
                || tag.eq_ignore_ascii_case("ppc64le")
                || tag.eq_ignore_ascii_case("ppc64")
        }
        other => tag.eq_ignore_ascii_case(other),
    }
}

/// Rank a Vulkan ICD manifest path for `prefix` (`nvidia_icd`, `radeon_icd`, `intel_icd`) on `target_arch`:
/// - `Some(0)` for an explicit current-arch manifest (e.g. `nvidia_icd.x86_64.json` on `x86_64`)
/// - `Some(1)` for a plain archless manifest (e.g. `nvidia_icd.json`)
/// - `None` for foreign-arch manifests (e.g. `nvidia_icd.i686.json` on `x86_64`) or unrelated files.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vulkan_icd_match_tier(path: &str, prefix: &str, target_arch: &str) -> Option<u8> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.strip_suffix(".json")?;
    if stem == prefix {
        return Some(1);
    }
    let tag = stem.strip_prefix(prefix)?.strip_prefix('.')?;
    if !tag.is_empty() && vulkan_icd_arch_matches(tag, target_arch) {
        Some(0)
    } else {
        None
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vulkan_icd_dir_priority(path: &str) -> u8 {
    if path.starts_with("/etc/vulkan/icd.d/") {
        0
    } else if path.starts_with("/usr/share/vulkan/icd.d/") {
        1
    } else {
        2
    }
}

/// Check whether an ELF header's class (32/64-bit) and `e_machine` match `target_arch`.
/// Non-ELF inputs (e.g. linker scripts) return `true` so we never false-reject them.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn elf_header_matches_arch(header: &[u8], target_arch: &str) -> bool {
    if header.len() < 20 || &header[0..4] != b"\x7fELF" {
        return true;
    }
    let ei_class = header[4]; // 1 = ELFCLASS32, 2 = ELFCLASS64
    let ei_data = header[5]; // 1 = ELFDATA2LSB, 2 = ELFDATA2MSB
    let e_machine = match ei_data {
        1 => u16::from_le_bytes([header[18], header[19]]),
        2 => u16::from_be_bytes([header[18], header[19]]),
        _ => return false,
    };
    match target_arch {
        "x86_64" => ei_class == 2 && e_machine == 62,
        "aarch64" => ei_class == 2 && e_machine == 183,
        "x86" => ei_class == 1 && e_machine == 3,
        "arm" => ei_class == 1 && e_machine == 40,
        "riscv64" => ei_class == 2 && e_machine == 243,
        "powerpc64" => ei_class == 2 && e_machine == 21,
        "s390x" => ei_class == 2 && e_machine == 22,
        "loongarch64" => ei_class == 2 && e_machine == 258,
        _ => true,
    }
}

/// Verify that a Vulkan ICD JSON manifest is parseable, has a non-empty `ICD.library_path`,
/// does not declare a foreign `ICD.library_arch`, and (when `library_path` is a concrete file path
/// without dynamic linker `$` tokens) points to an existing library whose ELF header matches `target_arch`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn icd_manifest_matches_arch(manifest_path: &std::path::Path, target_arch: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(manifest_path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let icd = &v["ICD"]; // i18n-ok: Vulkan ICD manifest JSON key
    let expected_bits = match target_arch {
        "x86_64" | "aarch64" | "riscv64" | "powerpc64" | "s390x" | "loongarch64" => Some("64"),
        "x86" | "arm" => Some("32"),
        _ => None,
    };
    if let (Some(decl), Some(want)) = (icd["library_arch"].as_str(), expected_bits) {
        if decl != want {
            return false;
        }
    }
    let Some(lib) = icd["library_path"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    // Bare SONAMEs (`libGLX_nvidia.so.0`) and dynamic string tokens (`$LIB`, `$ORIGIN`) are resolved by ld.so for our arch.
    if !lib.contains('/') || lib.contains('$') {
        return true;
    }
    let lib_path = if std::path::Path::new(lib).is_absolute() {
        std::path::PathBuf::from(lib)
    } else {
        manifest_path.parent().unwrap_or(std::path::Path::new(".")).join(lib)
    };
    let Ok(mut f) = std::fs::File::open(&lib_path) else {
        return false;
    };
    let mut header = [0u8; 20];
    let mut read_total = 0;
    while read_total < header.len() {
        match std::io::Read::read(&mut f, &mut header[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    elf_header_matches_arch(&header[..read_total], target_arch)
}

/// Return all matching hardware Vulkan ICD manifest paths for `target_arch` in deterministic priority order:
/// NVIDIA (when `/dev/nvidia0` is accessible and PCI `0x10de` is present), then Radeon (`0x1002`), then Intel (`0x8086`).
/// Foreign-architecture manifests (e.g. `.i686.`, `.i386.`, `.x86.` on 64-bit) are excluded; within each vendor,
/// manifests explicitly matching `target_arch` (e.g. `nvidia_icd.x86_64.json`) take priority over plain `<vendor>_icd.json`,
/// `/etc/vulkan/icd.d` takes priority over `/usr/share/vulkan/icd.d`, and ties break lexicographically so `read_dir` order
/// never causes nondeterminism.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn select_hardware_vulkan_icd_candidates_for_arch(
    vendors: &[&str],
    has_nvidia_dev: bool,
    available_icds: &[&str],
    target_arch: &str,
) -> Vec<String> {
    let collect = |prefix: &str| {
        let mut hits: Vec<(u8, u8, &str)> = available_icds
            .iter()
            .filter_map(|p| {
                let tier = vulkan_icd_match_tier(p, prefix, target_arch)?;
                Some((tier, vulkan_icd_dir_priority(p), *p))
            })
            .collect();
        hits.sort_unstable();
        hits.dedup_by(|a, b| a.2 == b.2);
        hits.into_iter().map(|(_, _, p)| p.to_string())
    };
    let mut out = Vec::new();
    if has_nvidia_dev && vendors.iter().any(|v| v.eq_ignore_ascii_case("0x10de")) {
        out.extend(collect("nvidia_icd"));
    }
    if vendors.iter().any(|v| v.eq_ignore_ascii_case("0x1002")) {
        out.extend(collect("radeon_icd"));
    }
    if vendors.iter().any(|v| v.eq_ignore_ascii_case("0x8086")) {
        out.extend(collect("intel_icd"));
    }
    out
}

/// Choose a hardware Vulkan ICD path for `target_arch` from detected PCI vendor IDs + available ICD manifests,
/// avoiding loading unused Mesa/LLVM/lavapipe ICDs (+49 MB RSS) when a hardware GPU is active.
/// Filters out foreign-architecture manifests (e.g. `.i686.json` on 64-bit), prefers `<vendor>_icd.<arch>.json`,
/// and falls back to plain `<vendor>_icd.json`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[cfg(test)]
pub(crate) fn select_hardware_vulkan_icd_for_arch(
    vendors: &[&str],
    has_nvidia_dev: bool,
    available_icds: &[&str],
    target_arch: &str,
) -> Option<String> {
    select_hardware_vulkan_icd_candidates_for_arch(vendors, has_nvidia_dev, available_icds, target_arch)
        .into_iter()
        .next()
}

/// Choose a hardware Vulkan ICD path on Linux for the current target architecture (`std::env::consts::ARCH`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[cfg(test)]
pub(crate) fn select_hardware_vulkan_icd(
    vendors: &[&str],
    has_nvidia_dev: bool,
    available_icds: &[&str],
) -> Option<String> {
    select_hardware_vulkan_icd_for_arch(vendors, has_nvidia_dev, available_icds, std::env::consts::ARCH)
}

/// Choose the highest-priority hardware Vulkan ICD manifest for `target_arch` that also passes
/// JSON + ELF architecture validation (`icd_manifest_matches_arch`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn select_validated_hardware_vulkan_icd_for_arch(
    vendors: &[&str],
    has_nvidia_dev: bool,
    available_icds: &[&str],
    target_arch: &str,
) -> Option<String> {
    select_hardware_vulkan_icd_candidates_for_arch(vendors, has_nvidia_dev, available_icds, target_arch)
        .into_iter()
        .find(|p| icd_manifest_matches_arch(std::path::Path::new(p), target_arch))
}

/// Process-start allocator hygiene (must run at top of `main` before allocating or spawning threads):
/// cap glibc malloc arenas to 1 (so `malloc_trim(0)` reclaims freed heap from worker/hub threads too)
/// and lower the mmap threshold.
fn init_memory_hygiene() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// Narrow Vulkan ICD enumeration on Linux to the active hardware GPU when `VK_DRIVER_FILES` and
/// `VK_ICD_FILENAMES` are unset (avoids loading unused Mesa/LLVM/lavapipe ICDs, saving ~49 MB RSS).
/// Must run single-threaded right before `Application::new()` (after early exits and `selfupdate::at_launch`
/// so trial/helper child processes do not inherit an auto-narrowed `VK_DRIVER_FILES` without the fallback flag).
fn init_vulkan_icd_hygiene() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("VK_DRIVER_FILES").is_none()
        && std::env::var_os("VK_ICD_FILENAMES").is_none()
    {
        let mut vendors = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("card") && !name.contains('-') {
                    if let Ok(v) = std::fs::read_to_string(entry.path().join("device/vendor")) {
                        vendors.push(v.trim().to_string());
                    }
                }
            }
        }
        let mut icds = Vec::new();
        for dir in ["/etc/vulkan/icd.d", "/usr/share/vulkan/icd.d"] {
            if let Ok(entries) = std::fs::read_dir(dir) {
                let mut dir_icds = Vec::new();
                for entry in entries.flatten() {
                    if let Some(s) = entry.path().to_str() {
                        if s.ends_with(".json") {
                            dir_icds.push(s.to_string());
                        }
                    }
                }
                dir_icds.sort();
                icds.extend(dir_icds);
            }
        }
        let vendor_refs: Vec<&str> = vendors.iter().map(|s| s.as_str()).collect();
        let icd_refs: Vec<&str> = icds.iter().map(|s| s.as_str()).collect();
        let has_nvidia_dev = std::fs::File::open("/dev/nvidia0").is_ok();
        if let Some(icd) = select_validated_hardware_vulkan_icd_for_arch(
            &vendor_refs,
            has_nvidia_dev,
            &icd_refs,
            std::env::consts::ARCH,
        ) {
            // SAFETY: called single-threaded before `Application::new()` or any background thread starts.
            unsafe { std::env::set_var("VK_DRIVER_FILES", icd); }
            gpui::set_vk_driver_files_auto_narrowed(true);
        }
    }
}

fn main()->anyhow::Result<()> {
    // Windows invokes the URL handler with a single argument. Reject extra switches before any startup actions.
    #[cfg(windows)]
    if std::env::args().nth(1).is_some_and(|arg| pairing::is_link(&arg)) && std::env::args_os().len() != 2 {
        return Ok(());
    }
    #[cfg(target_os="linux")] if let Some(code)=screens::notify_bus::connecting(){std::process::exit(code);} // a short-lived run that connects one notification
    init_memory_hygiene();
    #[cfg(target_os="macos")] plat::adopt_app_bundle(); // Backplane.app's launcher named the app as this process's bundle (deploy/mac/launcher.c)
    #[cfg(feature="cef")]
    if let Some(code)=viewers::cef::subprocess(){std::process::exit(code);} // a CEF helper process (renderer, gpu...) is this executable run again
    // `--install [DIR]`: the headless install of an unpacked Windows release (install.rs); nothing else runs
    #[cfg(windows)] if let Some(dir)=install::install_arg(&std::env::args().collect::<Vec<_>>()) {std::process::exit(install::headless(dir));}
    if let Some(why)=plat::display_problem(std::env::var("DISPLAY").ok().as_deref(),std::env::var("WAYLAND_DISPLAY").ok().as_deref()) {eprintln!("backplane-gpui: {why}");eprintln!("GPUI_LOG {}",serde_json::json!({"no_display":why}));std::process::exit(3);}
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let started=Instant::now();let config=hub::Config::parse()?;let exit_after=config.exit_after;
    let special=config.swatches||config.gallery||config.fonts||config.solid_demo.is_some()||config.script.is_some()||exit_after.is_some();
    // Single-instance deep-link handoff (Windows WinRT toast protocol click, Linux xdg-open):
    // if another Backplane window is already running, focus it and open the target there instead of opening a second window.
    if !special && !cfg!(target_os = "macos") && std::env::args_os().len() == 2 {
        if let Some(link) = config.pair_link.as_deref().filter(|l| pairing::is_open_link(l)) {
            if screens::desk::try_forward_to_running(link) {
                return Ok(());
            }
        }
    }
    if config.swatches||config.gallery||config.fonts||std::env::var_os("BACKPLANE_GPUI_RECTS").is_some(){art::enable_rects();}
    if std::env::var_os("BACKPLANE_GPUI_AUDIT").is_some(){gpui::audit::enable();art::enable_rects();}
    script::metric(started,"process_start",serde_json::json!({}));
    // Windows: an unpacked release asks to install itself where the guard can update it (install.rs); on Install the installed one runs
    #[cfg(windows)] if install::maybe_install(config.pending) { return Ok(()) }
    // a hub on another machine: this app keeps its own build (selfupdate.rs); a staged build is tried here, before any window, and this process may become it
    {
        let saved=launch::load();
        let hub_list=hubs::load();
        let env_home=std::env::var_os("BACKPLANE_HOME").map_or(false,|h|!h.is_empty());
        let special=config.swatches||config.gallery||config.fonts||config.solid_demo.is_some()||config.script.is_some();
        let is_remote=selfupdate::remote(config.pending,config.paired,&config.hub,env_home,hubs::local_target(&hub_list).is_some(),&saved.url,special);
        let hub_key=hub_list.first().map(|h|h.key.as_str()).filter(|s|!s.is_empty()).unwrap_or(saved.url.as_str());
        selfupdate::at_launch(!env_home&&!special,is_remote,hub_key);
    }
    #[cfg(windows)] install::heal_installed_guard_and_shortcut();
    if !special {
        screens::desk::install_native_delegate();
    }
    init_vulkan_icd_hygiene();
    let app=Application::new().with_assets(art::Assets);
    // Start the single-instance IPC listener thread after Application::new() so Linux Vulkan ICD
    // fallback in BladeContext::new() can safely unset VK_DRIVER_FILES while still single-threaded.
    if !special && !cfg!(target_os = "macos") {
        screens::desk::start_instance_server();
    }
    // macOS hands a backplane:// link to the app itself, at launch and while it runs
    app.on_open_urls(|urls|for u in urls {if pairing::is_link(&u) {let _=OPENED.0.try_send(u);}});
    app.run(move|cx:&mut App|{
        art::load_fonts(cx);keys::bind_all(cx,&local::Local::load());prof_only!{devprof::start();}
        cx.on_action(|_:&keys::Quit,cx|{#[cfg(target_os="macos")] crate::viewers::native_child::cancel_yield(); if closing::free(cx,quit_later){quit_later(cx)}}); // Cmd+Q and Backplane → Quit Backplane: this client only, the hub runs on
        // Cmd+H, Alt+Cmd+H and Backplane → Hide Backplane / Hide Others / Show All (#1198): KiCad's embedded editor, another app's window, leaves
        // the screen with ours through the pane's watch (kicad_pane mac_watch: our window is no longer visible) and comes back with it
        cx.on_action(|_:&keys::HideApp,cx|{#[cfg(target_os="macos")] crate::viewers::native_child::cancel_yield(); cx.hide()});cx.on_action(|_:&keys::HideOthers,cx|cx.hide_other_apps());cx.on_action(|_:&keys::ShowAll,cx|cx.unhide_other_apps());
        cx.on_window_closed(|cx|if cx.windows().is_empty(){quit_later(cx);}).detach();
        // BACKPLANE_GPUI_SIZE=WxH: the window's size in logical px (the size-matrix e2e; docs/e2e/SIZES.md)
        let (ww,wh)=std::env::var("BACKPLANE_GPUI_SIZE").ok().and_then(|v|{let (w,h)=v.split_once('x')?;Some((w.trim().parse::<f32>().ok()?,h.trim().parse::<f32>().ok()?))}).unwrap_or((1400.,900.));
        let fit=std::env::var_os("BACKPLANE_GPUI_SIZE").is_none();let bounds=centered_window(size(px(ww),px(wh)),fit,cx);
        // i18n-ok: the start's window title, until the hub says where the window is (screens/detach.rs main_title); Linux keeps it, its e2e scripts and dev-reload.sh find the window by it
        let title=if cfg!(target_os="linux") {"Backplane GPUI · experimental"} else {"Backplane"};
        // (the 3D page alone has no bar of ours to be its title bar)
        let opts=if config.solid_demo.is_some() {window_options(bounds,title)} else {main_window_options(bounds,title)};
        if let Some(spec)=config.solid_demo.clone() { // --solid-demo TRIS|FILE[,STEPS]: the 3D page alone on a synthetic model or a frame file (measurement, check mode)
            let mut it=spec.split(',');let source=it.next().unwrap_or("100000").to_string();let steps=it.next().and_then(|t|t.parse().ok()).unwrap_or(200);
            cx.open_window(opts,move|_,cx|cx.new(|cx|viewers::demo::Demo::new(cx,&source,steps,started))).unwrap_or_else(window_failed);
        } else {
            let measure=config.script.is_some();
            if config.pending { // no --url: this device's own hub, or the chooser
                let mut c=config.clone();c.launched=true;let saved=launch::load();
                let env=std::env::var_os("BACKPLANE_HOME").filter(|h|!h.is_empty()).map(std::path::PathBuf::from);
                // this computer's hub is the one this client was started on, when it kept one; if that local hub is stopped, fall through to First/ensure_hub so it boots automatically instead of sitting on "Hub disconnected"
                if let (Some((url,tf)),true)=(hubs::local_target(&hubs::load()),env.is_none()) {
                    if launch::answering_url(&url) {
                        c.hub=url.replacen("http://","ws://",1);c.token_file=tf;c.pending=false;
                        cx.open_window(opts,move|window,cx|cx.new(|cx|Backplane::new(window,cx,c,started))).unwrap_or_else(window_failed);
                    } else {
                        let auto=launch::home_of_token(&tf).or_else(||(!saved.home.is_empty()).then(||saved.home.clone().into()));
                        cx.open_window(opts,move|window,cx|cx.new(|cx|screens::first::First::new(window,cx,c,started,auto))).unwrap_or_else(window_failed);
                    }
                }
                else if !saved.url.is_empty()&&env.is_none() {c.hub=saved.url.replacen("http://","ws://",1);c.token_file=saved.token_file.into();c.pending=false;c.paired=true;/* a hub the chooser paired with: its 401 means this device was revoked */cx.open_window(opts,move|window,cx|cx.new(|cx|Backplane::new(window,cx,c,started))).unwrap_or_else(window_failed);}
                else {let auto=env.or_else(||(!saved.home.is_empty()).then(||saved.home.clone().into()));cx.open_window(opts,move|window,cx|cx.new(|cx|screens::first::First::new(window,cx,c,started,auto))).unwrap_or_else(window_failed);}
            } else {
            cx.open_window(opts,move|window,cx|cx.new(|cx|{let mut b=Backplane::new(window,cx,config,started);b.screens.plots.measure=measure;b})).unwrap_or_else(window_failed);
            }
        }
        cx.activate(true);
        // Return startup/font/shader-compile heap spikes to the OS once the window settles, and periodically while idle.
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            trim_allocator();
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                trim_allocator();
            }
        }).detach();
        // BACKPLANE_GPUI_LOOPTRACE: how late a 100 ms foreground timer wakes (the main loop's stall hunt; vendor/gpui x11 client logs the rest)
        if std::env::var_os("BACKPLANE_GPUI_LOOPTRACE").is_some() {cx.spawn(async move|cx|{loop{let t=Instant::now();cx.background_executor().timer(Duration::from_millis(100)).await;let late=t.elapsed().as_secs_f64()*1e3-100.;if late>50.{eprintln!("GPUI_LOOP {{\"what\":\"wake\",\"ms\":{late:.1},\"at_ms\":{}}}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|d|d.as_millis()));}}}).detach();}
        if let Some(secs)=exit_after {cx.spawn(async move|cx|{cx.background_executor().timer(Duration::from_secs_f64(secs)).await;prof_only!{let _=bp_prof::flush_now();}let _=cx.update(|cx|cx.quit());}).detach();}
    });Ok(())
}

/// Collapse consecutive `Event::Picture` items in a drained batch so a busy UI thread skips
/// superseded snapshots instead of falling behind and blocking the hub WS task on `events.send`.
fn coalesce_events(events: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    for ev in events {
        // a newer picture holds the newer draft too; a draft seen after a picture still has to be told
        while matches!(ev, Event::Picture(..) | Event::DraftSeen(..)) && matches!(out.last(), Some(Event::DraftSeen(..))) { out.pop(); }
        if matches!(ev, Event::Picture(..)) && matches!(out.last(), Some(Event::Picture(..))) {
            *out.last_mut().unwrap() = ev;
        } else {
            out.push(ev);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::ThreadCache;
    
    use std::path::{Path, PathBuf};

    #[test]
    fn thread_cache_keeps_short_filled_viewports_and_releases_long_history() {
        let mut cache = ThreadCache::default();
        for count in [12, 80] {
            let mut rows = vec![serde_json::json!({"historyPage":"cursor","id":"older"}); count];
            rows.push(serde_json::json!({"id":"newest"}));
            cache.keep("t".into(), serde_json::json!({"entries":rows,"historyOlder":"next"}));
            let restored = cache.take("t").unwrap();
            assert_eq!(restored["entries"].as_array().unwrap().len(), if count == 12 { 13 } else { 1 });
            assert_eq!(restored["historyOlder"], if count == 12 { "next" } else { "cursor" });
        }
    }

    fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn only_the_main_window_has_its_buttons_in_our_bar() {
        use gpui::{point, px, size, Bounds};
        let b = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let (main, other) = (crate::main_window_options(b, "Backplane"), crate::window_options(b, "KiCad"));
        let (main, other) = (main.titlebar.unwrap(), other.titlebar.unwrap());
        assert_eq!((main.title.unwrap().to_string(), other.title.unwrap().to_string()), ("Backplane".to_string(), "KiCad".to_string()));
        assert_eq!(main.appears_transparent, cfg!(target_os = "macos"));
        assert_eq!(main.traffic_light_position, cfg!(target_os = "macos").then_some(crate::LIGHTS_AT));
        assert!(!other.appears_transparent && other.traffic_light_position.is_none());
        // the middle of the Classic bar (ui.rs, 36 px), one pixel under it at most in Studio's (shell.rs, 34 px)
        let middle = f32::from(crate::LIGHTS_AT.y) + 8.;
        assert_eq!(middle, 18.); assert!((middle - 17.).abs() <= 1.);
    }
    #[test]
    fn every_window_options_goes_through_window_options_helper() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&src_dir, &mut files);
        files.sort();

        fn non_test_prefix(raw: &str) -> &str {
            let mut offset = 0;
            while let Some(pos) = raw[offset..].find("#[cfg(test)]\nmod ") {
                let start = offset + pos;
                let mod_line = raw[start + "#[cfg(test)]\n".len()..].lines().next().unwrap_or("");
                if mod_line.contains('{') {
                    return &raw[..start];
                }
                offset = start + "#[cfg(test)]\nmod ".len();
            }
            raw
        }

        let mut hits = Vec::new();
        for file in files {
            let raw = std::fs::read_to_string(&file).unwrap();
            let non_test = non_test_prefix(&raw);
            let rel = file.strip_prefix(&src_dir).unwrap().to_string_lossy().replace('\\', "/");
            for (idx, line) in non_test.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("").replace("-> WindowOptions", "");
                let count = code.matches("WindowOptions {").count()
                    + code.matches("WindowOptions{").count()
                    + code.matches("WindowOptions::").count();
                for _ in 0..count {
                    hits.push(format!("{rel}:{}", idx + 1));
                }
            }
        }

        assert_eq!(
            hits.len(),
            1,
            "all WindowOptions values must go through crate::window_options so app_id is never omitted; found: {hits:?}"
        );
        assert!(
            hits[0].starts_with("main.rs:"),
            "expected the sole WindowOptions literal in main.rs, found: {hits:?}"
        );
    }

    #[test]
    fn hardware_vulkan_icd_selection_skips_lavapipe_and_unused_vendors() {
        let icds = [
            "/usr/share/vulkan/icd.d/lvp_icd.json",
            "/usr/share/vulkan/icd.d/radeon_icd.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.json",
            "/usr/share/vulkan/icd.d/intel_icd.json",
        ];
        assert_eq!(
            crate::select_hardware_vulkan_icd(&["0x1002", "0x10de"], true, &icds).as_deref(),
            Some("/usr/share/vulkan/icd.d/nvidia_icd.json")
        );
        assert_eq!(
            crate::select_hardware_vulkan_icd(&["0x1002"], false, &icds).as_deref(),
            Some("/usr/share/vulkan/icd.d/radeon_icd.json")
        );
        assert_eq!(
            crate::select_hardware_vulkan_icd(&["0x8086"], false, &icds).as_deref(),
            Some("/usr/share/vulkan/icd.d/intel_icd.json")
        );
        assert_eq!(
            crate::select_hardware_vulkan_icd(&[], false, &icds),
            None
        );
        // Current host arch manifest via select_hardware_vulkan_icd
        let host_nvidia = format!("/usr/share/vulkan/icd.d/nvidia_icd.{}.json", std::env::consts::ARCH);
        let host_foreign = if std::env::consts::ARCH == "x86" {
            "/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json"
        } else {
            "/usr/share/vulkan/icd.d/nvidia_icd.i686.json"
        };
        assert_eq!(
            crate::select_hardware_vulkan_icd(&["0x10de"], true, &[host_foreign, host_nvidia.as_str()]).as_deref(),
            Some(host_nvidia.as_str())
        );
    }

    #[test]
    fn hardware_vulkan_icd_selection_filters_foreign_arches_regardless_of_order() {
        // Issue #2671: Fedora/Arch multilib with both 32-bit i686 and 64-bit x86_64 manifests in either read_dir order.
        let i686_first = [
            "/usr/share/vulkan/icd.d/lvp_icd.i686.json",
            "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.i686.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/radeon_icd.i686.json",
            "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/intel_icd.i686.json",
            "/usr/share/vulkan/icd.d/intel_icd.x86_64.json",
        ];
        let x86_64_first = [
            "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/lvp_icd.i686.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.i686.json",
            "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/radeon_icd.i686.json",
            "/usr/share/vulkan/icd.d/intel_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/intel_icd.i686.json",
        ];
        for list in [&i686_first[..], &x86_64_first[..]] {
            assert_eq!(
                crate::select_hardware_vulkan_icd_for_arch(&["0x1002", "0x10de"], true, list, "x86_64").as_deref(),
                Some("/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json")
            );
            assert_eq!(
                crate::select_hardware_vulkan_icd_for_arch(&["0x1002"], false, list, "x86_64").as_deref(),
                Some("/usr/share/vulkan/icd.d/radeon_icd.x86_64.json")
            );
            assert_eq!(
                crate::select_hardware_vulkan_icd_for_arch(&["0x8086"], false, list, "x86_64").as_deref(),
                Some("/usr/share/vulkan/icd.d/intel_icd.x86_64.json")
            );
        }

        // Foreign-only and non-dot-delimited suffix manifests must never be selected on 64-bit.
        let foreign_only = [
            "/usr/share/vulkan/icd.d/nvidia_icd.i686.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.i386.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.x86.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.aarch64.json",
            "/usr/share/vulkan/icd.d/nvidia_icd32.json",
            "/usr/share/vulkan/icd.d/nvidia_icd_extra.json",
            "/usr/share/vulkan/icd.d/radeon_icd.i686.json",
            "/usr/share/vulkan/icd.d/intel_icd.i386.json",
            "/usr/share/vulkan/icd.d/intel_hasvk_icd.x86_64.json",
        ];
        assert_eq!(crate::select_hardware_vulkan_icd_for_arch(&["0x10de"], true, &foreign_only, "x86_64"), None);
        assert_eq!(crate::select_hardware_vulkan_icd_for_arch(&["0x1002"], false, &foreign_only, "x86_64"), None);
        assert_eq!(crate::select_hardware_vulkan_icd_for_arch(&["0x8086"], false, &foreign_only, "x86_64"), None);

        // On aarch64, x86_64/i686 are rejected and aarch64 is selected.
        assert_eq!(
            crate::select_hardware_vulkan_icd_for_arch(&["0x10de"], true, &foreign_only, "aarch64").as_deref(),
            Some("/usr/share/vulkan/icd.d/nvidia_icd.aarch64.json")
        );
        assert_eq!(
            crate::select_hardware_vulkan_icd_for_arch(&["0x1002"], false, &x86_64_first, "aarch64"),
            None
        );

        // Hybrid GPU: if only 32-bit NVIDIA manifest exists, fall through to 64-bit Radeon instead of picking i686.
        let hybrid_missing_64_nv = [
            "/usr/share/vulkan/icd.d/nvidia_icd.i686.json",
            "/usr/share/vulkan/icd.d/radeon_icd.i686.json",
            "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
        ];
        assert_eq!(
            crate::select_hardware_vulkan_icd_for_arch(&["0x1002", "0x10de"], true, &hybrid_missing_64_nv, "x86_64").as_deref(),
            Some("/usr/share/vulkan/icd.d/radeon_icd.x86_64.json")
        );
    }

    #[cfg(unix)]
    #[test]
    fn vulkan_icd_manifest_validation_rejects_mismatched_or_broken_libraries() {
        fn fake_elf_le(class: u8, machine: u16) -> [u8; 20] {
            let mut h = [0u8; 20];
            h[0..4].copy_from_slice(b"\x7fELF");
            h[4] = class;
            h[5] = 1;
            let [lo, hi] = machine.to_le_bytes();
            h[18] = lo;
            h[19] = hi;
            h
        }

        let dir = crate::tmp::dir("vk-icd-test");
        let lib64 = dir.join("libGLX_nvidia_64.so.0");
        let lib32 = dir.join("libGLX_nvidia_32.so.0");
        let lib64_link = dir.join("libGLX_nvidia_link.so.0");
        std::fs::write(&lib64, fake_elf_le(2, 62)).unwrap();
        std::fs::write(&lib32, fake_elf_le(1, 3)).unwrap();
        std::os::unix::fs::symlink(&lib64, &lib64_link).unwrap();

        let write_icd = |name: &str, body: serde_json::Value| {
            let p = dir.join(name);
            std::fs::write(&p, body.to_string()).unwrap();
            p
        };

        // Bare SONAME and $LIB token accepted
        let bare = write_icd("bare.json", serde_json::json!({"ICD": {"library_path": "libGLX_nvidia.so.0"}}));
        let token = write_icd("token.json", serde_json::json!({"ICD": {"library_path": "/usr/lib/$LIB/libvulkan_radeon.so"}}));
        assert!(crate::icd_manifest_matches_arch(&bare, "x86_64"));
        assert!(crate::icd_manifest_matches_arch(&token, "x86_64"));

        // Concrete library paths (including symlinks and relative paths) validated by ELF header
        let good64 = write_icd("nvidia_icd.x86_64.json", serde_json::json!({"ICD": {"library_path": lib64.to_str().unwrap()}}));
        let sym64 = write_icd("sym64.json", serde_json::json!({"ICD": {"library_path": lib64_link.to_str().unwrap()}}));
        let bad32 = write_icd("nvidia_icd.json", serde_json::json!({"ICD": {"library_path": lib32.to_str().unwrap()}}));
        let rel64 = write_icd("radeon_icd.x86_64.json", serde_json::json!({"ICD": {"library_path": "./libGLX_nvidia_64.so.0"}}));
        let missing = write_icd("missing.json", serde_json::json!({"ICD": {"library_path": dir.join("does_not_exist.so").to_str().unwrap()}}));
        let decl32 = write_icd("decl32.json", serde_json::json!({"ICD": {"library_path": "libGLX_nvidia.so.0", "library_arch": "32"}}));
        let decl64 = write_icd("decl64.json", serde_json::json!({"ICD": {"library_path": "libGLX_nvidia.so.0", "library_arch": "64"}}));
        let malformed = dir.join("malformed.json");
        std::fs::write(&malformed, "{not json").unwrap();

        assert!(crate::icd_manifest_matches_arch(&good64, "x86_64"));
        assert!(!crate::icd_manifest_matches_arch(&good64, "aarch64"));
        assert!(crate::icd_manifest_matches_arch(&sym64, "x86_64"));
        assert!(!crate::icd_manifest_matches_arch(&sym64, "x86"));
        assert!(!crate::icd_manifest_matches_arch(&bad32, "x86_64"));
        assert!(crate::icd_manifest_matches_arch(&bad32, "x86"));
        assert!(crate::icd_manifest_matches_arch(&rel64, "x86_64"));
        assert!(!crate::icd_manifest_matches_arch(&missing, "x86_64"));
        assert!(!crate::icd_manifest_matches_arch(&decl32, "x86_64"));
        assert!(crate::icd_manifest_matches_arch(&decl32, "x86"));
        assert!(crate::icd_manifest_matches_arch(&decl64, "x86_64"));
        assert!(!crate::icd_manifest_matches_arch(&decl64, "x86"));
        assert!(!crate::icd_manifest_matches_arch(&malformed, "x86_64"));

        // Shared pipeline skips plain nvidia_icd.json whose ELF is 32-bit and falls through to valid 64-bit Radeon manifest.
        let bad32_s = bad32.to_string_lossy().to_string();
        let rel64_s = rel64.to_string_lossy().to_string();
        let picked = crate::select_validated_hardware_vulkan_icd_for_arch(
            &["0x1002", "0x10de"],
            true,
            &[bad32_s.as_str(), rel64_s.as_str()],
            "x86_64",
        );
        assert_eq!(picked.as_deref(), Some(rel64_s.as_str()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gpu_init_fallback_retries_once_only_when_vk_driver_files_was_auto_narrowed() {
        use std::cell::Cell;

        // 1. Happy path: first init succeeds -> VK_DRIVER_FILES stays narrowed.
        let calls = Cell::new(0);
        let cleared = Cell::new(false);
        let ok: Result<&str, &str> = gpui::init_gpu_with_vk_driver_fallback(
            || {
                calls.set(calls.get() + 1);
                Ok("gpu")
            },
            |_| true,
            || true,
            || cleared.set(true),
        );
        assert_eq!(ok, Ok("gpu"));
        assert_eq!(calls.get(), 1);
        assert!(!cleared.get());

        // 2. Auto-narrowed VK_DRIVER_FILES yields NoSupportedDeviceFound -> clears once and retries -> succeeds.
        let calls = Cell::new(0);
        let cleared = Cell::new(false);
        let recovered: Result<&str, &str> = gpui::init_gpu_with_vk_driver_fallback(
            || {
                let n = calls.get() + 1;
                calls.set(n);
                if n == 1 { Err("NoSupportedDeviceFound") } else { Ok("gpu-default") }
            },
            |e| *e != "Loading",
            || true,
            || cleared.set(true),
        );
        assert_eq!(recovered, Ok("gpu-default"));
        assert_eq!(calls.get(), 2);
        assert!(cleared.get());

        // 3. User-supplied VK_DRIVER_FILES (auto_narrowed == false) -> never cleared, never retried.
        let calls = Cell::new(0);
        let cleared = Cell::new(false);
        let err: Result<&str, &str> = gpui::init_gpu_with_vk_driver_fallback(
            || {
                calls.set(calls.get() + 1);
                Err("NoSupportedDeviceFound")
            },
            |_| true,
            || false,
            || cleared.set(true),
        );
        assert_eq!(err, Err("NoSupportedDeviceFound"));
        assert_eq!(calls.get(), 1);
        assert!(!cleared.get());

        // 4. Loader error (libvulkan missing) -> should_retry is false -> no useless retry.
        let calls = Cell::new(0);
        let cleared = Cell::new(false);
        let err: Result<&str, &str> = gpui::init_gpu_with_vk_driver_fallback(
            || {
                calls.set(calls.get() + 1);
                Err("Loading")
            },
            |e| *e != "Loading",
            || true,
            || cleared.set(true),
        );
        assert_eq!(err, Err("Loading"));
        assert_eq!(calls.get(), 1);
        assert!(!cleared.get());

        // 5. Both attempts fail -> clears once, retries once (2 attempts total), returns retry error.
        let calls = Cell::new(0);
        let cleared = Cell::new(0);
        let err: Result<&str, &str> = gpui::init_gpu_with_vk_driver_fallback(
            || {
                let n = calls.get() + 1;
                calls.set(n);
                if n == 1 { Err("first") } else { Err("second") }
            },
            |_| true,
            || true,
            || cleared.set(cleared.get() + 1),
        );
        assert_eq!(err, Err("second"));
        assert_eq!(calls.get(), 2);
        assert_eq!(cleared.get(), 1);
    }

    #[test]
    fn coalesce_events_collapses_consecutive_pictures_and_preserves_order() {
        use crate::hub::{Event, Timing};
        let pic = |n: u64| Event::Picture(serde_json::json!({"n": n}), Timing::default());
        let out = crate::coalesce_events(vec![
            pic(1),
            pic(2),
            pic(3),
            Event::Accepted,
            pic(4),
            pic(5),
            Event::Note("hi".into()),
            pic(6),
        ]);
        assert_eq!(out.len(), 5);
        assert!(matches!(&out[0], Event::Picture(v, _) if v["n"] == 3));
        assert!(matches!(&out[1], Event::Accepted));
        assert!(matches!(&out[2], Event::Picture(v, _) if v["n"] == 5));
        assert!(matches!(&out[3], Event::Note(s) if s == "hi"));
        assert!(matches!(&out[4], Event::Picture(v, _) if v["n"] == 6));
        let seen = |d: &str| Event::DraftSeen(crate::delta::DraftSeen { draft: serde_json::json!(d), ..Default::default() }, Timing::default());
        let out = crate::coalesce_events(vec![pic(1), seen("a"), seen("ab"), pic(2), seen("abc"), seen("abcd")]);
        assert_eq!(out.len(), 2);
        assert!(matches!(&out[0], Event::Picture(v, _) if v["n"] == 2));
        assert!(matches!(&out[1], Event::DraftSeen(s, _) if s.draft == "abcd"));
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
#[path = "../../memory_meter.rs"]
mod memory_meter;
#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
mod memory_bench;
