#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

slint::include_modules!();

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{Timer, TimerMode};

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::settings::{ContainerFormat, EncoderBackend, Resolution, VideoCodec};
use app::AppState;

mod app;
mod ffmpeg;
mod output;
mod settings;
mod video;

// --------------------------------------------------
// Вспомогательные функции
// --------------------------------------------------

fn is_cursor_inside_drop_zone(window: &MainWindow) -> bool {
    let mut cursor_position = POINT { x: 0, y: 0 };

    let success = unsafe { GetCursorPos(&mut cursor_position) };

    if success == 0 {
        return false;
    }

    window
        .window()
        .with_winit_window(|winit_window| {
            let Ok(window_position) = winit_window.inner_position() else {
                return false;
            };

            let scale_factor = winit_window.scale_factor();

            let cursor_x = (cursor_position.x - window_position.x) as f64 / scale_factor;
            let cursor_y = (cursor_position.y - window_position.y) as f64 / scale_factor;

            let drop_zone_width = window.get_drop_zone_width() as f64;
            let drop_zone_height = window.get_drop_zone_height() as f64;

            cursor_x >= 16.0
                && cursor_x <= 16.0 + drop_zone_width
                && cursor_y >= 16.0
                && cursor_y <= 16.0 + drop_zone_height
        })
        .unwrap_or(false)
}

fn is_supported_video(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v")
    )
}

fn format_duration(seconds: f64) -> String {
    let total_seconds = seconds.round() as u64;

    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;

    format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
}

fn format_file_size(bytes: u64) -> String {
    let megabytes = bytes as f64 / (1024.0 * 1024.0);

    format!("{:.2} MB", megabytes)
}

