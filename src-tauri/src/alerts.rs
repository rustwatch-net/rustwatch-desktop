use rodio::buffer::SamplesBuffer;
use rodio::{Decoder, OutputStream, Sink};
use std::f32::consts::TAU;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::AppHandle;
#[cfg(not(target_os = "linux"))]
use tauri_plugin_notification::NotificationExt;

const SAMPLE_RATE: u32 = 44_100;
const SR_F32: f32 = 44_100.0;
/// Maximum duration a repeating raid siren can loop before auto-stopping.
const REPEAT_SAFETY_CAP: Duration = Duration::from_secs(120);

fn push_silence(buf: &mut Vec<f32>, duration_ms: u32) {
    let n = (SAMPLE_RATE as usize * duration_ms as usize) / 1000;
    buf.extend(std::iter::repeat(0.0f32).take(n));
}

fn smooth_env(i: usize, total: usize, attack_ms: u32, release_ms: u32) -> f32 {
    if total <= 1 {
        return 0.0;
    }
    let attack = ((SAMPLE_RATE as usize * attack_ms as usize) / 1000).max(1);
    let release = ((SAMPLE_RATE as usize * release_ms as usize) / 1000).max(1);
    let dist_from_end = total.saturating_sub(1).saturating_sub(i);
    if i < attack {
        let p = i as f32 / attack as f32;
        0.5 * (1.0 - (std::f32::consts::PI * p).cos())
    } else if dist_from_end < release {
        let rem = dist_from_end as f32 / release as f32;
        0.5 * (1.0 - (std::f32::consts::PI * rem).cos())
    } else {
        1.0
    }
}

/// Deep, heavy air-raid warning horn using a low power-fifth chord (~3.2s).
/// Includes leading/trailing silence and exact zero-landing release envelopes
/// so hardware audio streams open and close without clicks or pops.
fn build_air_raid_horn() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 4);
    push_silence(&mut out, 30);
    for blast in 0..2 {
        let total = (SAMPLE_RATE as usize * 1250) / 1000;
        let mut p_root: f32 = 0.0;
        let mut p_fifth: f32 = 0.0;
        for i in 0..total {
            let progress = i as f32 / total as f32;
            let env = smooth_env(i, total, 260, 420);
            let pitch_mod = 1.0 + 0.03 * (std::f32::consts::PI * progress).sin();
            let f_root = 146.83 * pitch_mod; // D3
            let f_fifth = 220.0 * pitch_mod; // A3
            p_root += TAU * f_root / SR_F32;
            p_fifth += TAU * f_fifth / SR_F32;
            let wave = 0.50 * p_root.sin()
                + 0.25 * (2.0 * p_root).sin()
                + 0.12 * (3.0 * p_root).sin()
                + 0.38 * p_fifth.sin()
                + 0.15 * (2.0 * p_fifth).sin();
            out.push((wave * 0.30 * env).clamp(-0.95, 0.95));
        }
        if blast == 0 {
            push_silence(&mut out, 420);
        }
    }
    push_silence(&mut out, 200);
    out
}

/// Ultra-gentle, low-register muted droplet/pulse for frequent tracker alerts (~0.40s total).
/// Warm 310 -> 415 Hz pure fundamental (no harsh upper harmonics) with soft attack,
/// smooth exponential decay, and silent edges so repeated alerts stay unobtrusive.
fn build_tracker_chime() -> Vec<f32> {
    let mut out = Vec::with_capacity(SAMPLE_RATE as usize);
    push_silence(&mut out, 25);
    let total = (SAMPLE_RATE as usize * 220) / 1000;
    let mut phase: f32 = 0.0;
    let mut sub_phase: f32 = 0.0;
    for i in 0..total {
        let t = i as f32 / SR_F32;
        let env = smooth_env(i, total, 18, 95);
        let decay = (-13.0 * t).exp();
        let glide = 1.0 - (-t / 0.022).exp();
        let freq = 310.0 + 105.0 * glide;
        phase += TAU * freq / SR_F32;
        sub_phase += TAU * (freq * 0.5) / SR_F32;
        let wave = 0.92 * phase.sin() + 0.08 * sub_phase.sin();
        out.push((wave * 0.16 * env * decay).clamp(-0.95, 0.95));
    }
    push_silence(&mut out, 160);
    out
}

