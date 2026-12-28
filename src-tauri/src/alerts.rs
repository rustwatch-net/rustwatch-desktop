use crate::state::RaidAlarmSound;
use rodio::buffer::SamplesBuffer;
use rodio::{OutputStream, Sink};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
#[cfg(not(target_os = "linux"))]
use tauri_plugin_notification::NotificationExt;

const SAMPLE_RATE: u32 = 44_100;
const SR_F32: f32 = 44_100.0;

fn push_silence(buf: &mut Vec<f32>, duration_ms: u32) {
    let n = (SAMPLE_RATE as usize * duration_ms as usize) / 1000;
    buf.extend(std::iter::repeat(0.0f32).take(n));
}

fn smooth_env(i: usize, total: usize, attack_ms: u32, release_ms: u32) -> f32 {
    let attack = ((SAMPLE_RATE as usize * attack_ms as usize) / 1000).max(1);
    let release = ((SAMPLE_RATE as usize * release_ms as usize) / 1000).max(1);
    if i < attack {
        let p = i as f32 / attack as f32;
        0.5 * (1.0 - (std::f32::consts::PI * p).cos())
    } else if i + release >= total {
        let rem = (total.saturating_sub(i)) as f32 / release as f32;
        0.5 * (1.0 - (std::f32::consts::PI * rem).cos())
    } else {
        1.0
    }
}

/// Crisp, serious 3-beep tactical HUD cadence (2 groups of 3, ~1.8s).
fn build_tactical_beep() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 2);
    for group in 0..2 {
        for beep in 0..3 {
            let total = (SAMPLE_RATE as usize * 85) / 1000;
            for i in 0..total {
                let t = i as f32 / SR_F32;
                let env = smooth_env(i, total, 6, 18);
                let wave = (TAU * 1046.5 * t).sin()
                    + 0.22 * (TAU * 2093.0 * t).sin()
                    + 0.08 * (TAU * 3139.5 * t).sin();
                out.push((wave * 0.28 * env).clamp(-0.95, 0.95));
            }
            if beep < 2 {
                push_silence(&mut out, 65);
            }
        }
        if group == 0 {
            push_silence(&mut out, 340);
        }
    }
    out
}

/// Low-mid brassy bunker klaxon with subtle detuned harmonics (~2.6s).
fn build_klaxon() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 3);
    for pulse in 0..3 {
        let total = (SAMPLE_RATE as usize * 540) / 1000;
        let mut p1: f32 = 0.0;
        let mut p2: f32 = 0.0;
        for i in 0..total {
            let progress = i as f32 / total as f32;
            let env = smooth_env(i, total, 35, 95);
            // Smooth rise then settle like a mechanical horn spinning up.
            let freq = 205.0 + 55.0 * (1.0 - (progress * std::f32::consts::PI * 0.5).cos());
            p1 += TAU * freq / SR_F32;
            p2 += TAU * (freq * 1.012) / SR_F32;
            // Warm band-limited brass timbre (odd + even harmonics rolling off).
            let horn = 0.55 * p1.sin()
                + 0.35 * p2.sin()
                + 0.28 * (2.0 * p1).sin()
                + 0.16 * (3.0 * p1).sin()
                + 0.08 * (4.0 * p1).sin();
            out.push((horn * 0.28 * env).clamp(-0.95, 0.95));
        }
        if pulse < 2 {
            push_silence(&mut out, 300);
        }
    }
    out
}

/// Deep, heavy air-raid warning horn using a low power-fifth chord (~3.1s).
fn build_heavy_horn() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 4);
    for blast in 0..2 {
        let total = (SAMPLE_RATE as usize * 1250) / 1000;
        let mut p_root: f32 = 0.0;
        let mut p_fifth: f32 = 0.0;
        for i in 0..total {
            let progress = i as f32 / total as f32;
            let env = smooth_env(i, total, 260, 380);
            // Slight pitch swell at onset, gentle settle at tail.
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
    out
}

/// Modern facility Red Alert upward siren whoop (~2.5s).
fn build_siren_sweep() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 3);
    for sweep in 0..3 {
        let total = (SAMPLE_RATE as usize * 620) / 1000;
        let mut phase: f32 = 0.0;
        for i in 0..total {
            let progress = i as f32 / total as f32;
            let env = smooth_env(i, total, 30, 120);
            // Exponential sweep from 360 Hz to 760 Hz.
            let freq = 360.0 * (760.0_f32 / 360.0_f32).powf(progress);
            phase += TAU * freq / SR_F32;
            let wave = phase.sin() + 0.22 * (2.0 * phase).sin() + 0.07 * (3.0 * phase).sin();
            out.push((wave * 0.26 * env).clamp(-0.95, 0.95));
        }
        if sweep < 2 {
            push_silence(&mut out, 220);
        }
    }
    out
}

