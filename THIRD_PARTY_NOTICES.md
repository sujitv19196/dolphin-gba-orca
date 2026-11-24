# Third-party software

GBA Orca bundles the following programs as separate executables (sidecars in
`src-tauri/binaries/`). They run as their own processes and keep their own
licenses.

## FFmpeg

FFmpeg is used to capture and encode the GBA windows. The bundled builds are
compiled with `--enable-gpl` (they include libx264 and libvpx), so they are
licensed under the **GNU General Public License v3 or later**.

- Project and source code: <https://ffmpeg.org/download.html>
- License: <https://ffmpeg.org/legal.html>

| Platform | File | Build |
|---|---|---|
| macOS (Apple Silicon) | `ffmpeg-aarch64-apple-darwin` | FFmpeg 9.1 release, static build by Martin Riedl — <https://ffmpeg.martin-riedl.de/> (build scripts: <https://gitlab.com/martinr92/ffmpeg>) |
| Windows (x86_64) | `ffmpeg-x86_64-pc-windows-msvc.exe` | Static GPL build; run `ffmpeg -version` for its version and configuration |
| Linux (x86_64) | `ffmpeg-x86_64-unknown-linux-gnu` | Run `ffmpeg -version` for its version and configuration |

The exact FFmpeg source for a given build is the FFmpeg release tag matching
the version that `ffmpeg -version` reports.

## MediaMTX

MediaMTX v1.18.0 is used to turn the encoded streams into WebRTC.

- Project and source code: <https://github.com/bluenviron/mediamtx>
- License: MIT
