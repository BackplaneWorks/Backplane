//! Custom notification sound playback for incoming "Needs you" items and desk alerts.
//! Embeds the ElevenLabs-designed chime (`assets/sounds/notify.wav`), coalesces bursts with a short cooldown,
//! never chimes on initial hydration or hub switches, and respects the synced `notify.sound` setting.
use serde_json::Value;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

/// Embedded 44.1 kHz mono 16-bit PCM WAV chime (`assets/sounds/notify.wav`).
const NOTIFY_WAV: &[u8] = include_bytes!("../../../../assets/sounds/notify.wav");

/// Minimum interval between automatic alert chimes so bursts only play once.
pub const COOLDOWN: Duration = Duration::from_secs(3);

static ENABLED: AtomicBool = AtomicBool::new(true);
static LAST_PLAYED: Mutex<Option<Instant>> = Mutex::new(None);
static TRACKER: LazyLock<Mutex<NeedsTracker>> = LazyLock::new(|| Mutex::new(NeedsTracker::default()));
static WAV_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Pure tracker for newly arrived items in the `"needs"` sidebar section.
/// The first snapshot after connect/reset only hydrates the baseline and never chimes.
#[derive(Default)]
pub struct NeedsTracker {
    hydrated: bool,
    seen: HashSet<String>,
}

impl NeedsTracker {
    pub fn reset(&mut self) {
        self.hydrated = false;
        self.seen.clear();
    }

    /// Update with the current `"needs"` row IDs. Returns `true` iff hydrated and at least one new ID appeared.
    pub fn observe<I: IntoIterator<Item = String>>(&mut self, ids: I) -> bool {
        let next: HashSet<String> = ids.into_iter().filter(|id| !id.is_empty()).collect();
        if !self.hydrated {
            self.hydrated = true;
            self.seen = next;
            return false;
        }
        let added = next.iter().any(|id| !self.seen.contains(id));
        self.seen = next;
        added
    }
}

/// Extract row IDs from the `"needs"` section of a hub screen snapshot, if `"sections"` is present.
pub fn needs_ids(data: &Value) -> Option<Vec<String>> {
    let sections = data["sections"].as_array()?;
    let ids = sections
        .iter()
        .filter(|s| s["id"].as_str() == Some("needs"))
        .flat_map(|s| s["rows"].as_array().into_iter().flatten())
        .filter_map(|r| r["id"].as_str().map(str::to_string))
        .collect();
    Some(ids)
}

/// Update the local enabled flag (synced from the hub's `notify.sound` setting).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Reset hydration baseline (call on hub switch or disconnect so initial load never chimes).
pub fn reset() {
    TRACKER.lock().unwrap().reset();
}

/// Apply a fresh screen `data` snapshot from the hub: sync `notifySound` and chime if a new item entered `"needs"`.
pub fn on_data(data: &Value) {
    if let Some(on) = data["notifySound"].as_bool() {
        set_enabled(on);
    }
    if let Some(ids) = needs_ids(data) {
        if TRACKER.lock().unwrap().observe(ids) {
            play_alert();
        }
    }
}

/// Check cooldown and mark played if allowed. Pure helper for tests.
fn take_slot(last: &mut Option<Instant>, now: Instant, cooldown: Duration) -> bool {
    if let Some(prev) = *last {
        if now.saturating_duration_since(prev) < cooldown {
            return false;
        }
    }
    *last = Some(now);
    true
}

/// Play the notification chime for an incoming alert, respecting the mute toggle and 3-second cooldown.
pub fn play_alert() {
    if !is_enabled() {
        return;
    }
    let allowed = {
        let mut g = LAST_PLAYED.lock().unwrap();
        take_slot(&mut g, Instant::now(), COOLDOWN)
    };
    if allowed {
        spawn_playback();
    }
}

/// Play the notification chime immediately (for Settings -> Test sound), bypassing mute and cooldown.
pub fn play_test() {
    spawn_playback();
}

