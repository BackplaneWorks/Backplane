# Voice

Dictation into the composer, and a Pebble Index ring's voice notes, with a
personal dictionary, by one of two engines (Settings, Voice, Speech to
text: Auto, On this machine, OpenAI; setting `voice.engine`):

- **local**: NVIDIA Parakeet TDT 0.6B (int8, sherpa-onnx, Silero VAD) on the
  hub's machine. No key, no network, private, offline. Downloaded once
  from Settings (about 660 MB; `voice.model` parakeet-v2 English, or
  parakeet-v3, 25 languages). Auto uses it once it is downloaded.
- **cloud**: OpenAI's GPT-Live-Transcribe (`gpt-live-transcribe`), with an
  `sk-` key.

The design and why: `docs/voice-dictation-design.md`.

## The local engine

`backplane-voice live --engine local --local-dir <home>/voice/local`.
`local-install` puts three things in `<home>/voice/local`, each checked
against its pin before it is moved into place, then writes `ready-<model>`
(what the hub reads). Every file is fsynced before its rename (a crash on
2026-11-09 kept the renames and lost the data: names in place, 0 bytes), the
unpacked runtime gets a manifest (`.files`: size, sha256, name), and all of it
is checked again where it landed before the mark is written. `local-status` and
`live` check what is there (sizes; the VAD and runtime by hash at install), not
only that names exist: a piece that is not whole is fetched again, and a
`ready-<model>` over broken files is dropped, so the page offers the download.

- the runtime: sherpa-onnx's C library and ONNX Runtime, from npm, sha512
  pinned;
- the model: its four files, each pinned by size and sha256, from one fixed
  commit of the publisher's Hugging Face repository, which nobody can replace;
- the voice activity model, `silero_vad.onnx` (644 KB): the one piece the
  package carries, beside `backplane-voice` (release archives and dev cuts
  alike), because GitHub, its only source, fails for hours at a time. The copy
  is taken only when it matches its pin; an older package, or a copy that does
  not match, downloads it as before. `local-status` says `vadBundled` when a
  matching copy is there. Its notice is the archive's `licenses/silero-vad`;
  where it comes from is `native/voice/vad/README.md`.

Downloads that fail with a 5xx or a dropped connection are retried; a 4xx or
a checksum mismatch is final, and nothing half-checked is ever moved into
place. The details (pins, sources, retries) are `native/voice/README.md`,
"The local engine". The runtime and the models are not in the package (about
500 MB, and only for those who choose the local engine). Nothing loads in the
hub: the helper is its own process and opens the C library at run time, so a
crash there ends one session. The hub
publishes the download as info (`voice.job`, `voice.local`), so Settings
follows it wherever it is open, and a failure stays on the page until the next
try.

### Kept loaded (on-demand with idle unload)

While an audio feature runs on the local model (dictation from every client, the
Pebble ring and webhook recordings), the hub starts **one** recognizer on demand:
`backplane-voice serve` (`voice/resident.rs`), listening on
`<home>/voice/engine.sock` (0600), or on Windows on a named pipe that only this
user may open, with a new random name for every server. At startup and whenever idle past 3 min
(`IDLE_TTL_SECS`, overridable via `BACKPLANE_VOICE_IDLE_SECS`), no server
process runs (**0 MB** idle RSS). On the first dictation or recording, `serve`
binds its socket immediately before loading the model so `live` starts recording
the microphone at t=0 and decodes through the single shared model (~1.0 s cold
wake, zero double-loading). Follow-up sessions within the 3-minute warm window
connect in ~15 ms, and a ring recording costs ~50 MB in the helper instead of
~1.2 GB. Each session is still its own helper process (recorder, VAD, its
stdout), so a crash ends one session. With the cloud engine nothing loads. The
hub looks again every 5 s and at once after a voice setting, an install or a
remove; it lets the recognizer go after 3 min idle, when no feature uses the
local model, or when available memory drops under 1 GB (never mid-session), and
loads it again on the next dictation once 2.5 GB is available (Linux
MemAvailable; macOS free, purgeable and file pages; Windows available physical
memory). `serve` also
lazy-loads the end-of-turn model on first use (~20 MB saved when EOT is unused).
A server that dies unexpectedly is backed off from 5 s, doubling to 5 min.
Settings shows it (`voice.resident` info) on the Local model row while loaded.
When it is not up, a helper builds its own recognizer, as before.

