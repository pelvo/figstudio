//! figstudio — desktop and browser app for Figma `.fig` local copies.
// Proving `wgpu::Texture: Send` (the render worker sends GPU tiles to the UI thread) walks
// wgpu's internal types past the default depth of 128; newer compilers reject that.
#![recursion_limit = "256"]

mod a11y;
mod anim;
mod assets;
mod canvas;
mod canvas_a11y;
mod canvas_pick;
mod canvas_text;
mod chrome;
#[cfg(any(test, target_arch = "wasm32"))]
mod cjk;
mod code_connect;
mod command;
mod copy;
mod copy_menu;
#[cfg(target_os = "macos")]
mod dock_mac;
mod editor;
#[cfg(target_arch = "wasm32")]
mod emoji_canvas;
#[cfg(any(target_arch = "wasm32", test))]
mod emoji_canvas_bounds;
mod export_settings;
mod find;
#[cfg(windows)]
mod foreground_win;
mod gpu;
mod gpu_common;
#[cfg(any(test, target_arch = "wasm32"))]
mod gpu_credits;
mod gpu_registry;
#[cfg(any(test, target_arch = "wasm32"))]
mod gpu_scenes;
#[cfg(not(target_arch = "wasm32"))]
mod gpu_tiles;
#[cfg(target_arch = "wasm32")]
mod gpu_tiles_web;
#[cfg(not(target_arch = "wasm32"))]
mod handoff;
mod icons;
mod inspect;
mod instance_pick;
mod jpeg_export;
#[cfg(any(windows, test))]
mod jump_list;
mod keymap;
mod kit;
mod labels;
mod layers_edit;
mod link_open;
mod marquee;
#[cfg(any(test, target_arch = "wasm32"))]
mod mcp_backoff;
#[cfg(any(test, target_arch = "wasm32"))]
mod mcp_heartbeat;
#[cfg_attr(
    all(not(feature = "mcp"), not(target_arch = "wasm32")),
    path = "mcp_off.rs"
)]
#[cfg_attr(target_arch = "wasm32", path = "mcp_web.rs")]
mod mcp_host;
#[cfg(any(target_arch = "wasm32", test))]
mod mcp_join;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "mcp_join_dialog_tests.rs"]
mod mcp_join_dialog_tests;
#[cfg(any(test, target_arch = "wasm32"))]
mod mcp_pair;
#[cfg(any(test, target_arch = "wasm32"))]
mod mcp_relay;
#[cfg(any(feature = "mcp", test, target_arch = "wasm32"))]
mod mcp_state;
#[cfg(target_arch = "wasm32")]
mod mcp_upload;
#[cfg(any(test, target_arch = "wasm32"))]
mod mcp_wire;
mod menu;
mod menu_dispatch;
mod menu_egui;
#[cfg(any(target_os = "macos", windows))]
mod menu_native;
mod menu_windows;
mod motion_preview;
mod onboarding;
mod panels;
mod pick;
mod pick_cache;
mod preview;
mod recents;
#[cfg(not(target_arch = "wasm32"))]
mod recents_disk;
#[cfg(any(target_arch = "wasm32", test))]
mod recents_pictures;
#[cfg(target_arch = "wasm32")]
mod recents_web;
mod recordings;
mod region_clipboard;
mod region_copy;
mod region_png;
mod session;
mod session_store;
mod settings;
mod shader_code;
mod smart_animate_preview;
mod source;
mod space_editor;
mod spaces;
mod state;
mod swipe;
#[cfg(any(test, target_arch = "wasm32"))]
mod symbols;
mod tab;
mod tab_selection;
mod text_edit;
mod text_select;
mod theme;
mod tile_cache;
mod tile_queue;
mod tiles;
mod tiles_view;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ui_tests;
mod unsaved;
#[cfg(not(target_arch = "wasm32"))]
mod update;
#[cfg(not(target_arch = "wasm32"))]
mod update_attest;
#[cfg(not(target_arch = "wasm32"))]
mod update_view;
#[cfg(target_os = "macos")]
mod vibrancy;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
mod web_shaders;
#[cfg(target_arch = "wasm32")]
mod web_wake;
mod worker;

use std::path::PathBuf;

use canvas::Tool;
use egui::{Key, KeyboardShortcut};
use state::{OpenAction, Pending, Poll, classify, open_action};
use tab::Tab;
use worker::{Loaded, Workers};

const APP_NAME: &str = "figstudio";

