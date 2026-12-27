use std::path::PathBuf;

use crate::output::OutputSettings;
use crate::ffmpeg::capabilities::Capabilities;
use crate::settings::{ContainerFormat, EncodingSettings, Resolution};
use crate::video::{VideoFile, VideoInfo};

#[derive(Debug, Default)]
pub struct AppState {
    pub selected_video: Option<VideoFile>,
    pub output_settings: Option<OutputSettings>,
    pub output_directory: Option<PathBuf>,
    pub video_info: Option<VideoInfo>,
    pub encoding_settings: EncodingSettings,
    pub capabilities: Capabilities,
}

impl AppState {
    pub fn select_video(&mut self, video: VideoFile) {
        self.video_info = None;

        let mut output_settings = OutputSettings::from_video(&video);

        if let Some(directory) = &self.output_directory {
            output_settings.directory = directory.clone();
        }

        // Применяем расширение выбранного контейнера
        output_settings.set_extension(self.container_extension());

        self.output_directory = Some(output_settings.directory.clone());
        self.output_settings = Some(output_settings);

        self.selected_video = Some(video);
    }

    pub fn set_output_directory(&mut self, directory: PathBuf) {
        self.output_directory = Some(directory.clone());

        if let Some(settings) = self.output_settings.as_mut() {
            settings.directory = directory;
        }
    }

    pub fn finish_output_name_editing(&mut self) -> Option<String> {
        let output_settings = self.output_settings.as_mut()?;

        if output_settings.file_name.trim().is_empty() {
            let video = self.selected_video.as_ref()?;
            let default_settings = OutputSettings::from_video(video);

            output_settings.file_name = default_settings.file_name;
        }

        Some(output_settings.file_name.clone())
    }

    pub fn set_video_info(&mut self, info: VideoInfo) {
        if !Resolution::available_for_height(Some(info.height))
            .contains(&self.encoding_settings.resolution)
        {
            self.encoding_settings.resolution = Resolution::Original;
        }
        self.video_info = Some(info);
    }

    pub fn get_output_dimensions(&self) -> Option<(u32, u32)> {
        let video_info = self.video_info.as_ref()?;

        self.encoding_settings
            .resolution
            .calculate_dimensions(video_info.width, video_info.height)
    }

    pub fn update_encoding_settings(&mut self, mut settings: EncodingSettings) {
        settings.normalize();

        // Проверяем, подходит ли текущий пресет новому кодировщику.
        let available_presets = settings.available_presets();

        if !available_presets.contains(&settings.preset.as_str()) {
            settings.preset = settings.default_preset().to_string();
        }

        self.encoding_settings = settings;

        // Обновляем расширение выходного файла.
        let extension = self.container_extension();

        if let Some(output_settings) = self.output_settings.as_mut() {
            output_settings.set_extension(extension);
        }
    }

    fn container_extension(&self) -> String {
        match self.encoding_settings.container {
            ContainerFormat::Mp4 => "mp4",
            ContainerFormat::Mkv => "mkv",
        }
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::AppState;
    use crate::settings::Resolution;
    use crate::video::VideoInfo;

    #[test]
    fn selecting_smaller_video_resets_unsupported_resolution() {
        let mut state = AppState::default();
        state.encoding_settings.resolution = Resolution::Preset(1080);
        state.set_video_info(VideoInfo {
            width: 1280,
            height: 720,
            duration: 60.0,
            codec: "h264".to_string(),
            fps: 30.0,
            size: 10_000_000,
        });
        assert_eq!(state.encoding_settings.resolution, Resolution::Original);
    }

    #[test]
    fn app_state_calculates_output_dimensions() {
        let mut state = AppState::default();

        state.set_video_info(VideoInfo {
            width: 1920,
            height: 1080,
            duration: 60.0,
            codec: "h264".to_string(),
            fps: 30.0,
            size: 10_000_000,
        });

        assert_eq!(state.get_output_dimensions(), Some((1920, 1080)));

        state.encoding_settings.resolution = Resolution::Preset(720);

        assert_eq!(state.get_output_dimensions(), Some((1280, 720)));

        state.encoding_settings.resolution = Resolution::Preset(480);

        assert_eq!(state.get_output_dimensions(), Some((854, 480)));
    }

    #[test]
    fn app_state_returns_none_without_video_info() {
        let state = AppState::default();

        assert_eq!(state.get_output_dimensions(), None);
    }
}
