mod native_jobs;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use akamkd_core::bench_stats::{Segment, Summary};
use akamkd_core::diagnostics::StartupStep;
use akamkd_core::hud::Level;
use akamkd_gpu::hud::{Report, Results, ResultsExport, ResultsSettings, SystemInfo};
use akamkd_game::{frame_rate, resolution::{self, Fsr4Preset, Scaling, Upscaler}};
use akamkd_game::graphics_settings::{Graphics, Quality};
use akamkd_runtime::script_hook::{BenchmarkResults, BenchmarkResultsHooks};

use crate::benchmark::provenance::MenuGraphics;
use crate::benchmark::{CacheState, measured_hud_levels, shader_object_cache_label};

struct ShownBenchmark {
    run_id: String,
    summary: Option<Summary>,
    hud_level: Option<Level>,
    graphics: MenuGraphics,
}

struct BenchmarkReports {
    shown: Option<ShownBenchmark>,
    previous: BTreeMap<Level, (MenuGraphics, Summary)>,
}

static BENCHMARK_REPORTS: Mutex<BenchmarkReports> = Mutex::new(BenchmarkReports {
    shown: None,
    previous: BTreeMap::new(),
});

impl BenchmarkReports {
    fn finish(&mut self, run_id: &str, export: ResultsExport) {
        if let Some(shown) = self.shown.take_if(|shown| shown.run_id == run_id)
            && export == ResultsExport::Saved
            && let (Some(level), Some(summary)) = (shown.hud_level, shown.summary)
        {
            self.previous.insert(level, (shown.graphics, summary));
        }
    }

    fn comparable(&self, hud_level: Option<Level>, graphics: &MenuGraphics) -> Option<Summary> {
        let (prior, summary) = self.previous.get(&hud_level?)?;
        (graphics == prior).then(|| summary.clone())
    }
}

fn stable_hud_level(changes: &[(u64, Level)], start: u64, end: u64) -> Option<Level> {
    let levels = measured_hud_levels(changes, start, end);
    match levels.as_slice() {
        [level] => Some(level.level),
        _ => None,
    }
}

/// The level the HUD held through the measured window, from the history frozen with the run.
fn results_hud_level(results: &BenchmarkResults) -> Option<Level> {
    let window = results.windows.iter().find(|window| window.segment == Segment::Measured)?;
    stable_hud_level(&results.hud_changes, window.start_ns, window.end_ns)
}

fn show_benchmark_results(results: BenchmarkResults) -> Report {
    let mut system = SystemInfo::default();
    let mut settings = ResultsSettings::default();
    if let Some(source) = crate::run::session::results_system(&results.run_id) {
        let shader_object_cache = source.shader_object_cache.as_ref().map(shader_object_cache_label);
        system = SystemInfo {
            cpu: source.cpu,
            gpu: source.gpu,
            driver: source.driver,
            kernel: source.kernel_release,
        };
        settings = ResultsSettings {
            render_extent: source.render_extent_px,
            output_extent: source.output_extent_px,
            upscaler: source.upscaler,
            frame_generation: source.frame_generation,
            shader_object_cache,
            cache: source.cache.map(|state| match state {
                CacheState::Cold => "Cold".into(),
                CacheState::Warm => "Warm".into(),
            }),
        };
    }
    let mut reports = BENCHMARK_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    let hud_level = results_hud_level(&results);
    let graphics = MenuGraphics::current();
    let report = Report::new(Results {
        run_id: results.run_id.clone(),
        rush_hour: results.rush_hour,
        origin: results.origin,
        samples: results.samples,
        windows: results.windows,
        previous: reports.comparable(hud_level, &graphics),
        system,
        settings,
        timestamp: None,
    });
    reports.shown = Some(ShownBenchmark {
        run_id: results.run_id,
        summary: report.summary().cloned(),
        hud_level,
        graphics,
    });
    report
}

fn update_benchmark_results_export(run_id: &str, export: ResultsExport) {
    BENCHMARK_REPORTS.lock().unwrap_or_else(|e| e.into_inner()).finish(run_id, export);
}

#[derive(Clone, Copy)]
pub enum Mode {
    Bind { imports: bool },
    Execute { play: bool },
}

fn check_cpu_features_with(has_avx2: bool) -> Result<()> {
    if has_avx2 {
        return Ok(());
    }
    anyhow::bail!("this CPU does not support AVX2, which Xbox Series titles require");
}

fn check_cpu_features() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let has_avx2 = true;
    check_cpu_features_with(has_avx2)
}

fn attach_fsr(preset: Option<Fsr4Preset>, menu: bool) -> Option<Fsr4Preset> {
    if preset.is_none() && !menu {
        return None;
    }
    let settings = crate::settings::get();
    akamkd_hle::modules::fidelityfx::set_prefer_fsr3(
        settings.display.upscaler == akamkd_game::resolution::Upscaler::Fsr3,
    );
    let dir = settings.paths.fsr4();
    if preset.is_none() {
        akamkd_hle::modules::fidelityfx::defer_attach();
    }
    match akamkd_hle::modules::fidelityfx::ask(&dir) {
        Ok(what) => {
            println!("fsr4: {what}{}", if preset.is_some() { "" } else { " (ready for the menu to switch to)" });
            preset
        }
        Err(why) => {
            if preset.is_some() {
                println!("fsr4: {why}: the title's own upscaler runs");
            }
            None
        }
    }
}

/// The display the benchmark reports: the output the patches applied (the title's own default when
/// they refused), its render extent and the upscaler that is really in place.
struct DisplayReport {
    output: [u32; 2],
    render: [u32; 2],
    upscaler: String,
}

fn display_report(
    applied_output: Option<(u32, u32)>,
    scaling: Scaling,
    display: &crate::settings::Display,
) -> DisplayReport {
    let output = applied_output.unwrap_or_else(resolution::default_output);
    DisplayReport {
        output: output.into(),
        render: scaling.extent(output).into(),
        upscaler: crate::benchmark::provenance::upscaler_name(display, scaling.external),
    }
}

static DEPTH_OF_FIELD_DISABLED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub fn depth_of_field_active() -> bool {
    DEPTH_OF_FIELD_DISABLED.get().is_none()
}

fn finish_play() {
    akamkd_linux::crash::external::stage(akamkd_linux::crash::external::Stage::Exiting);
    akamkd_runtime::mods::shutdown();
    akamkd_gpu::external::clear_pre_upscale_hooks();
    akamkd_gpu::light::flush();
    crate::akamkd_menu::config::flush_hud_press();
    let generated = akamkd_gpu::vk::dlssg::generated_frames();
    if generated > 0 || !matches!(crate::settings::get().display.frame_generation, crate::settings::FrameGeneration::Off | crate::settings::FrameGeneration::Fsr) {
        tracing::info!(generated, "Frame generation: generated frames accepted for presentation");
        crate::run::channel::play_frame_generation(generated > 0);
    }
}

/// Whether this is a downtown or flight route run, which loads no mods.
fn route_run() -> bool {
    matches!(
        akamkd_runtime::settings::settings().script.as_ref().map(|s| &s.route),
        Some(akamkd_runtime::route::Route::RushHour | akamkd_runtime::route::Route::Downtown | akamkd_runtime::route::Route::Flight(_))
    )
}

struct Discovery<'a> {
    exe: &'a Path,
    bytes: Vec<u8>,
    hash: String,
    selection: Option<akamkd_gpu::vk::context::Selection>,
    fsr_files: bool,
    route: bool,
    mode: Mode,
}

struct LaunchPlan<'a> {
    exe: &'a Path,
    hash: String,
    build: Option<akamkd_game::SupportedBuild>,
    display: DisplayPlan,
    graphics: GraphicsPlan,
    memory: MemoryPlan,
    patches: PatchPlan,
    services: ServicePlan,
}

struct DisplayPlan {
    scaling: Scaling,
    interval_ms: Option<f64>,
    output: Option<(u32, u32)>,
    menu: Option<crate::akamkd_menu::BootAppliedState>,
    shared: bool,
    xess: bool,
}

struct GraphicsPlan {
    selection: Option<akamkd_gpu::vk::context::Selection>,
    settings: &'static Graphics,
    sun: crate::shadows::Preset,
}

