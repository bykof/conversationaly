# Transcription measurements

Tested locally on Apple Silicon with GigaAM Multilingual v2 RNNT Q8, using the
Rust test profile and the WAV fixtures from the pinned transcribe.cpp checkout.
The five clips were `turn-complete-en`, `jfk`, `dots`, `fleurs-de` and `ru-long`.
Each ran three times after loading the model, with language detection enabled.
No microphone, UI, disk writes or model loading were timed.

| Experiment | Observation | Decision |
| --- | --- | --- |
| Live pause of 1.2 s, previously 2 s | With 50 ms feeds and 2.5 s of appended silence, the first segment on `turn-complete-en` was ready at 3.90 s instead of 4.70 s. The question transcribed identically. | Keep 1.2 s for segmented live models. |
| Live pause of 0.9 s | Split `jfk` into three phrases including an isolated “Ask not.” | Reject. |
| File limit of 12 s with quiet cuts, previously 8 s with hard cuts | 9 decoder calls across the five clips, down from 13. The repeated “later” at the first cut on `dots` disappeared. Median total VAD and decode time was 3.87 s versus 3.98 s, within run-to-run variation. | Keep for fewer cuts and more context. |
| File limits of 15 s and 25 s | The 15 s trial produced an empty final decode on `ru-long`. At 25 s, median processing time on `dots` rose from 1.54 s to 1.80 s. | Reject both. |
| Reusing one decoder session or grouping 2–3 segments per call | No consistent time saving on the first 48 s of `dots-full`. | Keep individual calls so cancellation can be checked between segments. |

These clips test boundary behavior. A larger labeled corpus is needed to measure
word error rate. Timing on other models and devices may differ.

Run the segmentation checks with `cargo test -p conversationaly --lib audio::vad`.
For a longer file, set `TEST_AUDIO_PATH` to `samples/dots-full.wav` in the
transcribe.cpp checkout and run
`cargo test -p conversationaly --lib test_import_pipeline_decode_vad -- --ignored --nocapture`.
That test covers decoding the WAV and segmenting speech. It does not run the ASR model.

## File preparation

On the 305.91 s 16 kHz mono `dots-full.wav` fixture, reusing the decoded buffer
and combining validation with peak detection reduced median preparation time
from 91.7 ms to 36.1 ms across seven Rust test-profile runs. The output matched
all 4,894,582 input samples and reused the original 19,578,328-byte allocation.
This measurement excludes WAV decoding, speech detection and model inference.

## Quiet recordings

For each of `turn-complete-en`, `jfk`, `dots`, `fleurs-de` and `fleurs-en`, reduce
the decoded samples by 20, 40 and 50 dB before file preparation. Compare the
resulting GigaAM words against the original-volume transcript, ignoring case
and punctuation. Raising quiet files toward a peak of 0.25 with a 24 dB gain
limit increased exact matches from 4 to 10 of 15. Empty transcripts fell from
7 to 3. All five original-volume word sequences stayed the same. The `noise`
and `silence` fixtures produced no words at any tested level.

This tests sensitivity to volume. The reference is the model's original output,
so the comparison cannot establish absolute word error rate. A loud peak
anywhere in a file can still leave a quieter speaker hard to detect.

## Word error rate against reference text

Use the [LibriSpeech clean validation subset](https://huggingface.co/datasets/hf-internal-testing/librispeech_asr_dummy/tree/main/clean)
from the [LibriSpeech ASR corpus](https://www.openslr.org/12/) by Panayotov,
Chen, Povey and Khudanpur (CC BY 4.0). The 73 recordings contain 1,150 words
from one English audiobook reader. The following comparisons use the supplied
text labels, independent of GigaAM.

Sort by clip ID and join successive groups of eight without gaps, keeping the
last group. For file mode, prepare each group as one mono file. For segmented
live replay, feed 800 samples at a time at 16 kHz and flush at the end of each
group. As a sensitivity check, join all clips into one file with 200 ms of
zeros after each. Score the same words in each arrangement separately.

Lowercase, remove apostrophes, and tokenize runs of ASCII letters and digits.
Sum the word-level edit distances over groups and divide by 1,150. This strict
score counts spelling and formatting differences such as "two" versus "2".
The clips were used for tuning. They cannot establish accuracy on unseen
meetings, accents, languages or models.

| Cut policy | Groups of eight, file | Groups of eight, live | Single file with pauses |
| --- | ---: | ---: | ---: |
| Current 1.5 s search | 51 (4.43%) | 51 (4.43%) | 49 (4.26%) |
| 3 s search | 46 (4.00%) | 49 (4.26%) | 48 (4.17%) |
| 3 s search with a 6 dB preference for recent pauses | 57 (4.96%) | 47 (4.09%) | 53 (4.61%) |
| Prefer the last Silero pause of at least 300 ms within 3 s | 50 (4.35%) | 62 (5.39%) | 48 (4.17%) |

Kept the current policy. Extending the search to 3 s split a word on the
Russian `ru-long` check and increased live calls from 68 to 76. On the 73
individual files the 1.5 s and 3 s searches tied at 53 errors (4.61%).
The other candidates regressed on at least one arrangement.

### Effect of the existing gain correction

Multiply the decoded mono samples in each group of eight by 0.1 or 0.01.
Compare feeding those samples directly to file VAD with passing them through
the current file preparation first. At original volume all groups peaked
above 0.25 and below 1.0, so no gain was applied.

| Level relative to source | Without correction | With correction |
| --- | ---: | ---: |
| Original | 51 errors (4.43%) | 51 errors (4.43%) |
| −20 dB | 50 errors (4.35%) | 53 errors (4.61%) |
| −40 dB | 330 errors (28.70%) | 51 errors (4.43%) |

At −40 dB, deletions fell from 294 to 12. At −20 dB, deletions fell from
13 to 11 but substitutions and insertions rose. The benefit was concentrated
in very quiet speech. Digital attenuation does not simulate added room noise.

### Silero v4 and v6

silero-rs moved from the Silero v4 model to v6. The tables above were measured
with v4. The rows below use the same clips, grouping, scoring and GigaAM model.
The noisy rows add pink noise 5 dB below the speech and show the mean of five
noise samples.

| Arrangement | v4 | v6 |
| --- | ---: | ---: |
| Groups of eight, live | 51 (4.43%) | 57 (4.96%) |
| Groups of eight, file | 52 (4.52%) | 48 (4.17%) |
| Single file with pauses | 49 (4.26%) | 48 (4.17%) |
| Groups of eight, live, noise | 148 (12.87%) | 135 (11.76%) |
| Groups of eight, file, noise | 110 (9.57%) | 119 (10.38%) |

Neither version wins on word errors. v6 is much better at leaving out noise:
in a 61 s conversation of synthetic voices with noise at 5 to 20 dB, typing or
a very quiet voice, v4 passed 17–40% of the silence between sentences on to the
speech model and v6 less than 1%.
