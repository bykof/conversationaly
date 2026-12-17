use anyhow::{anyhow, Result};
use log::{debug, info, warn};
use silero_rs::{VadConfig, VadSession, VadTransition};
use std::time::Duration;

/// Represents a complete speech segment detected by VAD
#[derive(Debug, Clone)]
pub struct SpeechSegment {
    pub samples: Vec<f32>,
    pub start_timestamp_ms: f64,
    pub end_timestamp_ms: f64,
    pub confidence: f32,
}

/// Processes audio in 30ms chunks but returns complete speech segments
pub struct ContinuousVadProcessor {
    session: VadSession,
    max_segment_samples: usize,
    buffer: Vec<f32>,
    speech_segments: Vec<SpeechSegment>,
    current_speech: Vec<f32>,
    in_speech: bool,
    processed_samples: usize,
    /// Set once this utterance has been cut short by the segment limit.
    /// The VAD's own SpeechEnd carries the *whole* utterance, so after a cut only
    /// the tail we accumulated since is new text.
    mid_utterance_cut: bool,
}

const FRAME_SAMPLES: usize = 480; // Silero takes 30ms at 16 kHz.
// Release live phrases sooner. Files can bridge longer pauses for more context.
pub(crate) const LIVE_REDEMPTION_MS: u32 = 1_200;
pub(crate) const FILE_REDEMPTION_MS: u32 = 2_000;
const LIVE_MAX_SEGMENT_SAMPLES: usize = 8 * 16_000;
pub(crate) const FILE_MAX_SEGMENT_SAMPLES: usize = 12 * 16_000;

/// How much audio to keep in front of speech that has not been reported yet.
///
/// Silero cannot announce speech until it has heard `min_speech_time` (250ms)
/// of it, and its own segments are then backdated by `pre_speech_pad` (300ms).
/// Anything we build ourselves has to hold that much history or it starts
/// mid-word — which is what happened to every force-cut and flushed segment.
const PRE_ROLL_SAMPLES: usize = 9600; // 600ms @ 16kHz

/// Look back 1.5s at most. Center the cut inside a quiet 200ms window.
/// Measure variance so a DC offset doesn't hide pauses.
fn quiet_cut(samples: &[f32]) -> usize {
    const WINDOW: usize = 3200;
    let mut best = samples.len();
    let mut energy = 0.02 * 0.02 * WINDOW as f32;
    let start = samples.len().saturating_sub(24_000);
    for end in (start + WINDOW..=samples.len()).rev().step_by(FRAME_SAMPLES) {
        let window = &samples[end - WINDOW..end];
        let mean = window.iter().sum::<f32>() / WINDOW as f32;
        let sum = window.iter().map(|x| (x - mean).powi(2)).sum::<f32>();
        if sum < energy {
            energy = sum;
            best = end - WINDOW / 2;
        }
    }
    best
}

impl ContinuousVadProcessor {
    pub fn new(input_sample_rate: u32, redemption_time_ms: u32) -> Result<Self> {
        // Silero VAD MUST use 16kHz - this is hardcoded requirement
        const VAD_SAMPLE_RATE: u32 = 16000;

        let config = VadConfig {
            sample_rate: VAD_SAMPLE_RATE as usize,
            positive_speech_threshold: 0.50,
            negative_speech_threshold: 0.35,
            redemption_time: Duration::from_millis(redemption_time_ms as u64),
            pre_speech_pad: Duration::from_millis(300),
            post_speech_pad: Duration::from_millis(400.min(redemption_time_ms as u64)),
            min_speech_time: Duration::from_millis(250),
        };

        debug!("Creating VAD session with: sample_rate={}Hz, redemption={}ms, min_speech={}ms, input_rate={}Hz",
               VAD_SAMPLE_RATE, redemption_time_ms, 250, input_sample_rate);

        let session = VadSession::new(config)
            .map_err(|e| anyhow!("Failed to create VAD session: {:?}", e))?;

        Ok(Self {
            session,
            max_segment_samples: LIVE_MAX_SEGMENT_SAMPLES,
            buffer: Vec::with_capacity(FRAME_SAMPLES * 2),
            speech_segments: Vec::new(),
            current_speech: Vec::new(),
            in_speech: false,
            processed_samples: 0,
            mid_utterance_cut: false,
        })
    }