struct MemoryPlan {
    local_vram_mib: Option<u64>,
    integrated: bool,
    heavy_graphics: bool,
    series_s: bool,
    series_s_heavy_graphics: bool,
    workers: Option<usize>,
    decoded_store_gib: Option<u64>,
}

struct PatchPlan {
    recording: akamkd_game::recording_threads::Plan,
    tall: bool,
    shadows: akamkd_gpu::d3d12x::pro_shadows::Passes,
    small_light_occlusion: bool,
}

struct ServicePlan {
    mode: Mode,
    saves: PathBuf,
    route: bool,
    rr_dir: Option<PathBuf>,
    require_rr: bool,
}

struct Prepared {
    graphics: akamkd_gpu::frame::Active,
    title: akamkd_loader::NativeTitle,
    services: ServicePlan,
}

fn startup_error<E>(step: StartupStep) -> impl FnOnce(&E) {
    move |_| {
        if let Some(channel) = crate::CHANNEL.get() {
            channel.send(&crate::run::channel::Message::StartupError { step });
        }
    }
}

pub fn run(exe: &Path, mode: Mode) -> Result<()> {
    let discovery = discover(exe, mode)?;
    let (plan, bytes) = resolve(discovery).inspect_err(startup_error(StartupStep::TitleSettings))?;
    match prepare(plan, bytes)? {
        Some(session) => play(session),
        None => Ok(()),
    }
}

fn discover(exe: &Path, mode: Mode) -> Result<Discovery<'_>> {
    let settings = crate::settings::get();
    let execute = matches!(mode, Mode::Execute { .. });
    let route = execute && route_run();
    let bytes = std::fs::read(exe).with_context(|| format!("reading {}", exe.display())).inspect_err(startup_error(StartupStep::Executable))?;
    let hash = blake3::hash(&bytes).to_hex().to_string();
    // A pool view's hole is allocated in the title's cgroup while dumped, and the OOM cuts the core.
    if !settings.dev.dump_shared
        && let Err(why) = akamkd_linux::crash::leave_shared_memory_out_of_cores()
    {
        tracing::warn!("core dumps keep shared memory: {why}");
    }
    if execute {
        check_cpu_features().inspect_err(startup_error(StartupStep::Cpu))?;
        akamkd_linux::wait::supported().map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::ThreadWait))?;
        // Before the network is cut, so programs started for mods can be given it.
        if let Some(folder) = settings.title.mods.as_deref()
            && !route
        {
            akamkd_runtime::mods::start_programs(folder);
        }
        akamkd_win32::steam_overlay::keep_sockets_on_host();
        // Must run before any thread starts.
        let network = akamkd_linux::net::isolate_loopback_only().map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::Network))?;
        if network == akamkd_linux::net::NetworkIsolation::SocketsRefused {
            tracing::info!("this host keeps programs from a network of their own; the title's network sockets are refused instead");
        }
        // Timer slack and nice are set before any thread spawns so every thread inherits them.
        akamkd_hle::runtime::use_console_timers();
        if let Some(dir) = settings.dev.frame_work.as_ref() {
            anyhow::ensure!(route, "frame work recording requires a benchmark route");
            #[cfg(feature = "frame-work")]
            akamkd_gpu::d3d12x::work::start(dir.as_ref(), settings.dev.frame_work_at.as_deref().unwrap_or("60"), settings.dev.frame_work_images)
                .map_err(anyhow::Error::msg)?;
            #[cfg(not(feature = "frame-work"))]
            anyhow::bail!("recording frame work to {} needs the frame-work feature", dir.as_ref().display());
        }
        akamkd_gpu::d3d12x::draw_probe::start(settings.dev.draw_probe.clone().map(Into::into));
    }
    crate::logging::start_writer();
    if execute {
        akamkd_win32::window::connect_display().map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::Display))?;
    }
    let fsr_files = execute && settings.paths.fsr4().join(akamkd_hle::modules::fidelityfx::DLL).is_file();
    let selection = execute.then(akamkd_gpu::vk::VkContext::select).transpose().inspect_err(startup_error(StartupStep::Adapter))?;
    Ok(Discovery { exe, bytes, hash, selection, fsr_files, route, mode })
}

fn resolve(discovery: Discovery<'_>) -> Result<(LaunchPlan<'_>, Vec<u8>)> {
    let Discovery { exe, bytes, hash, selection, fsr_files, route, mode } = discovery;
    let settings = crate::settings::get();
    let execute = matches!(mode, Mode::Execute { .. });
    let build = akamkd_game::identify(&hash);
    let display = &settings.display;
    let saves = settings.paths.saves.to_path_buf();
    let shared = execute && settings.live_upscaling() && fsr_files;
    let xess = execute && display.upscaler == Upscaler::Xess;
    let with_menu = execute && crate::akamkd_menu::enabled();
    let scaling = display.scaling(with_menu);
    let menu = with_menu.then(|| {
        let available = Scaling { external: scaling.external.filter(|_| fsr_files || xess), ..scaling };
        crate::akamkd_menu::resolve_output(&saves, fsr_files, shared, available)
    });
    let output = match menu {
        Some(st) => st.sized.then_some((st.rx, st.ry)),
        None if execute => resolution::asked_output(),
        None => None,
    };
    let graphics = &settings.graphics;
    let adapter = selection.as_ref().and_then(|s| s.adapter());
    let memory = MemoryPlan {
        local_vram_mib: adapter.as_ref().map(|a| a.local_vram_mib),
        integrated: adapter.is_some_and(|a| a.integrated),
        heavy_graphics: graphics.needs_larger_pools(),
        series_s: settings.title.console == akamkd_gpu::console::Console::SeriesS,
        series_s_heavy_graphics: graphics.exceeds_series_s(),
        workers: settings.dev.streaming_budget.map(|w| w.get() as usize),
        decoded_store_gib: settings.dev.decoded_store_gib.map(|g| u64::from(g.get())),
    };
    let patches = PatchPlan {
        recording: resolve_recording_plan(settings, crate::settings::decided(), execute),
        tall: build.is_some() && menu.is_none() && output.is_some_and(resolution::native_tall),
        shadows: settings.rt_shadow_passes(),
        small_light_occlusion: settings.dev.small_light_occlusion,
    };
    let rr_dir = (execute && settings.amd_ray_regeneration()).then(|| settings.paths.ray_regeneration());
    let require_rr = execute && display.ray_regeneration && settings.dev.script.benchmark_flight.is_some();
    if require_rr && rr_dir.is_none() {
        anyhow::bail!("AMD Ray Regeneration unavailable for this benchmark");
    }
    let plan = LaunchPlan {
        exe, hash, build,
        display: DisplayPlan { output, menu, scaling, shared, xess, interval_ms: frame_rate::asked_interval_ms() },
        graphics: GraphicsPlan { selection, settings: graphics, sun: crate::shadows::Preset::from_graphics(graphics) },
        memory, patches,
        services: ServicePlan { mode, saves, route, rr_dir, require_rr },
    };
    Ok((plan, bytes))
}

fn resolve_recording_plan(
    settings: &crate::settings::Settings,
    decided: &crate::settings::Decided,
    execute: bool,
) -> akamkd_game::recording_threads::Plan {
    if decided.recording_stock_fallback {
        if execute {
            tracing::warn!("recording threads: unsupported title build, keeping stock 5 threads");
        }
        return akamkd_game::recording_threads::Plan::Stock;
    }
    akamkd_game::recording_threads::Plan::resolve(
        settings.experiments.recording_threads.0 as usize,
        settings.experiments.recording_async_compute,
        execute && decided.lighting_first.is_on(),
    )
}