fn show_error_dialog(title: &str, message: &str) {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

// --------------------------------------------------
// Синхронизация настроек с интерфейсом
// --------------------------------------------------

fn label_model(labels: impl Iterator<Item = &'static str>) -> slint::ModelRc<slint::SharedString> {
    slint::ModelRc::new(slint::VecModel::from(
        labels.map(slint::SharedString::from).collect::<Vec<_>>(),
    ))
}

fn update_resolution_options_ui(window: &MainWindow, app_state: &Rc<RefCell<AppState>>) {
    let state = app_state.borrow();
    let options = Resolution::available_for_height(state.video_info.as_ref().map(|info| info.height));
    let index = options
        .iter()
        .position(|option| *option == state.encoding_settings.resolution)
        .unwrap_or(0);
    window.set_resolution_options(label_model(options.iter().filter_map(Resolution::label)));
    window.set_resolution_index(index as i32);
}

fn update_encoding_ui(window: &MainWindow, app_state: &Rc<RefCell<AppState>>) {
    let state = app_state.borrow();
    let settings = &state.encoding_settings;

    // Multipass и Fast Start
    window.set_multipass_available(settings.supports_multipass());
    window.set_fast_start_available(settings.supports_fast_start());

    window.set_multipass_enabled(settings.multipass);
    window.set_fast_start_enabled(settings.fast_start);
    window.set_show_target_bitrate(settings.multipass && settings.encoder == EncoderBackend::Software);
    window.set_target_bitrate(settings.target_bitrate_kbps.to_string().into());

    // Container
    window.set_container_index(match &settings.container {
        ContainerFormat::Mp4 => 0,
        ContainerFormat::Mkv => 1,
    });

    // Video codec
    let codecs = state.capabilities.codecs(settings.encoder);
    let backends = state.capabilities.backends();
    window.set_codec_options(label_model(codecs.iter().map(|codec| codec.label())));
    window.set_encoder_options(label_model(backends.iter().map(|backend| backend.label())));
    window.set_codec_index(codecs.iter().position(|codec| *codec == settings.codec).unwrap_or(0) as i32);
    window.set_encoder_index(backends.iter().position(|backend| *backend == settings.encoder).unwrap_or(0) as i32);
    window.set_can_encode(state.capabilities.supports(settings.encoder, settings.codec));

    // Доступные пресеты текущего кодировщика.
    let presets = settings.available_presets();

    let preset_index = presets
        .iter()
        .position(|preset| *preset == settings.preset)
        .unwrap_or(0);

    update_resolution_options_ui(window, app_state);

    let preset_model = slint::VecModel::from(
        presets
            .iter()
            .map(|preset| slint::SharedString::from(*preset))
            .collect::<Vec<_>>(),
    );

    window.set_encoder_presets(slint::ModelRc::new(preset_model));
    window.set_preset_index(preset_index as i32);
}

fn update_output_path_ui(window: &MainWindow, app_state: &Rc<RefCell<AppState>>) {
    let state = app_state.borrow();

    let output_path = state
        .output_settings
        .as_ref()
        .map(|settings| settings.full_path().display().to_string())
        .unwrap_or_default();

    window.set_output_full_path(output_path.into());
}

fn update_output_resolution_ui(window: &MainWindow, app_state: &Rc<RefCell<AppState>>) {
    let dimensions = app_state.borrow().get_output_dimensions();

    let output_resolution = dimensions
        .map(|(width, height)| format!("{} × {}", width, height))
        .unwrap_or_default();

    window.set_output_resolution(output_resolution.into());
}

// --------------------------------------------------
// Выбор и обработка видео
// --------------------------------------------------

fn select_video(path: &Path, app_state: &Rc<RefCell<AppState>>, window: &MainWindow) {
    if !is_supported_video(path) {
        return;
    }

    let Some(video) = video::VideoFile::new(path.to_path_buf()) else {
        return;
    };

    // Завершаем редактирование предыдущего имени до смены видео.
    window.invoke_finish_output_name_editing();

    window.set_selected_file(video.file_name.clone().into());

    app_state.borrow_mut().select_video(video);

    let selected_video = { app_state.borrow().selected_video.clone() };

    if let Some(video) = selected_video {
        match ffmpeg::get_video_info(&video.path) {
            Ok(info) => {
                // Передаём информацию в интерфейс
                window.set_video_resolution(format!("{} × {}", info.width, info.height).into());

                window.set_video_duration(format_duration(info.duration).into());

                window.set_video_fps(format!("{:.2}", info.fps).into());

                window.set_video_codec(info.codec.clone().into());

                window.set_video_size(format_file_size(info.size).into());

                // Сохраняем информацию в состоянии приложения
                app_state.borrow_mut().set_video_info(info);
                update_resolution_options_ui(window, app_state);
                update_output_resolution_ui(window, app_state);
            }

            Err(error) => {
                println!("Could not read video information: {}", error);
                app_state.borrow_mut().encoding_settings.resolution = Resolution::Original;
                update_resolution_options_ui(window, app_state);
                update_output_resolution_ui(window, app_state);
            }
        }
    }

    let output_settings = { app_state.borrow().output_settings.clone() };

    if let Some(settings) = output_settings {
        window.set_output_file_name(settings.file_name.into());

        window.set_output_directory(settings.directory.display().to_string().into());
    }

    update_output_path_ui(window, app_state);
}

// --------------------------------------------------
// Главная функция
// --------------------------------------------------

fn main() -> Result<(), slint::PlatformError> {
    // Проверка наличия FFmpeg и FFprobe
    if let Err(error) = ffmpeg::check_tools() {
        rfd::MessageDialog::new()
            .set_title("Required components not found")
            .set_description(&format!(
                "The application could not find the required FFmpeg tools.\n\n\
                Install \
                FFmpeg and FFprobe and add them to the system PATH.\n\n\
                Error:\n{}\n\n\
                Restart the application after installation.",
                error
            ))
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();

        return Ok(());
    }

    // Создание главного окна
    let main_window = MainWindow::new()?;

    // Создание состояния приложения
    let app_state = Rc::new(RefCell::new(AppState::default()));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    // Начальная синхронизация настроек
    update_encoding_ui(&main_window, &app_state);

    // Check encoders outside the UI thread.
    main_window.set_compression_status("Checking available encoders…".into());
    let (probe_tx, probe_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = probe_tx.send(ffmpeg::capabilities::detect());
    });
    let probe_timer = Rc::new(Timer::default());
    let weak_probe_timer = Rc::downgrade(&probe_timer);
    let weak_probe_window = main_window.as_weak();
    let state_for_probe = Rc::clone(&app_state);
    probe_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        match probe_rx.try_recv() {
            Ok(capabilities) => {
                if let Some(timer) = weak_probe_timer.upgrade() {
                    timer.stop();
                }
                let preferred = capabilities.preferred();
                {
                    let mut state = state_for_probe.borrow_mut();
                    state.capabilities = capabilities;
                    if let Some((encoder, codec)) = preferred {
                        let mut settings = state.encoding_settings.clone();
                        settings.encoder = encoder;
                        settings.codec = codec;
                        state.update_encoding_settings(settings);
                    }
                }
                if let Some(window) = weak_probe_window.upgrade() {
                    update_encoding_ui(&window, &state_for_probe);
                    window.set_compression_status(if preferred.is_some() {
                        "Idle"
                    } else {
                        "No working H.264/H.265 encoders found"
                    }.into());
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if let Some(timer) = weak_probe_timer.upgrade() {
                    timer.stop();
                }
                if let Some(window) = weak_probe_window.upgrade() {
                    window.set_compression_status("Could not check encoders".into());
                }
            }
        }
    });

    // --------------------------------------------------
    // Обработчики настроек кодирования
    // --------------------------------------------------

    // Multipass
    let weak_window_for_multipass = main_window.as_weak();
    let app_state_for_multipass = Rc::clone(&app_state);

    main_window.on_multipass_changed(move |enabled| {
        {
            let mut state = app_state_for_multipass.borrow_mut();
            let mut settings = state.encoding_settings.clone();

            settings.multipass = enabled;

            state.update_encoding_settings(settings);
        }

        if let Some(window) = weak_window_for_multipass.upgrade() {
            update_encoding_ui(&window, &app_state_for_multipass);
        }
    });

    // Fast Start
    let weak_window_for_fast_start = main_window.as_weak();
    let app_state_for_fast_start = Rc::clone(&app_state);

    main_window.on_fast_start_changed(move |enabled| {
        {
            let mut state = app_state_for_fast_start.borrow_mut();
            let mut settings = state.encoding_settings.clone();

            settings.fast_start = enabled;

            state.update_encoding_settings(settings);
        }

        if let Some(window) = weak_window_for_fast_start.upgrade() {
            update_encoding_ui(&window, &app_state_for_fast_start);
        }
    });

    // Container
    let weak_window_for_container = main_window.as_weak();
    let app_state_for_container = Rc::clone(&app_state);

    main_window.on_container_changed(move |value| {
        let mut settings = { app_state_for_container.borrow().encoding_settings.clone() };

        settings.container = match value.as_str() {
            "MP4" => ContainerFormat::Mp4,
            "MKV" => ContainerFormat::Mkv,
            _ => return,
        };

        app_state_for_container
            .borrow_mut()
            .update_encoding_settings(settings);

        if let Some(window) = weak_window_for_container.upgrade() {
            update_encoding_ui(&window, &app_state_for_container);
            update_output_path_ui(&window, &app_state_for_container);
        }
    });

    // Video codec
    let weak_window_for_codec = main_window.as_weak();
    let app_state_for_codec = Rc::clone(&app_state);

    main_window.on_codec_changed(move |value| {
        let mut settings = { app_state_for_codec.borrow().encoding_settings.clone() };

        settings.codec = match value.as_str() {
            "H.264" => VideoCodec::H264,
            "H.265" => VideoCodec::H265,
            _ => return,
        };
        if !app_state_for_codec.borrow().capabilities.supports(settings.encoder, settings.codec) {
            return;
        }

        app_state_for_codec
            .borrow_mut()
            .update_encoding_settings(settings);

        if let Some(window) = weak_window_for_codec.upgrade() {
            update_encoding_ui(&window, &app_state_for_codec);
        }
    });

    // --------------------------------------------------
    // Выбор кодировщика
    // --------------------------------------------------

    let weak_window_for_encoder = main_window.as_weak();
    let app_state_for_encoder = Rc::clone(&app_state);

    main_window.on_encoder_changed(move |value| {
        let mut settings = { app_state_for_encoder.borrow().encoding_settings.clone() };

        let state = app_state_for_encoder.borrow();
        let Some(encoder) = state.capabilities.backends().into_iter()
            .find(|encoder| encoder.label() == value.as_str()) else { return };
        settings.encoder = encoder;
        if !state.capabilities.supports(encoder, settings.codec) {
            let Some(codec) = state.capabilities.codecs(encoder).first().copied() else { return };
            settings.codec = codec;
        }
        drop(state);

        app_state_for_encoder
            .borrow_mut()
            .update_encoding_settings(settings);

        if let Some(window) = weak_window_for_encoder.upgrade() {
            update_encoding_ui(&window, &app_state_for_encoder);
        }
    });

    // --------------------------------------------------
    // Выбор пресета
    // --------------------------------------------------

    let weak_window_for_preset = main_window.as_weak();
    let app_state_for_preset = Rc::clone(&app_state);

    main_window.on_preset_changed(move |value| {
        let mut settings = { app_state_for_preset.borrow().encoding_settings.clone() };

        settings.preset = value.to_string();

        app_state_for_preset
            .borrow_mut()
            .update_encoding_settings(settings);

        if let Some(window) = weak_window_for_preset.upgrade() {
            update_encoding_ui(&window, &app_state_for_preset);
        }
    });

    let app_state_for_crf = Rc::clone(&app_state);

    main_window.on_crf_value_changed(move |crf| {
        let mut settings = { app_state_for_crf.borrow().encoding_settings.clone() };

        settings.crf = crf as u8;

        app_state_for_crf
            .borrow_mut()
            .update_encoding_settings(settings);
    });
    let app_state_for_bitrate = Rc::clone(&app_state);
    main_window.on_target_bitrate_changed(move |value| {
        app_state_for_bitrate.borrow_mut().encoding_settings.target_bitrate_kbps =
            value.trim().parse().unwrap_or(0);
    });
    let weak_window_for_resolution = main_window.as_weak();
    let app_state_for_resolution = Rc::clone(&app_state);

    main_window.on_resolution_changed(move |value| {
        {
            let mut state = app_state_for_resolution.borrow_mut();
            let options = Resolution::available_for_height(state.video_info.as_ref().map(|info| info.height));
            let Some(resolution) = options.into_iter().find(|option| option.label() == Some(value.as_str())) else {
                return;
            };

            let mut settings = state.encoding_settings.clone();
            settings.resolution = resolution;

            state.update_encoding_settings(settings);
        }

        if let Some(window) = weak_window_for_resolution.upgrade() {
            update_output_resolution_ui(&window, &app_state_for_resolution);
        }
    });

    // --------------------------------------------------
    // Drag & Drop
    // --------------------------------------------------

    let weak_window = main_window.as_weak();
    let weak_window_for_timer = weak_window.clone();

    let app_state_for_drop = Rc::clone(&app_state);

    let drag_timer = Rc::new(Timer::default());

    main_window.window().on_winit_window_event(move |_, event| {
        if let Some(window) = weak_window.upgrade() {
            match event {
                winit::event::WindowEvent::HoveredFile(_) => {
                    window.set_is_dragging_file(true);

                    let weak_window = weak_window_for_timer.clone();

                    drag_timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
                        if let Some(window) = weak_window.upgrade() {
                            let is_inside = is_cursor_inside_drop_zone(&window);

                            window.set_drop_zone_hovered(is_inside);
                        }
                    });
                }

                winit::event::WindowEvent::HoveredFileCancelled => {
                    drag_timer.stop();

                    window.set_is_dragging_file(false);
                    window.set_drop_zone_hovered(false);
                }

                winit::event::WindowEvent::DroppedFile(path) => {
                    let is_inside = is_cursor_inside_drop_zone(&window);

                    drag_timer.stop();

                    window.set_is_dragging_file(false);
                    window.set_drop_zone_hovered(false);

                    if is_inside {
                        select_video(path, &app_state_for_drop, &window);
                    }
                }

                _ => {}
            }
        }

        EventResult::Propagate
    });

    // --------------------------------------------------
    // Обработчики выходного файла
    // --------------------------------------------------

    // Изменение имени выходного файла
    let weak_window_for_output_name = main_window.as_weak();
    let app_state_for_output_name = Rc::clone(&app_state);

    main_window.on_output_file_name_changed(move |new_name| {
        if let Some(settings) = app_state_for_output_name
            .borrow_mut()
            .output_settings
            .as_mut()
        {
            settings.file_name = new_name.to_string();
        }

        if let Some(window) = weak_window_for_output_name.upgrade() {
            update_output_path_ui(&window, &app_state_for_output_name);
        }
    });

    // Завершение редактирования имени
    let weak_window_for_finish = main_window.as_weak();
    let app_state_for_finish = Rc::clone(&app_state);

    main_window.on_output_file_name_editing_finished(move || {
        let updated_name = app_state_for_finish
            .borrow_mut()
            .finish_output_name_editing();

        if let Some(window) = weak_window_for_finish.upgrade() {
            if let Some(name) = updated_name {
                window.set_output_file_name(name.into());
            }

            update_output_path_ui(&window, &app_state_for_finish);
        }
    });

    // --------------------------------------------------
    // Выбор папки сохранения
    // --------------------------------------------------

    let weak_window_for_directory = main_window.as_weak();
    let app_state_for_directory = Rc::clone(&app_state);

    main_window.on_choose_output_directory(move || {
        let current_directory = { app_state_for_directory.borrow().output_directory.clone() };

        let mut dialog = rfd::FileDialog::new();

        if let Some(directory) = current_directory {
            dialog = dialog.set_directory(directory);
        }

        if let Some(directory) = dialog.pick_folder() {
            app_state_for_directory
                .borrow_mut()
                .set_output_directory(directory.clone());

            if let Some(window) = weak_window_for_directory.upgrade() {
                window.set_output_directory(directory.display().to_string().into());

                update_output_path_ui(&window, &app_state_for_directory);
            }
        }
    });

    // --------------------------------------------------
    // Выбор видео через диалог
    // --------------------------------------------------

    let weak_window_for_file = main_window.as_weak();
    let app_state_for_dialog = Rc::clone(&app_state);

    main_window.on_choose_file(move || {
        let file = rfd::FileDialog::new()
            .add_filter("Video", &["mp4", "mkv", "mov", "avi", "webm", "m4v"])
            .pick_file();

        if let Some(path) = file {
            if let Some(window) = weak_window_for_file.upgrade() {
                select_video(&path, &app_state_for_dialog, &window);
            }
        }
    });

    // --------------------------------------------------
    // Запуск сжатия
    // --------------------------------------------------

    let weak_window_for_start = main_window.as_weak();
    let app_state_for_start = Rc::clone(&app_state);
    let cancel_flag_for_start = Arc::clone(&cancel_flag);
    let cancel_flag_for_stop = Arc::clone(&cancel_flag);

    main_window.on_start_compression(move || {
        cancel_flag_for_start.store(false, Ordering::Relaxed);
        // Prepare FFmpeg arguments.
        let args_result = {
            let state = app_state_for_start.borrow();
            if !state.capabilities.supports(state.encoding_settings.encoder, state.encoding_settings.codec) {
                return;
            }

            let Some(video) = state.selected_video.as_ref() else {
                return;
            };

            let Some(video_info) = state.video_info.as_ref() else {
                return;
            };

            let Some(output_settings) = state.output_settings.as_ref() else {
                return;
            };

            let output_path = output_settings.full_path();

            // Do not overwrite an existing file.
            if output_path.exists() {
                if let Some(window) = weak_window_for_start.upgrade() {
                    window.set_compression_status("The destination file already exists".into());
                }

                return;
            }

            // Reject identical input and output paths.
            if video.path == output_path {
                if let Some(window) = weak_window_for_start.upgrade() {
                    window.set_compression_status("The input and output files are the same".into());
                }

                return;
            }

            ffmpeg::build_ffmpeg_args(
                &video.path,
                &output_path,
                video_info,
                &state.encoding_settings,
            ).map(|args| (args, output_path, state.encoding_settings.clone()))
        };

        let (args, output_path, settings) = match args_result {
            Ok(job) => job,
            Err(error) => {
                if let Some(window) = weak_window_for_start.upgrade() {
                    window.set_compression_status("Compression failed".into());
                    show_error_dialog("Compression error", &error);
                }

                return;
            }
        };

        // Read the duration before starting the worker thread.
        let duration = {
            app_state_for_start
                .borrow()
                .video_info
                .as_ref()
                .map(|info| info.duration)
                .unwrap_or(0.0)
        };

        // Обновляем интерфейс.
        if let Some(window) = weak_window_for_start.upgrade() {
            window.set_is_compressing(true);
            window.set_compression_progress(0.0);
            window.set_compression_status("Compressing...".into());
        }

        // Run FFmpeg in a worker thread.
        let weak_window = weak_window_for_start.clone();
        let cancel_flag = Arc::clone(&cancel_flag_for_start);

        std::thread::spawn(move || {
            let result = ffmpeg::job::run(args, &output_path, &settings, duration, cancel_flag, {
                let weak_window = weak_window.clone();

                move |progress| {
                    let weak_window = weak_window.clone();

                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(window) = weak_window.upgrade() {
                            window.set_compression_progress(progress);
                        }
                    });
                }
            });

            // Return the result to the UI thread.
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak_window.upgrade() {
                    window.set_is_compressing(false);

                    match result {
                        Ok(()) => {
                            window.set_compression_progress(100.0);
                            window.set_compression_status("Compression completed".into());
                        }
                        Err(ffmpeg::process::ProcessError::Cancelled) => {
                            window.set_compression_status("Compression cancelled".into());
                        }
                        Err(ffmpeg::process::ProcessError::Failed(error)) => {
                            eprintln!("Compression error:\n{}", error);
                            window.set_compression_status("Compression failed".into());
                            show_error_dialog("Compression error", &error);
                        }
                    }
                }
            });
        });
    });

    main_window.on_stop_compression(move || {
        cancel_flag_for_stop.store(true, Ordering::Relaxed);
    });
    // Wait for the native window before setting its icon and position.
    main_window.show()?;
    let weak_window = main_window.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(main_window) = weak_window.upgrade() else { return };
        let Ok(window) = main_window.window().winit_window().await else { return };
        let icon_size: u32 = include_str!(concat!(env!("OUT_DIR"), "/icon-size.txt"))
            .parse()
            .expect("Invalid generated icon size");
        let icon_pixels = include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba"));
        let icon = winit::window::Icon::from_rgba(icon_pixels.to_vec(), icon_size, icon_size)
            .expect("Invalid generated application icon");
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowExtWindows;
            window.set_taskbar_icon(Some(icon.clone()));
        }
        window.set_window_icon(Some(icon));

        if let Some(monitor) = window.current_monitor().or_else(|| window.primary_monitor()) {
            let origin = monitor.position();
            let screen = monitor.size();
            let size = window.outer_size();
            let x = origin.x as i64 + (screen.width as i64 - size.width as i64) / 2;
            let y = origin.y as i64 + (screen.height as i64 - size.height as i64) / 2;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x as i32, y as i32));
        }
    });

    // Запуск приложения
    main_window.run()
}