    /// Process incoming 16kHz audio and return any complete speech segments.
    ///
    /// Input must already be 16kHz — every caller resamples before this point,
    /// so the resampling branch that used to live here was dead code wrapped
    /// around the app's worst resampler.
    pub fn process_audio(&mut self, samples: &[f32]) -> Result<Vec<SpeechSegment>> {
        // Sanitize once, including the partial frame that may go straight to flush.
        // A NaN can poison Silero's recurrent state for the rest of the meeting.
        self.buffer.extend(
            samples.iter().map(|&s| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 }),
        );

        let mut buffer = std::mem::take(&mut self.buffer);
        let mut frames = buffer.chunks_exact(FRAME_SAMPLES);
        for frame in &mut frames {
            // On failure never replay already processed frames on the next feed.
            self.process_chunk(frame)?;
        }
        buffer.drain(..buffer.len() - frames.remainder().len());
        self.buffer = buffer;

        Ok(std::mem::take(&mut self.speech_segments))
    }

    /// Flush any remaining audio and return final speech segments
    pub fn flush(&mut self) -> Result<Vec<SpeechSegment>> {
        debug!("VAD flush: in_speech={}, current_speech_len={}, buffer_len={}, speech_segments_queued={}",
              self.in_speech, self.current_speech.len(), self.buffer.len(), self.speech_segments.len());

        // Carry the sub-frame remainder into the final segment rather than
        // zero-padding it up to a frame and running Silero on it. Padding
        // injected up to 30ms of manufactured silence into the emitted audio
        // and pushed processed_samples (and so every timestamp after it) past
        // the real end of the recording. Silero's verdict on a partial frame is
        // worth nothing here anyway — we are force-ending regardless.
        if !self.buffer.is_empty() {
            self.processed_samples += self.buffer.len();
            self.current_speech.extend_from_slice(&self.buffer);
            self.buffer.clear();
        }

        if self.in_speech {
            self.cut_current_speech(0.8, self.processed_samples);
            self.in_speech = false;
            self.mid_utterance_cut = false;
        }

        Ok(std::mem::take(&mut self.speech_segments))
    }

    fn process_chunk(&mut self, chunk: &[f32]) -> Result<()> {
        let transitions = self
            .session
            .process(chunk)
            .map_err(|e| anyhow!("VAD processing failed: {}", e))?;

        // Silero backdates SpeechStart. Preserve the onset for forced cuts and flush.
        self.processed_samples += chunk.len();
        self.current_speech.extend_from_slice(chunk);

        for transition in transitions {
            match transition {
                VadTransition::SpeechStart { timestamp_ms } => {
                    debug!("VAD: Speech started at {timestamp_ms}ms");
                    self.in_speech = true;
                }
                VadTransition::SpeechEnd { start_timestamp_ms, end_timestamp_ms, samples } => {
                    debug!("VAD: Speech ended at {end_timestamp_ms}ms");
                    self.in_speech = false;

                    if self.mid_utterance_cut {
                        // Silero returns the whole utterance. Keep only the uncommitted
                        // tail, excluding the wait for silence and padding-only tails.
                        self.mid_utterance_cut = false;
                        let end = end_timestamp_ms * 16;
                        let trailing = self.processed_samples.saturating_sub(end);
                        if self.session.current_silence_samples() >= self.current_speech.len() {
                            self.current_speech.clear();
                        } else {
                            let keep = self.current_speech.len().saturating_sub(trailing);
                            self.current_speech.truncate(keep);
                            self.cut_current_speech(0.9, end);
                        }
                    } else {
                        // Silero's own segment already carries pre/post padding
                        // and excludes the redemption silence, so prefer it.
                        let speech_samples = if samples.is_empty() {
                            std::mem::take(&mut self.current_speech)
                        } else {
                            samples
                        };

                        if !speech_samples.is_empty() {
                            let segment = SpeechSegment {
                                samples: speech_samples,
                                start_timestamp_ms: start_timestamp_ms as f64,
                                end_timestamp_ms: end_timestamp_ms as f64,
                                confidence: 0.9, // VAD confidence
                            };

                            info!("VAD: Completed speech segment: {:.1}ms duration, {} samples",
                                  end_timestamp_ms - start_timestamp_ms, segment.samples.len());

                            self.speech_segments.push(segment);
                        }

                        self.current_speech.clear();
                    }
                }
            }
        }

        if self.in_speech {
            // Leave room for the next frame, including a partial frame on flush.
            if self.current_speech.len() + FRAME_SAMPLES > self.max_segment_samples {
                self.mid_utterance_cut = true;
                let split = quiet_cut(&self.current_speech);
                let tail = self.current_speech.split_off(split);
                self.cut_current_speech(0.8, self.processed_samples - tail.len());
                self.current_speech = tail;
            }
        } else {
            // Silero normally frees its own audio on SpeechEnd. Long silence may
            // never trigger one. Trim only in confirmed silence, away from onset.
            if self.processed_samples % (FRAME_SAMPLES * 200) == 0
                && self.session.current_silence_samples() >= PRE_ROLL_SAMPLES
            {
                self.session.trim_start_silence();
            }
            // Idle: keep only enough history to open the next utterance cleanly.
            let excess = self.current_speech.len().saturating_sub(PRE_ROLL_SAMPLES);
            if excess > 0 {
                self.current_speech.drain(..excess);
            }
        }

        Ok(())
    }

    fn cut_current_speech(&mut self, confidence: f32, end_sample: usize) {
        if self.current_speech.is_empty() {
            return;
        }
        let sample_to_ms = |s: usize| s as f64 / 16.0;
        let end_ms = sample_to_ms(end_sample);
        let start_ms = sample_to_ms(end_sample.saturating_sub(self.current_speech.len()));

        info!(
            "VAD: Cut speech segment at {:.1}ms ({} samples, {:.1}s)",
            end_ms,
            self.current_speech.len(),
            self.current_speech.len() as f64 / 16000.0
        );

        self.speech_segments.push(SpeechSegment {
            samples: std::mem::take(&mut self.current_speech),
            start_timestamp_ms: start_ms,
            end_timestamp_ms: end_ms,
            confidence,
        });
    }
}