fn trailing_silence_buffer(duration_ms: u32) -> SamplesBuffer<f32> {
    let mut buf = Vec::new();
    push_silence(&mut buf, duration_ms);
    SamplesBuffer::new(1, SAMPLE_RATE, buf)
}

/// Validates that `path` points to a readable, decodable audio file
/// (`wav`, `mp3`, `ogg`, `flac`).
pub fn validate_audio_file(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if !p.is_file() {
        return Err("Selected audio file does not exist.".to_string());
    }
    let file = File::open(p).map_err(|e| format!("Could not read audio file: {e}"))?;
    Decoder::new(BufReader::new(file))
        .map(|_| ())
        .map_err(|_| "Unsupported or unreadable audio format (use WAV, MP3, OGG, or FLAC).".to_string())
}

/// Local alert audio controller. Plays raid sirens directly through the OS audio
/// output (with optional repeat-until-silenced) and subtle tracker alert chimes.
#[derive(Clone, Default)]
pub struct SirenController {
    generation: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
    chime_generation: Arc<AtomicU64>,
}

impl SirenController {
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub fn silence(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.playing.store(false, Ordering::Release);
    }

    /// Plays the user's custom audio file if present and decodable,
    /// automatically falling back to the built-in Air Raid Horn otherwise.
    /// When `repeat` is true, loops until silenced (auto-stops after 2 minutes).
    pub fn play_raid_siren(&self, custom_path: Option<String>, volume: f32, repeat: bool) {
        let my_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let gen_ref = self.generation.clone();
        let playing = self.playing.clone();
        let clamped_volume = volume.clamp(0.05, 1.0);

        std::thread::spawn(move || {
            playing.store(true, Ordering::Release);
            let started = Instant::now();
            if let Ok((_stream, handle)) = OutputStream::try_default() {
                if let Ok(sink) = Sink::try_new(&handle) {
                    sink.set_volume(clamped_volume);
                    let mut stopped_early = false;

                    loop {
                        let loaded_custom = custom_path
                            .as_deref()
                            .filter(|p| !p.trim().is_empty())
                            .and_then(|p| File::open(p).ok())
                            .and_then(|f| Decoder::new(BufReader::new(f)).ok());

                        if let Some(decoder) = loaded_custom {
                            sink.append(decoder);
                            sink.append(trailing_silence_buffer(200));
                        } else {
                            let source = SamplesBuffer::new(1, SAMPLE_RATE, build_air_raid_horn());
                            sink.append(source);
                        }

                        while !sink.empty() {
                            if gen_ref.load(Ordering::Acquire) != my_gen {
                                sink.stop();
                                stopped_early = true;
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }

                        if stopped_early || !repeat || started.elapsed() >= REPEAT_SAFETY_CAP {
                            break;
                        }

                        // Pause cleanly between repeated cycles while listening for silence.
                        for _ in 0..50 {
                            if gen_ref.load(Ordering::Acquire) != my_gen
                                || started.elapsed() >= REPEAT_SAFETY_CAP
                            {
                                stopped_early = gen_ref.load(Ordering::Acquire) != my_gen;
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        if stopped_early || started.elapsed() >= REPEAT_SAFETY_CAP {
                            break;
                        }
                    }

                    if !stopped_early {
                        // Let the OS audio ring buffer finish draining silence before
                        // tearing down the OutputStream, preventing an end-of-playback pop.
                        std::thread::sleep(Duration::from_millis(140));
                    }
                    sink.stop();
                }
            }
            if gen_ref.load(Ordering::Acquire) == my_gen {
                playing.store(false, Ordering::Release);
            }
        });
    }

    /// Plays a subtle tracker notification chime (custom audio or built-in soft chime).
    /// Skips playback if a raid siren is currently sounding so alerts never drown out sirens.
    pub fn play_tracker_ping(&self, custom_path: Option<String>, volume: f32) {
        if self.is_playing() {
            return;
        }
        let my_gen = self.chime_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let gen_ref = self.chime_generation.clone();
        let clamped_volume = volume.clamp(0.05, 1.0);

        std::thread::spawn(move || {
            if let Ok((_stream, handle)) = OutputStream::try_default() {
                if let Ok(sink) = Sink::try_new(&handle) {
                    sink.set_volume(clamped_volume);

                    let loaded_custom = custom_path
                        .as_deref()
                        .filter(|p| !p.trim().is_empty())
                        .and_then(|p| File::open(p).ok())
                        .and_then(|f| Decoder::new(BufReader::new(f)).ok());

                    if let Some(decoder) = loaded_custom {
                        sink.append(decoder);
                        sink.append(trailing_silence_buffer(160));
                    } else {
                        let source = SamplesBuffer::new(1, SAMPLE_RATE, build_tracker_chime());
                        sink.append(source);
                    }

                    let mut stopped_early = false;
                    while !sink.empty() {
                        if gen_ref.load(Ordering::Acquire) != my_gen {
                            sink.stop();
                            stopped_early = true;
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    if !stopped_early {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    sink.stop();
                }
            }
        });
    }
}

#[cfg(target_os = "linux")]
fn cached_icon_path() -> Option<&'static str> {
    use std::sync::OnceLock;
    static ICON_PATH: OnceLock<Option<String>> = OnceLock::new();
    ICON_PATH
        .get_or_init(|| {
            let dir = dirs::cache_dir()?.join("rustwatch-desktop");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("icon-rw-128.png");
            std::fs::write(&path, include_bytes!("../icons/128x128.png")).ok()?;
            path.to_str().map(|s| s.to_string())
        })
        .as_deref()
}

/// Send a native OS desktop notification (used when custom HUD toasts are disabled).
pub fn send_native_notification(app: &AppHandle, title: &str, body: &str, critical: bool) {
    let summary = if critical && !title.to_ascii_uppercase().starts_with("RAID ALARM") {
        format!("RAID ALARM: {title}")
    } else {
        title.to_string()
    };

    #[cfg(target_os = "linux")]
    {
        let _ = app;
        let urgency = if critical {
            notify_rust::Urgency::Critical
        } else {
            notify_rust::Urgency::Normal
        };
        let mut notif = notify_rust::Notification::new();
        notif
            .appname("RustWatch Desktop")
            .summary(&summary)
            .body(body)
            .urgency(urgency)
            .hint(notify_rust::Hint::DesktopEntry(
                "rustwatch-desktop".to_string(),
            ));
        if let Some(icon_path) = cached_icon_path() {
            notif.icon(icon_path);
        }
        if critical {
            notif.timeout(notify_rust::Timeout::Never);
        }
        let _ = notif.show();
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = app
            .notification()
            .builder()
            .title(&summary)
            .body(body)
            .show();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_raid_horn_has_silent_edges_and_no_discontinuities() {
        let samples = build_air_raid_horn();
        assert!(samples.len() > SAMPLE_RATE as usize * 3);
        assert!(samples[..882].iter().all(|&s| s == 0.0));
        assert!(samples[samples.len() - 6615..].iter().all(|&s| s == 0.0));
        let max_delta = samples
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_delta < 0.05,
            "unexpected waveform discontinuity: max_delta={max_delta}"
        );
    }

    #[test]
    fn tracker_chime_has_silent_edges_and_no_discontinuities() {
        let samples = build_tracker_chime();
        assert!(samples.len() > SAMPLE_RATE as usize / 3);
        assert!(samples[..441].iter().all(|&s| s == 0.0));
        assert!(samples[samples.len() - 4410..].iter().all(|&s| s == 0.0));
        let max_delta = samples
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_delta < 0.08,
            "unexpected chime discontinuity: max_delta={max_delta}"
        );
    }

    #[test]
    fn validate_audio_file_rejects_missing_path() {
        assert!(validate_audio_file("/nonexistent/rustwatch-test-siren.wav").is_err());
    }
}
