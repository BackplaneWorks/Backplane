use super::*;
use std::collections::HashMap;

/// Programs that say what a test lets them; `asked`: which were run since the last time it was read.
#[derive(Default)] struct Says { of: HashMap<&'static str, Ask<String>>, asked: Vec<String> }
impl Says {
    fn set(&mut self, p: &'static str, a: Ask<String>) { self.of.insert(p, a); }
    fn run(&mut self, c: &str, a: &[&str]) -> Ask<String> { let k = if c == "loginctl" { a[0] } else { c }; self.asked.push(k.into()); self.of.get(k).cloned().unwrap_or(Ask::Not) }
    fn asked(&mut self) -> String { std::mem::take(&mut self.asked).join(" ") }
}
fn seen<T>(t: T) -> Ask<T> { Ask::Seen(t) }
fn others(names: &[&str]) -> Ask<Vec<String>> { seen(names.iter().map(|n| n.to_string()).collect()) }
/// A stream: its serial, its app, and what it records from.
type S<'a> = (u32, &'a str, &'a str);
/// PipeWire with these capture streams, as `pw-cli ls Node` and `pw-dump` show it.
fn pipewire(p: &mut Says, s: &[S]) {
    let node = |n: u32, class: &str, app: &str| format!("\tid {n}, type PipeWire:Interface:Node/3\n \t\tobject.serial = \"{n}\"\n \t\tclient.id = \"32\"\n \t\tapplication.name = \"{app}\"\n \t\tnode.name = \"{app}\"\n \t\tmedia.class = \"{class}\"\n");
    p.set("pw-cli", seen(s.iter().fold("\tid 29, type PipeWire:Interface:Node/3\n \t\tobject.serial = \"29\"\n \t\tnode.name = \"Dummy-Driver\"\n".to_string() + &node(30, "Stream/Output/Audio", "Made-up Player"), |t, (n, app, _)| t + &node(*n, "Stream/Input/Audio", app))));
    let streams = s.iter().map(|(n, app, to)| format!(r#",{{"id":{n},"type":"PipeWire:Interface:Node","info":{{"props":{{"media.class":"Stream/Input/Audio","object.serial":{n},"application.name":"{app}","target.object":"{to}"}}}}}}"#)).collect::<String>();
    p.set("pw-dump", seen(format!("[{QUIET}{streams}]")));
}
/// What every PipeWire desktop lists with nobody recording: the last three have no `info.props`, and each was taken for "another app" once, so always-on stayed paused.
const QUIET: &str = r#"{"id":0,"type":"PipeWire:Interface:Core","info":{"props":{"core.name":"pipewire-0"}}},
    {"id":40,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Source","node.name":"made-up-microphone"}}},
    {"id":41,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Stream/Output/Audio","application.name":"Made-up Player"}}},
    {"id":2,"type":"PipeWire:Interface:SecurityContext","version":3,"permissions":["r","w","x","m"],"props":{"object.serial":2}},
    {"id":3,"type":"PipeWire:Interface:Profiler","version":3,"permissions":["r","w","x","m"],"props":{"object.serial":3}},
    {"id":35,"type":"PipeWire:Interface:Metadata","version":3,"permissions":["r","w","x","m"],"props":{"metadata.name":"default"},"metadata":[]}"#;
fn apps(json: &str, ignore: &str) -> Vec<String> { capturing(json, &[ignore.into()]).seen().unwrap().others.clone() }

#[test] fn pw_dump_only_a_capture_stream_is_another_app() {
    let of = |more: &str| apps(&format!("[{QUIET}{more}]"), "");
    let stream = |props: &str| format!(r#",{{"id":90,"type":"PipeWire:Interface:Node","info":{{"props":{{"media.class":"Stream/Input/Audio"{props}}}}}}}"#);
    assert!(of("").is_empty(), "nobody records: {:?}", of(""));
    // one that says no name records all the same
    assert_eq!(of(&(stream(r#","application.name":"Made-up Call""#) + &stream(""))), ["Made-up Call", "another app"]);
    let ours = stream(r#","application.name":"pw-record""#) + &stream(r#","application.process.binary":"backplane-voice""#);
    assert!(of(&(ours + &stream(r#","application.name":"Made-up Meter","target.object":"made-up-speakers.monitor""#))).is_empty(), "ours, and what a speaker plays");
}
#[test] fn pactl_lists_capture_streams_only() {
    assert_eq!(apps(r#"[{"index":7,"source":"51","properties":{"application.name":"Made-up Call"}},{"index":8,"source":"51","properties":{}}]"#, "Music"), ["Made-up Call", "another app"]);
    assert!(apps(r#"[{"index":9,"source":"made-up-speakers.monitor","properties":{"application.name":"Made-up Meter"}},{"index":10,"source":"51","properties":{"application.name":"parecord"}},{"index":11,"source":"51","properties":{"application.name":"Made-up Music"}}]"#, "Music").is_empty());
    assert!(apps("[]", "").is_empty()); assert_eq!(capturing("half of it", &[]), Ask::Failed);
}
#[test] fn pw_dump_is_asked_only_while_a_stream_is_there_that_it_did_not_say_is_ours() {
    let (mut p, mut m, t) = (Says::default(), Mics::default(), Instant::now()); let ours: S = (90, "pw-record", "");
    let mut look = |p: &mut Says, ignore: &str| { let a = m.look(t, &[ignore.to_string()], &mut |c, a| p.run(c, a)); (a, p.asked()) };
    let (cheap, dear) = ("pw-cli".to_string(), "pw-cli pw-dump".to_string());
    pipewire(&mut p, &[]); assert_eq!(look(&mut p, ""), (others(&[]), cheap.clone()), "nobody records");
    pipewire(&mut p, &[ours]); assert_eq!(look(&mut p, ""), (others(&[]), dear.clone()), "new: not known to be ours yet"); for _ in 0..3 { assert_eq!(look(&mut p, ""), (others(&[]), cheap.clone()), "ours alone"); }
    // somebody else's: at each look, since what it records, its name or what the person lets may change while the set stays the same
    pipewire(&mut p, &[ours, (91, "Made-up Call", "")]); for _ in 0..2 { assert_eq!(look(&mut p, ""), (others(&["Made-up Call"]), dear.clone())); }
    assert_eq!(look(&mut p, "made-up call"), (others(&[]), dear.clone()), "the person lets it now");
    pipewire(&mut p, &[ours, (91, "Made-up Call", "made-up-speakers.monitor")]); assert_eq!(look(&mut p, ""), (others(&[]), dear.clone()), "it records what a speaker plays now");
    pipewire(&mut p, &[ours, (91, "Made-up Call", "")]); assert_eq!(look(&mut p, ""), (others(&["Made-up Call"]), dear.clone()), "and the microphone again");
    pipewire(&mut p, &[ours]); assert_eq!(look(&mut p, "").0, others(&[])); assert_eq!(look(&mut p, ""), (others(&[]), cheap.clone()));
    // PipeWire was started again, and counts from the start: the same number is somebody else's
    pipewire(&mut p, &[(90, "Made-up Call", "")]); assert_eq!(look(&mut p, ""), (others(&["Made-up Call"]), dear.clone()));
    // ours went and one came: it is not ours before pw-dump says so, also when that does not answer
    pipewire(&mut p, &[ours]); look(&mut p, ""); pipewire(&mut p, &[(92, "pw-record", "")]); p.set("pw-dump", Ask::Late); for _ in 0..2 { assert_eq!(look(&mut p, ""), (Ask::Late, dear.clone())); }
    pipewire(&mut p, &[(92, "pw-record", "")]); assert_eq!(look(&mut p, ""), (others(&[]), dear.clone())); assert_eq!(look(&mut p, ""), (others(&[]), cheap));
}
#[test] fn without_an_answer_from_pw_cli_the_others_are_asked() {
    for no in [Ask::Not, Ask::Failed, Ask::Late, seen("".into()), seen("something else\n".into())] {
        let (mut p, mut m, t) = (Says::default(), Mics::default(), Instant::now()); let mut look = |p: &mut Says, s: u64| { let a = m.look(t + Duration::from_secs(s), &[], &mut |c, a| p.run(c, a)); (a, p.asked()) };
        pipewire(&mut p, &[(91, "Made-up Call", "")]); p.set("pw-cli", no.clone()); for s in 0..2 { assert_eq!(look(&mut p, s), (others(&["Made-up Call"]), "pw-cli pw-dump".into()), "{no:?}"); }
        p.set("pw-dump", Ask::Late); assert_eq!(look(&mut p, 2), (Ask::Late, "pw-cli pw-dump".into()), "{no:?}: not taken for free");
        p.set("pw-dump", Ask::Failed); assert_eq!(look(&mut p, 3), (Ask::Failed, "pw-cli pw-dump pactl".into()), "{no:?}"); assert_eq!(look(&mut p, 4).1, "pw-cli pw-dump pactl", "it was seen before: asked at each look");
        // PulseAudio: from then on it is asked alone
        p.set("pactl", seen(r#"[{"source":"51","properties":{"application.name":"Made-up Call"}}]"#.into())); assert_eq!(look(&mut p, 5), (others(&["Made-up Call"]), "pw-cli pw-dump pactl".into()));
        for s in 6..8 { assert_eq!(look(&mut p, s), (others(&["Made-up Call"]), "pactl".into())); } assert_eq!(look(&mut p, 35).1, "pw-cli pw-dump pactl", "PipeWire may be there by now");
        p.set("pactl", Ask::Late); assert_eq!(look(&mut p, 36), (Ask::Late, "pactl".into()));
    }
}
#[test] fn what_cannot_be_seen_is_asked_again_after_30_s() {
    for no in [Ask::Not, Ask::Failed] {
        let (mut p, mut m, mut l, t) = (Says::default(), Mics::default(), Lock::default(), Instant::now()); let none = Path::new("/no such folder");
        for k in ["pw-cli", "pw-dump", "pactl", "list-sessions"] { p.set(k, no.clone()) }
        let mut look = |p: &mut Says, s: u64| { let now = t + Duration::from_secs(s); let a = (m.look(now, &[], &mut |c, a| p.run(c, a)), l.look(now, 1000, none, &mut |c, a| p.run(c, a))); (matches!(a.0, Ask::Not | Ask::Failed) && matches!(a.1, Ask::Not | Ask::Failed), p.asked()) };
        assert_eq!(look(&mut p, 0), (true, "pw-cli pw-dump pactl list-sessions".into())); for s in [2, 28] { assert_eq!(look(&mut p, s), (true, "".into())); }
        assert_eq!(look(&mut p, 30), (true, "pw-cli pw-dump pactl list-sessions".into()));
    }
}
#[test] fn the_sessions_known_are_asked_and_listed_again_when_one_ends_and_every_30_s() {
    let (mut p, mut l, t) = (Says::default(), Lock::default(), Instant::now()); let mut look = |p: &mut Says, s: u64| { let a = l.look(t + Duration::from_secs(s), 1000, Path::new("/no such folder"), &mut |c, a| p.run(c, a)); (a, p.asked()) };
    let s = |u: u32, kind: &str, l: &str| format!("LockedHint={l}\nType={kind}\nUser={u}\n"); let (both, one) = ("list-sessions show-session".to_string(), "show-session".to_string());
    p.set("list-sessions", seen("2 1000 u seat0 tty2 active no -\n3 1001 other seat0 tty3 active no -\n".into())); p.set("show-session", seen(s(1000, "tty", "no") + "\n" + &s(1000, "wayland", "no")));
    assert_eq!(look(&mut p, 0), (seen(false), both.clone())); assert_eq!(look(&mut p, 2), (seen(false), one.clone()));
    p.set("show-session", seen(s(1000, "wayland", "yes") + "\n" + &s(1000, "tty", "no"))); assert_eq!(look(&mut p, 4), (seen(true), one.clone()));
    p.set("show-session", seen(s(1000, "x11", "no") + "\n" + &s(1001, "x11", "yes"))); assert_eq!(look(&mut p, 6), (seen(false), one.clone()), "another person's screen");
    p.set("show-session", Ask::Late); assert_eq!(look(&mut p, 8), (Ask::Late, one.clone())); p.set("show-session", Ask::Failed); assert_eq!(look(&mut p, 10), (Ask::Failed, "show-session list-sessions show-session".into()), "one has ended");
    p.set("show-session", seen(s(1000, "wayland", "no"))); assert_eq!(look(&mut p, 12), (seen(false), one)); assert_eq!(look(&mut p, 40), (seen(false), both), "there may be a new one");
    p.set("list-sessions", seen("4 1001 other\n".into())); assert_eq!(look(&mut p, 70), (Ask::Not, "list-sessions".into()), "none of this person's");
    for only in [s(1000, "tty", "no"), String::new()] { assert_eq!(hinted(&only, 1000), Ask::Not); }
}
#[cfg(unix)] #[test] fn a_locker_is_seen_at_the_look_after_it_has_its_name() {
    let d = crate::plat::tmp::dir("pause"); let uid = unsafe { libc::getuid() }; let t = Instant::now();
    let newest = |n: u32| std::fs::write(d.join("loadavg"), format!("0.10 0.20 0.30 1/99 {n}\n")).unwrap();
    let name = |pid: u32, comm: &str| { std::fs::create_dir_all(d.join(pid.to_string())).unwrap(); std::fs::write(d.join(format!("{pid}/comm")), format!("{comm}\n")).unwrap() };
    let start = |pid: u32, comm: &str| { name(pid, comm); newest(pid) }; let gone = |pid: u32| std::fs::remove_dir_all(d.join(pid.to_string())).unwrap();
    let mut l = Lock::default(); let mut look = |s: u64| l.locker(t + Duration::from_secs(s), uid, &d);
    start(1, "systemd"); start(7, "sh"); std::fs::create_dir_all(d.join("sys")).unwrap(); assert!(!look(0)); assert!(!look(2));
    start(8, "sh"); assert!(!look(4), "forked, and not the locker yet"); name(8, "swaylock"); newest(12); for s in [6, 8, 10] { assert!(look(s)); } gone(8); assert!(!look(12));
    start(15, "i3lock-something"); assert!(!look(14)); name(15, "i3lock"); assert!(look(16)); gone(15); assert!(!look(18));
    // one that took over a process looked at twice: the look at all of them finds it
    name(7, "slock"); assert!(!look(20)); assert!(look(30)); assert!(look(32)); gone(7); assert!(!look(34));
    // the numbers start again from the bottom, are too many at once, or are not said: all are looked at
    start(3, "gtklock"); assert!(look(36)); gone(3); assert!(!look(38)); name(9, "vlock"); newest(90_000); assert!(look(40)); gone(9); assert!(!look(42));
    std::fs::remove_file(d.join("loadavg")).unwrap(); assert!(!look(44)); name(5, "waylock"); assert!(look(46)); gone(5); assert!(!look(48));
}