/// Clean resonant radar / sonar ping with exponential decay (~2.2s).
fn build_radar_ping() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 3);
    for ping in 0..4 {
        let total = (SAMPLE_RATE as usize * 440) / 1000;
        let attack = (SAMPLE_RATE as usize * 8) / 1000;
        for i in 0..total {
            let t = i as f32 / SR_F32;
            let attack_env = if i < attack {
                i as f32 / attack.max(1) as f32
            } else {
                1.0
            };
            let decay = (-7.5 * t).exp();
            let tail_fade = smooth_env(i, total, 1, 30);
            let wave = (TAU * 880.0 * t).sin()
                + 0.30 * (TAU * 1318.5 * t).sin() * (-11.0 * t).exp();
            out.push((wave * 0.34 * attack_env * decay * tail_fade).clamp(-0.95, 0.95));
        }
        if ping < 3 {
            push_silence(&mut out, 110);
        }
    }
    out
}

/// Urgent alternating security panel pulse (~1.7s).
fn build_security_pulse() -> Vec<f32> {
    let mut out = Vec::with_capacity((SAMPLE_RATE as usize) * 2);
    let freqs: [f32; 6] = [783.99, 987.77, 783.99, 987.77, 783.99, 987.77]; // G5 / B5
    for (idx, freq) in freqs.iter().enumerate() {
        let total = (SAMPLE_RATE as usize * 150) / 1000;
        for i in 0..total {
            let t = i as f32 / SR_F32;
            let env = smooth_env(i, total, 8, 25);
            let wave = (TAU * freq * t).sin() + 0.18 * (TAU * (freq * 2.0) * t).sin();
            out.push((wave * 0.27 * env).clamp(-0.95, 0.95));
        }
        if idx < freqs.len() - 1 {
            push_silence(&mut out, 90);
        }
    }
    out
}

fn build_raid_alert_samples(sound: RaidAlarmSound) -> Vec<f32> {
    match sound {
        RaidAlarmSound::TacticalBeep => build_tactical_beep(),
        RaidAlarmSound::Klaxon => build_klaxon(),
        RaidAlarmSound::HeavyHorn => build_heavy_horn(),
        RaidAlarmSound::SirenSweep => build_siren_sweep(),
        RaidAlarmSound::RadarPing => build_radar_ping(),
        RaidAlarmSound::SecurityPulse => build_security_pulse(),
    }
}

/// Local alert controller. Plays directly through the OS audio output so raid
/// alarms are audible even when Rust is closed and desktop DND is active.
#[derive(Clone, Default)]
pub struct SirenController {
    generation: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
}

impl SirenController {
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub fn silence(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.playing.store(false, Ordering::Release);
    }

    pub fn play_raid_siren(&self, sound: RaidAlarmSound, volume: f32) {
        let my_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let gen_ref = self.generation.clone();
        let playing = self.playing.clone();
        let clamped_volume = volume.clamp(0.05, 1.0);

        std::thread::spawn(move || {
            playing.store(true, Ordering::Release);
            if let Ok((_stream, handle)) = OutputStream::try_default() {
                if let Ok(sink) = Sink::try_new(&handle) {
                    sink.set_volume(clamped_volume);
                    let source =
                        SamplesBuffer::new(1, SAMPLE_RATE, build_raid_alert_samples(sound));
                    sink.append(source);
                    while !sink.empty() {
                        if gen_ref.load(Ordering::Acquire) != my_gen {
                            sink.stop();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    sink.stop();
                }
            }
            if gen_ref.load(Ordering::Acquire) == my_gen {
                playing.store(false, Ordering::Release);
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
            let path = dir.join("icon-128.png");
            if !path.exists() {
                std::fs::write(&path, include_bytes!("../icons/128x128.png")).ok()?;
            }
            path.to_str().map(|s| s.to_string())
        })
        .as_deref()
}

/// Send a native OS desktop notification (used when custom HUD toasts are disabled).
/// On Linux (X11 and Wayland across KDE, GNOME, COSMIC), talks directly to
/// `org.freedesktop.Notifications` via `notify-rust` with the bundled app icon,
/// desktop entry hint, and `Urgency::Critical` for raid alarms.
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
