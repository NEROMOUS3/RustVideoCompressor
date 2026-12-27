use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use super::process::{self, ProcessError};
use crate::settings::{EncoderBackend, EncodingSettings, VideoCodec};

static NEXT_JOB: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
fn publish_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // MoveFileW does not replace an existing file.
    if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::hard_link(source, destination)
}

// This directory contains files for the current job only.
struct JobDirectory(PathBuf);

impl JobDirectory {
    fn create(parent: &Path) -> Result<Self, ProcessError> {
        loop {
            let number = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(
                ".video-compressor-{}-{}",
                std::process::id(),
                number
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(ProcessError::Failed(format!(
                        "Could not create the temporary directory: {error}"
                    )));
                }
            }
        }
    }
}

impl Drop for JobDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "Could not remove the temporary directory {}: {error}",
                self.0.display()
            );
        }
    }
}

fn add_options(args: &mut Vec<OsString>, options: &[&str]) {
    let index = args.len() - 1;
    args.splice(index..index, options.iter().map(OsString::from));
}

fn software_passes(args: Vec<OsString>, codec: &VideoCodec) -> (Vec<OsString>, Vec<OsString>) {
    let mut first = args.clone();
    let mut second = args;
    if *codec == VideoCodec::H265 {
        add_options(&mut first, &["-x265-params", "pass=1:stats=video.stats"]);
        add_options(&mut second, &["-x265-params", "pass=2:stats=video.stats"]);
    } else {
        add_options(&mut first, &["-pass", "1", "-passlogfile", "video-pass"]);
        add_options(&mut second, &["-pass", "2", "-passlogfile", "video-pass"]);
    }
    add_options(&mut first, &["-an", "-f", "null"]);
    (first, second)
}

pub fn run<H>(
    mut args: Vec<OsString>,
    output: &Path,
    settings: &EncodingSettings,
    duration: f64,
    cancel: Arc<AtomicBool>,
    mut progress: H,
) -> Result<(), ProcessError>
where
    H: FnMut(f32),
{
    let absolute = |path: &Path| {
        std::path::absolute(path)
            .map_err(|error| ProcessError::Failed(format!("Path error: {error}")))
    };
    let output = absolute(output)?;
    let parent = output
        .parent()
        .ok_or_else(|| ProcessError::Failed("No destination directory specified".into()))?;
    let extension = output
        .extension()
        .ok_or_else(|| ProcessError::Failed("No file extension specified".into()))?;
    let job = JobDirectory::create(parent)?;
    let mut temporary_name = OsString::from("output.");
    temporary_name.push(extension);
    let temporary_output = job.0.join(temporary_name);

    // Keep the input path absolute after changing the working directory.
    let input_index = args
        .iter()
        .position(|arg| arg == "-i")
        .ok_or_else(|| ProcessError::Failed("No input file specified".into()))?
        + 1;
    let input = absolute(Path::new(&args[input_index]))?;
    args[input_index] = input.into_os_string();
    *args
        .last_mut()
        .ok_or_else(|| ProcessError::Failed("No FFmpeg arguments".into()))? =
        temporary_output.as_os_str().to_owned();

    if settings.multipass && settings.encoder == EncoderBackend::Software {
        let (first, second) = software_passes(args, &settings.codec);
        process::start_process(&first, &job.0, duration, Arc::clone(&cancel), |value| {
            progress(value / 2.0)
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Err(ProcessError::Cancelled);
        }
        process::start_process(&second, &job.0, duration, Arc::clone(&cancel), |value| {
            progress(50.0 + value / 2.0)
        })?;
    } else {
        process::start_process(&args, &job.0, duration, Arc::clone(&cancel), &mut progress)?;
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(ProcessError::Cancelled);
    }
    // The temporary directory is on the same volume.
    publish_file(&temporary_output, &output).map_err(|error| {
        ProcessError::Failed(format!(
            "Could not save the output file: {error}"
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_passes_use_shared_statistics() {
        let (first, second) = software_passes(vec!["output.mp4".into()], &VideoCodec::H264);
        let first: Vec<_> = first.iter().map(|arg| arg.to_string_lossy()).collect();
        let second: Vec<_> = second.iter().map(|arg| arg.to_string_lossy()).collect();
        assert!(first.windows(2).any(|pair| pair == ["-pass", "1"]));
        assert!(second.windows(2).any(|pair| pair == ["-pass", "2"]));
        assert!(first.windows(2).any(|pair| pair == ["-f", "null"]));
        assert!(
            first
                .windows(2)
                .any(|pair| pair == ["-passlogfile", "video-pass"])
        );
        assert!(
            second
                .windows(2)
                .any(|pair| pair == ["-passlogfile", "video-pass"])
        );
        assert!(!second.iter().any(|arg| arg == "-an"));
    }

    #[test]
    fn h265_passes_use_x265_statistics() {
        let (first, second) = software_passes(vec!["output.mkv".into()], &VideoCodec::H265);
        let first: Vec<_> = first.iter().map(|arg| arg.to_string_lossy()).collect();
        let second: Vec<_> = second.iter().map(|arg| arg.to_string_lossy()).collect();
        assert!(
            first
                .windows(2)
                .any(|pair| pair == ["-x265-params", "pass=1:stats=video.stats"])
        );
        assert!(
            second
                .windows(2)
                .any(|pair| pair == ["-x265-params", "pass=2:stats=video.stats"])
        );
    }
}


