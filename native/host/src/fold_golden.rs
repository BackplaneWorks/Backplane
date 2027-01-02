//! What each checkpoint's fold makes of one fixed generated log, written down beside the stamp it had (`fold_golden.txt`). `fold_inputs.rs` finds what a fold reaches by its paths; this finds
//! what it does. A result that changes while its stamp does not is a stale checkpoint trusted by the next build: a file, a crate or a `NOT_INPUT` reason is wrong. Row by row:
//! same result: fine, whatever the stamp did; another result and the old stamp: the stamp misses something, never record that away; another result and another stamp: the fold was changed,
//! put the line the test prints in the place of the old one.
//! `INDEX`, `SEARCH`, `RECALL` and `SETTINGS_SYNC` have a number somebody bumps in place of a stamp, so for them this is the only check.
//! The log is made from the table below with no clock and no random source: it changes only when this file does, and then every row is recorded again.
use crate::store::Store;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `weight Event field=choice|choice ...` (`at` is added). In a choice: `$t` thread, `$b` bot, `$p` project, `$r` room, `$c` conversation, `$k` task, `$a` ask, `$o` routine, `$l` linked
/// machine, `$i` any other id, `$+` a new message id, `$m` a recent one, `$n` a number, `$s` a time near the line's, `$~` words, `·` a space, `%` a line end or a tab. A choice in JSON (`{`, `[`, a number, a word) is a value, else text.
const SHAPES: &str = r#"
2 ProjectCreated id=$p title=$~ root=/w/$p
1 ProjectRemoved id=$p
1 ProjectOrdered id=$p key=a$n
2 ProjectStateSet id=$p disposition=priority|snoozed goal=$~ next_action=$~ last_state=$~ last_state_at=$s by=auto|person
6 ThreadCreated id=$t project=$p| title=$~ env=local|worktree branch=|main worktree=|/w/$p provider=claude|codex|antigravity model=|opus|haiku
2 ThreadRenamed id=$t title=$~
1 ThreadProjectSet id=$t project=$p
1 ThreadArchived id=$t archived=true|false
1 ThreadDeleted id=$t
1 ThreadForked id=$t source=$t
2 ThreadSnoozed id=$t until=0|$s|99999999999
2 ThreadOrdered id=$t section=pinned|active key=|a$n
2 ThreadPinned id=$t pinned=true|false
3 ThreadSettled id=$t manual=true|false
2 ThreadUnsettled id=$t
1 ThreadUnsnoozed id=$t
2 ThreadWoke id=$t
1 ThreadMerged id=$t url=|https://x/$n
2 ThreadParentSet id=$t parent=|$t
2 ThreadLaunched id=$t by=$t|$b report=true|false
2 WorktreeSet id=$t branch=|b$n worktree=|/w/$p/$t
1 WorktreeRemoved id=$t
1 WorktreeSkipped id=$t
2 ProviderSet id=$t provider=claude|codex|antigravity model=|opus
2 ModesSet id=$t runtime=full-access|approval-required|auto-accept-edits interaction=default|plan model=|opus|haiku
3 SessionSet id=$t session=|s$n
30 MessagePosted thread=$t msg=$+ role=user|assistant|system text=$~|$~·$~|<voice_message·via=\"eot\">$~</voice_message> push={"kind":"done"}|{} refs=[]|[{"id":"$t"}]
3 MessagePosted thread=$t msg=$m role=assistant|user text=$~
8 MessageFrom thread=$t msg=$m from=$t|$b|person|backplane|bot:$b|thread:$t kind=system|thread|routine|carry|tell-person|launch|task|room|bot ref=|work|lock|$r|$k
2 MessageDeleted thread=$t msg=$m role=user|assistant
2 MessageAttached thread=$t msg=$m attachments=[{"id":"i$n","name":"a.png","size":$n}]
24 ActivityLogged thread=$t act=k$n tone=tool|info|thinking|step|error|handoff kind=shell|ride|thinking|git|end|outcome|account-start|steer|fallback-blocked|tool summary=$~|Bash:·$~|completed|read_file usage={"total_tokens":$n}
2 Reminded id=$o bot=$b thread=$t text=$~
24 TurnChanged thread=$t state=running|completed|interrupted|failed
2 TurnChanged thread=$t state=interrupted|failed failover=true
6 TurnQueued thread=$t msg=$+|handoff:$n|fallback:held:$n|t:$n text=$~|
3 QueueTaken thread=$t
2 QueueTakenOne thread=$t msg=$m
1 QueueEdited thread=$t msg=$m text=$~
1 QueueRemoved thread=$t msg=$m
1 QueueMoved thread=$t msg=$m to=0|1|2
6 UsageSet thread=$t used=$n window=$n|200000
8 TurnUsage thread=$t provider=claude|codex|antigravity model=opus|haiku| key=u$n input=$n cread=$n cwrite=$n output=$n reasoning=$n cost=$n known=irwotce|co| basis=b1|
4 AskOpened id=$a thread=$t kind=approval|input|question|plan tool=Bash|ask_user|AskUserQuestion|mcp_oauth:x|ExitPlanMode detail=$~|ls options=|a%b servers=[]
3 AskClosed id=$a answer=|y|$~
3 PendingChanged thread=$t count=0|1|2
3 TodosChanged thread=$t who=tools|agent data=[{"id":"1","text":"$~","status":"in_progress"},{"id":"2","text":"$~","status":"completed"}]|[]
2 TodosSet thread=$t who=person data=[{"id":"1","text":"$~","status":"pending"}]
4 WorkSet thread=$t kind=bg|watch rows=|w$n%running%c$n%$s%0%$~|w$n%done%c$n%$s%$s%$~
3 LockChanged name=land|board-$p|merge lock={"holder":{"id":"$t","kind":"thread","thread":"$t","note":"$~","since":$s,"lease":$n},"waiters":[{"id":"w$n","kind":"thread","thread":"$t","since":$s,"ready":true}]}|{}
3 TaskDelegated task=$k parent=$t child=$t depth=1|2 provider=claude|codex model=|opus
3 TaskStateSet task=$k state=queued|running|done|failed|cancelled summary=|$~
1 TaskDelivered task=$k
1 TaskNamed task=$k name=$~
2 TaskSet bot=$b slug=s$n json={}
1 TaskDeleted bot=$b slug=s$n
3 BotSet id=$b name=$~|Bub|Scout thread=$t| look=$n auto=true|false color=|#aabbcc|blue persona=|$~
1 BotDeleted id=$b
2 BotWoke bot=$b hop=0|1|3
2 UberSet bot=$b uid=u1
4 UberOp uid=u1 origin=m1|m2 n=$n stamp=$s.000001 op={\"k\":\"mem\",\"key\":\"k1\",\"v\":\"$~\"}|{\"k\":\"holder\",\"holder\":\"m1\",\"term\":2}|{}
1 CharterSet bot=$b text=may:·$~
2 DecisionLogged id=d$n bot=$b conv=$c run=$t text=$~ reason=$~
4 RunSet thread=$t bot=$b conv=$c mail=t:$t:$n|
4 ConvSet id=$c subject=$~ kind=pair|room|thread parts=bot:$b%thread:$t project=|$p tags=|a%b
8 MailPosted id=t:$t:$n|mail-$n conv=$c from=thread:$t|bot:$b|person to=bot:$b|thread:$t kind=room|routine|bot|thread|ask|launch|note ref=|$r#$n want=fyi|act| head=$~ size=$n
4 MailMarked bot=$b conv=$c status=open|done|unread seen=$n until=0|$s
2 MailTagged bot=$b conv=$c tags=|x%y
4 RoomSet id=$r name=$~|Swarm members=$b%$t|$b%$b|you%$t%$t ephemeral=true|false closed=false|true kind=swarm|room| project=$p goal=$~ by=$t| state=active|done|paused| reason=|chatter budget={"turns":$n}|{}
1 RoomDeleted id=$r
12 RoomPosted id=rp$n room=$r from=you|hub|$b|$t text=$~|@Bub·$~ hop=0|1 tags=[] mentions=["$b"] held=|guard|chatter guard=true|false thread=$t reply=rp$n
2 RoomPostDeleted room=$r id=rp$n
1 RoomRead id=$r
3 RoutineSet id=$o bot=$b name=$~ cron=|0·9·*·*·* prompt=$~ on=true|false
1 RoutineDeleted id=$o
2 RoutineFired id=$o
2 RoutinePlan id=$o once=0|$s tz=person| kind=|remind by=$b
2 RoutineSlot id=$o slot=$s
1 RoutineDone id=$o
3 MemorySaved bot=$b key=k$i kind=pref|fact|note text=$~ tags=|a scope=|$p pinned=true|false
1 MemoryForgot bot=$b key=k$i
2 HookSet id=h$i bot=$b| name=ci| revoked=true|false
1 HookHit id=h$i
2 DeviceRegistered id=v$i token=v$i platform=ios|android kind=start|alert thread=|$t env=production|sandbox bundle=b installation=|i$i hubKey= name=Phone
1 DeviceDropped token=v$i
1 DeviceSet id=v$i name=Phone
1 DeviceRemoved id=v$i
1 NavSet device=v$i thread=$t
1 MailFile name=n$i.jsonl text=$~
1 DeployAsked id=x$i thread=$t text=$~
1 DeployBuilt id=x$i ok=true|false
1 DeploySet id=x$i state=running|done|failed
1 FocusPillarSaved id=fp$i title=$~ rank=1|2
2 DevicePrefs token=v$i installation=|i$i mute=true|false private=true|false
3 PeerSet id=$l name=|Mac url=|http://$l revoked=true|false
1 SpaceSet bot=$b spec={"blocks":[]}
1 SpacePageSet bot=$b html=<p>$~</p>
2 WakeSet id=w$i by=$t kind=thread|lock target=$t events=["end"]|["done","ask"] once=true|false note=$~
1 WakeDropped id=w$i
3 RecallNotedV2 thread=$t nodes=[[1,$n,"$~"],[0,$n,"$~"]]
2 RecallViewV2 thread=$t parts=[[1,0]] indexed=true
2 RecallNoted thread=$t nodes=[[1,$n,"$~"]] n=1 text=$~
2 RecallView thread=$t parts=[[1,0]]
1 FocusPillarSet id=fp$i title=$~ detail=$~ projects=["$p"] rank=1|2 active=true|false
2 FocusDecisionSet id=fd$i title=$~ context=$~ kind=general|calendar_invite deadline_at=0|$s pillar_id=fp$i thread_id=$t project_id=$p staged_action=null|{"type":"x"} status=pending created_at=$s
2 FocusDecisionActed id=fd$i action=approve|snooze|dismiss|delegate note=$~ snooze_until=0|$s delegated_thread=|$t
2 FocusCommitmentSet id=fc$i title=$~ context=$~ owner=me|$~ project_id=$p thread_id=|$t pillar_id=fp$i due_at=0|$s status=open|delegated last_activity_at=$s created_at=$s
2 FocusCommitmentActed id=fc$i action=done|nudge|drop|snooze note=$~ delegated_thread=|$t
1 FocusBriefLogged id=fb$n kind=morning|eod|decay day_key=2026-11-0$i summary=$~ top_movers=["$~"] meeting_prep=[] shipped=["$~"] loose_commitments=[] overnight_proposals=[]
1 FocusOvernightLaunched brief_id=fb$n proposal_id=x$i thread_id=$t
1 FocusCalendarBlockLogged id=cb$i summary=$~ start=$s end=$s status=scheduled
2 PushSent key=x$n thread=|$t ask=|$a kind=needs_you|done title=$~ body=$~ badge=$n through=true|false sound=true sent=1 why= link= quick= sub= room= url=
2 PushOrdered id=x$n how=alert|alwayson bot=|$b reason=done|needs_you thread=$t| ask=|$a text=$~ kind=done|ask
1 PushCleared keys=["x$n"] badge=0
1 NobodyKnowsThis id=$i
"#;
/// Settings, by key; most values are taken from `VALUES`.
const KEYS: &str = "account.chosen.$t account.default.claude account.fallback.claude account.limit.c:0 account.seen.$t account.session.$t account.thread.$t accounts.inventory agent.lang agent.model agent.provider \
agent.thinking agy.x alert.$t allowance.c:0 ask.sel.$a auth.wait.$t autosettle.on autosettle.audience.$t autosettle.output.$t autosettle.quiet.$t autosettle.read.$t autosettle.seed.$t autosettle.unread.$t \
autosettle.version bg.$t board.$p bot.recall.$b bot.tools.$b buy.$t carry.wait.$t eda.project.$t effort.$t fail.$t failed.$t fallback.input.$t fallback.intent.$t fallback.outage.claude far.launched.$t files.max.mb \
focus.on fork.$t halt.$t harness.$t kicad.ipc kicad.main.$p kicad.offer.$t launch.$t launch.input.$t launch.n.$t launched.$t layout.$t limit.claude.c:0 limits.on liveness.$t lock.warning.$t locks.lease.minutes \
mail.on mail.done.$c mail.private.done.$t mail.private.handed.$t mail.private.input.$t mail.private.note.$t mail.private.owner.$t mail.private.said.$t mail.private.tell.$t mail.seen.$c machine.steps.hide.x \
memory.agent.max merged.$t models.favorites notify.on onboard.done order.enabled order.pick.$t order.quote.$t order.state.$t order.wait.$t owner.mail.id.$n peer.own.$l permissions.default person.tz plan.ask.once.$t \
plan.once.$t project.color.$p project.dormant.$p project.group.$p project.icon.$p project.pick.$p project.pin.$p projects.missing provider.resume.$t quota.stop.$t recall.bot.$b recall.bots recall.thread.$t \
registry.index registry.m.$l restart.continue restart.retry.$t restore.ask.$t resume.$t review.ro.$t ridden.$t ride.$t room.auto.$r room.claim.$r room.heard.$r room.joined.$r room.member.$r room.need.$r rule.$i \
run.forwarded.$t run.$t sandbox.$t secret.ask.$a seen.$t.claude session.$t.claude settle.$t sidebar.archived.$t sidebar.attention sidebar.cut.$t sidebar.fold.$p sidebar.folder.f$i sidebar.folder_of.$t \
sidebar.group.g$i sidebar.group.of.$t sidebar.group_name.$t sidebar.hide.$t sidebar.keys.moved.$t sidebar.looked.$t sidebar.order.$p sidebar.pagehost.$t sidebar.pane.$t sidebar.pin.$t sidebar.quiet.$t \
sidebar.read.$t sidebar.section.$t sidebar.snooze.$t sidebar.swarm.$r sidebar.swarm.settled.$r sidebar.swept sidebar.view sidebar.visit.$t sidebar.wait.$t speed.$t star.nudge.at stop.$t stopped.$t summary.$t \
summary.at.$t sync.$l task.budget.$t text.model text.provider thread.config.hold.$t thread.env thread.parent.$t thread.tree.$t title.person.$t todos.$t todos.base.$t tok.basis.claude tok.epoch tok.key.$t \
tok.recount told.$t triage.$b.$c turn.dur.$t turn.from.$t turn.last.$t turn.live.$t turn.models.$t turn.speed.$t turn.tier.$t tz.machine tz.rule.x uber.bot uber.link.$l uber.r.x uber.uid usage.$t voice.e.x \
wait.$t wake.seen.$t wakes.$t watch.$t watchdog.$t work.deadline.$t work.timeout.seconds wt.again.$t nobody.reads.this";
const VALUES: &str = "| |1|on|off|person|$t|$b|$s|$n|$~|high|{\"at\":$s,\"thread\":\"$t\",\"n\":$n}|[\"$t\",\"$p\"]|w$n%running%c$n%$s%0%$~|$s%$~|running:$s";
const WORDS: &str = "board pcb route fix hub kicad.sch the agent waits é漢字 \\\"quoted\\\" 1.50 done? datasheet - run https://x/y failed limit";
const LINES: usize = 24_000;

/// SplitMix64.
struct Gen { x: u64, line: u64, msg: u64 }
impl Gen {
    fn n(&mut self, k: usize) -> usize { self.x = self.x.wrapping_add(0x9e3779b97f4a7c15); let mut z = self.x; z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9); z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb); ((z ^ (z >> 31)) % k as u64) as usize }
    fn at(&self) -> u64 { 1_790_000_000 + self.line * 37 }
    fn put(&mut self, choice: &str) -> String {
        let mut o = String::new(); let mut c = choice.chars();
        while let Some(x) = c.next() {
            if x == '·' { o.push(' '); continue } if x == '%' { o.push_str(if choice.starts_with(['w', '$', '1']) && choice.contains("%c$n") || choice.starts_with("$s%") { "\\t" } else { "\\n" }); continue }
            if x != '$' { o.push(x); continue }
            let s = match c.next().unwrap() {
                't' => match self.n(20) { 0 => "home-1".into(), 1 => "run-1".into(), 2 => "mailcoord-b1-1".into(), 3 => format!("l1~t{}", self.n(3)), 4 => "improvement-1".into(), _ => format!("t{}", self.n(14)) },
                'b' => match self.n(8) { 0 => "l1~b1".into(), _ => format!("b{}", self.n(4)) },
                'p' => match self.n(10) { 0 => "chats".into(), 1 => "scratch".into(), _ => format!("p{}", self.n(4)) },
                'r' => format!("r{}", self.n(5)), 'c' => match self.n(3) { 0 => format!("dm:b{}", self.n(3)), 1 => format!("t:backplane:l{}", self.n(3)), _ => format!("c{}", self.n(8)) },
                'k' => format!("k{}", self.n(9)), 'a' => format!("a{}", self.n(12)), 'o' => format!("o{}", self.n(5)), 'l' => format!("l{}", 1 + self.n(3)), 'i' => self.n(6).to_string(),
                '+' => { self.msg += 1; format!("m{}", self.msg) } 'm' => format!("m{}", self.msg.saturating_sub(self.n(12) as u64)),
                'n' => self.n(400).to_string(), 's' => (self.at() + self.n(9000) as u64).saturating_sub(4000).to_string(),
                '~' => { let w: Vec<&str> = WORDS.split(' ').collect(); (0..1 + self.n(5)).map(|_| w[self.n(w.len())]).collect::<Vec<_>>().join(" ") }
                x => panic!("${x}"),
            };
            o.push_str(&s);
        }
        o
    }
    fn event(&mut self, name: &str, fields: &str) -> String {
        let mut o = format!("{{\"$\":\"{name}\"");
        for f in fields.split_whitespace() {
            let (k, v) = f.split_once('=').unwrap();
            if self.n(12) == 0 { continue } // a line from before the field, or from another build
            let c: Vec<&str> = v.split('|').collect(); let v = c[self.n(c.len())]; let raw = v.starts_with(['{', '[']) && !v.contains("\\\"") && !matches!(k, "json" | "spec") || matches!(v, "true" | "false" | "null" | "$n" | "$s") || !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
            let v = self.put(v);
            o.push_str(&if raw { format!(",\"{k}\":{v}") } else if matches!(k, "json" | "spec") { format!(",\"{k}\":{}", Value::String(v)) } else { format!(",\"{k}\":\"{v}\"") });
        }
        format!("{o},\"at\":{}}}", self.at())
    }
}
/// The log, whole: the shapes by their weights, then settings, and now and then a line no fold can use.
fn log() -> String {
    let mut g = Gen { x: 7, line: 0, msg: 0 }; let mut out = String::new();
    let shapes: Vec<(usize, &str, &str)> = SHAPES.trim().lines().map(|l| { let (w, r) = l.split_once(' ').unwrap(); let (n, f) = r.split_once(' ').unwrap(); (w.parse().unwrap(), n, f) }).collect();
    let total: usize = shapes.iter().map(|s| s.0).sum(); let keys: Vec<&str> = KEYS.split_whitespace().collect(); let values: Vec<&str> = VALUES.split('|').collect();
    let first: Vec<&(usize, &str, &str)> = shapes.iter().filter(|s| matches!(s.1, "ProjectCreated" | "ThreadCreated" | "BotSet" | "RoomSet" | "UberSet")).collect();
    for i in 0..LINES {
        g.line = i as u64;
        let l = if i < 400 { let s = first[i % first.len()]; g.event(s.1, s.2) }
            else if g.n(4) == 0 { let (k, v) = (keys[g.n(keys.len())], values[g.n(values.len())]); let (k, v) = (g.put(k), g.put(v)); format!("{{\"$\":\"SettingSet\",\"key\":\"{k}\",\"value\":{},\"at\":{}}}", if v.starts_with(['{', '[']) { Value::String(v).to_string() } else { format!("\"{v}\"") }, g.at()) }
            else { let mut w = g.n(total); let s = shapes.iter().find(|s| { if w < s.0 { true } else { w -= s.0; false } }).unwrap(); g.event(s.1, s.2) };
        out.push_str(&match g.n(700) { 0 => "not json".into(), 1 => String::new(), 2 => l.replacen("{\"$\":\"", "{ \"$\" : \"", 1), 3 => format!("{l}\r"), 4 => l.replace(&format!("\"at\":{}}}", g.at()), &format!("\"at\":\"{}\"}}", g.at())), _ => l }); out.push('\n');
    }
    out
}
/// A home whose log it is.
pub fn home(dir: &Path) -> PathBuf { let p = dir.join("events.jsonl"); std::fs::write(&p, log()).unwrap(); p }