/// The window and Dock icon (512 px PNG). Without one eframe shows the egui logo.
#[cfg(not(target_arch = "wasm32"))]
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// [`ICON_PNG`] decoded; `None` (eframe's default) if it ever fails to decode.
#[cfg(not(target_arch = "wasm32"))]
fn app_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(ICON_PNG)
        .inspect_err(|error| tracing::warn!("app icon not decoded: {error}"))
        .ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    // Started to run shader code for a figstudio process (`figstudio_shader::child`).
    if figstudio_shader::serve_if_worker() {
        return std::process::ExitCode::SUCCESS;
    }
    init_tracing();
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // Before any window: the first figstudio of this person keeps a lock; a later launch
    // with files hands them to it, which opens them in its window (`handoff.rs`).
    let instance = match handoff::folder().map_or(handoff::Start::Alone, |d| handoff::claim(&d)) {
        handoff::Start::First(instance) => Some(instance),
        handoff::Start::Running(inbox) => {
            if handoff::hand_over(&inbox, &files, handoff::WAIT, handoff::STARTING) {
                return std::process::ExitCode::SUCCESS;
            }
            None
        }
        handoff::Start::Alone => None,
    };
    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(APP_NAME)
            .with_inner_size([1400.0, 880.0])
            .with_min_inner_size([720.0, 480.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    if let Some(icon) = app_icon() {
        options.viewport = options.viewport.with_icon(icon);
    }
    // Arc-style frameless window: the traffic lights float over the sidebar, and the window
    // is transparent so the blur behind it (`vibrancy.rs`) shows through the gradient.
    #[cfg(target_os = "macos")]
    {
        options.viewport = options
            .viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_transparent(true);
    }
    options.wgpu_options.wgpu_setup = gpu::setup();
    let run = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, files);
            let ctx = cc.egui_ctx.clone();
            app.handed_over = instance.map(|i| i.watch(move || ctx.request_repaint()));
            #[cfg(windows)]
            {
                app.window = foreground_win::Window::of(cc);
            }
            app.attach_menu(cc);
            #[cfg(target_os = "macos")]
            {
                app.vibrancy = vibrancy::Vibrancy::attach(cc);
            }
            Ok(Box::new(app))
        }),
    );
    // No usable GPU adapter (or no window) ends here: say why instead of a bare Debug dump.
    match run {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("{APP_NAME}: could not start the window: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
mod canvas_font_order;
#[cfg(target_arch = "wasm32")]
mod canvas_fonts;

/// Configure pixels once for canvas workers and both export paths, before recording.
fn renderer(images: figstudio_render::images::Images) -> figstudio_render::Renderer {
    #[cfg(target_arch = "wasm32")]
    {
        canvas_fonts::renderer(images).1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        figstudio_render::Renderer::with_images(images)
    }
}

/// Renders `root` for export, reading every image it needs at full sharpness, cropped like
/// Figma's export (`Renderer::render_export_complete`).
fn export_frame(
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
    scale: f64,
    background: Option<figstudio_render::color::AlphaColor<figstudio_render::color::Srgb>>,
) -> Option<figstudio_render::Frame> {
    export_frame_with_bounds(images, doc, source, root, scale, background, false)
}

fn export_frame_with_bounds(
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
    scale: f64,
    background: Option<figstudio_render::color::AlphaColor<figstudio_render::color::Srgb>>,
    absolute_bounds: bool,
) -> Option<figstudio_render::Frame> {
    renderer(images).render_export_with_bounds(
        doc,
        root,
        scale,
        background,
        absolute_bounds,
        |want| source.and_then(|s| s.read(&want.entry).ok()),
    )
}

/// Encodes `root` as a PNG at `scale`, over `background` when one is given.
fn png_bytes(
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
    scale: f64,
    background: Option<figstudio_render::color::AlphaColor<figstudio_render::color::Srgb>>,
) -> anyhow::Result<(Vec<u8>, String)> {
    use anyhow::Context;
    let frame =
        export_frame(images, doc, source, root, scale, background).context("nothing to export")?;
    let gaps = region_png::gaps(&frame.stats);
    Ok((frame.pixmap.into_png().context("encode the PNG")?, gaps))
}

/// Largest SVG export: the markup of a huge page is dropped past this (an error, not a cut file).
const MAX_SVG_EXPORT_BYTES: usize = 256 * 1024 * 1024;

/// The SVG markup of `root` in design units, and what in it is not drawn exactly. SVG and PDF
/// export share it.
fn export_svg(
    scale: f64,
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
) -> anyhow::Result<(String, String)> {
    export_svg_with_bounds(scale, images, doc, source, root, false)
}

fn export_svg_with_bounds(
    scale: f64,
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
    absolute_bounds: bool,
) -> anyhow::Result<(String, String)> {
    use anyhow::Context;
    let svg = renderer(images)
        .render_export_svg_with_bounds(
            doc,
            root,
            scale,
            None,
            MAX_SVG_EXPORT_BYTES,
            absolute_bounds,
            |want| source.and_then(|s| s.read(&want.entry).ok()),
        )
        .context("nothing to export")?;
    anyhow::ensure!(
        !svg.over_limit,
        "the SVG is over 256 MiB; export a smaller layer"
    );
    let mut gaps = region_png::gaps(&svg.stats);
    if svg.approximated > 0 {
        if !gaps.is_empty() {
            gaps.push_str(", ");
        }
        gaps.push_str(&format!("{} steps SVG cannot express", svg.approximated));
    }
    Ok((svg.markup, gaps))
}

/// Encodes `root` in `format` for export, reading every image it needs at full sharpness.
/// Returns the bytes and what is not drawn exactly, listed as the status bar lists it (empty
/// when everything is), so the export says so instead of hiding it.
fn export_bytes(
    images: figstudio_render::images::Images,
    doc: &figstudio_fig::Document,
    source: Option<&source::Source>,
    root: figstudio_fig::Guid,
    format: worker::ExportFormat,
) -> anyhow::Result<(Vec<u8>, String)> {
    use anyhow::Context;
    match format {
        worker::ExportFormat::Batch(jobs) => export_settings::archive(images, doc, source, jobs),
        worker::ExportFormat::Png(scale) => png_bytes(images, doc, source, root, scale, None),
        worker::ExportFormat::SolidPng(scale) => {
            let page = doc.page_of(root).context("The layer is not on a page")?;
            let background = figstudio_render::page_background(doc, page);
            png_bytes(images, doc, source, root, scale, Some(background))
        }
        worker::ExportFormat::ConfiguredPng {
            scale,
            background,
            absolute_bounds,
        } => {
            let color = if background {
                let page = doc.page_of(root).context("The layer is not on a page")?;
                Some(figstudio_render::page_background(doc, page))
            } else {
                None
            };
            let frame =
                export_frame_with_bounds(images, doc, source, root, scale, color, absolute_bounds)
                    .context("nothing to export")?;
            let gaps = region_png::gaps(&frame.stats);
            Ok((frame.pixmap.into_png().context("encode the PNG")?, gaps))
        }
        worker::ExportFormat::ConfiguredJpeg {
            scale,
            absolute_bounds,
        } => {
            let frame =
                export_frame_with_bounds(images, doc, source, root, scale, None, absolute_bounds)
                    .context("nothing to export")?;
            let gaps = region_png::gaps(&frame.stats);
            let (w, h) = (
                u32::from(frame.pixmap.width()),
                u32::from(frame.pixmap.height()),
            );
            let bytes = jpeg_export::encode_over_white(frame.pixmap.data_as_u8_slice(), w, h)?;
            Ok((bytes, gaps))
        }
        worker::ExportFormat::ConfiguredSvg {
            scale,
            absolute_bounds,
        } => {
            let (markup, gaps) =
                export_svg_with_bounds(scale, images, doc, source, root, absolute_bounds)?;
            Ok((markup.into_bytes(), gaps))
        }
        worker::ExportFormat::Jpeg(scale) => {
            let frame = export_frame(images, doc, source, root, scale, None)
                .context("nothing to export")?;
            let gaps = region_png::gaps(&frame.stats);
            let (w, h) = (
                u32::from(frame.pixmap.width()),
                u32::from(frame.pixmap.height()),
            );
            let bytes = jpeg_export::encode_over_white(frame.pixmap.data_as_u8_slice(), w, h)?;
            Ok((bytes, gaps))
        }
        worker::ExportFormat::Svg(scale) => {
            let (markup, gaps) = export_svg(scale, images, doc, source, root)?;
            Ok((markup.into_bytes(), gaps))
        }
        #[cfg(target_arch = "wasm32")]
        worker::ExportFormat::Pdf(_) => anyhow::bail!("PDF export is only in the desktop app"),
        #[cfg(not(target_arch = "wasm32"))]
        worker::ExportFormat::Pdf(scale) => {
            let (markup, gaps) = export_svg(scale, images, doc, source, root)?;
            let tree = svg2pdf::usvg::Tree::from_str(&markup, &svg2pdf::usvg::Options::default())
                .context("read the SVG back for the PDF")?;
            let pdf = svg2pdf::to_pdf(
                &tree,
                svg2pdf::ConversionOptions::default(),
                svg2pdf::PageOptions::default(),
            )
            .map_err(|e| anyhow::anyhow!("encode the PDF: {e}"))?;
            Ok((pdf, gaps))
        }
        worker::ExportFormat::Motion { format, scale, fps } => {
            let mut rendering = match source {
                Some(s) => {
                    let s = s.clone();
                    figstudio_mcp_core::rendering::Rendering::with_reader(
                        std::sync::Arc::new(move |e| s.read(e).ok()),
                        images,
                    )
                }
                None => {
                    let mut plain = figstudio_mcp_core::rendering::Rendering::default();
                    plain.images = images;
                    plain
                }
            };
            rendering.system_fonts = true;
            let done = figstudio_mcp_core::motion_export::export(
                doc,
                &root.to_string(),
                format,
                fps,
                Some(scale),
                &rendering,
            )?;
            let mut gaps = region_png::gaps(&done.stats);
            if done.plan.cut {
                if !gaps.is_empty() {
                    gaps.push_str(", ");
                }
                gaps.push_str(&format!(
                    "cut to {} s",
                    figstudio_mcp_core::motion_export::MAX_SECONDS
                ));
            }
            Ok((done.bytes, gaps))
        }
    }
}

/// The toast after an export: the file, and what in it is not drawn exactly.
fn exported_text(file: &str, gaps: &str) -> String {
    if gaps.is_empty() {
        format!("Exported {file}")
    } else {
        format!("Exported {file}. Not exact: {gaps}")
    }
}

/// Logs go to stderr; stdout stays free for data. The default level is `warn`, `RUST_LOG`
/// overrides it. `FIGSTUDIO_PROFILE` also turns on the app's own `info` lines (the frame timings).
#[cfg(not(target_arch = "wasm32"))]
fn init_tracing() {
    use std::io::IsTerminal;
    use tracing_subscriber::filter::{EnvFilter, LevelFilter};
    let mut filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::WARN.into())
        .from_env_lossy();
    if std::env::var_os("FIGSTUDIO_PROFILE").is_some()
        && let Ok(directive) = "figstudio=info".parse()
    {
        filter = filter.add_directive(directive);
    }
    use tracing_subscriber::prelude::*;
    let fmt = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal());
    // The hosted MCP server's rmcp dumps requests and responses at debug: cap it.
    #[cfg(feature = "mcp")]
    let filter = figstudio_mcp::cap_rmcp(filter, std::env::var("RUST_LOG").ok().as_deref());
    tracing_subscriber::registry()
        .with(fmt.with_filter(filter))
        .init();
}

/// The browser starts the app from JavaScript (`web::start`) once the thread pool is up.
#[cfg(target_arch = "wasm32")]
fn main() {}

/// The window's layout, kept between launches in eframe's storage (with the window size and
/// the panel widths, which eframe and egui keep themselves).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct UiState {
    show_left: bool,
    show_right: bool,
    pages_share: f32,
    /// Settings preferences (absent in states saved before them).
    #[serde(default)]
    prefs: Prefs,
    /// The welcome sheet and tips seen (absent before them: shown once more).
    #[serde(default)]
    onboarding: onboarding::Progress,
    /// Retain existing legacy paths only while their private migration cannot commit.
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(
        rename = "workspace",
        skip_deserializing,
        skip_serializing_if = "session::Session::is_empty"
    )]
    legacy_workspace: session::Session,
}

/// Settings preferences (the rest lives in egui's options and the panels).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Prefs {
    /// macOS: the blurred, translucent window background.
    translucent: bool,
    /// The renderer for the next start.
    renderer: settings::Renderer,
    /// Names above top-level frames on the canvas.
    frame_labels: bool,
    /// A plain scroll wheel zooms (and pans with ⌘ / Ctrl).
    scroll_zooms: bool,
    /// Moved layers snap to their siblings and frame, with guides.
    snapping: bool,
    /// Shortcuts changed in Settings → Shortcuts.
    keymap: keymap::Keymap,
    /// The Recents page lists files in rows instead of cards.
    recents_list: bool,
    /// Desktop access only; browser bridge/relay connection rules are separate.
    #[cfg_attr(target_arch = "wasm32", serde(skip))]
    agents: settings::AgentPrefs,
    /// Settings → About: ask GitHub for a newer release once per launch (off until turned on).
    #[cfg_attr(target_arch = "wasm32", serde(skip))]
    check_updates: bool,
    /// The release whose popup "Don't remind me of this version again" turned off for the
    /// check at start ("" for none). A newer release, or Check now, shows its popup.
    #[cfg_attr(target_arch = "wasm32", serde(skip))]
    skip_update: String,
    /// Settings → Text size, or ⌘+ / ⌘−: egui's zoom factor (1 is 100 %).
    text_size: f32,
    /// A folder of shader code (Figma's "View code" zips) for every file, watched.
    #[cfg_attr(target_arch = "wasm32", serde(skip))]
    shader_folder: Option<PathBuf>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            translucent: true,
            renderer: settings::Renderer::Automatic,
            frame_labels: true,
            scroll_zooms: false,
            snapping: true,
            keymap: keymap::Keymap::default(),
            recents_list: false,
            agents: settings::AgentPrefs::default(),
            check_updates: false,
            skip_update: String::new(),
            text_size: 1.0,
            shader_folder: None,
        }
    }
}

