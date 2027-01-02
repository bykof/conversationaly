use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;
use anyhow::Result;
use log::{info, warn, error};
use tauri::{AppHandle, Runtime, Emitter, Manager, UserAttentionType};
use tokio::sync::mpsc;
use serde::{Serialize, Deserialize};
use std::path::PathBuf;

use super::recording_state::AudioChunk;
use super::audio_processing::create_meeting_folder;
use super::incremental_saver::IncrementalAudioSaver;
use crate::notifications::commands::{show_system_error_notification, NotificationManagerState};

/// Structured transcript segment for JSON export
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: String,
    pub text: String,
    pub audio_start_time: f64, // Seconds from recording start
    pub audio_end_time: f64,   // Seconds from recording start
    pub duration: f64,          // Segment duration in seconds
    pub display_time: String,   // Formatted time for display like "[02:15]"
    pub sequence_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

/// Meeting metadata structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingMetadata {
    pub version: String,
    pub meeting_id: Option<String>,
    pub meeting_name: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub duration_seconds: Option<f64>,
    pub devices: DeviceInfo,
    pub audio_file: String,
    pub transcript_file: String,
    pub sample_rate: u32,
    pub status: String,  // "recording", "completed", "error"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub microphone: Option<String>,
    pub system_audio: Option<String>,
}

/// New recording saver using incremental saving strategy
pub struct RecordingSaver {
    incremental_saver: Option<Arc<AsyncMutex<IncrementalAudioSaver>>>,
    meeting_folder: Option<PathBuf>,
    meeting_name: Option<String>,
    metadata: Option<MeetingMetadata>,
    transcript_segments: Arc<Mutex<Vec<TranscriptSegment>>>,
    worker: Option<tokio::task::JoinHandle<Result<()>>>,
    pub(super) warn_on_failure: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// When transcripts.json was last written, so the incremental save can be
    /// rate-limited. See [`RecordingSaver::add_transcript_segment`].
    last_transcript_write: Arc<Mutex<Option<std::time::Instant>>>,
}

/// Shortest gap between incremental transcripts.json writes.
///
/// The file is rewritten whole every time, so writing it per transcript row is
/// quadratic in the length of the meeting — and it happens inline on the thread
/// decoding audio, because Tauri runs Rust event listeners on the emitting
/// thread. An hour in, every few seconds of speech re-serialised the whole hour
/// before the decoder could look at the next chunk.
///
/// The file only exists to survive a crash, and 5 seconds is a fine amount of
/// transcript to lose to one. A clean stop always writes it in full.
const TRANSCRIPT_WRITE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

impl RecordingSaver {
    pub fn new() -> Self {
        Self {
            incremental_saver: None,
            meeting_folder: None,
            meeting_name: None,
            metadata: None,
            transcript_segments: Arc::new(Mutex::new(Vec::new())),
            worker: None,
            warn_on_failure: None,
            last_transcript_write: Arc::new(Mutex::new(None)),
        }
    }

