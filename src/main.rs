// In release builds on Windows, do not open a console window.
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod app;
mod cli;
mod cliconvert;
mod cliprint;
#[cfg(windows)]
mod cms_win;
mod commands;
mod compare;
mod compare_comments;
mod compare_diff;
mod compare_report;
mod compare_visual;
mod compare_visual_align;
mod compare_visual_diff;
mod compare_visual_model;
mod compare_visual_pages;
#[cfg(test)]
mod compare_visual_synth;
mod compare_visual_tiles;
mod config;
mod console;
mod cropbox;
#[cfg(windows)]
mod crypt32;
mod cursors;
mod der;
mod diag;
mod editing;
mod elevation;
mod endsession;
mod enhance;
mod export;
mod fileassoc;
mod fillform;
mod folderscan;
mod fonts;
mod handwriting;
mod http;
mod i18n;
mod icon;
mod icons;
mod imagepdf;
mod imagepdf_read;
mod imagepdf_tiff;
mod installed;
mod instance;
mod keylayout;
mod mail;
mod markset;
mod modal;
mod motion;
mod ocr;
#[cfg(windows)]
mod ocr_windows;
mod openedcopy;
mod outline_gen;
mod outline_text;
mod pagelabels;
mod pageview;
mod panes;
mod pdf;
mod places;
mod portable;
mod power;
mod presentation;
mod previews;
mod print;
mod quicksearch;
mod reading;
mod recent;
mod recovery;
mod redaction;
mod save;
mod scan;
#[cfg(windows)]
mod scan_wia;
mod session;
mod settings_file;
mod shellfile;
mod shortcuts;
mod sigattrs;
mod sigchain;
mod siglost;
#[cfg(windows)]
mod sign_win;
mod signedversion;
mod signing;
mod sigverify;
#[cfg(windows)]
mod sigverify_win;
mod splitmerge;
mod splitview;
#[cfg(windows)]
mod stamping_win;
mod summary_pdf;
mod tables_csv;
mod tables_number;
mod tables_sheet;
mod tables_xlsx;
mod textflow;
mod textflow_edges;
mod textflow_order;
mod textflow_pictures;
mod textflow_runs;
mod textflow_tables;
mod textflow_tables_aligned;
mod textflow_tables_hrules;
mod textflow_tables_join;
mod textflow_tables_multiline;
mod textflow_tables_page;
mod textflow_write;
mod textflow_write_pictures;
mod textflow_write_tables;
mod tilecache;
mod timestamp;
#[cfg(windows)]
mod timestamp_win;
mod tools;
mod undo;
mod update;
mod view;
mod winclip;

use std::cell::Cell;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use eframe::egui;

/// The wgpu fallback renderer: only Direct3D 12 when a (non-software) DX12 adapter exists. By
/// default wgpu loads the Vulkan, DX12 and OpenGL drivers and the graphics stack alone takes much
/// more memory (measured with an empty window: 516 MB private bytes by default, 325 MB with DX12
/// only). Without DX12, or when `WGPU_BACKEND` is set, the defaults are kept.
#[cfg(windows)]
fn prefer_dx12() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    if std::env::var_os("WGPU_BACKEND").is_none() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            backend_options: wgpu::BackendOptions::from_env_or_default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let dx12 = block_on(instance.enumerate_adapters(wgpu::Backends::DX12))
            .iter()
            .any(|a| a.get_info().device_type != wgpu::DeviceType::Cpu);
        if dx12 {
            setup.instance_descriptor.backends = wgpu::Backends::DX12;
        }
    }
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

/// Runs a future that completes without waiting (wgpu's native adapter enumeration).
#[cfg(windows)]
fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// Opens the window with the given renderer; `created` is set once the app exists.
fn run(renderer: eframe::Renderer, created: &Cell<bool>, startup: &Startup) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 650.0])
            .with_min_inner_size([500.0, 300.0])
            .with_title(app::base_title())
            // Drop a PDF on the window to open it (not on by default).
            .with_drag_and_drop(true)
            .with_icon(Arc::new(egui::IconData {
                rgba: icon::rgba(64),
                width: 64,
                height: 64,
            })),
        renderer,
        // The DX12 probe only when wgpu is really used (it loads the DX12 driver).
        #[cfg(windows)]
        wgpu_options: if renderer == eframe::Renderer::Wgpu {
            prefer_dx12()
        } else {
            Default::default()
        },
        ..Default::default()
    };
    let startup = startup.clone();
    eframe::run_native(
        "MMPdfEdit",
        options,
        Box::new(move |cc| {
            created.set(true);
            Ok(Box::new(app::App::new(cc, startup)))
        }),
    )
}