Measured on the desktop (32 cores, 2026-11-10, Parakeet v2 int8, 4 threads):

| | before | kept loaded |
|---|---|---|
| spawn to `loaded` (warm / page cache cold) | 1.09–1.15 s / 1.62 s | 13–17 ms |
| spawn to first `hyp` (speech from t=0) | 1.13–1.19 s / 1.66 s | 0.33 s (the VAD's, not the model's) |
| a ring recording (13 s) | 1.34 s, 1.17 GB peak | 0.32 s, 53 MB in the helper |
| the server | | ~700 MB after load, ~1.0 GB after decodes, ~1.2 GB plateau after 20 s segments (ONNX Runtime's arena); 0 CPU idle |

Building the recognizer is the whole wait (0.94 s warm, 1.39 s cold);
loading the runtime is 1–8 ms, the VAD 2–4 ms, a first decode of 1 s ~42 ms,
the microphone's first audio ~140 ms (pw-record). The C API offers no
session options (optimisation level, mmap'd weights), so it is kept loaded
instead; `malloc_trim` after the build gives back ~300 MB of parse buffers.

The helper without a server loads the model
when a session starts (audio heard
meanwhile is kept) and exits with the session. One model does both the live
words and the final ones: while the VAD has a segment open, its audio so far
is decoded again every 300 ms (about 25 ms of CPU per second of speech on 4
threads) and sent as `hyp` with each word's start, end (centiseconds) and
probability (percent); the segment's last decode is its `done`.

## Live words, calmly

The hub settles each hypothesis with `vdict::Settle`: words two hypotheses in
a row agree on, ending 0.4 s or more before the audio so far, are committed;
unsure ones (under 85 %) at the end wait for the next sure one. Committed
words go through the correction pass (`VDict::fix`). The hub keeps a shadow of
the draft (`place::Place`) and sends each step as one edit, `{"ev":"edit",
"del", "ins", "adv", "to"}`, relative to a mark the client keeps: committed
words never move or change; only the tail, at the end, is rewritten. All the
rules are the hub's; a client's whole part is `place::apply`. The cloud engine's deltas settle the same
way (untimed: never the last two words). The strip shows one word for the
state (Starting, Loading the model, Listening, Writing, Finishing) and the
level, never the words; after a segment its fixes are chips that undo.

### Sending while dictating

Send (or Steer) while the microphone is on cuts the transcript there: every
word written so far, the tail included, goes with that message, and the next
draft starts empty with only what is said after them; no word is written
twice, none heard after them is lost. Each edit frame carries `cut` (the
session's sends so far) and `seq` (its number). On Send the client empties its
box, puts its mark at 0, counts the send and tells the hub with
`voice.act`/`act` `voice-clear` plus `cut` and `seq` (the last edit it wrote);
until the hub has it, edits keep coming with the old `cut` and the client
drops them. The hub (`Reader::cut`) counts as sent exactly the words up to
edit `seq` (`Settle::rewind`) and writes everything after into the new draft,
including words of edits the client dropped, and the rest of a segment that
finished in between. The desktop empties its box only when the hub took the
message, so it holds newer edits until then (3 s at most; past that the send
did not go and they are written at the end). Nov 11: a send mid-sentence put
the last word, "stuff.", at the start of the next draft, the uncommitted tail
being committed into the empty box.

## End of turn

`voice.auto_send` (Settings, Voice, **Auto-send dictation**; on by default) is the master switch for every automatic dictation send (end of turn, spoken send phrases, send after silence, and hold-to-talk release). When set to `off`, dictated words are inserted into the composer and stay there until the person presses Send manually; every `view` frame carries `auto_send` so clients suppress hold-to-talk auto-send too.

`voice/eot.rs`, `voice/jev.rs`, the helper's `turn.rs`. When the person stops after a finished thought the
message sends itself; a thinking pause, "and…" or "um" keeps listening, however long.

1. At each pause that closes a segment (≥ 0.5 s of quiet) the helper's end-of-turn model gives a probability
   from the audio (`turn`), before the segment's last decode.
2. With that segment written, the hub asks **Jev** (TypeSafe's System One model) when Settings, Voice, End of
   turn: Jev is on and its key is in the vault (`typesafe-api-key`): one Noul, "The speaker has finished their
   message and is ready to send it", with the draft so far (only the current draft), the pause, the audio
   model's probability and the thread's last reply. The key is read from the vault when the request goes and
   passed to curl in a 0600 file that is removed after; nothing is cached. Over 400 ms, failing or off: the audio
   model decides alone. No model at all: a full stop and 2 s of silence.
3. The countdown starts at the pause itself (the `turn` event) when the audio model says done, and Jev is
   asked at that moment alongside: its "not done" (under the threshold) stops the countdown, its "done" starts
   one the audio model did not. The segment's last decode lands while it runs. At or over the threshold (0.65
   by default; Eager 0.50 to Patient 0.85) the client shows "Sending…" with Keep talking for 2.5 s (a little
   longer when patient); new speech or Keep talking cancels it; when it ends the hub cuts the transcript and
   the client posts the message at once (`command`), shown in the thread like a typed one. Undo is on that
   message's bubble for 4 s: it takes the message back (out of the queue, or its turn stopped) and its words
   return to the draft. There is no second "Sending…".
4. Learning, on the hub only: each end-of-turn send counts; an Undo within 15 s of one (`voice-undid`) makes the
   threshold 0.02 more patient (at most +0.15), each kept send 0.002 less (at most −0.05)
   (`voice.eot.learned`, Reset learning in Settings).

Frames: `{"ev":"countdown","ms":2500,"by":"jev|audio|silence"}` (`ms` 0: cancelled), then `command`. Client acts:
`voice-hold` (Keep talking), `voice-undid` (an Undo of a voice send).

Measured 2026-11-11 on this desktop:

| | accuracy | false sends | missed sends |
|---|---|---|---|
| Smart Turn v3.2 (Python reference), 873 English clips of smart-turn-data-v3.1-test (CC-BY-4.0), > 0.5 | 95.6 % | 5.9 % | 2.8 % |
| the same model through the helper (Rust features, the bundled onnxruntime 1.28) | 95.8 % | 5.4 % | 3.0 % |
| Parakeet's transcript alone (punctuation, trailing "and"/"um") | 83.4 % | 26.0 % | 7.0 % |
| Jev on the words and the pause, 200 clips, ≥ 0.5 | 83 % | 18 % | 16 % |
| Jev given the audio model's probability too, same 200 | 97.5 % | 3 % | 2 % |

Jev's round trip: 137 ms median, 169–174 ms at the 90th percentile (the hub's own smoke test: 120–149 ms). Smart Turn: ~20 ms of features and
~27 ms of model on one thread. LiveKit's turn-detector was not used: its licence allows it only inside LiveKit
Agents. On the person's own narrations (23 min, 250 pauses, the audio model alone at 0.65, kept on this machine)
3 of 58 mid-sentence pauses (5.2 %) would start a countdown, and 72 of 192 pauses after a full sentence (37.5 %),
where in a narration the next sentence usually starts and cancels it. The clips in native/voice/tests/turn
(Kokoro-82M, Apache-2.0) are the recorded-sample tests: a finished request 0.99, a thinking pause 0.03, "So I'll
send it to Kati, and then" 0.02.

## Always on

`voice/always.rs`, Settings, Voice, Always on (off by default; desktop for now). The microphone stays open
(`live --always`: no time limit; the resident recognizer decodes) and the hub writes nothing until a message
starts:

- **Start.** Real words: at least one (or two, or 400 ms of speech, as set) that is not a filler ("um", "uh",
  "hmm", …) and that the engine was at least 60 % sure of; a cough, keys or a fan give no word or an unsure
  one. Until then a segment is forgotten whole, its settling with it.
- **Where.** The open thread; none open, Bub's chat. A name said first, before a comma ("Bub, …", "KiCad
  thread, …", two words at most, or three ending in "thread"), sends that message to the thread whose title
  starts with it (else the one title that has it as a word) and is not written. The window tells the hub when
  another thread opens (`voice-target`); a message already going stays where it started.
- **Send.** End of turn (above) with its countdown and undo; then it listens for the next, no click.
- **Pause.** Checked every 2 s (`bp_plat::pause`, the same code for the hub and for a window that records): the
  screen locked (logind `LockedHint`, and the lockers that do not set it, while they run: i3lock, swaylock,
  hyprlock, ...), another app using the microphone (PipeWire's capture streams, else `pactl`; our own recorder
  and the person's "may use the microphone" list excepted: Discord in a voice channel or a game's voice chat
  count, as a call would), and, when asked, Backplane in the background. Paused, the helper stops (the microphone
  is closed) and the strip says why; it listens again when that ends. The first look comes before the microphone
  opens. Each program asked has 0.8 s. One that does not answer in time (a busy machine, a program that hangs)
  leaves what was known as it was, as does one that fails after it has answered once; before its first answer the
  microphone stays closed. What cannot be seen at all (no such program, no session) pauses nothing and is asked
  for again after 30 s. The cheap questions
  come first: `pw-cli` says which streams there are, and `pw-dump`, several times as dear, is asked only while one is
  there that it did not say is ours; a new login session is noticed within 30 s.
- **Controls.** A pill beside the mic in the composer, on the desktop and the phones, whenever it is on in
  Settings: "● Listening · Stop" (or "Paused · Stop"); one press stops it, and muted it reads "Always on ·
  Listen", the same press to listen again. The desktop's sidebar top line says the same, and Ctrl/Cmd+Shift+M
  in the window toggles it. No tray icon, and no system-wide hotkey (none without a new dependency).
- **Phones**, while the app is open: the phone records itself (as its dictation does) and the hub restarts
  the session as on the desktop, telling the phone where to send the audio next (`audio`); the app going to
  the background stops it and coming back starts it again. This machine's lock and microphone do not pause a
  phone's always-on.
- **A window on another machine** records itself and pauses for the same three reasons, seen on its own machine
  (`voice_pause.rs`), looked for before the microphone opens and every 2 s after, by the same rules. Paused, it
  ends its recorder as a stop does (what was said before still arrives) and starts again when no reason is left
  and always-on is still wanted. On Linux it looks as the hub does. On Windows the lock is the session's lock
  state (`WTSSessionInfoEx`), and another app is Windows' own record (`ConsentStore`). On macOS the lock is
  `CGSSessionScreenIsLocked`, and another app is not seen. What cannot be seen pauses nothing, and Settings says so
  ("Not seen on this machine"), also for the hub's own microphone, which is watched on Linux only.
- **Privacy.** Audio stays on this machine; nothing is kept or sent before a message starts; only a message's
  words go to its thread (and to Jev at its pauses, when Jev is on).

Idle cost on this desktop (2026-11-11, 30 s of quiet, the resident recognizer already loaded): the helper 0.33 %
of one core and 41 MB, pw-record 0.1 % and 9 MB. The look every 2 s (2026-12-26, a desktop at load 30 to 40): 11.9 ms
of processor time, 0.6 % of one core, and about 30 ms while another app records.

- **Speaker check** (off by default, the person's call 2026-11-11; `voice/speaker.rs`). Off, nothing of it is
  fetched or loaded: always-on relies on the real-word gate and the Stop pill. On: Only the person's voice starts a message. The helper
  gives each live segment of a second or more its embedding (NeMo TitaNet small, 40 MB, CC-BY-4.0 like
  NVIDIA's TitaNet cards: worth a look before it ships on; `local-speaker` fetches it, the hub once by
  itself) as `voice` before its `done`. The voiceprint is their mean over the person's own dictation with the
  mic button (whoever presses it is the person), in `<home>/voice/voiceprint.json` (0600), never sent; Re-enrol
  clears it. Once it has 3 stretches, an always-on message starts only at the end of a segment within 0.5
  (cosine) of it: its words show at the first pause, not as they come, and a segment too short to tell (under
  a second) starts nothing. Chosen on this desktop (2026-11-11) over CAM++ and WeSpeaker ResNet34, which put
  other voices as close as the same one: TitaNet, enrolled from 20 s of the person's narration, gave their own
  other passages 0.75 and 0.79 and three other voices below 0; the test clips (Kokoro-82M) 0.77 for the
  enrolled voice, 0.24 and 0.45 for two others. A segment takes ~15 ms.

Not done: echo cancellation against Backplane's own sound (the speaker check also turns its voice away), and
the cloud end-of-turn modes (the person's call, 2026-11-11: Jev decides).

## Hold to talk

The mic chip held (0.4 s or more) is hold-to-talk on the desktop, iOS and Android: dictation starts on the
press (on the phones when the hold is recognised), and letting go stops it; once its last words are in, the
draft goes with the same undo window as any voice send. A tap still starts or stops dictation.

## Voice commands

`voice/cmds.rs`. What is said at the very end of an utterance (the segment the
VAD closes after its pause) can be a command instead of words; mid-sentence it
never is ("send it to Kati" is words). Matching ignores case and punctuation and
takes the engine's endings of long words ("message completed"); short words
must be exact ("I sent it." is words).

- **Send** (on by default): "message complete", "send it", "send message", or
  the person's own phrases (`voice.cmd.send`, comma separated; `-` turns
  sending by voice off). The phrase is not written (or is taken back if it was
  already committed, an edit with `back`), the hub cuts the transcript as for a
  Send, and sends `{"ev":"command","cmd":"send","cut":n,"voice":{…}}`. The
  client takes the whole draft out of the box (dictation goes on into the empty
  box), flashes Send and posts it at once as the button does (turn.start, mode
  steer: it steers a running turn), marked as spoken; Undo is on its bubble for
  4 s and puts the text back in front of what was dictated since.
- Off until turned on: **scratch that** (`voice.cmd.scratch`: the last sentence
  goes), **new line** (`voice.cmd.newline`), **cancel message**
  (`voice.cmd.cancel`: the draft goes, with the same Undo), and **send after
  silence** (`voice.cmd.auto`: 3, 5 or 10 s with no words, no segment open and
  words written since the last send).
- A Pebble ring note loses a send phrase said at its end.

An edit's `back` (characters before the mark replaced too) exists only for
commands; every client applies it (`test/fixtures/voice-edits.json`).

## Spoken messages

`voice/mark.rs`. A message sent by dictation (end of turn, a spoken command, hold to talk, always on, the Send
button on a dictated draft, a Pebble ring note) is posted with `voice` (`turn.start`, the phones'
`message.send`): `{via, stt, conf, doubt, edited}`. The hub wraps it for the agent, every provider and every bot
alike:

```text
<voice_message via="eot" stt="parakeet-v2" confidence="0.86" doubt="PA0; Kati" edited="no">
Route the reset to PA0 and tell Kati.
</voice_message>
(Spoken and transcribed: expect transcription errors such as homophones and misheard part numbers, above all in the doubtful words. Ask if something is ambiguous.)
```

`confidence` is the mean of the engine's word probabilities, `doubt` the words under 70 %, `edited` whether the
person typed in the draft. The log keeps the message as the agent got it; the model's rows (`model.rs`) show
its words alone and carry the mark (`voice`) to every client, which draws a mic on the bubble (the desktop's
hover says the engine, how sure it was, the unsure words and "edited"; the phones show the percent). The hub
sends the client what it knows of the draft as it is dictated (`meta`), so a Send by the button is marked too.

Timings on this desktop (2026-11-11), from the end of speech: the segment closes at ~480 ms (the VAD's half
second); the countdown starts there, and the final decode (~110 ms) and Jev (~140 ms) run inside it; the
countdown was 1000 ms then (2500 ms now); then the message is shown at once and the hub has it ~10 ms later (turn.start answered in
7–11 ms). Before: Jev waited for the final decode, the countdown was 1500 ms and a 3000 ms undo window held the
message back ("Sending by voice…"), so the message came 3 s or more after the countdown ended.

## The dictionary

Settings (all clients see them; they live in the hub's log):

- `voice.e.<key>`: an entry as typed: `KiCad` (a term), `KiCad = key cad,
  kai cad` (a term and how it sounds), `jason -> JSON` (a replacement),
  `!um` (a word to drop). Settings, Voice, Dictionary takes many at once,
  one a line.
- `voice.l.<heard>`: a learned fix, `<written>\t<confirmed>\t<undone>`.
  It applies by itself once confirmed twice and never undone; undoing a fix's
  chip undoes one.

An empty value removes either. The correction pass (`VDict::fix`): drop words, replacements and how terms sound
(exact phrases, longest first), terms written another way (`kicad`,
`stm 32`), then sound-alikes of terms (a rough sound key and edit
distance: "Kai CAD", "SBI" for SPI), applied by themselves only where the
engine was itself unsure (local engine). Post-dictation clarification prompts
are off for now (`dictation::CLARIFY_ASK = false`), so guesses and low-confidence
words are not prompted above the composer; `VDict::asks` is still used for Pebble
ring notes, and the agent still receives each spoken message's confidence and
doubt metadata (`voice/mark.rs`).
`dictionary.txt` (older hubs) is still read as more terms; a bot's
`voice_dictionary_add` writes a `voice.e.` entry. The hub reads the settings
itself, so a ring's recording needs no client.

## Another machine, a phone

The microphone is the one in front of the person; the engine is the hub's.
A window whose hub is on its own machine (127.0.0.1) lets the hub record its
microphone. A window on another machine records itself (`backplane-voice
record`) and a phone natively, 16 kHz s16le, and starts with `src: "client"`;
the hub names `/voice/in?s=<key>`, where it POSTs ~200 ms pieces in order
(`&end=1` last). The window (`voice_up.rs`) puts all the sound that waits in each
request, at most 10 s, so a slow line does not fall behind; `&at=<n>` says where
it begins, in bytes since the start. The hub skips what it has already and
answers `ok <how much it has>`, so a request that broke is sent again and nothing
is heard twice (a hub from before `at` answers `ok`: there it is not sent again).
A stop waits for the sound: the window ends its recorder at once and tells the
hub as its last request starts. The hub closes the sound 3 s after the last of it
came (a client that sends `at` may be silent longer), and 15 s after the stop
whatever still comes: a client that goes on recording is not listened to. One
without `at` that was stopped elsewhere may not know it: its sound closes 3 s
after the stop, whatever still comes. Sound
that comes later is answered 409, never `ok`. A stop that did not come from the
client that records (another window, Settings) is told to it as `{"t":"voice",
"ev":"stop","thread"}`: it ends its recorder. The window also ends it when the
hub's connection is gone, when the hub takes no more, and after 5 s without a way
through. What
did not arrive is said in the strip ("Dictation: the upload did not arrive
whole"), and a message held to talk then stays in the draft. The hub copies each body straight into the helper's stdin
and the helper converts it to the engine's rate. The dictionary and learned fixes are the hub's settings, so every
client of that hub shares them.

One session at a time: a start while another client is heard is refused ("already
listening"), and changes nothing for the session that runs. A client whose
connection broke without the hub hearing of it (another Wi-Fi, an app that was
killed) is not heard any more, and a new start takes its place: from the same
paired device over another connection after 2 s without a byte of its sound (the
start waits for that, 4 s at most: a phone gives up on it after 8 s; it is
refused then only if the old one began a new request meanwhile, as one that still
records does), from any
other device after 65 s, because a client that still records may be silent for
60 s on a line that stands still. The old session is cut off: what it heard last
is lost, its client is told `stop`, and its sound is answered 404. The hub's own
microphone, and a session that was stopped already, keep their place.

## Pieces

- `native/voice/` builds `backplane-voice` (Rust): it records the microphone
  (WASAPI on Windows; `pw-record`, `parecord` or `arecord` on Linux), runs the local engine, streams to
  `wss://…/v1/realtime?intent=transcription` and prints NDJSON events. It also
  transcribes a finished recording (`file`: ffmpeg to PCM, then the same
  socket; `gpt-transcribe` over REST when ffmpeg is missing). Its README has
  the protocol.
- `native/host/src/voice/`: `words` (the plain dictionary, `unsure`, `put`),
  `vdict` (entries, the correction pass, settle), `place` (the draft's shadow),
  `dictation` (a thread's state, chips, the helper's lines), `page` (Settings'
  rows) and `ring`, all pure; `session` is the IO: `bots.voice` (`op`: status,
  key, unkey, add, start, stop, view, act, page, page-act, install, remove, and
  the API keys' api-add, api-del) and `/voice/in`.
- `native/gpui/src/screens/voice.rs`, `voice_mic.rs`: the window. The phones:
  `docs/PHONE-DATA.md`, "Dictation".

## Storage

- The key: `<home>/secrets/openai.key` (0600). The helper reads the file
  (`--key-file`), so it is never in an argv, an environment, the event log
  or a message; clients see it masked (`sk-…WXYZ`).
- The dictionary: `<home>/voice/dictionary.txt`, a term a line; it is the
  helper's `keywords`.
- The microphone: the setting `voice.device` ("" for the default source).
- A live session is the hub's child: a stop closes its stdin.

## Dictating

The mic chip beside the paperclip starts a session in the thread on screen. The
hub sends `{"t":"voice","thread","ev",…}` to that client only: `view` (what to
draw: the strip's one word, the note, the fixes, and `ask`, currently `null`), `level`
(0..100, four times a second), `edit` and `draft`. Nothing is sent to the agent
until the person sends it. The session ends with its client.

Opening another thread stops the session in the one left (desktop: `voice_leave`;
always on is not stopped, it follows the open thread). The last words still go
into that thread's kept draft, never into the box now on screen; nothing is sent
and nothing starts in the new thread. The hub has one session at a time, so a
mic pressed in the new thread while the old one is still ending stops that one
and starts once its strip goes off (within 8 s; pressed again, it does not).

Each segment goes into the draft where the caret was and reads on from what is
there (`words::put`): a space before it unless the draft ends in a space, a new
line or a bracket, one after it when a word follows. Mid-sentence, its first
word loses the capital the transcriber gives every segment, unless it is "I",
not a plain word (USB, KiCad), or opens with a dictionary term; before a
lower-case word its closing period goes. The caret moves past it and ctrl+z
takes it back out.

The helper opens the recorder and the OpenAI session at once: `ready` goes out
as soon as the microphone gives audio, and what is heard before the session
opens is kept and sent the moment it does.

Post-dictation word-clarification prompts (`ask`: "Heard …" with Fix… / Add to
dictionary / Skip) are currently disabled in the hub (`dictation::CLARIFY_ASK =
false`), so `view.ask` is always `null` and dictated text goes straight into the
composer (or sends when `voice.auto_send` is on) without prompting. Clients keep
their `ask` rendering code so turning the hub switch back on restores it.

## A Pebble ring

Set the ring's webhook (docs/bots.md) to send the recording (or both).
Forms may be 2 MB. A form with an `audio` part (M4A) that is let in (its
bearer token, or its Index signature, checked over the body's bytes) is
answered 202 at once; the recording is transcribed with the dictionary and
deleted, and the bot gets Backplane's words, with the words it may have
misheard, instead of the ring's own transcription. With no key, or no
words, the ring's transcription goes as before. A bot can add a term the
person confirms with `voice_dictionary_add`.

## Platforms

Recording on a desktop uses WASAPI on Windows and PipeWire, PulseAudio or ALSA
tools on Linux; the phones record natively. The ring's recordings work wherever
the hub runs.