/// Legacy function for backward compatibility - now uses the optimized approach
pub fn extract_speech_16k(samples_mono_16k: &[f32]) -> Result<Vec<f32>> {
    let mut processor = ContinuousVadProcessor::new(16000, 400)?;

    // Process all audio
    let mut all_segments = processor.process_audio(samples_mono_16k)?;
    let final_segments = processor.flush()?;
    all_segments.extend(final_segments);

    // Concatenate all speech segments
    let mut result = Vec::new();
    let num_segments = all_segments.len();
    for segment in &all_segments {
        result.extend_from_slice(&segment.samples);
    }

    // Apply balanced energy filtering for very short segments
    if result.len() < 1600 { // Less than 100ms at 16kHz
        let input_energy: f32 = samples_mono_16k.iter().map(|&x| x * x).sum::<f32>() / samples_mono_16k.len() as f32;
        let rms = input_energy.sqrt();
        let peak = samples_mono_16k.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);

        // BALANCED FIX: Lowered thresholds to preserve quiet speech while still filtering silence
        // Previous aggressive values (0.08/0.15) were discarding valid quiet speech
        // New values (0.03/0.08) are more balanced - catch quiet speech, reject pure silence
        if rms < 0.2 || peak < 0.20 {
            info!("-----VAD detected silence/noise (RMS: {:.6}, Peak: {:.6}), skipping to prevent hallucinations-----", rms, peak);
            return Ok(Vec::new());
        } else {
            info!("VAD detected speech with sufficient energy (RMS: {:.6}, Peak: {:.6})", rms, peak);
            return Ok(samples_mono_16k.to_vec());
        }
    }

    debug!("VAD: Processed {} samples, extracted {} speech samples from {} segments",
           samples_mono_16k.len(), result.len(), num_segments);

    Ok(result)
}