/// What the command line asks the window to do.
#[derive(Clone, Default)]
pub struct Startup {
    /// The files to open (existing ones only).
    pub files: Vec<std::path::PathBuf>,
    /// `--page N` (1-based) for the first file.
    pub page: Option<usize>,
    /// `--lang`: the UI language for this run only (not saved).
    pub lang: Option<String>,
    /// Started by the updater: the tabs come back whatever the settings say.
    pub after_update: bool,
}

/// Reads the command line (#11). `--help`, `--version` and invalid options show a message and end
/// the program; `--print` prints without a window and ends it too.
fn command_line(cfg: &config::Config) -> Startup {
    let fail = |e: cli::CliError| -> ! {
        let msg = e.message();
        cli::show_message(&t!("cli.title.error"), &msg, &msg, true);
        std::process::exit(2)
    };
    let opts = cli::parse(std::env::args_os().skip(1)).unwrap_or_else(|e| fail(e));
    let languages: Vec<String> = i18n::available().into_iter().map(|l| l.code).collect();
    // The language first, so the help and the messages are already in it.
    let lang = match opts.lang.as_deref().map(|l| cli::check_lang(l, &languages)) {
        Some(Ok(code)) => Some(code),
        Some(Err(e)) if !opts.help && !opts.version => fail(e),
        _ => None,
    };
    i18n::set_language(lang.as_deref().unwrap_or(&cfg.language));
    if opts.help || opts.version {
        if opts.help {
            let langs = languages.join(", ");
            // Aligned with spaces on the console, with tabs in the message box.
            cli::show_message(
                &t!("cli.title.help"),
                &cli::help_text(&langs, false),
                &cli::help_text(&langs, true),
                false,
            );
        } else {
            let text = app::base_title();
            cli::show_message(&t!("cli.title.version"), &text, &text, false);
        }
        std::process::exit(0)
    }
    // A missing file is told at once (the exit code matters for scripts); a file that is there
    // but is no PDF is told by the window / the print job.
    if let Some(missing) = opts.files.iter().find(|p| !p.is_file()) {
        let msg = format!(
            "{}

{}",
            t!("cli.error.no_file", file = missing.display()),
            t!("cli.error.hint")
        );
        if opts.print {
            console::attach_console();
            console::err(&msg);
        } else {
            cli::show_message(&t!("cli.title.error"), &msg, &msg, true);
        }
        std::process::exit(2)
    }
    if let Some(target) = opts.convert {
        console::attach_console();
        let job = cliconvert::Job {
            files: opts.files,
            target,
            page: opts.page,
            dpi: opts.dpi.unwrap_or(export::DEFAULT_DPI),
            output: opts.output,
            ocr_language: opts.ocr_lang,
            split: opts.split,
            split_name: opts.split_name,
            page_size: opts.page_size,
            keep_headers: opts.keep_headers,
            no_pictures: opts.no_pictures,
            fill: fillform::FillOptions {
                data: opts.form_data,
                name: opts.fill_name,
                flatten: opts.flatten,
            },
            merge: splitmerge::MergeOptions {
                keep_bookmarks: !opts.no_bookmarks,
                file_bookmarks: opts.file_bookmarks,
            },
        };
        diag::info("cli", "--convert started");
        match cliconvert::run(&job) {
            Ok(report) => {
                console::out(&report);
                std::process::exit(0)
            }
            Err(e) => {
                // Not the message: it names the file.
                diag::warn("cli", "--convert failed");
                console::err(&e);
                std::process::exit(1)
            }
        }
    }
    if opts.print {
        // Unattended: messages go to the console it was started from, never to a message box.
        // No `instance::claim`: a printing process must not become the owner of the window.
        console::attach_console();
        let job = cliprint::Job {
            files: opts.files,
            printer: opts.printer,
            output: opts.output,
        };
        diag::info("cli", "--print started");
        match cliprint::run(&job, cfg) {
            Ok(report) => {
                console::out(&report);
                std::process::exit(0)
            }
            Err(e) => {
                diag::warn("cli", "--print failed");
                console::err(&e);
                std::process::exit(1)
            }
        }
    }
    Startup {
        files: opts.files,
        page: opts.page,
        lang,
        after_update: opts.after_update.is_some(),
    }
}

