//! Local zero-RTT acoustic voice-onset detector and shared onset timestamp clock.
//! Used to pair `FrameStore::Replay` keyframes `[-2, -1, ★0, +1, +2]` with the moment speech began,
//! without waiting on cloud ASR or adding overhead on static screens.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Default RMS threshold above which a 40ms PCM16 chunk counts as active speech energy.
pub const DEFAULT_RMS_THRESHOLD: f32 = 0.022;
/// Minimum consecutive voiced chunks before emitting onset (~80ms at 40ms chunks).
pub const DEFAULT_MIN_FRAMES: usize = 2;
/// Silence duration required to re-arm onset detection for the next utterance.
pub const DEFAULT_SILENCE_RESET: Duration = Duration::from_millis(300);

pub fn pcm16_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| {
        let v = s as f64 / 32768.0;
        v * v
    }).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

#[derive(Clone, Debug)]
pub struct VoiceOnsetDetector {
    pub rms_threshold: f32,
    pub noise_floor: f32,
    pub min_consecutive_frames: usize,
    pub silence_reset: Duration,
    consecutive: usize,
    first_speech_at: Option<Instant>,
    in_utterance: bool,
    last_speech_at: Option<Instant>,
}

impl Default for VoiceOnsetDetector {
    fn default() -> Self {
        Self {
            rms_threshold: DEFAULT_RMS_THRESHOLD,
            noise_floor: 0.005,
            min_consecutive_frames: DEFAULT_MIN_FRAMES,
            silence_reset: DEFAULT_SILENCE_RESET,
            consecutive: 0,
            first_speech_at: None,
            in_utterance: false,
            last_speech_at: None,
        }
    }
}

impl VoiceOnsetDetector {
    pub fn reset(&mut self) {
        self.consecutive = 0;
        self.first_speech_at = None;
        self.in_utterance = false;
        self.last_speech_at = None;
    }

    /// Feed one PCM16 chunk captured at `now`.
    /// Returns `Some(onset_instant)` once per utterance, backdated to the first voiced chunk.
    pub fn feed(&mut self, samples: &[i16], now: Instant) -> Option<Instant> {
        let rms = pcm16_rms(samples);
        let gate = self.rms_threshold.max(self.noise_floor * 3.0);
        if rms >= gate {
            self.last_speech_at = Some(now);
            if self.in_utterance {
                return None;
            }
            if self.consecutive == 0 {
                self.first_speech_at = Some(now);
            }
            self.consecutive += 1;
            if self.consecutive >= self.min_consecutive_frames.max(1) {
                self.in_utterance = true;
                return self.first_speech_at;
            }
            None
        } else {
            // Track background noise slowly while quiet.
            self.noise_floor = (self.noise_floor * 0.92 + rms * 0.08).clamp(0.001, 0.04);
            self.consecutive = 0;
            self.first_speech_at = None;
            if self.in_utterance
                && self.last_speech_at.is_some_and(|t| now.saturating_duration_since(t) >= self.silence_reset)
            {
                self.in_utterance = false;
                self.last_speech_at = None;
            }
            None
        }
    }
}

#[derive(Default)]
struct OnsetClock {
    detector: VoiceOnsetDetector,
    latest: Option<Instant>,
}

fn clock() -> &'static Mutex<OnsetClock> {
    static CLOCK: OnceLock<Mutex<OnsetClock>> = OnceLock::new();
    CLOCK.get_or_init(|| Mutex::new(OnsetClock::default()))
}

/// Process a live PCM16 audio chunk on any platform and latch the latest utterance onset.
pub fn feed_pcm(samples: &[i16]) -> Option<Instant> {
    let now = Instant::now();
    let mut g = clock().lock().ok()?;
    let onset = g.detector.feed(samples, now);
    if let Some(t) = onset {
        g.latest = Some(t);
    }
    onset
}

/// Explicitly mark voice onset (e.g. from hardware PTT press or native ASR speech-begin callback).
pub fn mark_onset(at: Instant) {
    if let Ok(mut g) = clock().lock() {
        g.latest = Some(at);
        g.detector.in_utterance = true;
        g.detector.last_speech_at = Some(at);
    }
}

/// Read the most recent onset if it is no older than `max_age`.
pub fn peek_recent(max_age: Duration) -> Option<Instant> {
    let g = clock().lock().ok()?;
    g.latest.filter(|t| t.elapsed() <= max_age)
}

/// Consume and clear the most recent onset if it is no older than `max_age`.
pub fn take_recent(max_age: Duration) -> Option<Instant> {
    let mut g = clock().lock().ok()?;
    let t = g.latest.take()?;
    (t.elapsed() <= max_age).then_some(t)
}

/// Purge cached onset state on task end, interruption, or sensitive screen lock.
pub fn clear() {
    if let Ok(mut g) = clock().lock() {
        g.latest = None;
        g.detector.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(amp: i16) -> Vec<i16> {
        vec![amp; 960]
    }

    #[test]
    fn ignores_silence_and_single_frame_click() {
        let mut d = VoiceOnsetDetector::default();
        let t0 = Instant::now();
        assert_eq!(d.feed(&chunk(0), t0), None);
        assert_eq!(d.feed(&chunk(4000), t0 + Duration::from_millis(40)), None);
        assert_eq!(d.feed(&chunk(0), t0 + Duration::from_millis(80)), None);
    }

    #[test]
    fn fires_once_on_two_voiced_frames_backdated_to_first() {
        let mut d = VoiceOnsetDetector::default();
        let t0 = Instant::now();
        assert_eq!(d.feed(&chunk(3000), t0), None);
        let onset = d.feed(&chunk(3000), t0 + Duration::from_millis(40));
        assert_eq!(onset, Some(t0));
        // Sustained speech does not re-fire.
        assert_eq!(d.feed(&chunk(3000), t0 + Duration::from_millis(80)), None);
        assert_eq!(d.feed(&chunk(3000), t0 + Duration::from_millis(120)), None);
    }

    #[test]
    fn rearms_after_silence_reset() {
        let mut d = VoiceOnsetDetector::default();
        let t0 = Instant::now();
        assert_eq!(d.feed(&chunk(3000), t0), None);
        assert_eq!(d.feed(&chunk(3000), t0 + Duration::from_millis(40)), Some(t0));
        // 320ms silence (> 300ms reset)
        for i in 2..=10 {
            assert_eq!(d.feed(&chunk(0), t0 + Duration::from_millis(40 * i)), None);
        }
        let t2 = t0 + Duration::from_millis(480);
        assert_eq!(d.feed(&chunk(3000), t2), None);
        assert_eq!(d.feed(&chunk(3000), t2 + Duration::from_millis(40)), Some(t2));
    }

    #[test]
    fn shared_clock_mark_peek_take_and_clear() {
        clear();
        let now = Instant::now();
        mark_onset(now);
        assert!(peek_recent(Duration::from_secs(2)).is_some());
        assert!(take_recent(Duration::from_secs(2)).is_some());
        assert!(peek_recent(Duration::from_secs(2)).is_none());
        mark_onset(now);
        clear();
        assert!(peek_recent(Duration::from_secs(2)).is_none());
    }
}
