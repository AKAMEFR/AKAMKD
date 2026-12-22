use std::path::PathBuf;

use akamkd_core::config::Installed;
use akamkd_core::paths::Place;

use crate::script_hook::Script;

#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// Frame generation is on: the script hook reads the title's camera for it.
    pub frame_generation: bool,
    pub asi: Option<Place>,
    pub discord: Option<crate::presence::Show>,
    pub script: Option<Script>,
    pub benchmark_session: Option<Place>,
    pub geometry_probe: Option<Place>,
    pub geometry_probe_verify_candidates: bool,
}

#[derive(Debug)]
pub struct SessionView {
    pub session_id: String,
    pub route_path: PathBuf,
    pub last_run: u64,
}

static SETTINGS: Installed<Settings> = Installed::new();

pub fn install(settings: Settings, title: akamkd_game::settings::Settings) {
    akamkd_game::settings::install(title);
    akamkd_loader::install(akamkd_loader::ImageServices {
        register_tls: settings.asi.as_ref().is_some_and(|path| !path.as_os_str().is_empty()),
        thread_attached: akamkd_game::table_copies::lane_taken,
        thread_detached: akamkd_game::table_copies::lane_given,
        access_fault: akamkd_game::access_fault,
        watchdog: akamkd_game::watchdog::reason,
        script_state: crate::script_hook::at_fault,
    });
    SETTINGS.install(settings);
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_install(Settings::default)
}