fn prepare(plan: LaunchPlan<'_>, bytes: Vec<u8>) -> Result<Option<Prepared>> {
    let exe = plan.exe;
    let settings = crate::settings::get();
    let display = &settings.display;
    let execute = matches!(plan.services.mode, Mode::Execute { .. });
    let hash = &plan.hash;
    let label = plan.build.map_or("unknown", |build| build.label());
    println!("build          {label} ({hash})");
    let saves = &plan.services.saves;
    let data_subdir = |sub: String| -> Result<std::path::PathBuf> {
        let dir = saves.join(sub);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display())).inspect_err(startup_error(StartupStep::Storage))?;
        Ok(dir)
    };
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    let title = akamkd_hle::runtime::Title::from_dir(title_dir);
    let storage = data_subdir(format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    akamkd_hle::modules::files::mount_at('G', title_dir);
    let temp = data_subdir(format!("{:08X}/temp", title.id))?;
    akamkd_hle::modules::files::mount_at('T', &temp);
    if execute {
        akamkd_loader::log_crashes_to(temp.with_file_name("crashes.log"))
            .map_err(anyhow::Error::msg)?;
        akamkd_win32::psm::hold_instance(&temp.with_file_name("instance.lock"))
            .map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::Instance))?;
        akamkd_win32::psm::after_suspend(finish_play);
        akamkd_win32::psm::end_on_signals().map_err(anyhow::Error::msg)?;
        let run = &settings.run;
        let smart = run.precompile == crate::settings::Precompile::Smart && !plan.services.route;
        akamkd_gpu::d3d12x::warm_objects(run.warm_objects, smart.then(|| title_dir.to_owned()));
    }
    if execute && let Some(set) = &settings.dev.title_set {
        let shadow = settings.paths.cache.join(format!("{:08X}/title-set", title.id));
        akamkd_hle::modules::title_set::setup(set, &storage, &shadow);
    }
    akamkd_hle::runtime::set_title(akamkd_hle::runtime::Title { storage, ..title });
    if execute && let Some(path) = &settings.dev.audio_capture {
        akamkd_hle::modules::audio::capture::start(path.to_path_buf());
    }
    println!("console        {}", akamkd_hle::console::current().name());

    let DisplayPlan { xess, shared, .. } = plan.display;
    akamkd_hle::modules::fidelityfx::models::choose(display.fsr4_model);
    akamkd_hle::modules::fidelityfx::set_sharpness(display.fsr_sharpness);
    if plan.services.rr_dir.is_some() {
        akamkd_gpu::external::want_fp8();
    }
    if shared {
        akamkd_hle::modules::fidelityfx::enable_switching(
            display.upscaler, display.upscaler_quality,
            settings.dlss_files(akamkd_gpu::settings::settings().ngx.is_some()),
            settings.verified_xess().then(|| settings.paths.xess()),
        ).map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::Upscaler))?;
    }
    let fsr4 = if xess && !shared {
        akamkd_hle::modules::fidelityfx::xess::ask(&settings.paths.xess(), &settings.paths.fsr4(), display.upscaler_quality)
            .map_err(anyhow::Error::msg).inspect_err(startup_error(StartupStep::Upscaler))?;
        Some(display.upscaler_quality)
    } else if execute {
        attach_fsr(plan.display.scaling.external, plan.display.menu.is_some())
    } else {
        None
    };
    if let Some(selection) = plan.graphics.selection {
        if let Some(adapter) = selection.adapter().filter(|adapter| adapter.integrated) {
            crate::shared_memory::start(&adapter);
        }
        selection.activate();
        if akamkd_hle::modules::bvh_builder::enable_if_supported() {
            println!("ray tracing    host acceleration structures (XboxBvhBuilder.dll replaced)");
        } else {
            println!("ray tracing    the console's BVH, built by the title's XboxBvhBuilder.dll");
        }
    }
    let title = bind(exe, bytes, plan.services.mode).inspect_err(startup_error(StartupStep::TitleLoad))?;
    if !execute {
        return Ok(None);
    }
    let base = title.main.image_base as usize;
    let size = title.main.info.size_of_image as usize;
    let mapped = Mapped { base, size };
    let verified = plan.build.map(|build| build.verify(&mapped)).transpose()
        .map_err(|refused| anyhow::anyhow!("the hook table does not fit the mapped image: {refused}"))?;
    let hooks = verified.map(akamkd_game::hooks::VerifiedHooks::get);
    let gate_hooks = if let Some(hooks) = hooks {
        if let Some(beat) = hooks.frame_heartbeat {
            let heartbeat = unsafe { std::mem::transmute::<usize, extern "win64" fn()>(base + beat.rva) };
            akamkd_gpu::d3d12x::on_urgent_compile(heartbeat);
        }
        Some((
            hooks,
            hooks
                .gate_store
                .ok_or_else(|| anyhow::anyhow!("the hook table of this build holds no gate store"))?,
            hooks
                .bvh
                .ok_or_else(|| anyhow::anyhow!("the hook table of this build holds no structure arena"))?,
        ))
    } else {
        None
    };
    unsafe { plan.patches.recording.install(verified, base, size) }.map_err(anyhow::Error::msg)?;
    let dev = &settings.dev;
    let decided = crate::settings::decided();
    if let Some(workers) = plan.memory.workers {
        akamkd_hle::modules::dstorage::set_budget(workers);
        println!("streaming      at most {workers} workers unpack while the title simulates (dev.streaming_budget)");
    }
    if dev.fast_bcpack {
        akamkd_hle::modules::dstorage::use_fast_bcpack(true);
        println!("streaming      BCPack unpacked with fast-bcpack (dev.fast_bcpack)");
    }
    if decided.shadow_batch.is_on() {
        akamkd_gpu::d3d12x::enable_shadow_batch();
    }
    if let Some(gib) = plan.memory.decoded_store_gib {
        let dir = settings.paths.cache.join("decoded");
        akamkd_hle::modules::dstorage::open_decoded_store(dir.clone(), u64::from(gib) << 30);
        println!("streaming      unpacked textures kept in {} up to {gib} GiB (dev.decoded_store_gib)", dir.display());
    }
    if let Some(checked) = verified {
        unsafe { crate::stream_pager::startup::install(checked, &mapped, base, dev.pager_drift, plan.memory.integrated) }?;
    } else if dev.pager_drift != crate::settings::PagerDrift::Off {
        return Err(akamkd_game::hooks::HookError::UnknownBuild { blake3: plan.hash }.into());
    }
    if let Some(hooks) = hooks {
        // SAFETY: the original executable is the retail build these offsets were checked
        // on; the image is bound and no title thread runs yet.
        match unsafe {
            akamkd_game::prompts::hook::install(
                &akamkd_game::rico_image(base, &title.main.info),
                hooks.key_prompts,
            )
        } {
            Ok(()) => println!("prompts        RICO key caps: hook placed"),
            Err(refused) => println!("prompts        controller pictures: {refused}"),
        }
    } else {
        println!("prompts        controller pictures: RICO's key caps need the retail build");
    }
    akamkd_hle::require_unified_memory();
    match hooks.and_then(|h| h.mips.as_ref()) {
        // SAFETY: the supported image is mapped, `for_build` found the table's bytes in it
        // (after `finish`'s and the prompts hook's writes, which touch none of them), and no
        // title thread has run yet.
        Some(m) => match unsafe { crate::mips::install(base, m, akamkd_gpu::streamed::start, || {
            use crate::akamkd_menu::config;
            (!config::picked_lod_scale()).then(config::lod_scale)
        }) } {
            Ok(sites) => println!("streamed       the mips group placed: {sites} sites"),
            Err(crate::mips::NotPlaced::Refused(why)) => {
                println!("streamed       the mips group is not placed: {why}")
            }
            Err(crate::mips::NotPlaced::LeftIn(why)) => {
                anyhow::bail!("the mips group is left in part in the title's code: {why}")
            }
        },
        None => println!("streamed       the mips group is not placed: the hook table of this build holds none (the retail build has it)"),
    }
    let interval = plan.display.interval_ms;
    let rate = interval.map(frame_rate::title_rate);
    let done = unsafe { frame_rate::apply(base, size, rate, &frame_rate::SITES) };
    if let (Some(ms), Some(rate)) = (interval, rate) {
        let patched = done
            .iter()
            .filter(|d| **d == frame_rate::Patched::Done)
            .count();
        println!(
            "frame rate: our clock {ms} ms; the title's rate {rate} ({patched} of {} reads of its setting patched; it asks for {} us at 60 Hz)",
            done.len(),
            frame_rate::title_interval_us(rate, false)
        );
    }
    if hooks.is_some() {
        // SAFETY: the supported image is mapped and its entry point has not run.
        unsafe { akamkd_game::pad_effects::install_asked(base, size) };
        unsafe { akamkd_game::haptics::install_asked(base, size) };
        // SAFETY: as above.
        if let Err(left) = unsafe { akamkd_game::first_person::apply_asked(base, size) } {
            anyhow::bail!("first person: a failed write left the title's code patched or writable: {left}");
        }
        if settings.display.hdr {
            // SAFETY: as above.
            unsafe { akamkd_game::hdr_calibration::install(base, size) };
        }
        // SAFETY: as above.
        unsafe { akamkd_game::phone_exposure::install(base, size) };
        if let Err(left) = unsafe { akamkd_game::first_person::apply_view_key(base, size) } {
            anyhow::bail!("camera key: a failed write left the title's code patched or writable: {left}");
        }
    }
    let output = plan.display.output;
    let minimum = plan.memory.heavy_graphics.then(akamkd_game::pool_sizes::high_graphics_minimum);
    unsafe { akamkd_game::transient_pages::install(base, size) }?;
    let applied = match (plan.display.menu, output) {
        (Some(st), Some((w, h))) if st.use_vi_ultrawide => akamkd_game::ultrawide::apply_boot_patches(
            base, w, h, st.aspect_override, f64::from(st.hud_scale), st.native_pool, minimum,
        ),
        (None, Some((w, h))) if plan.patches.tall => {
            let native = fsr4.is_none_or(|preset| preset == Fsr4Preset::NativeAA);
            akamkd_game::ultrawide::apply_boot_patches(base, w, h, None, 1.0, native, minimum)
        }
        _ => None,
    }.unwrap_or_else(|| unsafe { resolution::apply_asked(base, size, output, plan.memory.series_s) });
    let ultrawide = applied.ultrawide();
    let applied_output = applied.size;
    unsafe { akamkd_game::resolution::apply_even_render_size(base, size, applied_output) };
    let prepare_fsr = shared || (!xess && akamkd_hle::modules::fidelityfx::serving());
    let selected = unsafe { resolution::apply_upscaler(base, size, fsr4, display.upscaler, prepare_fsr) };
    let fsr4_applied = selected && fsr4.is_some();
    if xess && !fsr4_applied {
        anyhow::bail!("XeSS: could not enable the title upscaler interface");
    }
    let own_scale = plan.display.scaling.own.filter(|&scale| unsafe {
        resolution::apply_scale(base, size, scale, plan.display.menu.is_some())
    });
    let scaling = Scaling { external: fsr4.filter(|_| fsr4_applied), own: own_scale };
    let report = display_report(applied_output, scaling, &settings.display);
    let output = (report.output[0], report.output[1]);
    let renderer = crate::frame_input::session(
        akamkd_gpu::frame::DisplayState { listed_wide: applied.listed_wide, interval_ms: interval },
        scaling, display.upscaler, output,
    ).begin().context("a renderer is already active").inspect_err(startup_error(StartupStep::Renderer))?;
    let boot_render = scaling.reserve(output, plan.display.menu.is_some());
    let render = if shared && fsr4_applied {
        Some(output)
    } else {
        boot_render
    };
    let MemoryPlan { local_vram_mib, integrated, heavy_graphics, series_s, series_s_heavy_graphics, .. } = plan.memory;
    let slot2_hooks = hooks.and_then(|h| h.slot2.as_ref());
    let pools = (!ultrawide).then(|| akamkd_game::pool_sizes::BootSizing {
        output, render, boot_render, heavy_graphics, series_s_heavy_graphics, series_s,
    }.plan());
    let needs_64bit_pool2 = pools.as_ref().is_some_and(|p| p.requires_demand());
    let (use_slot2, slot2_reason) = if needs_64bit_pool2 && decided.slot2_demand.on.is_none() && slot2_hooks.is_some() {
        (true, "auto: pool 2 needs >4 GiB (64-bit demand heap)")
    } else {
        crate::settings::slot2_demand(
            &decided.slot2_demand,
            local_vram_mib,
            integrated,
            slot2_hooks.is_some(),
        )
    };
    let slot2_active = use_slot2 && slot2_hooks.is_some();
    let capacity = pools.map(|p| unsafe { p.apply(base, size, slot2_active) }).transpose()?;
    if slot2_active {
        unsafe { akamkd_game::pool_sizes::add_slot2_room(base, size) };
    }
    if let Some(menu) = plan.display.menu {
        crate::akamkd_menu::install(base, menu, applied, scaling, capacity);
    } else {
        crate::akamkd_menu::install_graphics(base);
    }
    // AKAMKD's own pause menu adds its Exit Game row; the title's is shown only without it.
    let native_exit = plan.display.menu.is_none();
    // SAFETY: the image is mapped and relocated, and nothing of it has run yet.
    match unsafe { akamkd_game::native_pause::install(base, size, native_exit, exit_game) } {
        akamkd_game::native_pause::Outcome::Placed if native_exit => println!("pause menu     Exit Game ends the title"),
        akamkd_game::native_pause::Outcome::Placed => {}
        refused => tracing::warn!(?refused, "pause menu: the title's Exit Game is left as it is"),
    }
    let graphics = plan.graphics.settings;
    unsafe {
        akamkd_game::job_workers::install(base, size);
        akamkd_game::x3d_fixes::install(base, size);
        akamkd_game::watchdog::apply_asked(base, size);
        akamkd_game::weather::apply(base, size);
        akamkd_game::cull_area::apply(base, size);
        akamkd_game::entity_components::install(base, size);
        akamkd_game::console_preset::apply(base, size, graphics.preset.key());
    }
    let sun = plan.graphics.sun;
    let preset = Graphics::preset_values(graphics.preset);
    let mut launch = graphics.clone();
    launch.sharpen_enabled = graphics.sharpen_enabled.or(preset.sharpen_enabled);
    if display.title_gi_off() {
        let own = graphics
            .global_illumination_quality
            .or(preset.global_illumination_quality)
            .unwrap_or(Quality::Medium);
        crate::akamkd_menu::engine::launch_without_gi(own as u32);
        launch.global_illumination_quality = Some(Quality::Low);
    }
    let mut fields = launch.fields();
    // Let the first render targets use the requested AA. A later change in SettingsManager::set
    // rebuilds them while the first set can still be resident. Keep the menu's live check as fallback.
    if display.anti_aliasing.is_some() {
        fields.push(akamkd_game::graphics_settings::taa(crate::akamkd_menu::config::title_taa_mode()));
    }
    if let Some(sites) = hooks.and_then(|h| h.shadows) {
        if sun.needs_hooks() {
            // SAFETY: all retail sites were verified before starting title threads.
            unsafe { crate::shadows::place(base, sites, sun) }
                .map_err(|why| anyhow::anyhow!("could not install directional shadows: {why}"))?;
        }
        sun.map_fields(&mut fields);
        tracing::info!(?sun, "directional shadows at startup");
    } else if sun.needs_hooks() {
        tracing::warn!("enhanced directional shadows require the verified retail build");
    }
    let text = match graphics.fields().len() {
        0 => format!("graphics: {:?} preset", graphics.preset),
        n => format!("graphics: {:?} preset, custom ({n} settings set over it)", graphics.preset),
    };
    tracing::info!("{text}");
    println!("{text}");
    // SAFETY: the image stays mapped and nothing of it has run yet.
    unsafe { akamkd_game::graphics_settings::apply(base, size, fields) };
    if plan.patches.small_light_occlusion {
        unsafe { crate::shadows::small_light_occlusion(base, size)? };
    }
    let shadows = plan.patches.shadows;
    shadows.configure();
    if shadows.local {
        // SAFETY: as above.
        unsafe { akamkd_game::rt_local_shadows::apply(base, size, akamkd_gpu::rt_shadow_unpack::record_for_hook, shadows.hair()) };
    }
    // SAFETY: the image stays mapped for the process.
    unsafe {
        akamkd_game::script_heap::explain_faults(
            base,
            size,
            akamkd_gpu::um::tell_now,
            akamkd_gpu::title_memory_off_limits,
        );
        akamkd_game::model_lists::explain_faults(
            base,
            size,
            akamkd_gpu::um::tell_now,
            akamkd_hle::modules::title_memory,
            akamkd_gpu::title_memory_off_limits,
        );
        akamkd_game::vehicle_pool::watch(base, size, akamkd_gpu::title_memory_off_limits);
        akamkd_game::at_pool::watch(base, size);
    }
    if akamkd_runtime::settings::settings()
        .benchmark_session
        .is_some()
    {
        akamkd_runtime::script_hook::install_benchmark_results_hooks(BenchmarkResultsHooks {
            show: show_benchmark_results,
            update_export: update_benchmark_results_export,
            before_exit: crate::run::channel::await_benchmark_exports,
        })
        .map_err(|_installed| anyhow::anyhow!("benchmark results hooks already installed"))?;
    }
    unsafe {
        akamkd_runtime::script_hook::install_asked(base, &title.main.info, akamkd_gpu::presents)
    };
    // Frame generation rides on the FSR 4 patch: a requested preset that did not apply never
    // generates frames, whatever the settings and the DLL say.
    let frame_generation =
        fsr4_applied && crate::benchmark::provenance::frame_generation(crate::settings::get());
    crate::diagnostics::display(report.output, report.render, &report.upscaler, frame_generation);
    crate::run::channel::benchmark_display(
        report.output,
        report.render,
        report.upscaler,
        frame_generation,
    );
    // SAFETY: the image stays mapped and nothing of it has run yet.
    unsafe { akamkd_game::constant_heap::install(base, size) };
    akamkd_game::constant_heap::watch();
    akamkd_gpu::set_table_drain(
        akamkd_game::table_copies::drain_now,
        akamkd_game::table_copies::issued,
    );
    akamkd_gpu::set_pool_table_scan(akamkd_game::table_copies::scan_pool_writes);
    akamkd_gpu::set_table_copy_hold(
        akamkd_game::table_copies::try_rewrite,
        akamkd_game::table_copies::with_rewrite_batch,
    );
    akamkd_gpu::start_slot_map();
    akamkd_game::table_copies::set_worker_pin(akamkd_gpu::topology::pin_background_worker);
    let tables_seen = unsafe {
        akamkd_game::table_copies::watch(
            base,
            size,
            akamkd_gpu::table_copies_compact,
            akamkd_gpu::begin_table_drain,
        )
    }
    .map_err(anyhow::Error::msg)?;
    let frees_seen = unsafe { akamkd_game::title_frees::watch(base, size, akamkd_gpu::title_freed) };
    unsafe { akamkd_game::fence_polls::install(base, size, akamkd_gpu::title_fence_polled) };
    akamkd_gpu::slot_sources_seen(frees_seen, tables_seen);
    match gate_hooks {
        Some((hooks, gates, arena)) => {
            let code = |f: akamkd_game::hooks::Function| akamkd_game::gate_store::Code {
                rva: f.rva,
                bytes: f.entry,
                rip_relative: f.rip_relative,
            };
            // SAFETY: the supported image is mapped and no title code has run; `for_build`
            // found the table's bytes in it before any patcher touched the image.
            let placed = unsafe {
                akamkd_game::gate_store::install(
                    base,
                    size,
                    code(gates.store),
                    code(gates.init),
                    gates.pointer,
                    gates.counter,
                    akamkd_gpu::title_stored,
                )
            };
            if !placed {
                anyhow::bail!("the title's stores to its memory-gate word could not be hooked");
            }
            // SAFETY: as above: `for_build` found the table's bytes in the mapped image, and no
            // title thread runs yet.
            unsafe { crate::arena::place(base, &arena) }
                .map_err(|refused| anyhow::anyhow!("the title's structure arena could not be hooked: {refused}"))?;
            unsafe { native_jobs::install(base, hooks) }?;
        }
        None => tracing::warn!(
            %hash,
            "this build is not the retail one: the title's own stores to its memory-gate word are not hooked and nothing else watches them, so a wait on memory that only the title's CPU releases can stand forever"
        ),
    }
    unsafe {
        akamkd_game::spin_fixes::install(base, size);
        akamkd_game::tupdate::install(base, size);
        if hooks.is_some() {
            akamkd_game::water_order::install(base);
        }
    }
    // SAFETY: `for_build` found the table's bytes in the mapped image, and no title thread runs yet.
    match hooks.and_then(|h| h.frame_trace).map(|trace| unsafe { crate::frame_trace::place(base, &trace) }) {
        Some(Ok(())) => println!("frames         the title's frame beginnings are paced at its pace wait"),
        Some(Err(refused)) => println!("frames         the title's pace wait is not hooked, its presents are paced: {refused}"),
        None => println!("frames         its presents are paced: pacing the title's frame beginnings needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.tree_lod).map(|site| unsafe { crate::tree_lod::place(base, site) }) {
        Some(Ok(())) => println!("tree LOD       tree transition distance control available"),
        Some(Err(refused)) => println!("tree LOD       control unavailable: {refused}"),
        None => println!("tree LOD       control needs the retail build"),
    }
    let display = &settings.display;
    crate::vignette::set(display.vignette);
    akamkd_gpu::vk::compose::grade::set(display.colour_filter);
    if display.colour_filter {
        println!("colour filter  on");
    }
    match hooks.and_then(|h| h.vignette).map(|hook| unsafe { crate::vignette::place(base, hook) }) {
        Some(Ok(())) if !display.vignette => println!("vignette       off"),
        Some(Ok(())) => {}
        Some(Err(refused)) => println!("vignette       stays on: {refused}"),
        None => println!("vignette       stays on: turning it off needs the retail build"),
    }
    // SAFETY: the retail hook table, both spotmeter guards included, was checked above.
    match hooks.and_then(|h| h.aim_vignette).map(|guards| unsafe { crate::vignette::spotmeter::place(base, guards) }) {
        Some(Ok(())) if !crate::vignette::spotmeter::drawn() => println!("aim vignette   off (aiming and high speed)"),
        Some(Ok(())) => {}
        Some(Err(refused)) => println!("aim vignette   stays on: {refused}"),
        None => println!("aim vignette   stays on: turning it off needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.heat_haze).map(|hook| unsafe { crate::heat_haze::place(base, hook) }) {
        Some(Ok(())) => {
            crate::heat_haze::set(display.heat_haze);
            if !display.heat_haze {
                println!("heat haze      off");
            }
        }
        Some(Err(refused)) => println!("heat haze      toggle unavailable: {refused}"),
        None => println!("heat haze      toggle needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    if let Some(hook) = hooks.and_then(|h| h.world_markers)
        && let Err(refused) = unsafe { crate::world_markers::place(base, hook) }
    {
        println!("world markers  interpolation unavailable: {refused}");
    }
    if !display.depth_of_field {
        const NO_STORE: [u8; 6] = [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00];
        let left_out = hooks.and_then(|h| h.depth_of_field).map(|hook| unsafe {
            akamkd_loader::detour::patch(base + hook.mode_store, hook.mode_store_code, &NO_STORE)
        });
        match left_out {
            Some(Ok(())) => {
                let _ = DEPTH_OF_FIELD_DISABLED.set(());
                println!("depth of field off");
            }
            Some(Err(refused)) => println!("depth of field stays on: {refused}"),
            None => println!("depth of field stays on: turning it off needs the retail build"),
        }
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.glass_scene).map(|hook| unsafe { crate::glass_scene::place(base, hook) }) {
        Some(Ok(())) => println!("glass          under water it keeps the scene copy the title makes for it"),
        Some(Err(refused)) => println!("glass          under water it gets the title's black: {refused}"),
        None => println!("glass          under water it gets the title's black: keeping the scene copy needs the retail build"),
    }
    if use_slot2 {
        match slot2_hooks {
            Some(s) => {
                // SAFETY: `for_build` found the table's bytes in the mapped image, which no write
                // above touches, and no title thread runs yet.
                unsafe { crate::slot2::place(base, s) }
                    .map_err(|refused| anyhow::anyhow!("slot 2 on demand could not be hooked: {refused}"))?;
                println!(
                    "slot2          on demand: the heap's 5 allocator functions and 2 calls placed ({slot2_reason}, local_vram_mib={local_vram_mib:?})"
                );
            }
            None => println!("slot2          experiments.slot2_demand needs the retail build: left as it is"),
        }
    } else {
        println!("slot2          full heap ({slot2_reason}, local_vram_mib={local_vram_mib:?})");
    }
    if dev.marks {
        match hooks.and_then(|h| h.render_phases) {
            Some(phases) => {
                let mapped = Mapped { base, size };
                if let Err(why) = phases.verify(&mapped) {
                    tracing::warn!(%why, "render phases: prologue mismatch; marks will report phase=\"none\"");
                } else {
                    // SAFETY: the retail image is mapped, `phases.verify` matched `phases.invoke`
                    // bytes above, phase records passed to `frame_render_phase_invoke` are
                    // readable through `phases.id + 4`, and no title thread runs yet.
                    match unsafe {
                        akamkd_game::render_phases::install(
                            base,
                            phases.invoke.rva,
                            phases.invoke.entry,
                            phases.invoke.rip_relative,
                            phases.id,
                            phases.names,
                        )
                    } {
                        Ok(()) => println!("render phases  hooked ({} labels)", phases.names.len()),
                        Err(why @ akamkd_game::render_phases::InstallError::WrittenButUnprotected(_)) => {
                            tracing::warn!(%why, "render phases: detour is active and the title's code page stays writable for this run; phase tracking stays enabled");
                        }
                        Err(why) => tracing::warn!(%why, "render phases: detour refused; marks will report phase=\"none\""),
                    }
                }
            }
            None => tracing::warn!(%hash, "render phases: no hook table for this build; marks will report phase=\"none\""),
        }
    }
    let mut line = format!("\"{}\"", exe.file_name().unwrap_or_default().to_string_lossy());
    for arg in akamkd_hle::runtime::title_args() {
        line.push(' ');
        line.push_str(arg);
    }
    akamkd_win32::crt::set_command_line(&line);
    let route_run = plan.services.route;
    let mods = settings.title.mods.as_deref();
    if let Some(mods_root) = mods {
        let prefs = crate::settings::written()
            .map(|w| crate::settings::legacy_mod_prefs(&w.file, w.profile.as_deref()))
            .unwrap_or_default();
        crate::mods_folder::migrate_legacy_setup(
            mods_root,
            &akamkd_core::paths::mods(),
            &settings.paths.saves,
            settings.game.is_some(),
            &prefs,
        );
        if route_run {
            if crate::mods_folder::has_enabled_mods(mods) {
                tracing::info!(folder = %mods_root.display(), "mods: skipped on downtown/flight route run");
            }
        } else {
            // SAFETY: all built-in patches are in place and no title thread has started.
            if let Err(why) = unsafe {
                akamkd_runtime::mods::load(
                    mods_root,
                    exe,
                    base,
                    &title.main.info,
                    akamkd_runtime::mods::HostServices {
                        play_clip: akamkd_hle::modules::audio::sink::play_mod_clip,
                        open_stream: akamkd_hle::modules::audio::sink::open_mod_stream,
                        register_pcm_tap: akamkd_hle::modules::apu::register_mod_pcm_tap,
                        unregister_pcm_tap: akamkd_hle::modules::apu::unregister_mod_pcm_tap,
                        clear_pcm_taps: akamkd_hle::modules::apu::clear_mod_pcm_taps,
                        register_vfs_override: akamkd_hle::modules::dstorage::register_mod_override,
                        unregister_vfs_override: akamkd_hle::modules::dstorage::unregister_mod_override,
                        clear_vfs_overrides: akamkd_hle::modules::dstorage::clear_mod_overrides,
                        register_pre_upscale: akamkd_gpu::external::register_pre_upscale_hook,
                        unregister_pre_upscale: akamkd_gpu::external::unregister_pre_upscale_hook,
                        clear_pre_upscale: akamkd_gpu::external::clear_pre_upscale_hooks,
                        notify_vram_write: crate::stream_pager::vram::written,
                        exit_game: Some(crate::akamkd_menu::menu::exit_game),
                        graphics: true,
                    },
                )
            } {
                tracing::error!(
                    folder = %mods_root.display(),
                    %why,
                    "mods: failed to load; continuing without mods"
                );
            }
        }
    }
    Ok(Some(Prepared { title, graphics: renderer, services: plan.services }))
}

fn bind(exe: &Path, bytes: Vec<u8>, mode: Mode) -> Result<akamkd_loader::NativeTitle> {
    use akamkd_hle::{HleResolver, HostPolicy};
    let (execute, imports) = match mode {
        Mode::Bind { imports } => (false, imports),
        Mode::Execute { .. } => (true, false),
    };
    let resolver = HleResolver::new(HostPolicy::none());
    fn wanted(dll: &str) -> bool {
        HostPolicy::default().allows(dll) || !akamkd_hle::registry().iter().any(|m| m.serves(dll))
    }
    // SAFETY: nothing else maps at the images' ranges; they stay mapped for the process.
    let title = unsafe { akamkd_loader::map_native_title(exe, &bytes, &wanted)? };
    drop(bytes);
    crate::run::channel::benchmark_title_loaded(&title.main.info)?;
    let base = title.main.image_base as usize;
    akamkd_hle::runtime::set_main_image(base);
    akamkd_hle::runtime::set_image_path(base, exe);
    println!(
        "mapped at      {base:#x} (preferred {:#x})",
        title.main.info.image_base
    );
    rico::keyboard_events::start(base);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    for dll in &title.dlls {
        println!("title dll      {} at {:#x}", dll.name, dll.image_base as usize);
        akamkd_hle::runtime::set_image_path(dll.image_base as usize, &title_dir.join(&dll.name));
    }
    let with_dlls = akamkd_loader::NativeTitleDlls {
        inner: &resolver,
        dlls: &title.dlls,
    };
    let with_dlls = akamkd_hle::modules::bink::SkipMovies { inner: &with_dlls };
    let reports = title.bind(&with_dlls)?;
    let mut missing: Vec<&str> = Vec::new();
    for (name, bound) in &reports {
        println!(
            "bound          {name}: {} hle/title, {} win32, {} missing",
            bound.hle,
            bound.win32,
            bound.missing.len()
        );
        for m in &bound.missing {
            println!("  missing      {m}");
            missing.push(m);
        }
        if imports {
            for (import, by) in &bound.bound {
                println!("  import       {name}\t{import}\t{by}");
            }
        }
    }
    let imported: Vec<&str> = title.main.info.imports.iter().map(|m| m.dll.as_str()).collect();
    let mapped: Vec<&str> = title.dlls.iter().map(|d| d.name.as_str()).collect();
    let absent = absent_title_dlls(&imported, &mapped, &missing);
    if !absent.is_empty() {
        let message = format!(
            "{} not in {}, and AKAMKD does not provide {}: the package is incomplete; copy \
             every file of the package next to the executable",
            absent.join(", "),
            title_dir.display(),
            if absent.len() == 1 { "it" } else { "them" },
        );
        println!("missing dlls   {message}");
        if execute {
            anyhow::bail!("the title's own DLLs are missing: {message}");
        }
    }
    // SAFETY: bound above; no title code has run.
    unsafe { title.finish()? };
    // SAFETY: the title, mapped, its TLS set up by `finish`.
    unsafe { akamkd_loader::remember_title_tls(base, &title.main.info) };
    // Keep IMAGE_PATHS in step when the loader forgets a module path (unload),
    // so a reused base never resolves to the previous module's path.
    akamkd_win32::loader::set_forget_hook(akamkd_hle::runtime::forget_image);
    let late_dir = title_dir.to_path_buf();
    akamkd_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        if !wanted(file) {
            return Ok(None);
        }
        let resolver = HleResolver::new(HostPolicy::none());
        let chain = akamkd_hle::modules::bink::SkipMovies { inner: &resolver };
        // SAFETY: the title calls `LoadLibrary` on a thread with a TEB, after `finish`.
        let loaded = unsafe { akamkd_loader::load_late(file, &late_dir, &wanted, &chain, false) }
            .map_err(|e| format!("{e:#}"))?;
        Ok(loaded.map(|(base, new)| {
            for dll in new {
                println!("title dll      {} at {:#x} (loaded by the title)", dll.name, dll.base);
                println!(
                    "bound          {}: {} hle/title, {} win32, {} missing",
                    dll.name,
                    dll.bound.hle,
                    dll.bound.win32,
                    dll.bound.missing.len()
                );
                for m in &dll.bound.missing {
                    println!("  missing      {m}");
                }
                akamkd_hle::runtime::set_image_path(dll.base, &late_dir.join(&dll.name));
            }
            base
        }))
    }));
    let (tls_images, callbacks) = akamkd_loader::tls_summary();
    println!("tls            {tls_images} images with static TLS, {callbacks} TLS callbacks");
    Ok(title)
}

