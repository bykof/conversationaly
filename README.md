<div align="center" style="border-bottom: none">
    <h1>Conversationaly</h1>
    <a href="https://github.com/bykof/conversationaly/stargazers"><img alt="GitHub Repo stars" src="https://img.shields.io/github/stars/bykof/conversationaly?style=flat"></a>
    <a href="LICENSE.md"><img src="https://img.shields.io/badge/License-MIT-blue" alt="License"></a>
    <img src="https://img.shields.io/badge/Supported_OS-macOS,_Windows,_Linux-white" alt="Supported OS">
    <h3>Live transcripts and meeting notes on your own computer</h3>
    <p>Get a reminder when a call starts, follow the transcript live, and turn the conversation into notes that fit your team’s format. Free on macOS, Windows, and Linux. No account required.</p>
    <p><a href="https://github.com/bykof/conversationaly/releases/latest"><strong>Download Conversationaly</strong></a> · <a href="#why-choose-conversationaly-over-meetily">Compare with Meetily</a> · <a href="#installation">Installation guide</a></p>

<img src="docs/imgs/live-recording.gif" alt="Conversationaly opening, a recording starting, and the first spoken words being transcribed live" width="100%">

</div>

<details>
<summary>Table of Contents</summary>

- [Why choose Conversationaly over Meetily?](#why-choose-conversationaly-over-meetily)
- [Screenshot highlights](#screenshot-highlights)
- [Features](#features)
- [Installation](#installation)
- [How It Works](#how-it-works)
- [System Architecture](#system-architecture)
- [For Developers](#for-developers)
- [Contributing](#contributing)
- [License](#license)
- [Acknowledgments](#acknowledgments)

</details>

## Why choose Conversationaly over Meetily?

Conversationaly is an MIT-licensed fork of [Meetily](https://github.com/Zackriya-Solutions/meetily). Both apps can transcribe and summarize meetings locally. Choose Conversationaly if you want **custom summary templates, recording reminders, and a wider choice of local speech models** in one free edition. There’s no paid tier or license key.

| What you need | Conversationaly | Meetily Community Edition |
| --- | --- | --- |
| A reminder to hit record | A prompt lets you start recording or dismiss it | Meetily lists automatic meeting detection under Pro |
| Notes in your team’s format | Create, duplicate, and edit templates for free | Meetily lists custom templates under Pro |
| Local transcription | 87 model variants across Whisper, Parakeet, Nemotron, GigaAM, Canary, Qwen3-ASR, and other families via [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) | Meetily documents Whisper and Parakeet |

See Meetily’s [Community features](https://github.com/Zackriya-Solutions/meetily#key-features-in-action) and [Pro offering](https://github.com/Zackriya-Solutions/meetily#meetily-pro) for its current lineup.

## Screenshot highlights

### Catch the start of a call

<img src="docs/imgs/recording-reminder.png" alt="Teams is using your microphone. Conversationaly is not recording. Choose Not now or Start recording." width="394">

On macOS, the reminder can appear when your microphone becomes active, even if Teams has been open all day. On Windows and Linux, it watches for Teams, Zoom, or Webex to launch. Recording starts only when you choose **Start recording**.

### Put names to the conversation

![Label speakers setting with a switch for automatic labeling after recording](docs/imgs/speaker-labels.png)

Turn on **Settings → Transcription → Label speakers** or use **Speakers** on a saved meeting. The local model separates up to four voices. Rename the numbered speakers once you know who’s who.

### Give every meeting its own format

In **Settings → Summary → Summary Templates**, duplicate a template and tell the model what belongs in each section. For a weekly sync, ask for a one-paragraph recap followed by a checklist of tasks, owners, and due dates.

![Summary template editor with a paragraph for the summary and a list for key decisions](docs/imgs/summary-template.png)

## Features

- **Local transcription** — compare download size, estimated speed, and word error rate in the model picker. Try Nemotron 3.5 Q8 for streaming or GigaAM Multilingual v2 Q8 for sentence-by-sentence transcription.
- **Live transcript** — streaming-native models transcribe continuously as you speak; batch-only models are segmented by voice activity and still work live.
- **Built-in AI, no Ollama required** — a bundled `llama-helper` sidecar runs Gemma 4 locally for summaries, and can also transcribe directly as an audio LLM.
- **Bring your own LLM** — summaries via Built-in AI, Ollama, Claude, Groq, OpenRouter, OpenAI, or any OpenAI-compatible endpoint.
- **Optional cloud STT** — Deepgram, ElevenLabs, Groq, or OpenAI, if you prefer a hosted transcriber.
- **Professional audio mixing** — microphone and system audio captured together with RMS-based ducking and clipping prevention.
- **Import & enhance** `Beta` — transcribe existing audio files, or re-transcribe a past meeting with a different model or language.
- **Summary templates** — pick or write the structure your summaries follow, and set the summary language independently of the spoken one.
- **GPU acceleration** — Metal on Apple Silicon, CUDA (NVIDIA), Vulkan (AMD/Intel), ROCm (AMD on Linux).
- **Local storage** — meetings, transcripts, and models live in a SQLite database and a model directory on your disk.

<p align="center">
  <img src="docs/imgs/transcription_settings.png" alt="Transcription settings listing downloadable local models with quality, WER, speed and size" width="49%">
  <img src="docs/imgs/summary_models.png" alt="Summary settings listing the built-in Gemma 4 and Qwen 3.5 models" width="49%">
</p>

## Installation

Prebuilt installers (macOS `.dmg`, Windows `.exe`, Linux `.deb`/`.rpm`/`.AppImage`) are published on the [Releases page](https://github.com/bykof/conversationaly/releases) when a version is tagged, each alongside a `SHA256SUMS` file to check them against.

```bash
# macOS
brew install --cask --no-quarantine bykof/tap/conversationaly
```

```powershell
# Windows
scoop bucket add conversationaly https://github.com/bykof/conversationaly
scoop install conversationaly
```

The builds are not code-signed, so macOS and Windows each block them once on
first launch. [docs/INSTALL.md](docs/INSTALL.md) has the click-through for every
platform, how to verify a download, and what to do when macOS forgets the
microphone permission after an update.

### Build from source

Requires Rust, Node.js, pnpm, and cmake. See [docs/BUILDING.md](docs/BUILDING.md) for per-platform prerequisites.

```bash
git clone https://github.com/bykof/conversationaly
cd conversationaly/frontend
pnpm install

# macOS
./clean_build.sh

# Linux (auto-detects GPU backend)
./build-gpu.sh

# Windows
clean_build_windows.bat
```

Linux specifics: [docs/building_in_linux.md](docs/building_in_linux.md).

### Permissions

- **macOS** — microphone, plus screen recording for system audio (ScreenCaptureKit, macOS 13+).
- **Windows** — microphone; system audio uses WASAPI loopback.

## How It Works

On first launch, onboarding downloads one transcription model and one Gemma 4 tier. From then on:

1. Microphone and system audio are captured, mixed, and written to a recording.
2. The same mixed audio is resampled to 16 kHz and fed to the transcription engine, which emits transcript lines as the meeting runs.
3. When you ask for a summary, the transcript goes to whichever LLM provider you configured — the local sidecar by default.

![A finished meeting: the transcript on the left, the generated summary on the right](docs/imgs/meeting_transcription_summary.png)

With local models, your audio and transcripts stay on your machine. Cloud transcription and cloud summaries are separate opt-ins.

## System Architecture

A single Tauri application: a Rust core (audio capture, transcription, storage, summary orchestration) and a Next.js frontend, communicating over Tauri commands and events. There is no separate server to run.

Details: [docs/architecture.md](docs/architecture.md).

## For Developers

```bash
cd frontend
pnpm install

./clean_run.sh              # macOS: build and run (info logging)
./clean_run.sh debug        # verbose logging
clean_run_windows.bat       # Windows
./dev-gpu.sh                # Linux

pnpm run tauri:dev          # plain dev mode
pnpm run tauri:dev:metal    # force a specific GPU backend
pnpm run tauri:dev:cuda
pnpm run tauri:dev:vulkan
pnpm run tauri:dev:cpu
```

Architecture notes and conventions for contributors live in [CLAUDE.md](CLAUDE.md); GPU backend details in [docs/GPU_ACCELERATION.md](docs/GPU_ACCELERATION.md).

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for project structure and guidelines.

## License

MIT — see [LICENSE.md](LICENSE.md).

## Acknowledgments

- Conversationaly is a fork of [Meetily](https://github.com/Zackriya-Solutions/meetily) by Zackriya Solutions, which it builds on under the MIT license.
- Transcription runs on [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp), built on [ggml](https://github.com/ggerganov/ggml) / [whisper.cpp](https://github.com/ggerganov/whisper.cpp).
- Local LLM inference uses [llama.cpp](https://github.com/ggerganov/llama.cpp) via [llama-cpp-2](https://crates.io/crates/llama-cpp-2).
- We borrowed some code from [Screenpipe](https://github.com/mediar-ai/screenpipe) and [transcribe-rs](https://crates.io/crates/transcribe-rs).
- Import & Enhance was contributed by [Jeremi Joslin](https://github.com/jeremi), improved by [Vishnu P S](https://github.com/p-s-vishnu) and [Mohammed Safvan](https://github.com/mohammedsafvan).
- Thanks to **NVIDIA** for the **Parakeet** and **Nemotron** speech models, and to the teams behind the other model families in the catalog.
