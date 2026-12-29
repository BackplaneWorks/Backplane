//! Custom notification sound playback for incoming "Needs you" items and desk alerts.
//! Embeds the ElevenLabs-designed chime (`assets/sounds/notify.wav`), coalesces bursts with a short cooldown,
//! never chimes on initial hydration or hub switches, and respects the synced `notify.sound` and
//! `notify.sound.volume` settings.
use serde_json::Value;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        LazyLock, Mutex,
    },
    time::{Duration, Instant},
};

/// Embedded 44.1 kHz mono 16-bit PCM WAV chime (`assets/sounds/notify.wav`).
const NOTIFY_WAV: &[u8] = include_bytes!("../../../../assets/sounds/notify.wav");

/// Minimum interval between automatic alert chimes so bursts only play once.
pub const COOLDOWN: Duration = Duration::from_secs(3);

static ENABLED: AtomicBool = AtomicBool::new(true);
static VOLUME: AtomicU8 = AtomicU8::new(100);
static LAST_PLAYED: Mutex<Option<Instant>> = Mutex::new(None);
static TRACKER: LazyLock<Mutex<NeedsTracker>> = LazyLock::new(|| Mutex::new(NeedsTracker::default()));
static CACHED_WAV: Mutex<Option<(u8, PathBuf)>> = Mutex::new(None);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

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

/// Update the local volume percentage (`0..=100`, synced from the hub's `notify.sound.volume` setting).
pub fn set_volume(pct: u8) {
    VOLUME.store(pct.min(100), Ordering::Relaxed);
}

pub fn volume() -> u8 {
    VOLUME.load(Ordering::Relaxed)
}

/// Perceptual amplitude gain (`0.0..=1.0`) for a `0..=100` volume percentage.
/// Uses a quadratic curve so 50% sounds roughly half as loud (-12 dB) and 100% is full gain (1.0).
pub fn volume_gain(pct: u8) -> f32 {
    let x = pct.min(100) as f32 / 100.0;
    x * x
}

/// Scale the 16-bit signed PCM sample data inside a RIFF/WAVE buffer by `volume_gain(volume_pct)`.
/// Preserves all header/metadata chunks (`fmt `, `LIST`, etc.); at `>= 100` returns the original bytes unchanged.
pub fn scale_wav_pcm16(wav: &[u8], volume_pct: u8) -> Vec<u8> {
    if volume_pct >= 100 {
        return wav.to_vec();
    }
    let mut out = wav.to_vec();
    if out.len() < 12 || &out[0..4] != b"RIFF" || &out[8..12] != b"WAVE" { // i18n-ok: WAV RIFF header magic
        return out;
    }
    let gain = volume_gain(volume_pct);
    let mut is_pcm16 = false;
    let mut pos = 12usize;
    while pos + 8 <= out.len() {
        let id = [out[pos], out[pos + 1], out[pos + 2], out[pos + 3]];
        let size = u32::from_le_bytes([out[pos + 4], out[pos + 5], out[pos + 6], out[pos + 7]]) as usize;
        let body = pos + 8;
        let end = body.saturating_add(size).min(out.len());
        if &id == b"fmt " && end.saturating_sub(body) >= 16 { // i18n-ok: WAV fmt chunk magic
            let audio_fmt = u16::from_le_bytes([out[body], out[body + 1]]);
            let bits = u16::from_le_bytes([out[body + 14], out[body + 15]]);
            is_pcm16 = audio_fmt == 1 && bits == 16;
        } else if &id == b"data" && is_pcm16 { // i18n-ok: WAV data chunk magic
            for sample in out[body..end].chunks_exact_mut(2) {
                let s = i16::from_le_bytes([sample[0], sample[1]]);
                let scaled = if volume_pct == 0 {
                    0i16
                } else {
                    (s as f32 * gain).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
                };
                sample.copy_from_slice(&scaled.to_le_bytes());
            }
            break;
        }
        // RIFF chunks are word-aligned (padded with a single byte when size is odd).
        let step = 8usize.saturating_add(size).saturating_add(size & 1);
        if step == 0 {
            break;
        }
        pos = pos.saturating_add(step);
    }
    out
}

/// Reset hydration baseline (call on hub switch or disconnect so initial load never chimes).
pub fn reset() {
    TRACKER.lock().unwrap().reset();
}