fn play(Prepared { title, graphics: _graphics, services }: Prepared) -> Result<()> {
    title.main.promote_code_pages();
    let base = title.main.image_base as usize;
    if crate::run::console::enabled() {
        anyhow::ensure!(crate::akamkd_menu::engine::installed(), "The console needs the settings hook");
        crate::run::console::start(crate::akamkd_menu::console::registry())?;
    }
    let entry = base + title.main.info.entry_rva as usize;
    let stack = usize::try_from(title.main.info.stack_reserve).unwrap_or(usize::MAX).max(8 << 20);
    let dlls: Vec<(String, usize, u32)> = title
        .dlls
        .iter()
        .map(|d| (d.name.clone(), d.image_base as usize, d.info.entry_rva))
        .collect();
    let accounts = akamkd_gpu::start_memory_accounts()
        .inspect_err(|why| tracing::warn!(%why, "card memory: could not start the reporting thread"))
        .ok();
    let marks = akamkd_gpu::start_marks();
    if matches!(services.mode, Mode::Execute { play: true }) || akamkd_gpu::light::allocations_enabled() {
        crate::light::install(crate::settings::get().run.performance_history);
    }
    let ServicePlan { rr_dir, require_rr, .. } = services;
    let main = std::thread::Builder::new()
        .name("title main".into())
        .stack_size(stack)
        .spawn(move || -> Result<Result<u32, u32>> {
            let _registered = akamkd_linux::thread::register_current(
                akamkd_linux::thread::Class::Title { priority: 0 },
                "title main",
            )
            .map_err(anyhow::Error::msg)?;
            let (low, high) = stack_bounds();
            let teb = akamkd_loader::TebPeb::enter(low, high)?;
            let ran = akamkd_win32::thread::run_catching_exit(|| -> Result<u32> {
                for (name, dll_base, entry_rva) in &dlls {
                    akamkd_loader::run_module_tls_callbacks(*dll_base, akamkd_loader::DLL_PROCESS_ATTACH);
                    if *entry_rva == 0 {
                        akamkd_loader::module_attached(*dll_base);
                        continue;
                    }
                    // SAFETY: the DLL's entry point, its imports bound; `reserved` non-null as for a
                    // DLL loaded with the executable.
                    let dll_main: extern "win64" fn(usize, u32, usize) -> i32 =
                        unsafe { std::mem::transmute(dll_base + *entry_rva as usize) };
                    if dll_main(*dll_base, akamkd_loader::DLL_PROCESS_ATTACH, 1) == 0 {
                        anyhow::bail!("{name}'s DllMain refused DLL_PROCESS_ATTACH");
                    }
                    akamkd_loader::module_attached(*dll_base);
                    println!("attached       {name}");
                }
                if let Some(rr_dir) = rr_dir {
                    if let Err(why) = akamkd_hle::modules::fidelityfx::rr::attach(&rr_dir) {
                        if require_rr {
                            anyhow::bail!("AMD Ray Regeneration unavailable: {why}");
                        }
                        tracing::warn!(%why, "AMD Ray Regeneration unavailable");
                    }
                }
                if let Some(what) = akamkd_hle::modules::fidelityfx::attach().map_err(|why| anyhow::anyhow!("upscaler: {why}"))? {
                    println!("upscaler: {what}");
                }
                akamkd_loader::run_module_tls_callbacks(base, akamkd_loader::DLL_PROCESS_ATTACH);
                akamkd_loader::module_attached(base);
                println!(
                    "entry          {entry:#x} on a thread with TEB {:#x}, stack {} MiB",
                    teb.teb_base() as usize,
                    stack >> 20
                );
                akamkd_linux::crash::external::stage(akamkd_linux::crash::external::Stage::Running);
                // SAFETY: the image's entry point, its imports bound; it is title code from here.
                let start: extern "win64" fn() -> u32 = unsafe { std::mem::transmute(entry) };
                Ok(start())
            });
            let ended = match ran {
                Ok(returned) => Ok(returned?),
                Err(code) => {
                    akamkd_win32::thread::retire_current_thread(code);
                    Err(code)
                }
            };
            drop(teb);
            Ok(ended)
        })?;
    let code = match main
        .join()
        .ok()
        .ok_or_else(|| anyhow::anyhow!("title main thread panicked"))??
    {
        Ok(code) => code,
        Err(code) => {
            println!("title main thread ended with ExitThread({code}); the title runs on");
            loop {
                std::thread::park();
            }
        }
    };
    finish_play();
    crate::stream_pager::startup::seal_for_exit();
    drop(marks);
    drop(accounts);
    drop(title);
    println!("title exited with {code}");
    println!("{}", akamkd_gpu::um::virtual_alloc_report());
    Ok(())
}