    pub fn configure<R: Runtime>(&mut self, name: String, app: AppHandle<R>) {
        self.meeting_name = Some(name);
        self.warn_on_failure = Some(Arc::new(move |message: &str| {
            let _ = app.emit("recording-save-warning", message);

            // During a call the window is usually covered or closed, where nobody sees that.
            // macOS shows notifications only to users who allowed them, hence the Dock icon.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.request_user_attention(Some(UserAttentionType::Critical));
            }
            let (app, message) = (app.clone(), message.to_owned());
            tauri::async_runtime::spawn(async move {
                let notifications = app.state::<NotificationManagerState<R>>();
                if let Err(e) = show_system_error_notification(&notifications, message).await {
                    warn!("Could not show the recording warning as a notification: {e}");
                }
            });
        }));
    }

    /// Show the user a warning about the running recording.
    pub fn warn(&self, message: &str) {
        if let Some(notify) = &self.warn_on_failure {
            notify(message);
        }
    }

    /// Set device information in metadata
    pub fn set_device_info(&mut self, mic_name: Option<String>, sys_name: Option<String>) {
        if let Some(ref mut metadata) = self.metadata {
            metadata.devices.microphone = mic_name;
            metadata.devices.system_audio = sys_name;

            // Write updated metadata to disk if folder exists
            if let Some(folder) = &self.meeting_folder {
                let metadata_clone = metadata.clone();
                if let Err(e) = self.write_metadata(folder, &metadata_clone) {
                    warn!("Failed to update metadata with device info: {}", e);
                }
            }
        }
    }

    /// Add or update a structured transcript segment (upserts based on sequence_id)
    /// Also saves incrementally to disk
    pub fn add_transcript_segment(&self, segment: TranscriptSegment) {
        if let Ok(mut segments) = self.transcript_segments.lock() {
            // Check if segment with same sequence_id exists (update it)
            if let Some(existing) = segments.iter_mut().find(|s| s.sequence_id == segment.sequence_id) {
                *existing = segment.clone();
                info!("Updated transcript segment {} (seq: {}) - total segments: {}",
                      segment.id, segment.sequence_id, segments.len());
            } else {
                // New segment, add it
                segments.push(segment.clone());
                info!("Added new transcript segment {} (seq: {}) - total segments: {}",
                      segment.id, segment.sequence_id, segments.len());
            }
        } else {
            error!("Failed to lock transcript segments for adding segment {}", segment.id);
        }

        // Save incrementally to disk, but no more often than the interval: this
        // runs on the audio decode thread (see TRANSCRIPT_WRITE_INTERVAL).
        if let Some(folder) = &self.meeting_folder {
            if self.claim_transcript_write() {
                if let Err(e) = self.write_transcript_files(folder) {
                    warn!("Failed to write incremental transcript update: {}", e);
                }
            }
        }
    }

    /// True when enough time has passed to write transcripts.json again.
    /// Records the attempt, so callers must actually write when it returns true.
    fn claim_transcript_write(&self) -> bool {
        let Ok(mut last) = self.last_transcript_write.lock() else {
            // A poisoned lock must not cost us the transcript file.
            return true;
        };
        let now = std::time::Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < TRANSCRIPT_WRITE_INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }

    /// Legacy method for backward compatibility - converts text to basic segment
    pub fn add_transcript_chunk(&self, text: String) {
        let segment = TranscriptSegment {
            id: format!("seg_{}", chrono::Utc::now().timestamp_millis()),
            text,
            audio_start_time: 0.0,
            audio_end_time: 0.0,
            duration: 0.0,
            display_time: "[00:00]".to_string(),
            sequence_id: 0,
            speaker: None,
        };
        self.add_transcript_segment(segment);
    }

    /// Start accumulation with optional incremental saving
    ///
    /// # Arguments
    /// * `auto_save` - If true, creates checkpoints and enables saving. If false, audio chunks are discarded.
    pub fn start_accumulation(&mut self, auto_save: bool) -> mpsc::UnboundedSender<AudioChunk> {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let init = match self.meeting_name.clone() {
            Some(name) => self.initialize_meeting_folder(
                &super::recording_preferences::get_default_recordings_folder(),
                &name,
                auto_save,
            ),
            None => Ok(()),
        };
        let saver = self.incremental_saver.clone();
        let notify = self.warn_on_failure.clone();
        self.worker = Some(tokio::spawn(async move {
            let result = async {
                init?;
                if let Some(saver) = saver {
                    while let Some(chunk) = receiver.recv().await {
                        // A failed checkpoint stays buffered. Stop here before another chunk
                        // can trigger another encode of an ever-growing buffer.
                        saver.lock().await.add_chunk(chunk)?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(e) = &result {
                error!("Recording file write failed: {e}");
                if let Some(notify) = notify {
                    notify(&format!(
                        "File saving stopped. Transcription continues. {e}"
                    ));
                }
            }
            result
        }));
        sender
    }

    /// Initialize meeting folder structure and metadata
    ///
    /// # Arguments
    /// * `meeting_name` - Name of the meeting
    /// * `create_checkpoints` - Whether to create .checkpoints/ directory and IncrementalAudioSaver
    fn initialize_meeting_folder(
        &mut self,
        base_folder: &PathBuf,
        meeting_name: &str,
        create_checkpoints: bool,
    ) -> Result<()> {
        let meeting_folder = create_meeting_folder(base_folder, meeting_name, create_checkpoints)?;

        // Only initialize incremental saver if checkpoints are needed (auto_save is true)
        if create_checkpoints {
            let incremental_saver = IncrementalAudioSaver::new(meeting_folder.clone(), 48000)?;
            self.incremental_saver = Some(Arc::new(AsyncMutex::new(incremental_saver)));
            info!("✅ Incremental audio saver initialized for meeting: {}", meeting_name);
        } else {
            info!("⚠️  Skipped incremental audio saver (auto-save disabled)");
        }

        // Create initial metadata
        let metadata = MeetingMetadata {
            version: "1.0".to_string(),
            meeting_id: None,  // Will be set by backend
            meeting_name: Some(meeting_name.to_string()),
            created_at: chrono::Utc::now().to_rfc3339(),
            completed_at: None,
            duration_seconds: None,
            devices: DeviceInfo {
                microphone: None,  // Could be enhanced to store actual device names
                system_audio: None,
            },
            audio_file: if create_checkpoints { "audio.mp4".to_string() } else { "".to_string() },
            transcript_file: "transcripts.json".to_string(),
            sample_rate: 48000,
            status: "recording".to_string(),
        };

        // Write initial metadata.json
        self.write_metadata(&meeting_folder, &metadata)?;

        self.meeting_folder = Some(meeting_folder);
        self.metadata = Some(metadata);

        Ok(())
    }

    /// Write metadata.json to disk (atomic write with temp file)
    fn write_metadata(&self, folder: &PathBuf, metadata: &MeetingMetadata) -> Result<()> {
        let metadata_path = folder.join("metadata.json");
        let temp_path = folder.join(".metadata.json.tmp");

        let json_string = serde_json::to_string_pretty(metadata)?;
        std::fs::write(&temp_path, json_string)?;
        std::fs::rename(&temp_path, &metadata_path)?;  // Atomic

        Ok(())
    }

    /// Write transcripts.json + transcript.md to disk (atomic writes with temp files)
    fn write_transcript_files(&self, folder: &PathBuf) -> Result<()> {
        // Clone segments to avoid holding lock during I/O
        let segments_clone = if let Ok(segments) = self.transcript_segments.lock() {
            segments.clone()
        } else {
            error!("Failed to lock transcript segments for writing");
            return Err(anyhow::anyhow!("Failed to lock transcript segments"));
        };

        info!("Writing {} transcript segments to JSON", segments_clone.len());

        let transcript_path = folder.join("transcripts.json");
        let temp_path = folder.join(".transcripts.json.tmp");

        // Create JSON structure
        let json = serde_json::json!({
            "version": "1.0",
            "segments": segments_clone,
            "last_updated": chrono::Utc::now().to_rfc3339(),
            "total_segments": segments_clone.len()
        });

        // Serialize to pretty JSON string
        let json_string = serde_json::to_string_pretty(&json)
            .map_err(|e| {
                error!("Failed to serialize transcripts to JSON: {}", e);
                anyhow::anyhow!("JSON serialization failed: {}", e)
            })?;

        // Write to temp file with error handling
        std::fs::write(&temp_path, &json_string)
            .map_err(|e| {
                error!("Failed to write transcript temp file to {}: {}", temp_path.display(), e);
                anyhow::anyhow!("Failed to write temp file: {}", e)
            })?;

        // Verify temp file was written correctly
        if !temp_path.exists() {
            error!("Temp transcript file does not exist after write: {}", temp_path.display());
            return Err(anyhow::anyhow!("Temp file verification failed"));
        }

        // Atomic rename
        std::fs::rename(&temp_path, &transcript_path)
            .map_err(|e| {
                error!("Failed to rename transcript file from {} to {}: {}",
                       temp_path.display(), transcript_path.display(), e);
                anyhow::anyhow!("Failed to rename transcript file: {}", e)
            })?;

        info!("✅ Successfully wrote transcripts.json with {} segments", segments_clone.len());

        // Human-readable mirror of the same segments. Best-effort: the JSON is
        // what the app reads back, so a failed .md must not fail the recording.
        let md_segments: Vec<(f64, String)> = segments_clone
            .iter()
            .map(|s| {
                let text = match &s.speaker {
                    Some(speaker) => {
                        format!("{}: {}", super::common::speaker_label(speaker), s.text)
                    }
                    None => s.text.clone(),
                };
                (s.audio_start_time, text)
            })
            .collect();
        if let Err(e) = super::common::write_transcript_md(
            folder,
            self.meeting_name.as_deref(),
            &md_segments,
        ) {
            warn!("Failed to write transcript.md: {}", e);
        }

        Ok(())
    }

    // in frontend/src-tauri/src/audio/recording_saver.rs
    pub fn get_stats(&self) -> (usize, u32) {
        if let Some(ref saver) = self.incremental_saver {
            if let Ok(guard) = saver.try_lock() {
                (guard.get_checkpoint_count() as usize, 48000)
            } else {
                (0, 48000)
            }
        } else {
            (0, 48000)
        }
    }

    /// Stop and save using incremental saving approach
    ///
    /// # Arguments
    /// * `app` - Tauri app handle for emitting events
    /// * `recording_duration` - Actual recording duration in seconds (from RecordingState)
    pub async fn stop_and_save<R: Runtime>(
        &mut self,
        app: &AppHandle<R>,
        recording_duration: Option<f64>
    ) -> Result<Option<String>, String> {
        info!("Stopping recording saver");

        let Some(final_audio_path) = self.finish_files(recording_duration).await? else {
            return Ok(None);
        };

        // Emit save event with audio and transcript paths
        let save_event = serde_json::json!({
            "audio_file": final_audio_path.to_string_lossy(),
            "transcript_file": self.meeting_folder.as_ref()
                .map(|f| f.join("transcripts.json").to_string_lossy().to_string()),
            "meeting_name": self.meeting_name,
            "meeting_folder": self.meeting_folder.as_ref()
                .map(|f| f.to_string_lossy().to_string())
        });

        if let Err(e) = app.emit("recording-saved", &save_event) {
            warn!("Failed to emit recording-saved event: {}", e);
        }

        // Clean up transcript segments
        if let Ok(mut segments) = self.transcript_segments.lock() {
            segments.clear();
        }

        Ok(Some(final_audio_path.to_string_lossy().to_string()))
    }

    async fn finish_files(
        &mut self,
        recording_duration: Option<f64>,
    ) -> Result<Option<PathBuf>, String> {
        // The pipeline has dropped its sender. Drain the queue before merging audio.
        let audio = self.finish_audio().await;
        // A failed audio merge must never prevent the last transcript write.
        self.finish_transcripts(recording_duration, audio.is_ok())?;
        audio
    }

    async fn finish_audio(&mut self) -> Result<Option<PathBuf>, String> {
        if let Some(worker) = self.worker.take() {
            worker
                .await
                .map_err(|e| format!("Recording writer stopped: {e}"))?
                .map_err(|e| format!("Recording file write failed: {e}"))?;
        }
        let Some(saver) = &self.incremental_saver else {
            return Ok(None);
        };
        saver
            .lock()
            .await
            .finalize()
            .await
            .map(Some)
            .map_err(|e| format!("Failed to finalize audio: {e}"))
    }

    fn finish_transcripts(&self, recording_duration: Option<f64>, audio_ok: bool) -> Result<(), String> {
        // Save final transcripts.json with validation
        if let Some(folder) = &self.meeting_folder {
            if let Err(e) = self.write_transcript_files(folder) {
                error!("❌ Failed to write final transcripts: {}", e);
                return Err(format!("Failed to save transcripts: {}", e));
            }

            // Verify transcripts were written correctly
            let transcript_path = folder.join("transcripts.json");
            if !transcript_path.exists() {
                error!("❌ Transcript file was not created at: {}", transcript_path.display());
                return Err("Transcript file verification failed".to_string());
            }
            info!("✅ Transcripts saved and verified at: {}", transcript_path.display());
        }

        // Record the final status even if only the transcript survived.
        if let (Some(folder), Some(mut metadata)) = (&self.meeting_folder, self.metadata.clone()) {
            metadata.status = if audio_ok { "completed" } else { "error" }.to_string();
            metadata.completed_at = Some(chrono::Utc::now().to_rfc3339());

            // Use actual recording duration from RecordingState (more accurate than transcript segments)
            // Falls back to last transcript segment if duration not provided
            metadata.duration_seconds = recording_duration.or_else(|| {
                if let Ok(segments) = self.transcript_segments.lock() {
                    segments.last().map(|seg| seg.audio_end_time)
                } else {
                    None
                }
            });

            if let Err(e) = self.write_metadata(folder, &metadata) {
                error!("❌ Failed to update metadata to completed: {}", e);
                return Err(format!("Failed to update metadata: {}", e));
            }

            info!("✅ Metadata updated with duration: {:?}s", metadata.duration_seconds);
        }

        Ok(())
    }

    /// Get the meeting folder path (for passing to backend)
    pub fn get_meeting_folder(&self) -> Option<&PathBuf> {
        self.meeting_folder.as_ref()
    }

    /// Get accumulated transcript segments (for reload sync)
    pub fn get_transcript_segments(&self) -> Vec<TranscriptSegment> {
        if let Ok(segments) = self.transcript_segments.lock() {
            segments.clone()
        } else {
            Vec::new()
        }
    }

    /// Get meeting name (for reload sync)
    pub fn get_meeting_name(&self) -> Option<String> {
        self.meeting_name.clone()
    }
}

impl Default for RecordingSaver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::recording_state::DeviceType;

    #[test]
    fn transcript_history_ignores_legacy_scores() {
        let saver = RecordingSaver::new();
        saver.add_transcript_chunk("example".into());
        let mut json = serde_json::to_value(&saver.get_transcript_segments()[0]).unwrap();
        assert!(json.get("confidence").is_none());
        json["confidence"] = serde_json::json!(0.0);
        let restored: TranscriptSegment = serde_json::from_value(json).unwrap();
        assert_eq!(restored.text, "example");
    }

    #[tokio::test]
    async fn transcript_only_stop_flushes_the_last_update_and_completes_metadata() {
        let root = tempfile::tempdir().unwrap();
        let mut saver = RecordingSaver::new();
        saver
            .initialize_meeting_folder(&root.path().to_owned(), "Meeting", false)
            .unwrap();
        saver.add_transcript_chunk("first".into());
        saver.add_transcript_chunk("last".into());
        assert_eq!(saver.finish_files(Some(12.0)).await.unwrap(), None);
        let folder = saver.get_meeting_folder().unwrap();
        for file in ["transcripts.json", "transcript.md"] {
            assert!(std::fs::read_to_string(folder.join(file))
                .unwrap()
                .contains("last"));
        }
        let metadata: MeetingMetadata =
            serde_json::from_slice(&std::fs::read(folder.join("metadata.json")).unwrap()).unwrap();
        assert_eq!(metadata.status, "completed");
        assert_eq!(metadata.duration_seconds, Some(12.0));
    }

    #[tokio::test]
    async fn broken_checkpoint_stops_the_writer_and_preserves_transcripts() {
        let root = tempfile::tempdir().unwrap();
        let mut saver = RecordingSaver::new();
        saver
            .initialize_meeting_folder(&root.path().to_owned(), "Meeting", true)
            .unwrap();
        let folder = saver.get_meeting_folder().unwrap().clone();
        std::fs::remove_dir(folder.join(".checkpoints")).unwrap();
        let (warning, mut warnings) = mpsc::unbounded_channel();
        saver.warn_on_failure = Some(Arc::new(move |e: &str| warning.send(e.to_owned()).unwrap()));
        let sender = saver.start_accumulation(true);
        sender
            .send(AudioChunk {
                data: vec![0.1; 48000 * 30],
                sample_rate: 48000,
                timestamp: 0.0,
                chunk_id: 0,
                device_type: DeviceType::Microphone,
                mic_rms: 0.0,
                sys_rms: 0.0,
            })
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), sender.closed())
            .await
            .unwrap();
        assert!(warnings.try_recv().is_ok());
        saver.add_transcript_chunk("after failure".into());
        assert!(saver.finish_files(None).await.is_err());
        assert!(std::fs::read_to_string(folder.join("transcripts.json"))
            .unwrap()
            .contains("after failure"));
    }
}