/// `v` in one order: maps by key and lists by their text, as both can come out of a hash map.
fn plain(v: Value) -> Value {
    match v {
        Value::Array(a) => { let mut a: Vec<(String, Value)> = a.into_iter().map(|x| { let x = plain(x); (x.to_string(), x) }).collect(); a.sort_by(|x, y| x.0.cmp(&y.0)); Value::Array(a.into_iter().map(|x| x.1).collect()) }
        Value::Object(o) => { let mut o: Vec<(String, Value)> = o.into_iter().map(|(k, v)| (k, plain(v))).collect(); o.sort_by(|x, y| x.0.cmp(&y.0)); Value::Object(o.into_iter().collect()) }
        v => v,
    }
}
/// Hold `v`, what `name`'s fold gives, against what is written down.
pub fn check(name: &str, stamp: u64, v: Value) {
    let result = crate::ckpt::fnv(plain(v).to_string().as_bytes());
    let path = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("run by cargo")).join("src/fold_golden.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let row = text.lines().find(|l| l.split(' ').next() == Some(name)).map(|l| { let mut n = l.split(' ').skip(1).map(|x| u64::from_str_radix(x, 16).unwrap()); (n.next().unwrap(), n.next().unwrap()) });
    if row.is_some_and(|r| r.1 == result) { return }
    let missed = row.is_some_and(|r| r.0 == stamp);
    assert!(!missed, "{name}: its fold gives another result, and its stamp is still {stamp:016x}: the next build would trust the old checkpoint. What changed must be in the stamp \
        (fold_inputs.rs: FOLDS, DEPS, or a wrong NOT_INPUT; for a fold with a number of its own, bump that). If the log itself (fold_golden.rs) changed, delete the rows first.");
    panic!("{name}: its fold gives another result than the one written down, and its stamp has moved since then. If you changed a file or a crate the stamp covers ({}), \
        write this line in src/fold_golden.txt in the place of the old one; if you changed something else, the stamp misses it: add it in fold_inputs.rs.\n{name} {stamp:016x} {result:016x}",
        crate::fold_inputs::FOLDS.iter().find(|f| f.0 == name).map_or("its own number".into(), |_| crate::fold_inputs::inputs(name).join(", ")));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ckpt::stamps;
    fn json(v: &impl serde::Serialize) -> Value { serde_json::to_value(v).unwrap() }
    fn bytes(p: &Path) -> Value { Value::String(format!("{:016x}", crate::ckpt::fnv(&std::fs::read(p).unwrap()))) }

    /// search.bin with its newest texts in one order: they are written out of a hash map (16 bytes each, from the header's [64..72] up to its [72..80]).
    fn search(p: &Path) -> Value {
        let mut b = std::fs::read(p).unwrap(); let at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as usize; let (from, to) = (at(64), at(72));
        b[from..to].as_chunks_mut::<16>().0.sort_unstable();
        Value::String(format!("{:016x}", crate::ckpt::fnv(&b)))
    }

    #[test] fn fold_golden_results_only_change_with_their_stamps() {
        let d = crate::plat::tmp::dir("fold-golden"); let s = Store::open(&home(&d)).unwrap(); let n = s.len(); let lines = s.range(0, n).unwrap(); let ck = d.join("ckpt");
        assert!(n > LINES * 99 / 100, "the shapes make JSON: {n} of {LINES}");
        let mut out: Vec<(&str, u64, Value)> = vec![];
        out.push(("MODEL", stamps::MODEL, crate::model::Model::build(&s).unwrap().digest()));
        let mut c = crate::state::fam::policy::Core::new(); for (i, l) in lines.iter().enumerate() { s.fold(i, l, |l| c.fold_line(i, l)) } out.push(("STATE", stamps::STATE, json(&c.st)));
        let mut w = crate::commands::fold::Fold::default(); w.sync(&s).unwrap(); out.push(("COMMANDS", stamps::COMMANDS, json(&w)));
        let mut w = crate::agents::world::World::default(); w.sync(&s).unwrap(); out.push(("AGENTS", stamps::AGENTS, json(&w)));
        let mut w = crate::bots::world::World::default(); w.sync(&s).unwrap(); out.push(("BOTS", stamps::BOTS, json(&w)));
        let mut w = crate::agents::wake::Book::default(); for l in &lines { w.apply(l) } out.push(("WAKES", stamps::WAKES, json(&w)));
        let mut w = crate::net::feed::Index::default(); for (i, l) in lines.iter().enumerate() { w.fold(i as u32 + 1, &serde_json::from_str(l).unwrap()) } out.push(("FEED", stamps::FEED, json(&w)));
        let mut w = crate::net::peers::Peers::default(); for l in &lines { crate::net::peers::fold_line(&mut w, l) } out.push(("PEERS", stamps::PEERS, json(&w)));
        let mut w = crate::term::tasks_fold::TaskFold::default(); w.sync_to(&s, n).unwrap(); out.push(("TERM_TASKS", stamps::TERM_TASKS, json(&w)));
        let mut w = crate::data::asks::AskIndex::default(); w.fold_batch(0, &lines); out.push(("ASKS", stamps::ASKS, json(&w)));
        let rows = crate::data::previewfile::all(&s); assert!(rows.iter().filter(|r| !r.2.is_empty()).count() > 3, "the log has messages to preview: {rows:?}"); out.push(("PREVIEWS", stamps::PREVIEWS, json(&rows)));
        assert!(s.save_index().unwrap() > 0); out.push(("INDEX", crate::ckpt::VERSION, bytes(&ck.join("index.bin"))));
        let mut w = crate::session::index::Index::default(); w.sync(&s); assert!(w.flush_to_disk(&s)); out.push(("SEARCH", crate::session::index::FORMAT_VERSION, search(&ck.join("search.bin"))));
        for (name, _, _) in crate::fold_inputs::FOLDS { assert!(out.iter().any(|o| o.0 == *name), "{name} has no row here") }
        if let Ok(p) = std::env::var("BACKPLANE_FOLD_GOLDEN_DUMP") { for o in &out { std::fs::write(Path::new(&p).join(o.0), serde_json::to_string_pretty(&plain(o.2.clone())).unwrap()).unwrap() } std::fs::copy(d.join("events.jsonl"), Path::new(&p).join("events.jsonl")).unwrap(); }
        let bad: Vec<String> = out.into_iter().filter_map(|(n, st, v)| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(n, st, v))).err().map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    }
    /// Every event a fold's code names is in the generated log, so a fold that learns one is held too.
    #[test] fn fold_golden_log_has_every_event_the_folds_name() {
        /// Not events: the tools an agent calls (agents/lines.rs) and a key's first letters (bots/projstate.rs).
        const OTHER: &[&str] = &["AIza", "CronCreate", "CronDelete", "ScheduleWakeup", "TaskCreate", "TaskUpdate", "TodoWrite"];
        let src = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("run by cargo")).join("src");
        let has: std::collections::HashSet<&str> = SHAPES.trim().lines().filter_map(|l| l.split(' ').nth(1)).chain(["SettingSet"]).collect();
        let mut files: Vec<&str> = crate::fold_inputs::FOLDS.iter().flat_map(|f| crate::fold_inputs::inputs(f.0)).chain(["net/settings_sync.rs", "session/index.rs", "bots/recall/mod.rs"]).collect(); files.sort_unstable(); files.dedup();
        let (mut seen, mut bad) = (0, vec![]);
        for f in files {
            // a word of two or more capitals in quotes is an event's name
            for w in crate::fold_inputs::code(&std::fs::read_to_string(src.join(f)).unwrap()).split('"') {
                if !w.starts_with(|c: char| c.is_ascii_uppercase()) || !w.chars().all(|c| c.is_ascii_alphabetic()) || w.chars().filter(|c| c.is_ascii_uppercase()).count() < 2 || !w.contains(|c: char| c.is_ascii_lowercase()) { continue }
                seen += 1; if !has.contains(w) && !OTHER.contains(&w) { bad.push(format!("{w} ({f})")) }
            }
        }
        bad.sort(); bad.dedup(); assert!(seen > 90, "the names are found: {seen}");
        assert!(bad.is_empty(), "a fold reads these, and the generated log has none: add a line to SHAPES for each, then record the results again:\n{}", bad.join("\n"));
    }
    #[tokio::test(flavor = "multi_thread")] async fn fold_golden_settings_sync() {
        let d = crate::plat::tmp::dir("fold-golden-sync"); home(&d);
        let hub = crate::hub::Hub::start(crate::hub::Cfg { home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, std::sync::Arc::new(crate::presenter::Canned { reply: Value::Null })).await.unwrap();
        let v = tokio::task::spawn_blocking(move || json(&crate::net::settings_sync::collect(&hub))).await.unwrap();
        check("SETTINGS_SYNC", crate::net::settings_sync::ckpt_stamp(), v);
    }
}