/// Apply a fresh screen `data` snapshot from the hub: sync `notifySound`/`notifySoundVolume` and chime if a new item entered `"needs"`.
pub fn on_data(data: &Value) {
    if let Some(on) = data["notifySound"].as_bool() {
        set_enabled(on);
    }
    if let Some(v) = data["notifySoundVolume"].as_u64() {
        set_volume(v.min(100) as u8);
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

/// Play the notification chime for an incoming alert, respecting the mute toggle, volume, and 3-second cooldown.
pub fn play_alert() {
    let vol = volume();
    if !is_enabled() || vol == 0 {
        return;
    }
    let allowed = {
        let mut g = LAST_PLAYED.lock().unwrap();
        take_slot(&mut g, Instant::now(), COOLDOWN)
    };
    if allowed {
        spawn_playback(vol);
    }
}

/// Play the notification chime immediately (for Settings -> Test sound), bypassing mute and cooldown (0% remains silent).
pub fn play_test() {
    let vol = volume();
    if vol == 0 {
        return;
    }
    spawn_playback(vol);
}

#[cfg(any(not(target_os = "windows"), test))]
fn wav_file_path(vol: u8) -> Option<PathBuf> {
    let mut cache = CACHED_WAV.lock().unwrap();
    if let Some((cached_vol, ref path)) = *cache {
        if cached_vol == vol && path.is_file() {
            return Some(path.clone());
        }
    }
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("backplane");
    std::fs::create_dir_all(&dir).ok()?;
    let bytes = scale_wav_pcm16(NOTIFY_WAV, vol);
    let path = dir.join("notify.wav");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("notify.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&tmp, &bytes).ok()?;
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&path, &bytes).ok()?;
    }
    *cache = Some((vol, path.clone()));
    Some(path)
}

fn spawn_playback(vol: u8) {
    if vol == 0 {
        return;
    }
    // Test override (mirrors BACKPLANE_GPUI_NOTIFY_CMD in desk.rs)
    if let Ok(cmd) = std::env::var("BACKPLANE_GPUI_SOUND_CMD") {
        if !cmd.is_empty() {
            #[cfg(not(target_os = "windows"))]
            let path = wav_file_path(vol).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            #[cfg(target_os = "windows")]
            let path = format!("volume:{vol}");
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
        // Play scaled PCM directly from memory on a background thread using SND_SYNC so `buf` stays alive for the full playback.
        const SND_SYNC: u32 = 0x0000;
        const SND_NODEFAULT: u32 = 0x0002;
        const SND_MEMORY: u32 = 0x0004;
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(psz_sound: *const u8, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
        }
        let buf = scale_wav_pcm16(NOTIFY_WAV, vol);
        std::thread::spawn(move || {
            unsafe {
                let _ = PlaySoundW(buf.as_ptr(), core::ptr::null_mut(), SND_MEMORY | SND_SYNC | SND_NODEFAULT);
            }
        });
        return;
    }

    #[cfg(not(target_os = "windows"))]
    {
        let Some(path) = wav_file_path(vol) else { return };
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

    fn peak_pcm16(wav: &[u8]) -> u16 {
        let mut pos = 12;
        while pos + 8 <= wav.len() {
            let id = &wav[pos..pos + 4];
            let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
            let body = pos + 8;
            let end = body.saturating_add(size).min(wav.len());
            if id == b"data" {
                return wav[body..end]
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
                    .max()
                    .unwrap_or(0);
            }
            pos += 8 + size + (size & 1);
        }
        0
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
    fn volume_gain_is_monotonic_and_clamped() {
        assert_eq!(volume_gain(0), 0.0);
        assert!((volume_gain(50) - 0.25).abs() < 1e-6);
        assert_eq!(volume_gain(100), 1.0);
        assert_eq!(volume_gain(200), 1.0);
        assert!(volume_gain(25) < volume_gain(50));
        assert!(volume_gain(50) < volume_gain(75));
    }

    #[test]
    fn scale_wav_pcm16_scales_embedded_chime_smoothly_and_silences_at_zero() {
        let full = scale_wav_pcm16(NOTIFY_WAV, 100);
        assert_eq!(full, NOTIFY_WAV, "100% keeps embedded WAV byte-identical");
        let p100 = peak_pcm16(&full);
        assert!(p100 > 1000, "embedded chime should have audible PCM samples");

        let w75 = scale_wav_pcm16(NOTIFY_WAV, 75);
        let w50 = scale_wav_pcm16(NOTIFY_WAV, 50);
        let w25 = scale_wav_pcm16(NOTIFY_WAV, 25);
        let w0 = scale_wav_pcm16(NOTIFY_WAV, 0);

        assert_eq!(w50.len(), NOTIFY_WAV.len(), "header and payload length preserved");
        assert_eq!(&w50[0..12], &NOTIFY_WAV[0..12], "RIFF/WAVE header preserved");

        let (p75, p50, p25, p0) = (peak_pcm16(&w75), peak_pcm16(&w50), peak_pcm16(&w25), peak_pcm16(&w0));
        assert_eq!(p0, 0, "0% produces pure silence");
        assert!(p0 < p25 && p25 < p50 && p50 < p75 && p75 < p100, "strictly monotonic peaks: {p0} < {p25} < {p50} < {p75} < {p100}");
        let expected_50 = (p100 as f32 * 0.25).round() as i32;
        assert!((p50 as i32 - expected_50).abs() <= 2, "50% peak {p50} should match 0.25x of {p100}");
    }

    #[test]
    fn on_data_syncs_and_clamps_volume() {
        on_data(&serde_json::json!({"notifySound": true, "notifySoundVolume": 35}));
        assert_eq!(volume(), 35);
        on_data(&serde_json::json!({"notifySoundVolume": 250}));
        assert_eq!(volume(), 100);
        on_data(&serde_json::json!({"notifySoundVolume": 0}));
        assert_eq!(volume(), 0);
        set_volume(100);
    }
}