struct Mapped {
    base: usize,
    size: usize,
}

impl akamkd_game::hooks::Image for Mapped {
    fn bytes_at(&self, rva: usize, len: usize) -> Option<&[u8]> {
        if rva.checked_add(len)? > self.size {
            return None;
        }
        // SAFETY: the image of `size` bytes stays mapped for the process.
        Some(unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) })
    }
}

fn package_dll(dll: &str) -> bool {
    let lower = dll.to_ascii_lowercase();
    let runtime = lower.starts_with("vcruntime140") || lower.starts_with("msvcp140");
    let system = lower == "combase.dll"
        || akamkd_win32::claims(dll)
        || (akamkd_hle::HostPolicy::default().allows(dll) && !runtime);
    !system && !akamkd_hle::registry().iter().any(|m| m.serves(dll))
}

fn absent_title_dlls(imported: &[&str], mapped: &[&str], missing: &[&str]) -> Vec<String> {
    let mut absent: Vec<String> = Vec::new();
    for &dll in imported {
        let unbound = missing.iter().any(|m| {
            m.split_once('!').is_some_and(|(from, _)| from.eq_ignore_ascii_case(dll))
        });
        if unbound
            && package_dll(dll)
            && !mapped.iter().any(|m| m.eq_ignore_ascii_case(dll))
            && !absent.iter().any(|a| a.eq_ignore_ascii_case(dll))
        {
            absent.push(dll.to_owned());
        }
    }
    absent
}

