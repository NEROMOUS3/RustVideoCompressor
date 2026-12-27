pub mod process;
pub mod job;
pub mod capabilities;
use std::process::Command;

use std::path::Path;

use serde::Deserialize;

use crate::video::VideoInfo;

use std::ffi::OsString;

use crate::settings::{ContainerFormat, EncoderBackend, EncodingSettings};

// Do not create a console window for FFmpeg tools when launched by the GUI.
fn hidden_command(executable: &str) -> Command {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

pub fn get_tool_version(executable: &str) -> Result<String, String> {
    let output = hidden_command(executable)
        .arg("-version")
        .output()
        .map_err(|error| format!("Could not start {}: {}", executable, error))?;

    if !output.status.success() {
        return Err(format!(
            "{} exited with an error: {}",
            executable,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let version_output = String::from_utf8_lossy(&output.stdout);

    let version = version_output
        .lines()
        .next()
        .unwrap_or("Unknown version")
        .to_string();

    Ok(version)
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    width: u32,
    height: u32,
    codec_name: String,
    avg_frame_rate: String,
    r_frame_rate: String,
}

#[derive(Debug, Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    size: Option<String>,
}

fn parse_frame_rate(value: &str) -> Option<f64> {
    let (numerator, denominator) = value.split_once('/')?;

    let numerator: f64 = numerator.parse().ok()?;
    let denominator: f64 = denominator.parse().ok()?;

    if denominator == 0.0 {
        return None;
    }

    Some(numerator / denominator)
}

pub fn get_video_info(path: &Path) -> Result<VideoInfo, String> {
    let output = hidden_command("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,codec_name,avg_frame_rate,r_frame_rate:format=duration,size",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|error| format!("Could not start FFprobe: {}", error))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).to_string());
    }

    let json = String::from_utf8_lossy(&output.stdout);

    let probe: ProbeOutput = serde_json::from_str(&json)
        .map_err(|error| format!("Could not parse FFprobe data: {}", error))?;

    let stream = probe
        .streams
        .first()
        .ok_or("No video stream found")?;

    let format = probe
        .format
        .ok_or("FFprobe returned no format information")?;

    let duration = format
        .duration
        .ok_or("Could not determine video duration")?
        .parse::<f64>()
        .map_err(|error| format!("Invalid video duration: {}", error))?;

    let size = format
        .size
        .ok_or("Could not determine file size")?
        .parse::<u64>()
        .map_err(|error| format!("Invalid file size: {}", error))?;

    let fps = parse_frame_rate(&stream.avg_frame_rate)
        .filter(|fps| *fps > 0.0)
        .or_else(|| parse_frame_rate(&stream.r_frame_rate))
        .ok_or("Could not determine FPS")?;

    Ok(VideoInfo {
        width: stream.width,
        height: stream.height,
        duration,
        codec: stream.codec_name.clone(),
        fps,
        size,
    })
}