/// `--register-files` / `--unregister-files` of setup and uninstaller (#128): the exit code. The
/// settings are not read; setup passes its language with `--lang`.
fn file_registration(opts: &cli::Options) -> i32 {
    let res = if opts.register_files {
        i18n::set_language(opts.lang.as_deref().unwrap_or(""));
        fileassoc::register(&t!("assoc.type_name"))
    } else {
        fileassoc::unregister_if_ours()
    };
    match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("file association: {e}");
            1
        }
    }
}

fn main() -> eframe::Result {
    // Held by every process of the program, helpers too: setup and uninstaller wait for it (#128).
    installed::hold_running_mutex();
    // Started by the program itself to run PDFium for one document (#27): nothing else is touched.
    if pdf::remote::is_helper() {
        pdf::remote::serve();
    }
    if let Ok(opts) = cli::parse(std::env::args_os().skip(1)) {
        if opts.register_files || opts.unregister_files {
            std::process::exit(file_registration(&opts));
        }
        // Restarted by the updater: first the old process has to be gone (it still writes the
        // settings and the session, and holds the single instance lock).
        if let Some(pid) = opts.after_update {
            update::wait_for_exit(pid);
        }
    }
    let (cfg, _) = config::Config::load();
    // The log and the panic hook first: whatever follows can be investigated (#126).
    if let Some(dir) = config::Config::dir() {
        diag::init(&dir);
    }
    diag::set_file_names(cfg.log_file_names);
    diag::install_panic_hook();
    let startup = command_line(&cfg);
    // Only one window: the first process owns it, the others hand their files over and end.
    if cfg.single_instance
        && let Some(dir) = config::Config::dir()
        && instance::claim(&dir, &startup.files, startup.page) == instance::Role::Forwarded
    {
        diag::info(
            "start",
            "second start: the files went to the running window",
        );
        return Ok(());
    }
    update::cleanup_old();
    installed::sync_version();
    start(&startup)
}

/// Opens the main window with OpenGL, or with wgpu when OpenGL fails.
fn start(startup: &Startup) -> eframe::Result {
    // OpenGL (glow) by default: with wgpu the AMD driver kept one CPU core fully busy while the
    // window was idle (seen in RusTrace, issue #6), and OpenGL also needs less memory. When
    // OpenGL cannot start (a remote desktop or VM with only the software OpenGL 1.1), wgpu is
    // used instead. `MMPDFEDIT_RENDERER=wgpu` forces wgpu.
    let forced = std::env::var("MMPDFEDIT_RENDERER").ok();
    let renderer = match forced.as_deref() {
        Some("wgpu") => eframe::Renderer::Wgpu,
        _ => eframe::Renderer::Glow,
    };
    let fallback = renderer == eframe::Renderer::Glow && forced.is_none();
    if !fallback {
        diag::set_renderer(if renderer == eframe::Renderer::Wgpu {
            "wgpu (forced by MMPDFEDIT_RENDERER)"
        } else {
            "OpenGL (glow)"
        });
        return run(renderer, &Cell::new(false), startup);
    }
    diag::set_renderer("OpenGL (glow)");
    // eframe's OpenGL start-up can also panic (e.g. no matching pixel format), so a panic before
    // the app exists falls back too; later panics and errors are passed on.
    let created = Cell::new(false);
    let res = std::panic::catch_unwind(AssertUnwindSafe(|| run(renderer, &created, startup)));
    match res {
        Ok(Err(e)) if !created.get() => {
            eprintln!("OpenGL renderer failed ({e}), using wgpu");
            diag::warn("start", format!("OpenGL renderer failed ({e}), using wgpu"));
            diag::set_renderer("wgpu (fallback: OpenGL failed)");
            run(eframe::Renderer::Wgpu, &created, startup)
        }
        Err(_) if !created.get() => {
            eprintln!("OpenGL renderer failed, using wgpu");
            diag::warn("start", "OpenGL start-up panicked, using wgpu");
            diag::set_renderer("wgpu (fallback: OpenGL failed)");
            run(eframe::Renderer::Wgpu, &created, startup)
        }
        Ok(res) => res,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