/// Simple convenience function to get speech chunks from audio
/// Uses the optimized ContinuousVadProcessor with configurable redemption time
pub fn get_speech_chunks(samples_mono_16k: &[f32], redemption_time_ms: u32) -> Result<Vec<SpeechSegment>> {
    get_speech_chunks_with_progress(samples_mono_16k, redemption_time_ms, |_, _| true)
}

/// Get speech chunks with progress callback and cancellation support
/// The callback receives (progress_percent, segments_found) and returns false to cancel
pub fn get_speech_chunks_with_progress<F>(
    samples_mono_16k: &[f32],
    redemption_time_ms: u32,
    mut progress_callback: F,
) -> Result<Vec<SpeechSegment>>
where
    F: FnMut(u32, usize) -> bool,
{
    let mut processor = ContinuousVadProcessor::new(16000, redemption_time_ms)?;
    processor.max_segment_samples = FILE_MAX_SEGMENT_SAMPLES;

    let total_samples = samples_mono_16k.len();

    // For large files (>1 minute at 16kHz = 960,000 samples), process in chunks with progress logging
    const LARGE_FILE_THRESHOLD: usize = 960_000;
    const CHUNK_SIZE: usize = 160_000; // 10 seconds at 16kHz

    let mut all_segments = Vec::new();

    if total_samples > LARGE_FILE_THRESHOLD {
        info!("VAD: Processing large file ({} samples = {:.1}s), will log progress...",
              total_samples, total_samples as f64 / 16000.0);

        let mut processed = 0;
        let mut last_progress = 0u32;
        let mut chunk_count = 0;
        let total_chunks = (total_samples + CHUNK_SIZE - 1) / CHUNK_SIZE;

        for chunk in samples_mono_16k.chunks(CHUNK_SIZE) {
            chunk_count += 1;

            let start_time = std::time::Instant::now();
            let segments = processor.process_audio(chunk)?;
            let elapsed = start_time.elapsed();

            // Debug log for chunk processing details
            debug!("VAD: Chunk {}/{} processed in {:?}, found {} segments",
                  chunk_count, total_chunks, elapsed, segments.len());

            // Warn if chunk processing took too long (>1 second)
            if elapsed.as_secs() > 1 {
                warn!("VAD: Chunk {} took {:?} - possible performance issue", chunk_count, elapsed);
            }

            all_segments.extend(segments);

            processed += chunk.len();
            let progress = ((processed * 100) / total_samples) as u32;

            // Call progress callback every 5%
            if progress >= last_progress + 5 {
                debug!("VAD: Progress {}% ({} segments found so far)", progress, all_segments.len());

                // Check for cancellation
                if !progress_callback(progress, all_segments.len()) {
                    info!("VAD: Cancelled by callback at {}%", progress);
                    return Err(anyhow!("VAD processing cancelled"));
                }

                last_progress = progress;
            }
        }

        let final_segments = processor.flush()?;
        all_segments.extend(final_segments);

        info!("VAD: Complete! Found {} speech segments", all_segments.len());
    } else {
        // Small file - process all at once
        all_segments = processor.process_audio(samples_mono_16k)?;
        let final_segments = processor.flush()?;
        all_segments.extend(final_segments);
    }

    Ok(all_segments)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generate synthetic speech-like audio with alternating speech/silence
    fn generate_test_audio_with_speech(duration_seconds: f32, sample_rate: u32) -> Vec<f32> {
        let total_samples = (duration_seconds * sample_rate as f32) as usize;
        let mut samples = vec![0.0f32; total_samples];

        // Create speech-like patterns: bursts of sine waves with varying amplitude
        // Speech every 10 seconds for 5 seconds
        let speech_interval = 10.0; // seconds between speech starts
        let speech_duration = 5.0;  // seconds of speech

        for i in 0..total_samples {
            let time = i as f32 / sample_rate as f32;
            let cycle_time = time % speech_interval;

            // Speech occurs in the first `speech_duration` seconds of each cycle
            if cycle_time < speech_duration {
                // Generate speech-like signal: multiple frequencies with amplitude modulation
                let freq1 = 200.0 + (time * 50.0).sin() * 100.0; // Varying fundamental
                let freq2 = freq1 * 2.0; // Harmonic
                let freq3 = freq1 * 3.0; // Another harmonic

                let amplitude = 0.3 + 0.1 * (time * 5.0).sin(); // Amplitude modulation
                samples[i] = amplitude * (
                    0.5 * (2.0 * std::f32::consts::PI * freq1 * time).sin() +
                    0.3 * (2.0 * std::f32::consts::PI * freq2 * time).sin() +
                    0.2 * (2.0 * std::f32::consts::PI * freq3 * time).sin()
                );
            }
            // else: silence (already 0.0)
        }

        samples
    }

    #[test]
    fn cuts_find_pauses_and_preserve_every_sample_and_timestamp() {
        for cap in [LIVE_MAX_SEGMENT_SAMPLES, FILE_MAX_SEGMENT_SAMPLES] {
            let mut vad = ContinuousVadProcessor::new(16000, LIVE_REDEMPTION_MS).unwrap();
            vad.max_segment_samples = cap;
            vad.in_speech = true;
            let mut audio: Vec<_> = (0..2 * cap + 173)
                .map(|i| if i % 2 == 0 { 0.3 } else { -0.1 })
                .collect();
            // The input has a DC offset even during the pause.
            let pause = cap - 16_000..cap - 11_200;
            audio[pause.clone()].fill(0.1);
            let mut segments = Vec::new();
            for chunk in audio.chunks(797) {
                segments.extend(vad.process_audio(chunk).unwrap());
            }
            segments.extend(vad.flush().unwrap());
            assert!(pause.contains(&segments[0].samples.len()));
            let mut pos = 0;
            for segment in segments {
                assert!(segment.samples.len() <= cap);
                assert_eq!(segment.start_timestamp_ms, pos as f64 / 16.0);
                assert_eq!(segment.samples, audio[pos..pos + segment.samples.len()]);
                pos += segment.samples.len();
                assert_eq!(segment.end_timestamp_ms, pos as f64 / 16.0);
            }
            assert_eq!(pos, audio.len());
            assert!(vad.flush().unwrap().is_empty());
        }
    }

    #[test]
    fn no_quiet_window_keeps_the_full_segment() {
        let samples = [0.2, -0.2].repeat(LIVE_MAX_SEGMENT_SAMPLES / 2);
        assert_eq!(quiet_cut(&samples), samples.len());
    }

    #[test]
    fn short_speech_is_only_emitted_once_at_flush() {
        let mut vad = ContinuousVadProcessor::new(16000, LIVE_REDEMPTION_MS).unwrap();
        vad.in_speech = true;
        let samples = vec![0.1; 16_000];
        assert!(vad.process_audio(&samples).unwrap().is_empty());
        let segments = vad.flush().unwrap();
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].samples, samples);
        assert!(vad.flush().unwrap().is_empty());
    }

    #[test]
    fn invalid_samples_do_not_poison_later_frames_or_the_tail() {
        let mut vad = ContinuousVadProcessor::new(16000, LIVE_REDEMPTION_MS).unwrap();
        vad.in_speech = true;
        let mut samples = vec![0.1; FRAME_SAMPLES * 2];
        samples[FRAME_SAMPLES] = f32::NAN;
        vad.process_audio(&samples).unwrap();
        vad.process_audio(&[f32::INFINITY, -1.5, 0.25]).unwrap();
        let segments = vad.flush().unwrap();
        assert_eq!(segments.len(), 1);
        let pcm = &segments[0].samples;
        assert_eq!(pcm.len(), samples.len() + 3);
        assert_eq!(pcm[FRAME_SAMPLES], 0.0);
        assert_eq!(&pcm[samples.len()..], &[0.0, -1.0, 0.25]);
    }

    /// Regression: a segment only ever closed on VAD-detected silence, so a
    /// speaker who never pauses produced nothing at all until they stopped.
    /// Live transcription showed an empty screen for the whole utterance, and the
    /// backlog cap then discarded most of it when it arrived in one lump.
    ///
    /// Driven through the state directly: what needs testing is the cut policy,
    /// not whether Silero classifies a synthesized tone as speech.
    #[test]
    fn unbroken_speech_is_cut_before_the_vad_reports_an_end() {
        let mut vad = ContinuousVadProcessor::new(16000, 2000).expect("VAD");
        vad.in_speech = true; // mid-utterance, no SpeechEnd coming

        let mut segments = Vec::new();
        let secs = 30;
        for _ in 0..secs * 10 {
            // 100ms of quiet audio per iteration, as the pipeline feeds it. Silero
            // reports no transition on it, which is exactly the stuck-in-speech case.
            segments.extend(vad.process_audio(&vec![0.0f32; 1600]).expect("process"));
        }

        assert!(
            !segments.is_empty(),
            "{secs}s of unbroken speech produced no segment before flush"
        );
        let longest = segments.iter().map(|s| s.samples.len()).max().unwrap();
        assert!(
            longest <= LIVE_MAX_SEGMENT_SAMPLES,
            "segment of {longest} samples ignores the {LIVE_MAX_SEGMENT_SAMPLES}-sample cut"
        );
        // Cuts must partition the audio, not overlap it: re-decoding speech that
        // already went out is how the transcript ends up saying things twice.
        let emitted: usize = segments
            .iter()
            .chain(vad.flush().expect("flush").iter())
            .map(|s| s.samples.len())
            .sum();
        assert_eq!(emitted, secs * 16000, "emitted audio should equal audio fed");
    }

    #[test]
    fn a_forced_cut_never_exceeds_the_live_cap() {
        let mut vad = ContinuousVadProcessor::new(16000, 2000).expect("VAD");
        vad.in_speech = true; // mid-utterance, no SpeechEnd coming

        let mut segments = Vec::new();
        for _ in 0..400 {
            segments.extend(vad.process_audio(&vec![0.1f32; 1600]).expect("process"));
        }

        assert!(!segments.is_empty(), "expected forced cuts");
        for segment in &segments {
            assert!(
                segment.samples.len() <= LIVE_MAX_SEGMENT_SAMPLES,
                "a cut of {} samples is over the {LIVE_MAX_SEGMENT_SAMPLES} cap",
                segment.samples.len()
            );
        }
    }

    /// Regression: `current_speech` was cleared on SpeechStart, but Silero
    /// cannot raise SpeechStart until min_speech_time has already elapsed. Any
    /// segment we built ourselves therefore began ~570ms into the utterance,
    /// and force-cut and flushed transcripts started mid-word.
    #[test]
    fn speech_before_the_vad_notices_it_is_still_in_the_segment() {
        let mut vad = ContinuousVadProcessor::new(16000, 2000).expect("VAD");

        // 400ms of audio that Silero has not (yet) called speech. This is the
        // window the onset of a real utterance lives in.
        let onset = vec![0.42f32; 6400];
        vad.process_audio(&onset).expect("process");
        assert!(!vad.in_speech, "precondition: the VAD has not called this speech");

        // Now speech is recognised, and the utterance ends by flush.
        vad.in_speech = true;
        vad.process_audio(&vec![0.5f32; 16000]).expect("process");
        let segments = vad.flush().expect("flush");

        let emitted: usize = segments.iter().map(|s| s.samples.len()).sum();
        assert!(
            emitted > 16000,
            "segment holds {emitted} samples: the pre-speech onset was thrown away"
        );
        assert!(
            segments[0].samples.iter().any(|&s| s == 0.42),
            "the segment must actually contain the pre-speech audio, not just be long"
        );
    }

    /// Regression: resampling to 16kHz rings slightly past ±1.0, and Silero
    /// rejects any frame containing such a sample — so the segmented live path
    /// dropped every 30ms frame of loud audio and transcribed nothing.
    #[test]
    fn audio_that_overshoots_full_scale_is_still_processed() {
        let mut vad = ContinuousVadProcessor::new(16000, 2000).expect("VAD");

        // What the sinc downsampler hands over after the mixer clamped to 1.0.
        let overshoot: Vec<f32> = (0..16000)
            .map(|i| if i % 2 == 0 { 1.0003 } else { -1.0007 })
            .collect();

        vad.process_audio(&overshoot)
            .expect("out-of-range samples must not fail the frame");
    }

    /// The pre-roll must not grow without bound through a long silence.
    #[test]
    fn silence_does_not_accumulate_beyond_the_pre_roll() {
        let mut vad = ContinuousVadProcessor::new(16000, 2000).expect("VAD");
        for _ in 0..60 {
            vad.process_audio(&vec![0.0f32; 16000]).expect("process"); // 60s
            let (start, end) = vad.session.current_buffer_range();
            assert!(end - start < Duration::from_secs(7));
        }
        assert!(
            vad.current_speech.len() <= PRE_ROLL_SAMPLES,
            "held {} samples of silence, cap is {PRE_ROLL_SAMPLES}",
            vad.current_speech.len()
        );
    }

    #[test]
    fn live_releases_a_phrase_before_file_mode_with_the_same_padding() {
        let audio = generate_test_audio_with_speech(9.0, 16000);
        let first = |wait| {
            let mut vad = ContinuousVadProcessor::new(16000, wait).unwrap();
            for (i, chunk) in audio.chunks(FRAME_SAMPLES).enumerate() {
                if let Some(segment) = vad.process_audio(chunk).unwrap().pop() {
                    return (i * 30, segment);
                }
            }
            panic!("expected a completed phrase before flush");
        };
        let (live_ms, live) = first(LIVE_REDEMPTION_MS);
        let (file_ms, file) = first(FILE_REDEMPTION_MS);
        assert!(live_ms + 750 <= file_ms);
        assert_eq!(live.samples, file.samples);
        assert_eq!(live.end_timestamp_ms, file.end_timestamp_ms);
    }

    #[test]
    fn test_vad_chunked_vs_single_processing() {
        let audio = generate_test_audio_with_speech(65.0, 16000);
        let mut vad = ContinuousVadProcessor::new(16000, FILE_REDEMPTION_MS).unwrap();
        vad.max_segment_samples = FILE_MAX_SEGMENT_SAMPLES;
        let mut single = vad.process_audio(&audio).unwrap();
        single.extend(vad.flush().unwrap());
        let chunked = get_speech_chunks(&audio, FILE_REDEMPTION_MS).unwrap();
        assert_eq!(single.len(), chunked.len());
        for (a, b) in single.iter().zip(chunked) {
            assert_eq!(a.start_timestamp_ms, b.start_timestamp_ms);
            assert_eq!(a.end_timestamp_ms, b.end_timestamp_ms);
            assert_eq!(a.samples, b.samples);
        }
    }

    #[test]
    fn test_vad_large_file_progress() {
        // Generate 120 seconds (2 minutes) of audio - triggers large file threshold
        let audio = generate_test_audio_with_speech(120.0, 16000);
        let total_samples = audio.len();
        println!("Generated {} samples ({:.1}s)", total_samples, total_samples as f32 / 16000.0);

        // This should trigger the large file path (>960,000 samples)
        assert!(total_samples > 960_000, "Audio should be large enough to trigger chunked processing");

        let mut progress_updates = Vec::new();
        let segments = get_speech_chunks_with_progress(&audio, 2000, |progress, segments| {
            progress_updates.push((progress, segments));
            true // Don't cancel
        }).expect("Processing failed");

        println!("Found {} segments with {} progress updates", segments.len(), progress_updates.len());

        // The synthetic signal is not real speech, so Silero may merge it into
        // one long segment. This test is specifically for the large-file path:
        // it must still emit speech and report monotonic progress through 100%.
        assert!(!segments.is_empty(), "Expected at least one speech segment");
        assert!(
            segments.iter().all(|segment| !segment.samples.is_empty()
                && segment.end_timestamp_ms > segment.start_timestamp_ms),
            "Expected all speech segments to contain audio with positive duration"
        );

        // Should have received progress updates
        assert!(!progress_updates.is_empty(), "Expected progress updates for large file");
        assert_eq!(
            progress_updates.last().map(|(progress, _)| *progress),
            Some(100),
            "Expected progress to reach 100%"
        );
        assert!(
            progress_updates
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0),
            "Expected progress updates to increase monotonically: {:?}",
            progress_updates
        );
    }

    #[test]
    fn test_vad_cancellation() {
        let audio = generate_test_audio_with_speech(120.0, 16000);

        // Cancel at 50%
        let result = get_speech_chunks_with_progress(&audio, 2000, |progress, _| {
            progress < 50 // Cancel when reaching 50%
        });

        // Should return error due to cancellation
        assert!(result.is_err(), "Expected cancellation error");
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("cancelled"), "Error should mention cancellation: {}", err_msg);
    }

    #[test]
    fn test_vad_continuous_processor_state_across_chunks() {
        // Test that VAD state is correctly maintained across chunk boundaries
        let mut processor = ContinuousVadProcessor::new(16000, 2000).expect("Failed to create processor");

        // Generate audio with a speech segment that spans a chunk boundary
        let chunk_size = 160_000; // 10 seconds
        let audio = generate_test_audio_with_speech(30.0, 16000); // 30 seconds

        // Process in 10-second chunks
        let mut all_segments = Vec::new();
        for (i, chunk) in audio.chunks(chunk_size).enumerate() {
            let segments = processor.process_audio(chunk).expect("Processing failed");
            println!("Chunk {}: processed {} samples, found {} segments", i, chunk.len(), segments.len());
            all_segments.extend(segments);
        }

        // Flush remaining
        let final_segments = processor.flush().expect("Flush failed");
        all_segments.extend(final_segments);

        println!("Total segments found: {}", all_segments.len());

        // Should find speech segments
        assert!(all_segments.len() >= 1, "Expected at least 1 speech segment");
    }

    #[test]
    fn test_vad_400ms_vs_2000ms_segmentation() {
        // Demonstrates why 2000ms redemption is needed for batch processing:
        // 400ms creates excessive fragmentation, 2000ms bridges natural pauses.
        //
        // Audio pattern: 60s with 5s speech / 5s silence cycles
        // Natural pauses within speech (sentence gaps) are 500ms-1.5s
        let audio = generate_test_audio_with_speech(60.0, 16000);

        let segments_400 = get_speech_chunks(&audio, 400).expect("400ms processing failed");
        let segments_2000 = get_speech_chunks(&audio, 2000).expect("2000ms processing failed");

        println!(
            "400ms redemption: {} segments, 2000ms redemption: {} segments",
            segments_400.len(),
            segments_2000.len()
        );

        // 2000ms should produce fewer or equal segments (bridges more pauses)
        assert!(
            segments_2000.len() <= segments_400.len(),
            "2000ms redemption ({} segments) should not produce more segments than 400ms ({} segments)",
            segments_2000.len(),
            segments_400.len()
        );

        // Verify segments have reasonable durations with 2000ms
        for (i, seg) in segments_2000.iter().enumerate() {
            let duration_ms = seg.end_timestamp_ms - seg.start_timestamp_ms;
            println!("2000ms segment {}: {:.0}ms duration", i, duration_ms);
            // Each segment should be at least 250ms (min_speech_time)
            assert!(duration_ms >= 200.0, "Segment {} too short: {:.0}ms", i, duration_ms);
        }
    }
}