const UI_STATE_KEY: &str = "figstudio.ui";

struct Toast {
    text: String,
    error: bool,
    /// When it appeared and when it goes (egui time, seconds).
    born: f64,
    until: f64,
}

struct App {
    workers: Workers,
    tiles: tiles_view::Tiles,
    render_worker_lost: bool,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    tool: Tool,
    loading: Pending,
    /// A background worker is gone; reported once so the toast does not repeat every frame.
    worker_lost: state::Once,
    toasts: Vec<Toast>,
    /// Finished "Copy as PNG" renders (`region_png.rs`).
    png: region_png::Inbox,
    layer_filter: String,
    /// The sidebar lists assets (components, styles, variables) instead of layers.
    show_assets: bool,
    /// Share of the left dock's height given to the page list (the rest is layers).
    pages_share: f32,
    show_left: bool,
    show_right: bool,
    /// ⌘, (`settings.rs`).
    settings: settings::Settings,
    prefs: Prefs,
    /// File > Open Figma link and pending link requests.
    link: link_open::LinkOpen,
    #[cfg(any(target_os = "macos", windows))]
    native_menu: Option<menu_native::NativeMenu>,
    /// The shortcuts the native menu shows (`None` inside: none, while recording).
    #[cfg(any(target_os = "macos", windows))]
    native_keys: Option<Option<keymap::Keymap>>,
    cursor: Option<egui::Pos2>,
    /// `FIGSTUDIO_PROFILE=1` prints per-frame UI time and render times to stderr.
    profile: bool,
    /// macOS: no title bar; the traffic lights sit over the sidebar (`chrome.rs`).
    frameless: bool,
    /// ⌘L: search commands, files, pages and layers (`command.rs`).
    command: command::CommandBar,
    appearance: menu::Appearance,
    reduce_motion: bool,
    /// How Preview and Present size the screen (View → Prototype scaling).
    preview_scaling: preview::Scaling,
    /// The file the sidebar showed last frame, to slide it when the file changes.
    shown_file: Option<u64>,
    /// The canvas card from the last frame (toasts and the drop overlay sit on it).
    card_rect: Option<egui::Rect>,
    /// The Properties panel's rect this frame, and the rect of the container that holds it and
    /// the canvas card (`canvas_card` sets it for the next frame to paint).
    props_rect: Option<egui::Rect>,
    joined_rect: Option<egui::Rect>,
    /// What the canvas showed, so another file or page fades in over it (`chrome.rs`).
    crossfade: chrome::Crossfade,
    /// Closed files whose tiles a fade may still paint; dropped once none does.
    tiles_closed: Vec<u64>,
    /// The hidden sidebar is peeking out over the canvas (`chrome.rs`).
    peek: bool,
    /// Saved colours, symbols and names of spaces (`spaces.rs`).
    spaces: spaces::Store,
    /// A two-finger swipe over the sidebar (`swipe.rs`).
    swipe: swipe::Swipe,
    /// How far the sidebar's pages are moved (points, last frame) and how wide a page is.
    slide: f32,
    /// The slide is a far jump's short nudge (it fades), not a page turn (side by side).
    slide_nudge: bool,
    page_width: f32,
    /// Where each space's dot was drawn last frame (popovers open above it), the part of
    /// the footer they scroll in, and the file whose dot was last scrolled into view.
    space_dots: Vec<(u64, egui::Rect)>,
    /// The window title last sent (a viewport command asks for another frame, so it is
    /// sent only when it changes).
    window_title: String,
    dots_clip: egui::Rect,
    dot_in_view: (u64, f32),
    /// ⌘F: find text on the page (`find.rs`).
    find: find::FindBar,
    /// The space being edited (`space_editor.rs`).
    space_editing: Option<space_editor::SpaceEditor>,
    /// A popover that closed, drawn while it fades away.
    space_leaving: Option<space_editor::SpaceEditor>,
    /// macOS: the blur behind the transparent window; `None` keeps the gradient opaque.
    #[cfg(target_os = "macos")]
    vibrancy: Option<vibrancy::Vibrancy>,
    #[cfg(target_arch = "wasm32")]
    web: web::Inbox,
    /// The window size cap last sent (`gpu::cap_window`).
    #[cfg(not(target_arch = "wasm32"))]
    window_cap: Option<f32>,
    /// What draws the canvas tiles ("GPU (Metal)", "CPU"), for the status bar.
    renderer: String,
    /// Agent access: the MCP server (`mcp_host.rs`).
    mcp: mcp_host::McpHost,
    /// Settings → About's update check and install (`update.rs`).
    #[cfg(not(target_arch = "wasm32"))]
    updater: update::Updater,
    /// The welcome sheet and the one-time tips (`onboarding.rs`).
    onboarding: onboarding::Onboarding,
    /// Files opened before: the Recents page when none is open (`recents.rs`).
    recents: recents::Recents,
    /// The file the Recents page was shown from with the + (still the workspace's).
    recents_from: Option<u64>,
    /// Files later launches handed to this figstudio (`handoff.rs`).
    #[cfg(not(target_arch = "wasm32"))]
    handed_over: Option<handoff::Inbox>,
    /// The window, to bring it forward when files are handed over (`foreground_win.rs`).
    #[cfg(windows)]
    window: Option<foreground_win::Window>,
    /// Startup files still arriving from the decode workers.
    restoring: Option<session::Restore>,
    workspace_store: session_store::Store,
    /// Text payload captured from `egui::Event::Paste` when `⌘V` / `Ctrl+V` fires on the canvas.
    pending_paste_text: Option<String>,
    /// A close or quit waiting for the user's answer about unsaved edits (`unsaved.rs`).
    unsaved: Option<unsaved::Pending>,
    /// An in-flight asynchronous browser Save a copy (`unsaved.rs`).
    #[cfg(any(target_arch = "wasm32", test))]
    save_in_flight: Option<unsaved::InFlightSave>,
    #[cfg(any(target_arch = "wasm32", test))]
    next_save_id: u64,
    /// The user chose to quit without saving: the next window close goes through.
    quit_confirmed: bool,
    /// An update restart waiting on the unsaved-edits question: the bundle to start once
    /// the user agrees to quit.
    #[cfg(not(target_arch = "wasm32"))]
    restart_after_quit: Option<PathBuf>,
    /// Shader code for open files (`shader_code.rs`).
    shader_code: shader_code::State,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        let store = if cfg!(test) {
            session_store::Store::memory()
        } else {
            session_store::Store::load()
        };
        Self::with_workspace_store(cc, files, store)
    }

    fn with_workspace_store(
        cc: &eframe::CreationContext<'_>,
        files: Vec<PathBuf>,
        mut workspace_store: session_store::Store,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        theme::install_fonts(&cc.egui_ctx);
        // What the window looked like when it was last closed (eframe's storage).
        let saved = cc
            .storage
            .and_then(|s| eframe::get_value::<UiState>(s, UI_STATE_KEY));
        #[cfg(not(target_arch = "wasm32"))]
        let (workers, renderer, tiles) = {
            let mut tiles = tiles_view::Tiles::default();
            let state = cc.wgpu_render_state.as_ref();
            // The environment wins over Settings → Canvas.
            let env = std::env::var("FIGSTUDIO_RENDERER").ok().or_else(|| {
                saved
                    .as_ref()
                    .and_then(|s| s.prefs.renderer.env_value())
                    .map(str::to_owned)
            });
            let side = state.map(|s| s.device.limits().max_texture_dimension_2d);
            let kind = state.map(|s| s.adapter.get_info().device_type);
            let choice = gpu_tiles::choose(env.as_deref(), side, kind);
            let backend = state.map(|s| s.adapter.get_info().backend);
            tiles.gpu = state.map(gpu_tiles::Registry::new);
            let gpu = gpu_tiles::TileGpu::new(choice, state);
            let label = gpu_tiles::label(choice, backend);
            (Workers::with_gpu(&cc.egui_ctx, gpu), label, tiles)
        };
        #[cfg(target_arch = "wasm32")]
        let (workers, renderer, tiles) = {
            let mut tiles = tiles_view::Tiles::default();
            let (gpu, web_gpu, label) = gpu_tiles_web::start(cc.wgpu_render_state.as_ref());
            tiles.gpu = web_gpu;
            (Workers::with_gpu(&cc.egui_ctx, gpu), label, tiles)
        };
        let workspace = workspace_store.read(cc.storage);
        let mut app = App {
            workers,
            renderer,
            tiles,
            render_worker_lost: false,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            tool: Tool::Select,
            loading: Pending::default(),
            worker_lost: state::Once::default(),
            toasts: Vec::new(),
            png: Default::default(),
            layer_filter: String::new(),
            show_assets: false,
            pages_share: 0.55,
            show_left: true,
            show_right: true,
            settings: Default::default(),
            prefs: saved.as_ref().map(|s| s.prefs.clone()).unwrap_or_default(),
            link: Default::default(),
            #[cfg(any(target_os = "macos", windows))]
            native_menu: None,
            #[cfg(any(target_os = "macos", windows))]
            native_keys: None,
            cursor: None,
            profile: std::env::var_os("FIGSTUDIO_PROFILE").is_some(),
            frameless: cfg!(target_os = "macos"),
            command: Default::default(),
            // egui keeps the theme preference with its memory; the menu follows it.
            appearance: menu::Appearance::from(cc.egui_ctx.options(|o| o.theme_preference)),
            reduce_motion: anim::reduced(&cc.egui_ctx),
            preview_scaling: preview::Scaling::default(),
            shown_file: None,
            card_rect: None,
            props_rect: None,
            joined_rect: None,
            crossfade: chrome::Crossfade::default(),
            tiles_closed: Vec::new(),
            peek: false,
            // Tests never read or write the user's saved styles.
            spaces: if cfg!(test) {
                spaces::Store::memory()
            } else {
                spaces::Store::load()
            },
            space_editing: None,
            space_leaving: None,
            swipe: Default::default(),
            slide: 0.0,
            slide_nudge: false,
            page_width: 280.0,
            space_dots: Vec::new(),
            window_title: String::new(),
            dots_clip: egui::Rect::NOTHING,
            dot_in_view: (0, 0.0),
            find: Default::default(),
            pending_paste_text: None,
            unsaved: None,
            #[cfg(any(target_arch = "wasm32", test))]
            save_in_flight: None,
            #[cfg(any(target_arch = "wasm32", test))]
            next_save_id: 1,
            quit_confirmed: false,
            #[cfg(not(target_arch = "wasm32"))]
            restart_after_quit: None,
            shader_code: Default::default(),
            #[cfg(target_os = "macos")]
            vibrancy: None,
            #[cfg(target_arch = "wasm32")]
            web: web::Inbox::new(),
            #[cfg(not(target_arch = "wasm32"))]
            window_cap: None,
            mcp: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            // Tests never reach the network.
            updater: update::Updater::new(!cfg!(test)),
            // Tests turn it on themselves; it would cover every other test's window.
            onboarding: onboarding::Onboarding::new(
                saved
                    .as_ref()
                    .map(|s| s.onboarding.clone())
                    .unwrap_or_default(),
                !cfg!(test),
            ),
            // Tests never read or write the user's list.
            recents_from: None,
            #[cfg(not(target_arch = "wasm32"))]
            handed_over: None,
            #[cfg(windows)]
            window: None,
            recents: if cfg!(test) {
                recents::Recents::memory()
            } else {
                recents::Recents::load()
            },
            restoring: None,
            workspace_store,
        };
        if let Some(saved) = saved {
            app.show_left = saved.show_left;
            app.show_right = saved.show_right;
            app.pages_share = saved.pages_share.clamp(0.05, 0.95);
        }
        if let Some(access) = app.mcp.access() {
            *access.on = app.prefs.agents.on;
            *access.remote = app.prefs.agents.remote;
            access.remote_addr.clone_from(&app.prefs.agents.remote_addr);
        }
        // egui's own bounds for its zoom (`gui_zoom`); a damaged value starts at 100 %.
        let size = app.prefs.text_size;
        let size = if size.is_finite() {
            size.clamp(0.2, 5.0)
        } else {
            1.0
        };
        cc.egui_ctx.set_zoom_factor(size);
        app.restore_workspace(workspace, files);
        // What the last install left beside the app (the bundle it replaced). Tests never
        // touch the app's folder.
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) {
            update::clean_up_at_launch();
        }
        app
    }

    fn open(&mut self, path: PathBuf) {
        if let Some(restore) = &mut self.restoring {
            restore.explicitly_opened(&path);
        }
        self.open_file(path);
    }

    fn open_file(&mut self, path: PathBuf) {
        match open_action(
            &self.tabs.iter().map(|t| &t.path).collect::<Vec<_>>(),
            &mut self.loading,
            &path,
        ) {
            OpenAction::Focus(i) => self.active = i,
            // The browser opens files through `web::Inbox` (no paths there).
            #[cfg(not(target_arch = "wasm32"))]
            OpenAction::Load => self.workers.load(path),
            #[cfg(target_arch = "wasm32")]
            OpenAction::Load => self.loading.finish(&path),
            OpenAction::Ignore => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn open_dialog(&mut self, ctx: &egui::Context) {
        self.web.pick_files(ctx);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_dialog(&mut self, _ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Figma file", &["fig"])
            .pick_files()
        {
            for f in files {
                self.open(f);
            }
        }
    }

    /// Tells the user a background worker died. Once only: `poll` runs every frame and a dead
    /// channel stays dead.
    fn report_worker_lost(&mut self, ctx: &egui::Context) {
        if self.worker_lost.first_time() {
            self.toast(ctx, "A background worker stopped; reopen the file.", true);
        }
    }

    /// Whether the active tab is in Present.
    fn presenting(&self) -> bool {
        self.tabs
            .get(self.active)
            .and_then(|t| t.preview.as_ref())
            .is_some_and(|p| p.present)
    }

    fn toast(&mut self, ctx: &egui::Context, text: impl Into<String>, error: bool) {
        let now = ctx.input(|i| i.time);
        self.toasts.push(Toast {
            text: text.into(),
            error,
            born: now,
            until: now + if error { 8.0 } else { 3.0 },
        });
    }

    /// Whether the window background is see-through (macOS with the blur attached).
    fn translucent(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.vibrancy.is_some() && self.prefs.translucent
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn tab(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    /// Closes tab `i` without asking (see `close` in `unsaved.rs`).
    fn close_now(&mut self, i: usize) {
        if i < self.tabs.len() {
            let previous = self.tabs.get(self.active).map(|t| t.id);
            // A space popover on this file saves first: its style lives only on the tab.
            if self.space_editing.as_ref().map(|e| e.tab) == Some(self.tabs[i].id) {
                self.commit_space_editor();
            }
            // On the Recents page (after the last space) it stays.
            let home = self.active >= self.tabs.len();
            let closed = self.tabs.remove(i);
            if self.unsaved == Some(unsaved::Pending::Tab(closed.id)) {
                self.unsaved = None;
            }
            #[cfg(target_arch = "wasm32")]
            web::forget_upload(closed.id);
            self.workers.close_tab(closed.id);
            let (lineage, instance) = (closed.doc.lineage, closed.doc.instance);
            if !self.tabs.iter().any(|t| t.doc.lineage == lineage) {
                self.workers.close_document(lineage);
            }
            if !self.tabs.iter().any(|t| t.doc.instance == instance) {
                // Its picture may be what the next file fades in over (`canvas_card`).
                let mut forget = |doc: u64| {
                    if !self.tiles_closed.contains(&doc) {
                        self.tiles_closed.push(doc);
                    }
                };
                forget(instance);
                for layer in closed.draw_layers() {
                    forget(layer.doc);
                }
                if let Some(preview) = &closed.preview {
                    forget(preview.drawn.0);
                    for &doc in preview.complete.values() {
                        forget(doc);
                    }
                }
            }
            if home {
                self.active = self.tabs.len();
                // The file the page came from closed: the one beside it, as a shown one would.
                if self.recents_from == Some(closed.id) {
                    let beside = i.min(self.tabs.len().saturating_sub(1));
                    self.recents_from = self.tabs.get(beside).map(|t| t.id);
                }
            } else if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            } else if self.active > i {
                self.active -= 1;
            }
            self.workspace_closed(&closed, previous);
        }
    }

    fn export(&mut self, ctx: &egui::Context, selection_only: bool, format: worker::ExportFormat) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let root = if selection_only {
            tab.selection.unwrap_or(tab.page)
        } else {
            tab.page
        };
        self.export_root(ctx, root, format);
    }

    /// Exports `root` of the active tab as `format`: a save dialog (desktop) or a download
    /// (browser), then the render on a worker; a toast says how it went.
    fn export_root(
        &mut self,
        ctx: &egui::Context,
        root: figstudio_fig::Guid,
        format: worker::ExportFormat,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let name = tab
            .doc
            .node(root)
            .and_then(|n| n.data.text("name"))
            .filter(|n| !n.is_empty())
            .unwrap_or("export")
            .replace(['/', '\\'], "_");
        self.export_named(ctx, root, format, name);
    }

    fn export_settings(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        match export_settings::jobs(&tab.doc, &tab.selected()) {
            Ok(mut jobs) if jobs.len() == 1 && jobs[0].gap.is_empty() => {
                if let Some(job) = jobs.pop() {
                    self.export_named(ctx, job.root, job.format, job.name);
                }
            }
            Ok(jobs) => self.export_named(
                ctx,
                tab.page,
                worker::ExportFormat::Batch(jobs),
                "exports".into(),
            ),
            Err(e) => self.toast(ctx, e.to_string(), true),
        }
    }

    fn export_named(
        &mut self,
        ctx: &egui::Context,
        root: figstudio_fig::Guid,
        format: worker::ExportFormat,
        name: String,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (doc, source) = (tab.doc.clone(), tab.source.clone());
        #[cfg(target_arch = "wasm32")]
        {
            let file = format!("{name}.{}", format.extension());
            let images = self.workers.images();
            let started = self
                .workers
                .run_export(self.web.exports_tx.clone(), move || {
                    let bytes = export_bytes(images, &doc, source.as_ref(), root, format);
                    (file, bytes)
                });
            match started {
                Ok(()) => self.toast(ctx, "Exporting…", false),
                Err(e) => self.toast(ctx, e, true),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.save_export(ctx, doc, source, root, &name, format);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_export(
        &mut self,
        ctx: &egui::Context,
        doc: std::sync::Arc<figstudio_fig::Document>,
        source: Option<source::Source>,
        root: figstudio_fig::Guid,
        name: &str,
        format: worker::ExportFormat,
    ) {
        let ext = format.extension();
        // UI tests write into the temporary folder instead of asking.
        let chosen = if cfg!(test) {
            Some(std::env::temp_dir().join(format!(
                "figstudio-ui-export-{}-{name}.{ext}",
                std::process::id()
            )))
        } else {
            rfd::FileDialog::new()
                .add_filter(format.label(), &[ext])
                .set_file_name(format!("{name}.{ext}"))
                .save_file()
        };
        let Some(path) = chosen else {
            return;
        };
        // The render and encode run off the UI thread on an immutable snapshot of the
        // document. The result comes back through `poll`, which reports it once.
        if let Err(e) = self.workers.export(doc, root, format, path, source) {
            self.toast(ctx, e, true);
        }
    }

    /// Saves a `.fig` copy of the active tab (never overwriting the original unless explicitly
    /// picked in the save dialog).
    fn save_copy(&mut self, ctx: &egui::Context) {
        self.save_copy_for(ctx, false);
    }

    /// Saves a `.fig` copy of the active tab and routes its result through
    /// [`App::finish_save_copy`], closing the tab only when `close_after` is set and the saved
    /// snapshot still matches the tab on completion.
    pub(crate) fn save_copy_for(&mut self, ctx: &egui::Context, close_after: bool) {
        let Some(snapshot) = self.tabs.get(self.active).map(unsaved::SaveSnapshot::of) else {
            return;
        };
        #[cfg(any(target_arch = "wasm32", test))]
        if let Some(action) = self.check_in_flight_save(snapshot, close_after) {
            self.handle_in_flight_save_action(ctx, snapshot, close_after, action);
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let stem = tab.title().replace(['/', '\\'], "_");
        let default_name = format!("{stem}-edited.fig");
        #[cfg(target_arch = "wasm32")]
        {
            if tab.doc.is_lazy() {
                let doc = tab.doc.clone();
                match self.begin_async_save_copy(snapshot, close_after) {
                    Ok(save_id) => {
                        match self
                            .web
                            .save_lazy_copy(ctx, save_id, snapshot.tab, doc, default_name)
                        {
                            Ok(()) => self.toast(ctx, "Saving copy…", false),
                            Err(e) => self.complete_async_save_copy(
                                ctx,
                                save_id,
                                unsaved::SaveOutcome::Err(e.into()),
                            ),
                        }
                    }
                    Err(action) => {
                        self.handle_in_flight_save_action(ctx, snapshot, close_after, action);
                    }
                }
                return;
            }
            let outcome = match tab.doc.to_bytes() {
                Ok(bytes) => {
                    match web::download(&default_name, "application/octet-stream", &bytes) {
                        Ok(()) => unsaved::SaveOutcome::Downloaded(default_name),
                        Err(e) => unsaved::SaveOutcome::Err(e.to_string()),
                    }
                }
                Err(e) => unsaved::SaveOutcome::Err(e.to_string()),
            };
            self.finish_save_copy(ctx, snapshot, close_after, outcome);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let chosen = if cfg!(test) {
                Some(std::env::temp_dir().join(format!(
                    "figstudio-ui-savecopy-{}-{default_name}",
                    std::process::id()
                )))
            } else {
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("Figma file", &["fig"])
                    .set_file_name(&default_name);
                if let Some(dir) = tab.real_path.parent().filter(|p| p.exists()) {
                    dialog = dialog.set_directory(dir);
                }
                dialog.save_file()
            };
            let outcome = match chosen {
                None => unsaved::SaveOutcome::Cancelled,
                Some(path) => {
                    let lazy_src = tab.real_path.exists().then_some(tab.real_path.as_path());
                    match tab.doc.save_copy_checked(lazy_src, &path, true, false) {
                        // A copy does not hold the tab's edits: the tab stays unsaved.
                        Ok(saved_to) => unsaved::SaveOutcome::Saved(saved_to.display().to_string()),
                        Err(e) => unsaved::SaveOutcome::Err(e.to_string()),
                    }
                }
            };
            self.finish_save_copy(ctx, snapshot, close_after, outcome);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(problem) = self.workspace_store.take_problem() {
            self.toast(ctx, problem, true);
        }
        loop {
            let msg = match classify(self.workers.load_rx.try_recv()) {
                Poll::Msg(msg) => msg,
                Poll::Empty => break,
                Poll::Disconnected => {
                    self.report_worker_lost(ctx);
                    break;
                }
            };
            match msg {
                Loaded::Ok {
                    path,
                    doc,
                    doc_key,
                    real_path,
                    source,
                    cjk,
                    shaders,
                } => {
                    self.loading.finish(&path);
                    #[cfg(target_arch = "wasm32")]
                    self.web
                        .symbols
                        .load_if_needed(ctx, &doc, &path.to_string_lossy());
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = cjk;
                    if self.reuse_loaded_file(ctx, &path, real_path.as_deref()) {
                        continue;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let automatic = self
                        .restoring
                        .as_ref()
                        .is_some_and(|restore| restore.is_automatic(&path));
                    let id = self.next_id;
                    self.next_id += 1;
                    #[cfg(target_arch = "wasm32")]
                    web::bind_upload(&path, id);
                    #[cfg(target_arch = "wasm32")]
                    self.web.load_cjk_for(ctx, cjk, id);
                    let mut tab = Tab::new(id, path.clone(), doc, source)
                        .with_doc_key(doc_key)
                        .with_real_path(real_path);
                    tab.shaders.beside = shaders;
                    tab.tint = theme::pick_tint(&tab.title(), self.tabs.iter().map(|t| t.tint));
                    let title = tab.title();
                    tab.style = self
                        .spaces
                        .lookup(spaces::FileId::of(&tab, &title))
                        .unwrap_or_default();
                    let previous = self.tabs.get(self.active).map(|t| t.id);
                    self.tabs.push(tab);
                    self.active = self.tabs.len() - 1;
                    self.apply_shaders(self.active);
                    self.workspace_finished(&path, previous, None);
                    if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                        self.link_loaded(ctx, &path, i);
                        // After the link: the picture is of the page it shows. A file the
                        // workspace reopened by itself is not listed again (the browser lists
                        // only files picked or dropped there).
                        #[cfg(not(target_arch = "wasm32"))]
                        let listed = !automatic;
                        #[cfg(target_arch = "wasm32")]
                        let listed = true;
                        if listed {
                            self.note_recent(ctx, i);
                        }
                    }
                }
                Loaded::Err {
                    path,
                    real_path,
                    message,
                } => {
                    self.loading.finish(&path);
                    #[cfg(target_arch = "wasm32")]
                    web::fail_upload(&path);
                    #[cfg(not(target_arch = "wasm32"))]
                    self.recents.load_failed(&path);
                    self.link_failed(&path, real_path);
                    self.workspace_finished(&path, self.tabs.get(self.active).map(|t| t.id), None);
                    self.toast(
                        ctx,
                        format!("Could not open {}: {message}", path.display()),
                        true,
                    );
                }
            }
        }
        loop {
            match classify(self.workers.render_rx.try_recv()) {
                Poll::Msg(done) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == done.tab) {
                        self.tiles.accept(ctx, tab, done);
                    }
                }
                Poll::Empty => break,
                Poll::Disconnected => {
                    self.render_worker_lost = true;
                    self.report_worker_lost(ctx);
                    break;
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.tiles.pump_gpu(&mut self.tabs);
        #[cfg(not(target_arch = "wasm32"))]
        while let Ok(done) = self.workers.export_rx.try_recv() {
            match done.result {
                Ok(gaps) => {
                    let text = exported_text(&done.path.display().to_string(), &gaps);
                    self.toast(ctx, text, false);
                }
                Err(e) => self.toast(ctx, figstudio_fig::one_line(e.as_ref()), true),
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.poll_web(ctx);
        self.recents.sync(ctx);
        #[cfg(target_arch = "wasm32")]
        if let Some(n) = web::take_page_request()
            && let Some(tab) = self.tab()
            && let Some(page) = tab.page_at(n)
        {
            tab.set_page(page);
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let dropped = self.take_shader_zips(ctx, dropped);
        for f in dropped {
            #[cfg(target_arch = "wasm32")]
            {
                self.web.read_dropped(ctx, f);
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let path = f.path().to_path_buf();
            #[cfg(not(target_arch = "wasm32"))]
            if path.is_absolute() && path.exists() {
                self.open(path);
            } else {
                match f.bytes() {
                    Ok(bytes) => match open_action(
                        &self.tabs.iter().map(|t| &t.path).collect::<Vec<_>>(),
                        &mut self.loading,
                        &path,
                    ) {
                        OpenAction::Load => self.workers.load_bytes(path, bytes),
                        OpenAction::Focus(i) => self.active = i,
                        OpenAction::Ignore => {}
                    },
                    Err(e) => self.toast(ctx, format!("Could not read dropped file: {e}"), true),
                }
            }
        }
        let now = ctx.input(|i| i.time);
        self.toasts.retain(|t| t.until > now);
    }

    #[cfg(target_arch = "wasm32")]
    fn poll_web(&mut self, ctx: &egui::Context) {
        self.web.serve_ranges(ctx);
        if canvas_fonts::sync(ctx) {
            self.workers.fonts_changed();
            self.tiles.fonts_changed(self.workers.images_arrived());
            for tab in &mut self.tabs {
                self.tiles.forget(tab.doc.instance);
                tab.tile_requests.clear();
            }
            for i in 0..self.tabs.len() {
                self.refresh_recent_thumbnail(ctx, i);
            }
        }
        let mut cjk_updated = false;
        while let Ok((variant, font)) = self.web.fonts.try_recv() {
            if variant != self.web.font_variant() {
                continue;
            }
            match font {
                Ok(bytes) => {
                    theme::add_cjk_font(ctx, bytes);
                    cjk_updated = true;
                    self.web.font_state = web::FontState::Loaded;
                }
                Err(e) => {
                    self.web.font_state = web::FontState::Failed;
                    self.toast(
                        ctx,
                        format!(
                            "Could not load the CJK font: {}",
                            figstudio_fig::one_line(e.as_ref())
                        ),
                        true,
                    );
                }
            }
        }
        // set_fonts applies next frame; don't overwrite a pending CJK update with old definitions.
        if !cjk_updated && let Some(error) = self.web.symbols.poll(ctx) {
            self.toast(
                ctx,
                format!(
                    "Could not load symbol fonts: {}",
                    figstudio_fig::one_line(error.as_ref())
                ),
                true,
            );
        }
        while let Ok(picked) = self.web.files.try_recv() {
            match picked {
                web::Picked::Bytes(path, bytes, pick) => {
                    if self.loading.begin(&path) {
                        web::start_upload(&path, pick);
                        self.workers.load_bytes(path, bytes);
                    } else {
                        web::discard_upload(pick);
                    }
                }
                web::Picked::Lazy {
                    name,
                    file,
                    entries,
                    eager,
                    meta,
                    pick,
                    doc_key,
                } => {
                    // Made first: on a duplicate open, dropping it releases the `File`.
                    let source = self.web.source(file);
                    if self.loading.begin(&name) {
                        web::start_upload(&name, pick);
                        self.workers.decode(name, false, move || {
                            Ok((
                                web::decode_lazy(entries, eager, meta)?,
                                Some(source),
                                Some(doc_key),
                            ))
                        });
                    } else {
                        web::discard_upload(pick);
                    }
                }
                web::Picked::Failed(e) => self.toast(ctx, e, true),
                web::Picked::Unavailable { name, handle, why } => {
                    let shown = name.display().to_string();
                    let text = match why {
                        crate::recents_web::Unavailable::Missing => {
                            let id = recents::Id {
                                path: name,
                                handle: Some(handle),
                            };
                            self.recents.set_missing(&id, true);
                            format!("{shown} was moved or deleted. Pick it where it is now.")
                        }
                        crate::recents_web::Unavailable::Denied => format!(
                            "figstudio was not allowed to open {shown}. Click it again to allow it."
                        ),
                    };
                    self.toast(ctx, text, true);
                }
            }
        }
        while let Ok((name, bytes)) = self.web.exports.try_recv() {
            let ext = name.rsplit('.').next().unwrap_or_default();
            let mime = match figstudio_video::Format::from_extension(ext) {
                Some(motion) => motion.mime(),
                None if ext == "svg" => "image/svg+xml",
                None => "image/png",
            };
            match bytes.and_then(|(bytes, gaps)| {
                web::download(&name, mime, &bytes)?;
                Ok(gaps)
            }) {
                Ok(gaps) => self.toast(ctx, exported_text(&name, &gaps), false),
                Err(e) => self.toast(ctx, figstudio_fig::one_line(e.as_ref()), true),
            }
        }
        while let Ok(done) = self.web.saves.try_recv() {
            self.complete_async_save_copy(ctx, done.id, done.outcome);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // The unsaved-edits question is modal: its own buttons and Escape only.
        if self.unsaved.is_some() {
            return;
        }
        // Recording a new shortcut in Settings: every key goes there.
        if self.settings.recording().is_some() {
            return;
        }
        // The welcome sheet is modal while open: its own keys only (fading out it takes
        // none, so a shortcut pressed right after closing it works).
        if self.onboarding.sheet_open() {
            self.welcome_keys(ctx);
            return;
        }
        let keys = |b: keymap::Binding| self.prefs.keymap.get(b);
        // The command bar is modal, also while it fades out (it still covers the app): only
        // its own shortcut (which closes or reopens it) gets through, so nothing changes the
        // file under its results.
        if self.command.is_up(ctx) {
            if !self.native_takes(menu::Action::CommandBar, keys(keymap::Binding::CommandBar))
                && let Some(s) = keys(keymap::Binding::CommandBar)
                && ctx.input_mut(|i| i.consume_shortcut(&s))
            {
                self.command.toggle(ctx);
            }
            return;
        }
        // Keys without ⌘ / Ctrl / Alt wait while text is typed or a panel is up (or fading).
        let quiet = ctx.egui_wants_keyboard_input()
            || self.settings.is_up(ctx)
            || self.space_popover_up()
            || self.update_notes_up();
        // Most modifiers first: a Ctrl+Tab pattern also matches Ctrl+Shift+Tab.
        let mut bindings: Vec<(keymap::Binding, KeyboardShortcut)> = keymap::Binding::ALL
            .into_iter()
            .filter_map(|b| keys(b).map(|s| (b, s)))
            .collect();
        bindings.sort_by_key(|(_, s)| {
            let m = s.modifiers;
            std::cmp::Reverse(
                u8::from(m.command) + u8::from(m.ctrl) + u8::from(m.alt) + u8::from(m.shift),
            )
        });
        let in_preview = self
            .tabs
            .get(self.active)
            .is_some_and(|t| t.preview.is_some());
        let modal_open = self.find.is_open() || self.link.window || self.settings.is_up(ctx);
        // Canvas editing modes take their keys before document shortcuts when the canvas can edit.
        if !quiet
            && !modal_open
            && !in_preview
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            text_edit::keys(ctx, tab);
            if !editor::shape_builder_keys(ctx, tab) {
                editor::vector_keys(ctx, tab, self.tool == canvas::Tool::Pen);
            }
        }
        let mut captured_paste: Option<String> = None;
        let mut run = Vec::new();
        for (binding, shortcut) in bindings {
            use keymap::Binding as B;
            let action = binding.action();
            let plain = keymap::Binding::is_plain(&shortcut);
            let is_edit_or_create = matches!(
                binding,
                B::Undo
                    | B::Redo
                    | B::CopyForFigma
                    | B::PasteFromFigma
                    | B::DuplicateSelection
                    | B::DeleteSelection
                    | B::FrameTool
                    | B::SectionTool
                    | B::RectTool
                    | B::EllipseTool
                    | B::LineTool
                    | B::StarTool
                    | B::PolygonTool
                    | B::SliceTool
                    | B::TextTool
                    | B::PenTool
            );
            if (is_edit_or_create && in_preview)
                || (matches!(binding, B::SelectChild | B::SelectParent)
                    && (quiet || self.find.is_open() || self.command.is_up(ctx)))
                || (binding == B::PasteFromFigma && modal_open)
                || ((plain
                    || matches!(
                        binding,
                        B::Copy | B::PasteFromFigma | B::Undo | B::Redo | B::DuplicateSelection
                    ))
                    && quiet)
                || (binding == B::SelectAll && quiet)
                // ⌥ letters type characters in fields (⌥A is "å"), so edit shortcuts wait too.
                || (matches!(binding, B::Edit(_)) && (quiet || in_preview))
                || self.native_takes(action, Some(shortcut))
                || (matches!(binding, B::NextMatch | B::PreviousMatch) && !self.find.is_open())
            {
                continue;
            }
            let default = keymap::same(&shortcut, &binding.default_keys());
            let pressed = ctx.input_mut(|i| match binding {
                // Shift+digit: the logical key depends on the layout (Shift+1 is `!` on US
                // layouts), so the default also matches the physical key.
                B::ZoomFit if default => shifted_digit(i, Key::Num1, Some(Key::Exclamationmark)),
                B::ActualSize if default => shifted_digit(i, Key::Num0, None),
                // Platform clipboard integrations send Copy and Paste without a key event.
                B::Copy if default => {
                    let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
                    i.events.retain(|e| !matches!(e, egui::Event::Copy));
                    i.consume_shortcut(&shortcut) || copy
                }
                // The platform's paste arrives as `Event::Paste` (no key event), so it pastes
                // whatever the binding's own shortcut is.
                B::PasteFromFigma => {
                    let mut pasted = None;
                    i.events.retain(|e| match e {
                        egui::Event::Paste(s) => {
                            if pasted.is_none() {
                                pasted = Some(s.clone());
                            }
                            false
                        }
                        _ => true,
                    });
                    if let Some(s) = pasted {
                        captured_paste = Some(s);
                        true
                    } else {
                        i.consume_shortcut(&shortcut)
                    }
                }
                B::DeleteSelection if default => {
                    i.consume_shortcut(&shortcut)
                        || (i.key_pressed(Key::Delete) && i.modifiers.is_none())
                }
                // `+` where it needs no Shift (a keypad) zooms in too. Not with ⌘ / Ctrl:
                // that is egui's zoom of the whole UI (larger text).
                B::ZoomIn if default => {
                    i.consume_shortcut(&shortcut)
                        || (i.key_pressed(Key::Plus) && i.modifiers.is_none())
                }
                _ => i.consume_shortcut(&shortcut),
            });
            if pressed {
                run.push(action);
            }
        }
        if captured_paste.is_some() {
            self.pending_paste_text = captured_paste;
        }
        for action in run {
            self.apply(action, ctx);
        }
        // Escape cancels an active canvas drag first (keeping selection), then Preview, then
        // the find bar, and finally clears the selection.
        if !quiet
            && !layers_edit::is_renaming(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            if let Some(tab) = self
                .tabs
                .get_mut(self.active)
                .filter(|t| t.edit_drag.is_some())
            {
                crate::editor::cancel_edit_drag(tab);
            } else if let Some(tab) = self.tabs.get_mut(self.active)
                && tab.preview.is_none()
                && tab.image_crop.take().is_some()
            {
                // Escape leaves image repositioning before clearing the layer selection.
            } else if let Some(tab) = self.tabs.get_mut(self.active)
                && tab.preview.is_none()
                && tab.image_edit.take().is_some()
            {
                // Escape leaves Edit image before clearing the layer selection.
            } else if let Some(tab) = self.tabs.get_mut(self.active)
                && tab.preview.is_none()
                && tab.gradient.take().is_some()
            {
                // Escape leaves gradient handles before clearing the layer selection.
            } else if let Some(tab) = self
                .tabs
                .get_mut(self.active)
                .filter(|t| t.preview.is_some())
            {
                tab.stop_preview();
            } else if self.find.is_open() {
                self.find.hide();
            } else {
                self.apply(menu::Action::ClearSelection, ctx);
            }
        }
        // Arrow keys nudge the selection by 1, with Shift by 10 (page units).
        if !quiet
            && !in_preview
            && !modal_open
            && let Some(tab) = self.tabs.get_mut(self.active)
            && !tab.selected().is_empty()
            && tab.text_select.is_none()
        {
            let step = if ctx.input(|i| i.modifiers.shift) {
                10.0
            } else {
                1.0
            };
            for (key, dx, dy) in [
                (Key::ArrowLeft, -step, 0.0),
                (Key::ArrowRight, step, 0.0),
                (Key::ArrowUp, 0.0, -step),
                (Key::ArrowDown, 0.0, step),
            ] {
                let pressed = ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, key)
                        || i.consume_key(egui::Modifiers::SHIFT, key)
                });
                if pressed {
                    editor::nudge(tab, dx, dy);
                }
            }
        }
    }

    /// Numbers only (no names or content), for automated browser checks: see
    /// `window.figstudioStatus` in `web.rs`.
    #[cfg(target_arch = "wasm32")]
    fn status_json(&self) -> String {
        let tab = self.tabs.get(self.active);
        let s = tab.map(|t| &t.stats);
        let page = tab.and_then(Tab::page_index);
        format!(
            concat!(
                r#"{{"tabs":{},"loading":{},"page":{},"pages":{},"zoom":{},"drawn":{},"#,
                r#""culled":{},"images_loading":{},"images_missing":{},"render_ms":{:.1},"#,
                r#""image_cache_bytes":{},"images_arrived":{},"busy":{},"errors":{},"#,
                r#""cjk_font":"{:?}","cjk_variant":"{}","renderer":"{}","gpu_fallback_tiles":{},"#,
                r#""shaders_missing":{},"preview":{}}}"#
            ),
            self.tabs.len(),
            self.loading.len(),
            page.map_or(-1, |p| p as i64),
            tab.map_or(0, |t| t.doc.pages.len() + t.doc.internal_pages.len()),
            tab.map_or(0.0, |t| t.view.zoom),
            s.map_or(0, |s| s.nodes),
            s.map_or(0, |s| s.culled),
            s.map_or(0, |s| s.images_loading),
            s.map_or(0, |s| s.missing_images),
            tab.map_or(0.0, |t| t.render_time.as_secs_f64() * 1000.0),
            self.workers.images().bytes(),
            self.workers.images_arrived(),
            self.workers.busy(),
            self.toasts.iter().filter(|t| t.error).count(),
            self.web.font_state,
            self.web.font_variant().code(),
            // A fixed name ("GPU (WebGPU)", "CPU"): no device or driver names.
            self.renderer,
            s.map_or(0, |s| s.gpu_fallback_tiles),
            tab.map_or(0, |t| t.shaders.missing.len()),
            tab.is_some_and(|t| t.preview.is_some()),
        )
    }
}

/// Shift+digit. The logical key depends on the keyboard layout (Shift+1 is `!` on US layouts),
/// so match the physical key too.
fn shifted_digit(i: &egui::InputState, digit: Key, shifted: Option<Key>) -> bool {
    i.events.iter().any(|e| match e {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } => {
            (modifiers.shift && (*key == digit || *physical_key == Some(digit)))
                || shifted == Some(*key)
        }
        _ => false,
    })
}

impl eframe::App for App {
    /// Runs before every `ui`, and also when the window is not drawn (minimized: eframe
    /// skips `ui` then), so files a later launch hands over are taken either way.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.open_handed_over(ctx);
            self.poll_update(ctx);
        }
        // A hidden browser tab runs only this, on a throttled timer: keep agent access
        // alive there (keepalive, reconnect, reveals, edits, image reads) and keep unload
        // protection synchronized without waiting for a painted frame.
        #[cfg(target_arch = "wasm32")]
        {
            if web::page_hidden() {
                self.web.serve_ranges(ctx);
                while let Ok(done) = self.web.saves.try_recv() {
                    self.complete_async_save_copy(ctx, done.id, done.outcome);
                }
                if let Some(error) = self.mcp.frame(&mut self.tabs, &mut self.active) {
                    self.toast(ctx, error, true);
                }
                self.mcp.sync(ctx, &self.tabs, self.active);
            }
            web::set_unsaved(self.any_unsaved());
        }
    }

    /// Transparent only where the window blurs what is behind it (macOS with the blur
    /// attached); everywhere else an opaque colour under the gradient.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.translucent() {
            [0.0; 4]
        } else {
            visuals.window_fill.to_normalized_gamma_f32()
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let mut prefs = self.prefs.clone();
        if let Some(access) = self.mcp.access() {
            prefs.agents = settings::AgentPrefs {
                on: *access.on,
                remote: *access.remote,
                remote_addr: access.remote_addr.clone(),
            };
        }
        let workspace = session::Session::capture(self);
        self.workspace_store.save(&workspace);
        let state = UiState {
            show_left: self.show_left,
            show_right: self.show_right,
            pages_share: self.pages_share,
            prefs,
            onboarding: self.onboarding.progress.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            legacy_workspace: self.workspace_store.legacy_backup(),
        };
        eframe::set_value(storage, UI_STATE_KEY, &state);
    }

    fn on_exit(&mut self) {
        self.commit_space_editor();
        self.mcp.stop();
        // eframe drops the app before it closes the window: freeing a big document node by
        // node froze the window for seconds. The process is ending, so the OS takes it back.
        std::mem::forget(std::mem::take(&mut self.tabs));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.workspace_store.take_migration()
            && let Some(storage) = frame.storage_mut()
        {
            self.save(storage);
            storage.flush();
        }
        let started = web_time::Instant::now();
        self.frame_ui(ui);
        #[cfg(not(target_arch = "wasm32"))]
        gpu::cap_window(ui.ctx(), &mut self.window_cap);
        #[cfg(target_arch = "wasm32")]
        {
            web::set_unsaved(self.any_unsaved());
            web::cap_canvas(ui.ctx().input(|i| i.max_texture_side));
            web::publish_status(&self.status_json());
        }
        if self.profile {
            let tab = self.tabs.get(self.active);
            tracing::info!(
                "profile ui {:.1} ms; last render {:.1} ms, {} drawn, {} culled",
                started.elapsed().as_secs_f64() * 1000.0,
                tab.map_or(0.0, |t| t.render_time.as_secs_f64() * 1000.0),
                tab.map_or(0, |t| t.stats.nodes),
                tab.map_or(0, |t| t.stats.culled),
            );
        }
    }
}

impl App {
    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.poll_shader_code(&ctx);
        if let Some(tab) = self.tabs.get_mut(self.active) {
            editor::image_pick::poll(&ctx, tab);
        }
        if let Some(error) = self.mcp.frame(&mut self.tabs, &mut self.active) {
            self.toast(&ctx, error, true);
        }
        // A shortcut being recorded takes the keys before anything else sees them.
        if self.unsaved.is_none() {
            self.record_shortcut(&ctx);
        }
        // Polled first, so a listing that came back this frame is not still counted as
        // blocked for the links taken next.
        self.poll_link_searches(&ctx);
        for ask in self.mcp.take_links() {
            self.go_to_link_at(&ctx, &ask.link, Some(ask.done), ask.asked);
        }
        self.native_events(&ctx);
        // Ahead of the shortcuts: the dialog's Escape must be consumed first.
        self.mcp.confirm(&ctx);
        let unsaved_up = self.unsaved_confirm(&ctx);
        let unsaved_blocked = unsaved_up || self.unsaved.is_some();
        if unsaved_blocked {
            // One global input barrier behind the unsaved-edits modal: unsaved_confirm already
            // handled its own buttons, Escape, and focus capture on Order::Debug; strip raw
            // keyboard, text, clipboard, scroll, and zoom events so nothing behind it acts.
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Ime(_)
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Zoom(_)
                    )
                });
            });
        }
        // Before anything this frame moves focus (the command field, the welcome sheet): a
        // modal that opened remembers what had focus; one that closed gives it back at the
        // end of the frame (`give_focus_back`).
        // Settings → Text size and ⌘+ / ⌘− both change egui's zoom; Prefs keeps it.
        self.prefs.text_size = ctx.zoom_factor();
        crate::a11y::restore_focus(&ctx, "welcome", self.onboarding.sheet_open());
        crate::a11y::restore_focus(&ctx, "command-bar", self.command.is_open());
        crate::a11y::restore_focus(&ctx, "settings", self.settings.is_open());
        if !unsaved_blocked {
            self.shortcuts(&ctx);
        }
        // The right-click menus show shortcuts from the user's keymap.
        let keymap = self.prefs.keymap.clone();
        ctx.data_mut(|d| d.insert_temp(crate::menu_egui::keymap_id(), keymap));
        self.menu_windows(&ctx);
        let space_held = ctx.input(|i| i.key_down(Key::Space)) && !ctx.egui_wants_keyboard_input();
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

        self.note_active_file(&ctx);
        // The sidebar records where the tips point as it draws.
        self.onboarding.targets = Default::default();
        // The menu's check mark follows the real setting (a host may turn motion off too).
        self.reduce_motion = anim::reduced(&ctx);
        let p = theme::palette(&ctx);
        #[cfg(target_os = "macos")]
        if let Some(blur) = &mut self.vibrancy {
            blur.set_dark(p.dark);
        }
        chrome::paint_gradient(
            &ctx.layer_painter(egui::LayerId::background()),
            ctx.content_rect(),
            self.tint_now(&ctx),
            if self.translucent() {
                theme::TRANSLUCENT_TINT
            } else {
                1.0
            },
        );

        // Present shows the screen alone: no title strip, sidebar or Properties panel.
        let present = self.presenting();
        // Hidden sidebar: a thin strip keeps the window controls and the way back.
        let mut strip = !self.show_left && !present;
        egui::Panel::top("title-strip")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: 4,
                bottom: 0,
            }))
            .exact_size(36.0)
            .resizable(false)
            .show_separator_line(false)
            .show_collapsible(ui, &mut strip, |ui| self.title_strip(ui));
        let mut show_left = self.show_left && !present;
        egui::Panel::left(chrome::SIDEBAR)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 10,
                right: 2,
                top: 6,
                bottom: 4,
            }))
            .resizable(true)
            // The window's left edge peeks the hidden sidebar instead (`chrome::peek_sidebar`).
            .drag_to_open(false)
            .show_separator_line(false)
            .default_size(232.0)
            .size_range(196.0..=560.0)
            .show_collapsible(ui, &mut show_left, |ui| self.sidebar(ui));
        // The sidebar's own button may have hidden it this frame; a drag past its edge too.
        if !present {
            self.show_left = self.show_left && show_left;
        }

        let has_tab = self.tabs.get(self.active).is_some();
        let mut show_right = has_tab && self.show_right && !present;
        // The Properties card follows the space's colour, crossfading with the window.
        let space_tint = self.tint_now(&ctx);
        let card_p = p.on_tint(space_tint);
        // The kit's active states (tabs, sliders, hovered menu rows) read the space's accent.
        theme::set_accent(&ctx, space_tint.accent);
        // The Properties card sits inside the canvas card, as an element sits inside its page:
        // one container (the page's colour) holds the canvas and, inset at its right, the panel.
        // It is painted first, from last frame's rect, so both draw over it.
        if show_right
            && let Some(rect) = self.joined_rect
            && let Some(tab) = self.tabs.get(self.active)
        {
            let radius = egui::CornerRadius::same(theme::CARD_RADIUS);
            ui.painter()
                .add(chrome::card_shadow(&p, 16).as_shape(rect, radius));
            ui.painter()
                .rect_filled(rect, radius, canvas::to_color32(tab.background()));
        }
        let gap = theme::GAP as i8;
        let frame = egui::Frame::new()
            .inner_margin(egui::Margin::same(gap))
            .outer_margin(egui::Margin {
                left: 0,
                right: gap,
                top: gap,
                bottom: gap,
            });
        let inspector = egui::Frame::new()
            .fill(card_p.card)
            .corner_radius(egui::CornerRadius::same(theme::CARD_RADIUS))
            .stroke(egui::Stroke::new(1.0, p.card_stroke))
            .inner_margin(egui::Margin::same(14));
        let panel = egui::Panel::right("properties")
            .frame(frame)
            .resizable(true)
            .show_separator_line(false)
            .default_size((ctx.content_rect().width() * 0.26).clamp(256.0, 312.0))
            .size_range(240.0..=560.0)
            .show_collapsible(ui, &mut show_right, |ui| {
                // The card fills the panel's height.
                let room = ui.available_size();
                inspector.show(ui, |ui| {
                    // Height only: the panel reports its widest width on the first frame.
                    ui.set_min_height(room.y - 28.0);
                    // The section wells (`panels::section`) read this.
                    ui.visuals_mut().faint_bg_color = card_p.well;
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        // Another selection's properties fade in.
                        ui.multiply_opacity(anim::arrive(
                            ui.ctx(),
                            egui::Id::new("properties-in"),
                            (tab.id, tab.selection),
                            0.15,
                        ));
                        tab.pending_copy = panels::properties(ui, tab).or(tab.pending_copy.take());
                    }
                });
            });
        self.props_rect = panel.map(|p| p.response.rect);
        if has_tab && !present {
            self.show_right = show_right;
        }
        // A hidden sidebar has no handle (no drag to open); Properties always has one.
        if self.show_left {
            crate::a11y::panel_handle(&ctx, chrome::SIDEBAR, "Resize sidebar");
        }
        crate::a11y::panel_handle(&ctx, "properties", "Resize properties");

        let unsaved_blocked = unsaved_blocked || self.unsaved.is_some();
        let canvas_inert = unsaved_blocked
            || self.settings.is_up(&ctx)
            || self.command.is_up(&ctx)
            || self.onboarding.sheet_up(&ctx)
            || self.update_notes_up()
            || self.space_popover_up()
            || egui::Popup::is_any_open(&ctx);
        let mut cursor = None;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            cursor = self.canvas_card(ui, space_held, canvas_inert);
        });
        self.cursor = cursor;
        if let Some(error) = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| t.pending_edit_error.take())
        {
            self.toast(&ctx, error, true);
        }
        let tab = self.tabs.get_mut(self.active);
        for (text, error) in region_png::drive(&ctx, &self.workers, &self.png, tab) {
            self.toast(&ctx, text, error);
        }
        if let Some(action) = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| t.pending_action.take())
        {
            self.apply(action, &ctx);
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if let Some(root) = tab.pending_motion.take() {
                tab.motion_preview = motion_preview::Preview::new(
                    tab.doc.clone(),
                    root,
                    tab.source.clone(),
                    self.workers.images(),
                );
            }
            motion_preview::tick(&ctx, &mut tab.motion_preview, tab.page);
        }
        if let Some((root, format)) = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| t.pending_motion_export.take())
        {
            // Twice the layer's size for video and frames (sharp on a high-density screen),
            // its own size for a GIF (256 colours a frame grow fast).
            let scale = if format == figstudio_video::Format::Gif {
                1.0
            } else {
                2.0
            };
            self.export_root(
                &ctx,
                root,
                worker::ExportFormat::Motion {
                    format,
                    scale,
                    fps: None,
                },
            );
        }
        self.peek_sidebar(&ctx);
        self.space_popover(&ctx);
        self.drop_overlay(&ctx, hovering_files);
        self.tips(&ctx);
        self.command_bar(&ctx);
        self.welcome_sheet(&ctx);
        self.toasts(&ctx);
        // Last, when every widget of this frame is known (`a11y::restore_focus`).
        for modal in ["welcome", "command-bar", "settings"] {
            crate::a11y::give_focus_back(&ctx, modal);
        }
        let answers = self.take_link_answers();
        self.mcp
            .sync_then_answer(&ctx, &self.tabs, self.active, answers);
        let title = self.tabs.get(self.active).map_or_else(
            || APP_NAME.to_owned(),
            |tab| format!("{} — {APP_NAME}", tab.title()),
        );
        if title != self.window_title {
            self.window_title.clone_from(&title);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // Browser workers cannot wake the UI (see worker.rs), so poll while they work.
        #[cfg(target_arch = "wasm32")]
        if self.workers.busy() || self.tiles.gpu_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::chrome::{MIN_LAYERS, MIN_PAGES, split_height};

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_app_icon_decodes_as_a_square_of_at_least_256_px() {
        let icon = super::app_icon().expect("assets/icon.png decodes");
        assert_eq!(icon.width, icon.height);
        assert!(icon.width >= 256, "{}", icon.width);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }

    #[test]
    fn pages_get_more_room_than_layers_by_default() {
        let pages = split_height(800.0, 0.55);
        assert!(pages > 800.0 - pages, "pages {pages}");
    }

    #[test]
    fn the_split_keeps_both_lists_usable() {
        assert_eq!(split_height(800.0, 0.0), MIN_PAGES);
        assert_eq!(split_height(800.0, 1.0), 800.0 - MIN_LAYERS);
        // Too short for both: pages keep their minimum.
        assert_eq!(split_height(100.0, 0.5), MIN_PAGES);
    }
}
