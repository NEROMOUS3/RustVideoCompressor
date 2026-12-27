use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub enum ProcessError {
    Cancelled,
    Failed(String),
}

pub fn start_process<H>(
    args: &[OsString],
    working_directory: &Path,
    duration: f64,
    cancel_flag: Arc<AtomicBool>,
    mut on_progress: H,
) -> Result<(), ProcessError>
where
    H: FnMut(f32),
{
    let command_line = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    eprintln!("FFmpeg command:\nffmpeg {command_line}");

    let mut command = Command::new("ffmpeg");

    command
        .args(args)
        .current_dir(working_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command
        .spawn()
        .map_err(|error| ProcessError::Failed(format!("Could not start FFmpeg: {}", error)))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ProcessError::Failed("Could not access FFmpeg stdout".to_string()))?;

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ProcessError::Failed("Could not access FFmpeg stderr".to_string()))?;

    // Read stderr separately to prevent the pipe from filling up.
    let stderr_thread = thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut error_message = String::new();

        let _ = reader.read_to_string(&mut error_message);

        error_message
    });

    // Send progress from the stdout reader through a channel.
    let (progress_tx, progress_rx) = mpsc::channel();

    // Read stdout in a separate thread.
    let progress_thread = thread::spawn(move || {
        let reader = BufReader::new(stdout);

        for line in reader.lines() {
            let Ok(line) = line else {
                break;
            };

            if let Some(value) = line.strip_prefix("out_time=") {
                if let Some(current_time) = parse_ffmpeg_time(value) {
                    if duration > 0.0 {
                        let progress = (current_time / duration * 100.0).clamp(0.0, 99.0) as f32;

                        if progress_tx.send(progress).is_err() {
                            break;
                        }
                    }
                }
            }
        }
    });

    // Monitor FFmpeg and receive progress updates.
    let status = loop {
        // Check for cancellation.
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();

            let _ = progress_thread.join();
            let _ = stderr_thread.join();

            return Err(ProcessError::Cancelled);
        }

        // Drain available progress updates.
        while let Ok(progress) = progress_rx.try_recv() {
            on_progress(progress);
        }

        // Проверяем, завершился ли FFmpeg.
        match child.try_wait() {
            Ok(Some(status)) => break status,

            Ok(None) => {
                thread::sleep(Duration::from_millis(100));
            }

            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();

                let _ = progress_thread.join();
                let _ = stderr_thread.join();

                return Err(ProcessError::Failed(format!(
                    "Error waiting for FFmpeg: {}",
                    error
                )));
            }
        }
    };

    // Wait for the reader threads.
    let _ = progress_thread.join();

    // Drain the remaining progress updates.
    while let Ok(progress) = progress_rx.try_recv() {
        on_progress(progress);
    }

    let error_message = stderr_thread
        .join()
        .unwrap_or_else(|_| "Could not read FFmpeg stderr".to_string());

    if status.success() {
        Ok(())
    } else {
        Err(ProcessError::Failed(format!(
            "FFmpeg exited with an error:\n{}",
            error_message
        )))
    }
}

fn parse_ffmpeg_time(value: &str) -> Option<f64> {
    let mut parts = value.trim().split(':');

    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;

    if parts.next().is_some() {
        return None;
    }

    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}