fn wav_file_path() -> Option<PathBuf> {
    WAV_PATH
        .get_or_init(|| {
            let dir = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
                .unwrap_or_else(std::env::temp_dir)
                .join("backplane");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("notify.wav");
            let needs_write = std::fs::metadata(&path)
                .map(|m| m.len() != NOTIFY_WAV.len() as u64)
                .unwrap_or(true);
            if needs_write {
                std::fs::write(&path, NOTIFY_WAV).ok()?;
            }
            Some(path)
        })
        .clone()
}

fn spawn_playback() {
    // Test override (mirrors BACKPLANE_GPUI_NOTIFY_CMD in desk.rs)
    if let Ok(cmd) = std::env::var("BACKPLANE_GPUI_SOUND_CMD") {
        if !cmd.is_empty() {
            let path = wav_file_path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let mut c = std::process::Command::new(cmd);
            crate::launch::no_window(&mut c);
            let _ = c
                .arg(path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(|mut c| {
                    std::thread::spawn(move || {
                        let _ = c.wait();
                    });
                });
        }
        return;
    }

    #[cfg(target_os = "windows")]
    {
        // Play directly from embedded memory via winmm PlaySoundW (SND_MEMORY | SND_ASYNC | SND_NODEFAULT).
        const SND_ASYNC: u32 = 0x0001;
        const SND_NODEFAULT: u32 = 0x0002;
        const SND_MEMORY: u32 = 0x0004;
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(psz_sound: *const u8, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
        }
        unsafe {
            let _ = PlaySoundW(NOTIFY_WAV.as_ptr(), core::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
        return;
    }

    #[cfg(not(target_os = "windows"))]
    {
        let Some(path) = wav_file_path() else { return };
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            let candidates: &[(&str, &[&str])] = &[("afplay", &[])];
            #[cfg(not(target_os = "macos"))]
            let candidates: &[(&str, &[&str])] = &[("paplay", &[]), ("pw-play", &[]), ("aplay", &["-q"])];

            for (prog, prefix) in candidates {
                let mut cmd = std::process::Command::new(prog);
                cmd.args(*prefix)
                    .arg(&path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if let Ok(mut child) = cmd.spawn() {
                    let _ = child.wait();
                    return;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn embedded_wav_is_valid_riff_pcm() {
        assert!(NOTIFY_WAV.len() > 44);
        assert_eq!(&NOTIFY_WAV[0..4], b"RIFF");
        assert_eq!(&NOTIFY_WAV[8..12], b"WAVE");
    }

    #[test]
    fn tracker_does_not_chime_on_hydration_and_chimes_on_new_need() {
        let mut t = NeedsTracker::default();
        assert!(!t.observe(["a".into(), "b".into()]), "initial hydration never chimes");
        assert!(!t.observe(["a".into(), "b".into()]), "unchanged needs never chimes");
        assert!(!t.observe(["a".into()]), "clearing a need never chimes");
        assert!(t.observe(["a".into(), "c".into()]), "new need chimes");
        assert!(!t.observe(["a".into(), "c".into()]), "same need does not repeat");
        t.reset();
        assert!(!t.observe(["a".into(), "c".into(), "d".into()]), "post-reset hydration never chimes");
    }

    #[test]
    fn cooldown_coalesces_bursts() {
        let t0 = Instant::now();
        let mut last = None;
        assert!(take_slot(&mut last, t0, COOLDOWN));
        assert!(!take_slot(&mut last, t0 + Duration::from_secs(1), COOLDOWN));
        assert!(!take_slot(&mut last, t0 + Duration::from_millis(2999), COOLDOWN));
        assert!(take_slot(&mut last, t0 + Duration::from_secs(3), COOLDOWN));
    }

    #[test]
    fn extracts_needs_ids_from_sections() {
        let d = json!({"sections": [
            {"id": "needs", "rows": [{"id": "h|t1"}, {"id": "h|t2"}]},
            {"id": "running", "rows": [{"id": "h|t3"}]}
        ]});
        assert_eq!(needs_ids(&d), Some(vec!["h|t1".into(), "h|t2".into()]));
        assert_eq!(needs_ids(&json!({})), None);
    }
}