fn stack_bounds() -> (usize, usize) {
    #[cfg(unix)]
    // SAFETY: reads this thread's own attributes into a zeroed struct, then frees them.
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return (0, 0);
        }
        let (mut addr, mut size) = (std::ptr::null_mut(), 0);
        libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
        libc::pthread_attr_destroy(&mut attr);
        (addr as usize, addr as usize + size)
    }
    #[cfg(windows)]
    // SAFETY: kernel32 fills the current thread's exact low/high stack bounds.
    unsafe {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
        }
        let (mut low, mut high) = (0usize, 0usize);
        GetCurrentThreadStackLimits(&mut low, &mut high);
        (low, high)
    }
}

/// The title's own pause menu Exit Game: the clean shutdown its window's close button takes.
fn exit_game() {
    akamkd_win32::psm::end_title("Exit Game in the pause menu");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reported_display_follows_what_the_patches_applied() {
        use akamkd_game::resolution::{Fsr4Preset, RenderScale, Upscaler};

        let half = RenderScale::new(0.5).ok();
        let cases = [
            ("the title's upscaler at half render scale", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Quality, half, true), ([1920, 1080], [960, 540], "title")),
            ("fsr4 quality applied", Some((1920, 1080)), Some((Fsr4Preset::Quality, true)), (Upscaler::Fsr4, Fsr4Preset::Quality, None, true), ([1920, 1080], [1280, 720], "fsr4:quality")),
            ("an applied preset beats the manual scale", Some((1920, 1080)), Some((Fsr4Preset::Quality, true)), (Upscaler::Fsr3, Fsr4Preset::Quality, half, true), ([1920, 1080], [1280, 720], "fsr3:quality")),
            ("requested but the patch did not apply", Some((1920, 1080)), Some((Fsr4Preset::Quality, false)), (Upscaler::Fsr4, Fsr4Preset::Quality, half, true), ([1920, 1080], [960, 540], "title")),
            ("off renders at the output size over a scale", Some((1920, 1080)), None, (Upscaler::Off, Fsr4Preset::Quality, half, true), ([1920, 1080], [1920, 1080], "off")),
            ("the pause-menu page sets the title's upscaler quality", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Balanced, None, true), ([1920, 1080], [1128, 634], "title")),
            ("the title's upscaler stops at half", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::UltraPerformance, None, true), ([1920, 1080], [960, 540], "title")),
            ("without the page the quality does not apply", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Balanced, None, false), ([1920, 1080], [1280, 720], "title")),
            ("the output was refused", None, None, (Upscaler::Off, Fsr4Preset::Quality, None, true), ([3840, 2160], [3840, 2160], "off")),
        ];
        for (case, applied, fsr4, (upscaler, quality, render_scale, menu), (output, render, name)) in cases {
            let mut settings = crate::settings::Settings::default();
            settings.display.upscaler = upscaler;
            settings.display.upscaler_quality = quality;
            settings.display.render_scale = render_scale;
            settings.title.menu = menu;
            let actual = fsr4.and_then(|(preset, ok): (_, bool)| ok.then_some(preset));
            let scaling = Scaling { external: actual, ..settings.display.scaling(menu) };
            let report = display_report(applied, scaling, &settings.display);
            assert_eq!(
                (report.output, report.render, report.upscaler.as_str()),
                (output, render, name),
                "case {case}"
            );
        }
    }

    #[test]
    fn deltas_use_the_level_at_the_start_and_reject_a_mid_window_change() {
        let full = akamkd_core::bench_stats::summarize_intervals([20_000_000]).unwrap();
        let ultra = akamkd_core::bench_stats::summarize_intervals([25_000_000]).unwrap();
        let reports = BenchmarkReports {
            shown: None,
            previous: BTreeMap::from([
                (Level::Full, (MenuGraphics::Disabled, full)),
                (Level::Ultra, (MenuGraphics::Disabled, ultra)),
            ]),
        };
        let mut results = BenchmarkResults {
            rush_hour: None,
            run_id: "fixture".into(),
            origin: akamkd_runtime::script_hook::BenchmarkOrigin::InGame,
            samples: Vec::new(),
            windows: vec![akamkd_core::bench_stats::SegmentWindow { segment: Segment::Measured, start_ns: 10, end_ns: 20 }],
            hud_changes: vec![(0, Level::Ultra), (9, Level::Full)],
        };
        let prior = reports.comparable(results_hud_level(&results), &MenuGraphics::Disabled).unwrap();
        assert_eq!(prior.mean_fps, 50.0);
        results.hud_changes.extend([(11, Level::Ultra), (12, Level::Full)]);
        assert!(reports.comparable(results_hud_level(&results), &MenuGraphics::Disabled).is_none());
    }

    #[test]
    fn a_failed_export_stays_on_its_run() {
        let mut reports = BenchmarkReports { shown: None, previous: BTreeMap::new() };
        let shown = |id: &str, ns| ShownBenchmark {
            run_id: id.into(),
            summary: akamkd_core::bench_stats::summarize_intervals([ns]),
            hud_level: Some(Level::Full),
            graphics: MenuGraphics::Disabled,
        };
        reports.shown = Some(shown("session-1", 20_000_000));
        reports.finish("session-2", ResultsExport::Failed);
        reports.finish("session-1", ResultsExport::Saved);
        reports.shown = Some(shown("session-2", 25_000_000));
        reports.finish("session-1", ResultsExport::Saved);
        reports.finish("session-2", ResultsExport::Failed);
        let previous = reports.comparable(Some(Level::Full), &MenuGraphics::Disabled).unwrap();
        assert_eq!(previous.mean_fps, 50.0);
    }

    #[test]
    fn boot_render_size_follows_active_upscaler_and_scale_precedence() {
        use akamkd_game::resolution::{Fsr4Preset::*, RenderScale};
        let uhd = (3840, 2160);
        let wide = (7680, 2160);
        for (output, menu, quality, manual, external, want) in [
            (uhd, false, Quality, None, None, None),
            (uhd, true, NativeAA, None, None, Some(uhd)),
            (uhd, true, UltraQuality, None, None, Some((2952, 1660))),
            (uhd, true, Quality, None, None, Some((2560, 1440))),
            (uhd, true, Performance, None, None, Some((1920, 1080))),
            (uhd, false, Quality, Some(1.0), None, Some(uhd)),
            (uhd, false, Quality, Some(0.5), None, Some((2560, 1440))),
            (wide, false, Quality, Some(0.5), None, Some((5120, 1440))),
            (wide, true, Performance, None, None, Some((3840, 1080))),
            (wide, true, UltraQuality, Some(0.5), None, Some((3840, 1080))),
            (uhd, true, NativeAA, None, Some(Quality), Some((2560, 1440))),
            (uhd, false, Quality, Some(1.0), Some(Quality), Some((2560, 1440))),
            (uhd, true, Performance, Some(0.5), Some(NativeAA), Some(uhd)),
        ] {
            let mut display = crate::settings::Settings::default().display;
            display.upscaler = if external.is_some() { Upscaler::Fsr4 } else { Upscaler::Title };
            display.upscaler_quality = external.unwrap_or(quality);
            display.render_scale = manual.map(|s| RenderScale::new(s).unwrap());
            assert_eq!(display.scaling(menu).reserve(output, menu), want, "{output:?} {menu} {quality:?} {manual:?} {external:?}");
        }
    }

    #[test]
    fn unknown_build_falls_back_only_for_automatic_rdna2_default_and_rejects_explicit_requests() {
        use crate::run::driver::{AMD, Driver, Gpu};
        use crate::settings::{Decided, Family, Launch, RecordingThreads, Settings, Switch};
        use akamkd_game::recording_threads::Plan;
        use akamkd_gpu::settings::Card;

        let radv = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let rx_6750_xt = [Gpu {
            sysfs: PathBuf::new(),
            vendor: AMD,
            device: "0x73df".into(),
            revision: String::new(),
            boot: true,
            memory: 12 << 30,
        }];

        // Automatic RDNA 2 default on an unknown build falls back to Plan::Stock and installs cleanly.
        let mut auto_rdna2 = Settings::default();
        auto_rdna2.apply_gpu_defaults(&akamkd_core::config::Origins::default(), Some(Card { vendor: AMD, device: 0x73df }));
        let auto_decided = Decided::at_launch(&Launch {
            settings: &auto_rdna2,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: true,
            retail_build: false,
        });
        let auto_plan = resolve_recording_plan(&auto_rdna2, &auto_decided, true);
        assert!(matches!(auto_plan, Plan::Stock));
        assert!(unsafe { auto_plan.install(None, 0, 0) }.is_ok());

        // Explicit lighting_first on an unknown build keeps Plan::LightingFirst and hits the unsupported-build error.
        let mut lighting = Settings::default();
        lighting.experiments.lighting_first = Switch::On;
        lighting.apply_gpu_defaults(&akamkd_core::config::Origins::default(), Some(Card { vendor: AMD, device: 0x73df }));
        let lighting_decided = Decided::at_launch(&Launch {
            settings: &lighting,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: true,
            retail_build: false,
        });
        let lighting_plan = resolve_recording_plan(&lighting, &lighting_decided, true);
        assert!(matches!(lighting_plan, Plan::LightingFirst));
        assert!(unsafe { lighting_plan.install(None, 0, 0) }.is_err());

        // Explicit recording_threads on an unknown build keeps Plan::Expanded and hits the unsupported-build error.
        let mut explicit_threads = Settings::default();
        explicit_threads.experiments.recording_threads = RecordingThreads(6);
        explicit_threads.experiments.recording_async_compute = false;
        let explicit_decided = Decided::at_launch(&Launch {
            settings: &explicit_threads,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: false,
            retail_build: false,
        });
        let explicit_plan = resolve_recording_plan(&explicit_threads, &explicit_decided, true);
        assert!(matches!(explicit_plan, Plan::Expanded { threads: 6, keep_async: false }));
        assert!(unsafe { explicit_plan.install(None, 0, 0) }.is_err());
    }
}