pub fn build_ffmpeg_args(
    input: &Path,
    output: &Path,
    video_info: &VideoInfo,
    settings: &EncodingSettings,
) -> Result<Vec<OsString>, String> {
    if settings.multipass && !settings.supports_multipass() {
        return Err("Multipass is not supported by the selected encoder".to_string());
    }
    if settings.multipass && settings.encoder == EncoderBackend::Software
        && settings.target_bitrate_kbps == 0
    {
        return Err("Enter a positive target bitrate".to_string());
    }

    // Определяем видеокодек FFmpeg.
    let video_encoder = settings.encoder.ffmpeg_encoder(settings.codec);

    let mut args: Vec<OsString> = Vec::new();

    // Do not overwrite an existing output file.
    args.push("-n".into());

    // Send progress through stdout.
    args.push("-progress".into());
    args.push("pipe:1".into());

    // Disable the default FFmpeg statistics.
    args.push("-nostats".into());

    // Входной файл.
    args.push("-i".into());
    args.push(input.as_os_str().to_owned());

    // Выбираем первый видеопоток и все аудиопотоки, если они есть.
    args.push("-map".into());
    args.push("0:v:0".into());

    args.push("-map".into());
    args.push("0:a?".into());

    // Video codec.
    args.push("-c:v".into());
    args.push(video_encoder.into());

    // Пресет кодировщика.
    match settings.encoder {
        EncoderBackend::AmdAmf => {
            args.push("-quality".into());
            args.push(settings.preset.as_str().into());
        }

        _ => {
            args.push("-preset".into());
            args.push(settings.preset.as_str().to_lowercase().into());
        }
    }

    // Параметры качества в зависимости от кодировщика.
    match settings.encoder {
        EncoderBackend::Software => {
            if settings.multipass {
                args.push("-b:v".into());
                args.push(format!("{}k", settings.target_bitrate_kbps).into());
            } else {
                args.push("-crf".into());
                args.push(settings.crf.to_string().into());
            }
        }

        EncoderBackend::NvidiaNvenc => {
            args.push("-rc".into());
            args.push("vbr".into());

            args.push("-cq".into());
            args.push(settings.crf.to_string().into());

            args.push("-b:v".into());
            args.push("0".into());
            if settings.multipass {
                args.push("-multipass".into());
                args.push("fullres".into());
            }
        }

        EncoderBackend::AmdAmf => {
            args.push("-rc".into());
            args.push("cqp".into());

            args.push("-qp_i".into());
            args.push(settings.crf.to_string().into());

            args.push("-qp_p".into());
            args.push(settings.crf.to_string().into());
        }

        EncoderBackend::IntelQsv => {
            args.push("-global_quality".into());
            args.push(settings.crf.to_string().into());
        }
    }

    // Рассчитываем выходное разрешение.
    let dimensions = settings
        .resolution
        .calculate_dimensions(video_info.width, video_info.height)
        .ok_or_else(|| "Could not calculate output resolution".to_string())?;

    if dimensions != (video_info.width, video_info.height) {
        let (width, height) = dimensions;

        args.push("-vf".into());
        args.push(format!("scale={}:{}:flags=lanczos", width, height).into());
    }

    // Формат пикселей для совместимости.
    args.push("-pix_fmt".into());
    args.push("yuv420p".into());

    // Аудио кодируем в AAC.
    args.push("-c:a".into());
    args.push("aac".into());

    args.push("-b:a".into());
    args.push("192k".into());

    // Сохраняем метаданные исходного файла.
    args.push("-map_metadata".into());
    args.push("0".into());

    // Fast Start поддерживается для MP4.
    if settings.fast_start
        && settings.supports_fast_start()
        && matches!(settings.container, ContainerFormat::Mp4)
    {
        args.push("-movflags".into());
        args.push("+faststart".into());
    }

    // Output file.
    args.push(output.as_os_str().to_owned());

    Ok(args)
}

