//! Pure-Rust synthesized notification chimes for Focus Timer (Pomodoro).
//!
//! Zero external Cargo dependencies and zero idle RAM: WAV audio bytes are
//! synthesized on demand on a short-lived background thread and freed as soon
//! as playback finishes.

use std::f32::consts::PI;

const SAMPLE_RATE: u32 = 22_050;

/// Synthesizes a gentle, warm harmonic chime as a 16-bit mono PCM WAV buffer.
///
/// - `is_focus_complete == true`: ascending 3-note chime (C5 → E5 → G5) signaling
///   a completed Focus session (time for a break).
/// - `is_focus_complete == false`: calm 2-note chime (E5 → C5) signaling a
///   completed Break (ready to resume Focus).
pub fn synthesize_pomodoro_wav(is_focus_complete: bool) -> Vec<u8> {
    let notes: &[(f32, f32, f32)] = if is_focus_complete {
        // (start_sec, duration_sec, freq_hz)
        &[
            (0.00, 0.42, 523.25), // C5
            (0.16, 0.46, 659.25), // E5
            (0.32, 0.62, 783.99), // G5
        ]
    } else {
        &[
            (0.00, 0.42, 659.25), // E5
            (0.18, 0.56, 523.25), // C5
        ]
    };

    let total_secs = if is_focus_complete { 0.98f32 } else { 0.78f32 };
    let num_samples = (total_secs * SAMPLE_RATE as f32).round() as usize;
    let mut pcm = vec![0i16; num_samples];

    for (i, sample_out) in pcm.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let mut acc = 0.0f32;
        for &(start, dur, freq) in notes {
            if t >= start && t < start + dur {
                let local = t - start;
                // Smooth 10ms attack + natural exponential bell decay
                let attack = (local / 0.010).min(1.0);
                let decay = (-local * 6.5).exp();
                let env = attack * decay;
                // Warm fundamental + soft 2nd & 3rd harmonics
                let wave = (2.0 * PI * freq * local).sin() * 0.72
                    + (2.0 * PI * freq * 2.0 * local).sin() * 0.20
                    + (2.0 * PI * freq * 3.0 * local).sin() * 0.08;
                acc += wave * env * 0.42;
            }
        }
        let clamped = acc.clamp(-0.95, 0.95);
        *sample_out = (clamped * i16::MAX as f32) as i16;
    }

    encode_pcm16_mono_wav(&pcm, SAMPLE_RATE)
}

fn encode_pcm16_mono_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // Mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // Block align
    out.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Plays the Pomodoro completion chime asynchronously on a detached thread.
/// Never blocks the UI thread and silently ignores audio-device errors.
pub fn play_pomodoro_chime(is_focus_complete: bool) {
    let _ = std::thread::Builder::new()
        .name("micropdf-chime".to_string())
        .spawn(move || {
            let wav = synthesize_pomodoro_wav(is_focus_complete);
            play_wav_blocking(&wav);
        });
}

#[cfg(target_os = "windows")]
fn play_wav_blocking(wav: &[u8]) {
    const SND_SYNC: u32 = 0x0000;
    const SND_MEMORY: u32 = 0x0004;
    const SND_NODEFAULT: u32 = 0x0002;
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(psz_sound: *const u16, hmod: *mut core::ffi::c_void, fdw_sound: u32) -> i32;
    }
    if wav.len() >= 44 {
        unsafe {
            let _ = PlaySoundW(
                wav.as_ptr() as *const u16,
                core::ptr::null_mut(),
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn play_wav_blocking(wav: &[u8]) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut rand = [0u8; 8];
    if crate::config_crypto::fill_os_random(&mut rand).is_err() {
        return;
    }
    let hex: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let tmp_path = std::env::temp_dir().join(format!("micropdf_chime_{hex}.wav"));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let Ok(mut f) = opts.open(&tmp_path) else {
        return;
    };
    if f.write_all(wav).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    }
    drop(f);

    #[cfg(target_os = "macos")]
    let players: &[&str] = &["afplay"];
    #[cfg(all(unix, not(target_os = "macos")))]
    let players: &[&str] = &["paplay", "pw-play", "aplay"];

    for &bin in players {
        let status = Command::new(bin)
            .arg(&tmp_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if matches!(status, Ok(s) if s.success()) {
            break;
        }
    }

    let _ = std::fs::remove_file(&tmp_path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_synthesize_pomodoro_wav_valid_header_and_signal() {
        for is_focus in [true, false] {
            let wav = synthesize_pomodoro_wav(is_focus);
            assert!(wav.len() > 10_000, "WAV should have audio payload");
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[12..16], b"fmt ");
            assert_eq!(&wav[36..40], b"data");
            let data_len = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
            assert_eq!(wav.len(), 44 + data_len);
            // Verify non-silent audio
            let peak = wav[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(peak > 2000, "synthesized chime should be audible, peak={peak}");
        }
    }
}
