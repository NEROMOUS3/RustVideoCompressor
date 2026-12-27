# C0mpR3SS0Я

A Windows desktop video compressor built with Rust and Slint. Select a video, choose an encoder and output settings, and monitor compression progress in the app.

## Features

- Drag and drop a video or select it with the file picker.
- Encode to H.264 or H.265 in MP4 or MKV, depending on available encoders.
- Use software encoding or supported NVIDIA NVENC, AMD AMF, and Intel Quick Sync hardware encoders.
- Automatically test encoder availability with FFmpeg at startup and prefer an available hardware encoder. Only detected encoder/codec combinations are offered.
- Choose the original resolution or a smaller preset. Presets above the source resolution are hidden.
- Adjust compression settings, use multipass where supported, and enable MP4 Fast Start when applicable.
- View video information and compression progress, or cancel a job.

## Requirements

- Windows with a compatible system architecture for the downloaded executable.
- **FFmpeg and FFprobe** available on the system `PATH`.
- For hardware encoding, a compatible GPU, current drivers, and an FFmpeg build with the corresponding encoder support. Software encoding requires `libx264` and/or `libx265` in the FFmpeg build.

FFmpeg is an external runtime dependency and is not included in the application executable. No Rust installation is needed to run a release build.

## Install FFmpeg on Windows

### Option 1 — Windows Package Manager

Open PowerShell or Windows Terminal and run:

```powershell
winget install --id Gyan.FFmpeg --exact
```

### Option 2 — Manual installation

1. Visit the [official FFmpeg download page](https://ffmpeg.org/download.html) and choose a Windows build linked there.
2. Extract the archive to a permanent folder, such as `C:\ffmpeg`.
3. Add the folder containing `ffmpeg.exe` and `ffprobe.exe` (usually `C:\ffmpeg\bin`) to your user or system `Path` in Windows Environment Variables.

After installation, close and reopen your terminal and the application so they inherit the updated `PATH`. If the commands are still not recognized, restarting Windows can refresh the environment.

Verify both tools in a new terminal:

```powershell
ffmpeg -version
ffprobe -version
```

## Run a release

1. Download the Windows executable from the project's GitHub Releases page.
2. Install FFmpeg as described above and verify both commands.
3. Launch the executable, select a video, configure the output, and start compression.

If a hardware encoder is missing, check your GPU driver and FFmpeg build. The app tests actual encoding capability, so an encoder listed by FFmpeg may still be unavailable on your machine.

## Build from source

Install [Rust](https://www.rust-lang.org/tools/install) with Cargo and the Windows C++ build tools required by the MSVC Rust toolchain. FFmpeg and FFprobe are also needed to run the app.

```powershell
cargo build --release --locked
cargo test --locked
```

The release executable is placed in `target/release/`. For development, use `cargo run --locked`.

## Technology and dependencies

The project uses Rust edition 2024. The direct dependency versions resolved in the current `Cargo.lock` are listed below. FFmpeg and FFprobe are installed separately and have no pinned version in the project.

| Package | Version | Purpose |
| --- | --- | --- |
| Slint | 1.19.0 | Desktop UI |
| slint-build | 1.19.0 | UI compilation |
| rfd | 0.15.4 | Native file and message dialogs |
| serde | 1.0.229 | Serialization support |
| serde_json | 1.0.154 | FFprobe JSON parsing |
| windows-sys | 0.61.2 | Windows APIs |

See `Cargo.lock` for the complete dependency tree and exact resolved versions.

## AI disclosure

Most of the code was developed with AI assistance. The project author directs development and performs manual application testing.

## License

The project is distributed under the [MIT License](LICENSE). FFmpeg and third-party dependencies have their own licenses.
