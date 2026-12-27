use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::settings::{EncoderBackend, VideoCodec};

const BACKENDS: [EncoderBackend; 4] = [
    EncoderBackend::NvidiaNvenc,
    EncoderBackend::AmdAmf,
    EncoderBackend::IntelQsv,
    EncoderBackend::Software,
];
const CODECS: [VideoCodec; 2] = [VideoCodec::H264, VideoCodec::H265];

#[derive(Debug, Default, Clone)]
pub struct Capabilities {
    pairs: Vec<(EncoderBackend, VideoCodec)>,
}

impl Capabilities {
    pub fn supports(&self, backend: EncoderBackend, codec: VideoCodec) -> bool {
        self.pairs.contains(&(backend, codec))
    }

    pub fn backends(&self) -> Vec<EncoderBackend> {
        BACKENDS
            .into_iter()
            .filter(|backend| CODECS.iter().any(|codec| self.supports(*backend, *codec)))
            .collect()
    }

    pub fn codecs(&self, backend: EncoderBackend) -> Vec<VideoCodec> {
        CODECS
            .into_iter()
            .filter(|codec| self.supports(backend, *codec))
            .collect()
    }

    pub fn preferred(&self) -> Option<(EncoderBackend, VideoCodec)> {
        self.backends().into_iter().find_map(|backend| {
            self.codecs(backend)
                .first()
                .copied()
                .map(|codec| (backend, codec))
        })
    }
}

// Test actual encoding, including driver and device availability.
fn can_encode(encoder: &str) -> bool {
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=640x360:r=30",
            "-frames:v",
            "2",
            "-c:v",
            encoder,
            "-pix_fmt",
            "yuv420p",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("Encoder check {encoder}: could not start FFmpeg: {error}");
            return false;
        }
    };
    let stderr = child.stderr.take();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut bytes);
        }
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                eprintln!("Encoder check {encoder}: timed out or process error");
                break false;
            }
        }
    };
    let output = reader.join().unwrap_or_default();
    if !success {
        eprintln!(
            "Encoder check {encoder}: {}",
            String::from_utf8_lossy(&output).trim()
        );
    }
    success
}

pub fn detect() -> Capabilities {
    let mut result = Capabilities::default();
    for backend in BACKENDS {
        for codec in CODECS {
            if can_encode(backend.ffmpeg_encoder(codec)) {
                result.pairs.push((backend, codec));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_uses_available_gpu_and_codec() {
        let caps = Capabilities {
            pairs: vec![
                (EncoderBackend::Software, VideoCodec::H264),
                (EncoderBackend::AmdAmf, VideoCodec::H265),
            ],
        };
        assert_eq!(
            caps.preferred(),
            Some((EncoderBackend::AmdAmf, VideoCodec::H265))
        );
        assert_eq!(caps.codecs(EncoderBackend::AmdAmf), vec![VideoCodec::H265]);
        assert!(!caps.supports(EncoderBackend::NvidiaNvenc, VideoCodec::H264));
    }

    #[test]
    fn no_encoders_has_no_default() {
        assert_eq!(Capabilities::default().preferred(), None);
    }
}