pub fn check_tools() -> Result<(), String> {
    let mut errors = Vec::new();

    if let Err(error) = get_tool_version("ffmpeg") {
        errors.push(format!("FFmpeg: {}", error));
    }

    if let Err(error) = get_tool_version("ffprobe") {
        errors.push(format!("FFprobe: {}", error));
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::build_ffmpeg_args;
    use crate::settings::{
        ContainerFormat, EncoderBackend, EncodingSettings, Resolution, VideoCodec,
    };
    use crate::video::VideoInfo;
    use std::path::Path;

    fn create_video_info() -> VideoInfo {
        VideoInfo {
            width: 1920,
            height: 1080,
            duration: 120.0,
            codec: "h264".to_string(),
            fps: 30.0,
            size: 10_000_000,
        }
    }

    fn args_to_strings(args: Vec<std::ffi::OsString>) -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn software_h264_uses_libx264_and_crf() {
        let settings = EncodingSettings::default();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(args.windows(2).any(|pair| pair == ["-c:v", "libx264"]));
        assert!(args.windows(2).any(|pair| pair == ["-crf", "23"]));
        assert!(args.windows(2).any(|pair| pair == ["-preset", "medium"]));
    }

    #[test]
    fn software_h265_uses_libx265() {
        let mut settings = EncodingSettings::default();
        settings.codec = VideoCodec::H265;

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(args.windows(2).any(|pair| pair == ["-c:v", "libx265"]));
    }

    #[test]
    fn nvidia_encoder_uses_nvenc() {
        let mut settings = EncodingSettings::default();
        settings.encoder = EncoderBackend::NvidiaNvenc;
        settings.preset = "P5".to_string();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(args.windows(2).any(|pair| pair == ["-c:v", "h264_nvenc"]));
        assert!(args.windows(2).any(|pair| pair == ["-cq", "23"]));
        assert!(args.windows(2).any(|pair| pair == ["-preset", "p5"]));
    }

    #[test]
    fn amd_encoder_uses_amf() {
        let mut settings = EncodingSettings::default();
        settings.encoder = EncoderBackend::AmdAmf;
        settings.preset = "balanced".to_string();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(args.windows(2).any(|pair| pair == ["-c:v", "h264_amf"]));
        assert!(args.windows(2).any(|pair| pair == ["-rc", "cqp"]));
        assert!(args.windows(2).any(|pair| pair == ["-qp_i", "23"]));
        assert!(args.windows(2).any(|pair| pair == ["-quality", "balanced"]));
    }

    #[test]
    fn intel_encoder_uses_qsv() {
        let mut settings = EncodingSettings::default();
        settings.encoder = EncoderBackend::IntelQsv;

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(args.windows(2).any(|pair| pair == ["-c:v", "h264_qsv"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-global_quality", "23"])
        );
    }

    #[test]
    fn resolution_adds_scale_filter() {
        let mut settings = EncodingSettings::default();
        settings.resolution = Resolution::Preset(720);

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(
            args.windows(2)
                .any(|pair| pair == ["-vf", "scale=1280:720:flags=lanczos"])
        );
    }

    #[test]
    fn original_resolution_does_not_add_scale_filter() {
        let settings = EncodingSettings::default();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(!args.contains(&"-vf".to_string()));
    }

    #[test]
    fn fast_start_is_added_for_mp4() {
        let settings = EncodingSettings::default();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(
            args.windows(2)
                .any(|pair| pair == ["-movflags", "+faststart"])
        );
    }

    #[test]
    fn fast_start_is_not_added_for_mkv() {
        let mut settings = EncodingSettings::default();
        settings.container = ContainerFormat::Mkv;
        settings.normalize();

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mkv"),
            &create_video_info(),
            &settings,
        )
        .unwrap();

        let args = args_to_strings(args);

        assert!(!args.contains(&"-movflags".to_string()));
    }

    #[test]
    fn software_multipass_uses_target_bitrate() {
        let mut settings = EncodingSettings::default();
        settings.multipass = true;

        let args = build_ffmpeg_args(
            Path::new("input.mp4"),
            Path::new("output.mp4"),
            &create_video_info(),
            &settings,
        ).unwrap();

        let args = args_to_strings(args);
        assert!(args.windows(2).any(|pair| pair == ["-b:v", "4000k"]));
        assert!(!args.contains(&"-crf".to_string()));
    }

    #[test]
    fn nvenc_multipass_uses_encoder_option() {
        let mut settings = EncodingSettings::default();
        settings.encoder = EncoderBackend::NvidiaNvenc;
        settings.multipass = true;
        let args = build_ffmpeg_args(Path::new("input.mp4"), Path::new("output.mp4"),
            &create_video_info(), &settings).unwrap();
        assert!(args_to_strings(args).windows(2).any(|pair| pair == ["-multipass", "fullres"]));
    }

    #[test]
    fn unsupported_multipass_returns_error() {
        let mut settings = EncodingSettings::default();
        settings.encoder = EncoderBackend::AmdAmf;
        settings.multipass = true;
        assert!(build_ffmpeg_args(Path::new("input.mp4"), Path::new("output.mp4"),
            &create_video_info(), &settings).is_err());
    }
}


