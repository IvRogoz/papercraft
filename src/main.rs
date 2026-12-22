use anyhow::{Context, Result};
#[cfg(not(target_os = "windows"))]
use cancel_rw::{Cancellable, CancellationGuard, CancellationToken};
use cgmath::{Deg, Rad, Vector3, prelude::*};
#[cfg(not(target_os = "windows"))]
use easy_imgui_window::easy_imgui::id;
use easy_imgui_window::{
    EventLoopExt, LocalProxy,
    easy_imgui::{
        self as imgui, Color, ColorEditFlags, FontAndSize, MouseButton, TextureUniqueId, Vector2,
        lbl, lbl_id, vec2,
    },
    easy_imgui_renderer::{
        Renderer,
        easy_imgui_opengl::{
            self as glr, BinderDrawFramebuffer, BinderFramebuffer, BinderReadFramebuffer,
            BinderRenderbuffer, GlContext, Rgba,
        },
        glow::{self, HasContext},
    },
    winit,
};
use image::{EncodableLayout, GenericImage, Pixel};
use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, atomic::AtomicPtr},
    time::{Duration, Instant},
};
use tr::tr;
use winit::{event::WindowEvent, event_loop::EventLoop};

type Ui = imgui::Ui<Box<GlobalContext>>;

static MULTISAMPLES: &[i32] = &[16, 8, 4, 2];

#[cfg(not(target_os = "windows"))]
use easy_imgui_filechooser::{self as filechooser, CustomAtlas};
#[cfg(not(target_os = "windows"))]
use std::io::Read;

mod config;
mod file_dialog;
mod menu;
mod paper;
mod printable;
mod project_file;
mod scene_tools;
mod semaphore;
mod ttf_subset;
mod util_3d;
mod util_gl;
mod workspace;

mod ui;
use ui::*;

mod version;
use version::Version;

static LOGO_IMG: LazyLock<image::RgbaImage> =
    LazyLock::new(|| load_image_from_memory(include_bytes!("papercraft.png"), true).unwrap());

const MPLUS_TTF: &[u8] = include_bytes!("MPLUS1p-Regular.ttf");
const FONT_SIZE: f32 = 3.0;

static MPLUS_FONT_TTF: LazyLock<ttf_subset::FontFile<'static>> =
    std::sync::LazyLock::new(|| ttf_subset::FontFile::parse_ttf(MPLUS_TTF).unwrap());

use paper::{
    EdgeIdPosition, FlapStyle, FoldStyle, IslandKey, PaperOptions, Papercraft,
    formats::{export_model_file, import_model_file},
};
use util_3d::{Matrix3, Point2};
use util_gl::{UniformQuad, Uniforms2D, Uniforms2DDash, Uniforms3D};

use clap::Parser;

use crate::{
    paper::{LineConfig, MoveInOrderDirection},
    util_3d::TotalF32,
};

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
/// Long
struct Cli {
    #[arg(value_name = "MODEL_FILE")]
    name: Option<PathBuf>,

    #[arg(
        short,
        long,
        help = tr!("Prevents editing of the model, useful as reference to build a real model")
    )]
    read_only: bool,
}

include!(concat!(env!("OUT_DIR"), "/locale/translators.rs"));

fn set_locale(locale: &str) {
    log::info!("Change locale to {locale}");
    translators::set_locale(locale);
    #[cfg(not(target_os = "windows"))]
    easy_imgui_filechooser::set_locale(locale);
}

static LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("ja", "日本語"),
];

fn main() {
    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Info)
        .format_timestamp_millis()
        .parse_default_env()
        .init();

    let config = config::Config::load_or_default();
    log::info!("Restored config {config:?}");
    // Set the preferred language now for early messages
    set_locale(&config.locale);

    let cli = Cli::parse();

    let event_loop = EventLoop::with_user_event().build().unwrap();

    let data = AppData { cli, config };
    let mut main = easy_imgui_window::AppHandler::<Box<GlobalContext>>::new(&event_loop, data);
    let icon = winit::window::Icon::from_rgba(
        LOGO_IMG.as_bytes().to_owned(),
        LOGO_IMG.width(),
        LOGO_IMG.height(),
    )
    .unwrap();
    let attrs = main.attributes();
    attrs.window_icon = Some(icon);
    attrs.title = tr!("Papercraft");

    let maybe_fatal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        event_loop.run_app(&mut main).unwrap();
    }));
    // If it crashes try to save a backup
    if let Err(e) = maybe_fatal {
        CTX.store(std::ptr::null_mut(), std::sync::atomic::Ordering::Release);
        if let Some(ctx) = &main.app() {
            ctx.save_backup_on_panic();
        }
        std::panic::resume_unwind(e);
    }
}

#[allow(dead_code)]
enum MainLoopEvent {
    Crash,
    #[cfg(target_os = "windows")]
    Menu(u16),
}

struct AppData {
    cli: Cli,
    config: config::Config,
}

static CTX: AtomicPtr<GlobalContext> = AtomicPtr::new(std::ptr::null_mut());

impl easy_imgui_window::Application for Box<GlobalContext> {
    type UserEvent = MainLoopEvent;
    type Data = AppData;

    fn new(args: easy_imgui_window::Args<Self>) -> Box<GlobalContext> {
        let local_proxy = args.local_proxy();
        let easy_imgui_window::Args {
            window,
            data: AppData { cli, config },
            event_proxy,
            ..
        } = args;

        window.main_window().window().set_ime_allowed(true);
        let renderer = window.renderer();
        renderer.set_background_color(Some(Color::BLACK));
        let gl = renderer.gl_context().clone();
        let imgui = renderer.imgui();
        imgui.io_mut().set_allow_user_scaling(true);
        imgui.io_mut().nav_enable_keyboard(true);
        workspace::apply_theme(imgui.style_mut(), config.light_mode);

        // Initialize papercraft status
        let mut data = PapercraftContext::new(Papercraft::empty());
        let cmd_file_action = match cli {
            Cli {
                name: Some(name),
                read_only: false,
                ..
            } => Some(FileOperation::new(FileAction::ImportModel, name.clone())),
            Cli {
                name: Some(name),
                read_only: true,
                ..
            } => {
                // This will be rewritten when/if the file is loaded, but setting it here avoids a UI flicker
                data.ui.mode = MouseMode::ReadOnly;
                Some(FileOperation::new(
                    FileAction::OpenCraftReadOnly,
                    name.clone(),
                ))
            }
            _ => None,
        };

        let last_path = if let Some(file_op) = &cmd_file_action {
            file_op
                .file_name
                .parent()
                .map(|p| p.to_owned())
                .unwrap_or_default()
        } else {
            PathBuf::new()
        };

        let gl_model = GlModel::new(data.papercraft(), &gl).unwrap();
        let gl_view = GlView::new(data.papercraft(), &gl_model, &gl).unwrap();
        let gl_fixs = build_gl_fixs(gl).unwrap();

        let ctx = GlobalContext {
            config: config.clone(),
            gl_fixs,
            gl_model,
            gl_view,
            font_default: imgui::FontId::default(),
            font_default_size: 1.0,
            font_big_size: 1.0,
            font_small_size: 1.0,
            font_render_size: 1.0,
            logo_rect: imgui::CustomRectIndex::default(),
            toolbar_icons: Default::default(),
            scene_tools: scene_tools::SceneTools::default(),
            show_dimensions: false,
            scale_tool: false,
            show_reference: false,
            reference_height: 1750.0,
            auto_size: true,
            data,
            file_name: None,
            rebuild: RebuildFlags::all(),
            scene_fraction: 0.5,
            sz_scene: vec2(1.0, 1.0),
            sz_paper: vec2(1.0, 1.0),
            scene_ui_status: Canvas3dStatus::default(),
            paper_ui_status: Canvas3dStatus::default(),
            config_opened: None,
            // Apply the configuration as soon as possible
            config_applied: Some(config.clone()),
            options_opened: None,
            options_applied: None,
            about_visible: false,
            license_visible: false,
            current_version: Version::new(env!("CARGO_PKG_VERSION")),
            check_version_status: CheckVersionStatus::Idle,
            option_button_height: 0.0,
            file_dialog: None,
            #[cfg(not(target_os = "windows"))]
            filechooser_atlas: CustomAtlas::default(),
            file_operation: None,
            cmd_file_operation: cmd_file_action,
            last_path,
            last_export: PathBuf::new(),
            last_export_filter: None,
            error_message: None,
            confirmable_action: None,
            #[cfg(target_os = "windows")]
            confirmed_menu_action: None,
            quit_requested: None,
            title: String::new(),
            #[cfg(not(target_os = "windows"))]
            textures_to_delete: Vec::new(),
            proxy: local_proxy,
            #[cfg(target_os = "windows")]
            native_menu: menu::windows::NativeMenu::attach(
                window.main_window().window(),
                event_proxy.clone(),
            )
            .inspect_err(|error| log::error!("Failed to attach native menu: {error:#}"))
            .ok(),
            #[cfg(target_os = "windows")]
            native_commands: std::collections::VecDeque::new(),
        };
        let mut ctx = Box::new(ctx);
        ctx.build_fonts(window.imgui().io_mut().font_atlas_mut());

        // SAFETY: This code will only be run once, and the ctx is in a box,
        // so it will not be moved around memory.
        // Using the pointer will still be technical UB, probably, but hopefully
        // we'll never need it.
        unsafe {
            CTX.store(&raw mut *ctx, std::sync::atomic::Ordering::Release);
            install_crash_backup(event_proxy.clone());
        }
        ctx
    }
    fn window_event(
        &mut self,
        args: easy_imgui_window::Args<Self>,
        _event: WindowEvent,
        res: easy_imgui_window::EventResult,
    ) {
        let easy_imgui_window::Args {
            window, event_loop, ..
        } = args;

        #[cfg(not(target_os = "windows"))]
        self.textures_to_delete.clear();

        if let Some(new_title) = self.updated_title() {
            window.main_window().window().set_title(new_title);
        }
        if let Some((options, push_undo)) = self.options_applied.take() {
            self.set_papercraft_options(*options, push_undo);
            self.add_rebuild(RebuildFlags::all());
        }
        let imgui = window.imgui();
        if let Some(new_config) = self.config_applied.take() {
            #[cfg(target_os = "windows")]
            let locale_changed = self.config.locale != new_config.locale;
            self.config = new_config;
            set_locale(&self.config.locale);
            self.add_rebuild(RebuildFlags::all());

            workspace::apply_theme(imgui.style_mut(), self.config.light_mode);
            #[cfg(target_os = "windows")]
            if locale_changed
                && let Some(menu) = &mut self.native_menu
                && let Err(error) = menu.update_language()
            {
                log::error!("Failed to translate native menu: {error}");
            }
            match self.config.save() {
                Ok(_) => log::info!("Saved config {:?}", self.config),
                Err(e) => log::error!("Error saving config {e}"),
            }
        }

        if let Some(mut op) = self.file_operation.take() {
            if let FileOperationStep::ReadyToStart = op.step {
                // Do the thing!
                let res = self.run_file_action(imgui, &op);
                op.step = FileOperationStep::Done(res);
            }
            self.file_operation = Some(op);
            window.ping_user_input();
        }

        if res.window_closed && self.quit_requested.is_none() {
            self.quit_requested = Some(self.check_modified());
            window.ping_user_input();
        }
        if self.quit_requested == Some(WithConfirm::Confirmed) {
            event_loop.exit();
        } else {
            #[cfg(target_os = "windows")]
            self.show_pending_system_dialog(window);
        }
    }

    fn user_event(&mut self, _args: easy_imgui_window::Args<Self>, ev: MainLoopEvent) {
        match ev {
            MainLoopEvent::Crash => {
                //Fatal signal: it is about to be aborted, just stop whatever it is doing and
                //let the crash handler do its job.
                loop {
                    std::thread::park();
                }
            }
            #[cfg(target_os = "windows")]
            MainLoopEvent::Menu(id) => {
                if let Some(command) = self.native_menu.as_ref().and_then(|menu| menu.command(id)) {
                    self.native_commands.push_back(command);
                    _args.window.ping_user_input();
                }
            }
        }
    }
}

fn build_gl_fixs(gl: GlContext) -> Result<GlFixedObjects> {
    let prg_scene_solid =
        util_gl::program_from_source(&gl, include_str!("shaders/scene_solid.glsl"))
            .with_context(|| "scene_solid")?;
    let prg_scene_line = util_gl::program_from_source(&gl, include_str!("shaders/scene_line.glsl"))
        .with_context(|| "scene_line")?;
    let prg_paper_solid =
        util_gl::program_from_source(&gl, include_str!("shaders/paper_solid.glsl"))
            .with_context(|| "paper_solid")?;
    let prg_paper_line = util_gl::program_from_source(&gl, include_str!("shaders/paper_line.glsl"))
        .with_context(|| "paper_line")?;
    let prg_paper_line_dash =
        util_gl::program_from_source(&gl, include_str!("shaders/paper_line_dash.glsl"))
            .with_context(|| "paper_line_dash")?;
    let prg_quad = util_gl::program_from_source(&gl, include_str!("shaders/quad.glsl"))
        .with_context(|| "quad")?;
    let prg_text = util_gl::program_from_source(&gl, include_str!("shaders/text.glsl"))
        .with_context(|| "text")?;

    let vao = glr::VertexArray::generate(&gl)?;

    let fbo_scene = glr::Framebuffer::generate(&gl)?;
    let rbo_scene_color = glr::Renderbuffer::generate(&gl)?;
    let rbo_scene_depth = glr::Renderbuffer::generate(&gl)?;

    unsafe {
        let fb_binder = BinderFramebuffer::bind(&fbo_scene);

        let rb_binder = BinderRenderbuffer::bind(&rbo_scene_color);
        gl.renderbuffer_storage(rb_binder.target(), glow::RGBA8, 1, 1);
        gl.framebuffer_renderbuffer(
            fb_binder.target(),
            glow::COLOR_ATTACHMENT0,
            glow::RENDERBUFFER,
            Some(rbo_scene_color.id()),
        );

        rb_binder.rebind(&rbo_scene_depth);
        gl.renderbuffer_storage(rb_binder.target(), glow::DEPTH_COMPONENT, 1, 1);
        gl.framebuffer_renderbuffer(
            fb_binder.target(),
            glow::DEPTH_ATTACHMENT,
            glow::RENDERBUFFER,
            Some(rbo_scene_depth.id()),
        );
    }

    let fbo_paper = glr::Framebuffer::generate(&gl)?;
    let rbo_paper_color = glr::Renderbuffer::generate(&gl)?;
    let rbo_paper_stencil = glr::Renderbuffer::generate(&gl)?;

    unsafe {
        let fb_binder = BinderFramebuffer::bind(&fbo_paper);

        let rb_binder = BinderRenderbuffer::bind(&rbo_paper_color);
        gl.renderbuffer_storage(rb_binder.target(), glow::RGBA8, 1, 1);
        gl.framebuffer_renderbuffer(
            fb_binder.target(),
            glow::COLOR_ATTACHMENT0,
            glow::RENDERBUFFER,
            Some(rbo_paper_color.id()),
        );

        rb_binder.rebind(&rbo_paper_stencil);
        gl.renderbuffer_storage(rb_binder.target(), glow::STENCIL_INDEX, 1, 1);
        gl.framebuffer_renderbuffer(
            fb_binder.target(),
            glow::STENCIL_ATTACHMENT,
            glow::RENDERBUFFER,
            Some(rbo_paper_stencil.id()),
        );
    }

    Ok(GlFixedObjects {
        gl,
        vao,

        fbo_scene,
        rbo_scene_color,
        rbo_scene_depth,

        fbo_paper,
        rbo_paper_color,
        rbo_paper_stencil,

        prg_scene_solid,
        prg_scene_line,
        prg_paper_solid,
        prg_paper_line,
        prg_paper_line_dash,

        prg_quad,
        prg_text,
    })
}

struct GlFixedObjects {
    // The GL context is shared by all the GL objects, so it is kept here with
    // the rest of the fixed, non-model/view GL state.
    gl: GlContext,
    vao: glr::VertexArray,

    fbo_scene: glr::Framebuffer,
    rbo_scene_color: glr::Renderbuffer,
    rbo_scene_depth: glr::Renderbuffer,

    fbo_paper: glr::Framebuffer,
    rbo_paper_color: glr::Renderbuffer,
    rbo_paper_stencil: glr::Renderbuffer,

    prg_scene_solid: glr::Program,
    prg_scene_line: glr::Program,
    prg_paper_solid: glr::Program,
    prg_paper_line: glr::Program,
    prg_paper_line_dash: glr::Program,
    prg_quad: glr::Program,
    prg_text: glr::Program,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum FileAction {
    OpenCraft,
    OpenCraftReadOnly,
    SaveAsCraft,
    ImportModel,
    UpdateObj,
    ExportObj,
    GeneratePrintable,
}

impl FileAction {
    fn title(self) -> String {
        match self {
            FileAction::OpenCraft | FileAction::OpenCraftReadOnly => tr!("Opening..."),
            FileAction::SaveAsCraft => tr!("Saving..."),
            FileAction::ImportModel => tr!("Importing..."),
            FileAction::UpdateObj => tr!("Updating..."),
            FileAction::ExportObj => tr!("Exporting..."),
            FileAction::GeneratePrintable => tr!("Generating..."),
        }
    }
    fn is_save(self) -> bool {
        match self {
            FileAction::OpenCraft
            | FileAction::OpenCraftReadOnly
            | FileAction::ImportModel
            | FileAction::UpdateObj => false,
            FileAction::SaveAsCraft | FileAction::ExportObj | FileAction::GeneratePrintable => true,
        }
    }
}

#[derive(Debug)]
enum FileOperationStep {
    New,
    WaitForStart(Instant),
    ReadyToStart,
    Done(Result<()>),
}

#[derive(Debug)]
struct FileOperation {
    action: FileAction,
    file_name: PathBuf,
    file_format: Option<easy_imgui_filechooser::FilterId>,
    step: FileOperationStep,
}

impl FileOperation {
    fn new(action: FileAction, file_name: impl Into<PathBuf>) -> FileOperation {
        Self::new_with_file_format(action, file_name, None)
    }
    fn new_with_file_format(
        action: FileAction,
        file_name: impl Into<PathBuf>,
        file_format: Option<easy_imgui_filechooser::FilterId>,
    ) -> FileOperation {
        FileOperation {
            action,
            file_name: file_name.into(),
            file_format,
            step: FileOperationStep::New,
        }
    }
}

struct ConfirmableAction {
    title: String,
    message: String,
    action: MenuAction,
}

struct GlobalContext {
    config: config::Config,
    gl_fixs: GlFixedObjects,
    gl_model: GlModel,
    gl_view: GlView,
    font_default: imgui::FontId,
    font_default_size: f32,
    font_big_size: f32,
    font_small_size: f32,
    font_render_size: f32,
    logo_rect: imgui::CustomRectIndex,
    toolbar_icons: workspace::ToolbarIcons,
    scene_tools: scene_tools::SceneTools,
    show_dimensions: bool,
    scale_tool: bool,
    show_reference: bool,
    reference_height: f32,
    auto_size: bool,
    data: PapercraftContext,
    file_name: Option<PathBuf>,
    rebuild: RebuildFlags,
    scene_fraction: f32,
    sz_scene: Vector2,
    sz_paper: Vector2,
    scene_ui_status: Canvas3dStatus,
    paper_ui_status: Canvas3dStatus,
    config_opened: Option<config::Config>,
    config_applied: Option<config::Config>,
    options_opened: Option<PaperOptions>,
    // the .1 is true if the Options was accepted,
    // false, when doing an "Undo".
    options_applied: Option<(Box<PaperOptions>, bool)>,
    option_button_height: f32,
    about_visible: bool,
    license_visible: bool,
    current_version: Version,
    check_version_status: CheckVersionStatus,
    file_dialog: Option<FileDialog>,
    #[cfg(not(target_os = "windows"))]
    filechooser_atlas: filechooser::CustomAtlas,
    // Like file_action but from the command line, only used in the very first frame.
    cmd_file_operation: Option<FileOperation>,
    // file_operation is done out of the ui frame.
    file_operation: Option<FileOperation>,
    last_path: PathBuf,
    last_export: PathBuf,
    last_export_filter: Option<easy_imgui_filechooser::FilterId>,
    error_message: Option<String>,
    confirmable_action: Option<ConfirmableAction>,
    #[cfg(target_os = "windows")]
    confirmed_menu_action: Option<MenuAction>,
    quit_requested: Option<WithConfirm>,
    title: String,
    // If a texture is added to a window-list, but then deleted, it should be kept alive until after the render.
    #[cfg(not(target_os = "windows"))]
    textures_to_delete: Vec<glr::Texture>,
    proxy: LocalProxy<Box<GlobalContext>>,
    #[cfg(target_os = "windows")]
    native_menu: Option<menu::windows::NativeMenu>,
    #[cfg(target_os = "windows")]
    native_commands: std::collections::VecDeque<menu::Command>,
}

#[cfg(target_os = "windows")]
type FileDialog = file_dialog::Request;

#[cfg(not(target_os = "windows"))]
struct FileDialog {
    chooser: filechooser::FileChooser,
    preview_file: Option<PathBuf>,
    thumbnail_cancellation_guard: Option<CancellationGuard>,
    tex: Option<(glr::Texture, Vector2)>,
    title: String,
    action: FileAction,
    confirm: Option<PathBuf>,
}

#[cfg(not(target_os = "windows"))]
impl FileDialog {
    fn from_request(request: file_dialog::Request) -> FileDialog {
        let mut chooser = filechooser::FileChooser::new();
        let _ = chooser.set_path(&request.folder);
        chooser.set_file_name(&request.name);
        if !request.action.is_save() {
            chooser.add_flags(filechooser::Flags::MUST_EXIST);
        }
        if request.action == FileAction::OpenCraft {
            chooser.add_flags(filechooser::Flags::SHOW_READ_ONLY);
        }
        for filter in request.filters {
            chooser.add_filter(filter);
        }
        if let Some(filter) = request.selected_filter {
            chooser.set_active_filter(filter);
        }
        FileDialog {
            chooser,
            preview_file: None,
            thumbnail_cancellation_guard: None,
            tex: None,
            title: request.title,
            action: request.action,
            confirm: None,
        }
    }
}

#[cfg(not(target_os = "windows"))]
impl filechooser::PreviewBuilder<Box<GlobalContext>> for &Option<(glr::Texture, Vector2)> {
    fn width(&self) -> f32 {
        match self {
            Some(_) => 256.0,
            None => 0.0,
        }
    }

    fn do_ui(&mut self, ui: &Ui, _chooser: &filechooser::FileChooser) {
        let Some((tex, img_sz)) = self.as_ref() else {
            return;
        };
        let dl = ui.window_draw_list();
        let p1 = ui.get_cursor_screen_pos();
        let sz = ui.get_content_region_avail();
        let p2 = p1 + sz;
        // Maximize the image, respecting the ratio
        let (p1, p2) = if sz.y * img_sz.x > sz.x * img_sz.y {
            let h2 = sz.x * img_sz.y / img_sz.x;
            let my = (sz.y - h2) / 2.0;
            (vec2(p1.x, p1.y + my), vec2(p2.x, p2.y - my))
        } else {
            let w2 = sz.y * img_sz.x / img_sz.y;
            let mx = (sz.x - w2) / 2.0;
            (vec2(p1.x + mx, p1.y), vec2(p2.x - mx, p2.y))
        };
        dl.add_image(
            imgui::TextureRef::Id(Renderer::map_tex(tex.id())),
            p1,
            p2,
            vec2(0.0, 0.0),
            vec2(1.0, 1.0),
            Color::WHITE,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn load_thumbnail(full_name: &Path, ct: &CancellationToken) -> Result<image::RgbaImage> {
    let fs = std::fs::File::open(full_name)?;
    let fs = Cancellable::new(fs, ct.clone());
    let fs = std::io::BufReader::new(fs);
    let mut zip = zip::ZipArchive::new(fs)?;
    let mut zthumb = zip.by_name("thumb.png")?;
    let mut data = Vec::new();
    zthumb.read_to_end(&mut data)?;
    let rdr = std::io::Cursor::new(&data);
    let rdr = Cancellable::new(rdr, ct.clone());
    let mut ir = image::ImageReader::new(rdr);
    ir.set_format(image::ImageFormat::Png);
    let img = ir.decode()?;
    let img = img.to_rgba8();
    Ok(img)
}

#[derive(Debug)]
enum CheckVersionStatus {
    Idle,
    Checking,
    Newer(Version, String), // String is the url
    Current,
    Error(String),
}

#[derive(Debug)]
enum ViewSetting {
    ShowTextures,
    Show3dFaces,
    Show3dLines,
    ShowFlaps,
    XraySelection,
    ShowTexts,
    DrawPaper,
    HighlightOverlaps,
    Grid,
    Guides,
    Dimensions,
    Reference,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum WithConfirm {
    Requested,
    Confirmed,
}

#[derive(Debug)]
enum MenuAction {
    Open(WithConfirm),
    Save,
    SaveAs,
    ImportModel(WithConfirm),
    UpdateModel(WithConfirm),
    ExportObj,
    GeneratePrintable,
    Quit(WithConfirm),
    ResetViews,
    Unfold,
    ArrangePieces(ArrangePieces),
    ToggleScaleTool,
    SetReferenceHeight(f32),
    ApplyDisplayOptions {
        options: Box<PaperOptions>,
        enable_labels: bool,
    },
    Undo,
    MoveLabels(MoveInOrderDirection),
    ReorderLabels,
    ToggleSettings,
    ToggleAbout,
    ToggleLicense,
    ToggleSnap,
    SetMouseMode(MouseMode),
    ToggleDocProperties {
        ignore_changes: bool,
    },
    RepackIslands {
        alphabetically: bool,
    },
    ToggleViewSetting(ViewSetting),
}

impl MenuAction {
    fn requires_editable_document(&self) -> bool {
        matches!(
            self,
            Self::Save
                | Self::UpdateModel(_)
                | Self::ImportModel(_)
                | Self::Unfold
                | Self::ArrangePieces(_)
                | Self::ToggleScaleTool
                | Self::ApplyDisplayOptions { .. }
                | Self::Undo
                | Self::MoveLabels(_)
                | Self::ReorderLabels
                | Self::SetMouseMode(_)
                | Self::RepackIslands { .. }
        )
    }
}

// Returns `Some(true)` if "OK", `Some(false)`, if "Cancel" or not opened, `None` if opened.
#[cfg(not(target_os = "windows"))]
fn do_modal_dialog(
    ui: &Ui,
    title: &str,
    id: &str,
    message: &str,
    cancel: Option<&str>,
    ok: Option<&str>,
) -> Option<bool> {
    let mut output = None;
    let mut opened = true;
    ui.popup_modal_config(lbl_id(title, id))
        .opened(Some(&mut opened))
        .flags(imgui::WindowFlags::NoResize | imgui::WindowFlags::AlwaysAutoResize)
        .with(|| {
            let font_sz = ui.get_font_size();
            ui.text(message);

            ui.separator();

            if let Some(cancel) = cancel
                && ui
                    .button_config(lbl_id(cancel, "cancel"))
                    .size(vec2(font_sz * 5.5, 0.0))
                    .build()
                    | ui.shortcut(imgui::Key::Escape)
            {
                ui.close_current_popup();
                output = Some(false);
            }
            if let Some(ok) = ok {
                if cancel.is_some() {
                    ui.same_line();
                }
                if ui
                    .button_config(lbl_id(ok, "ok"))
                    .size(vec2(font_sz * 5.5, 0.0))
                    .build()
                    | ui.shortcut(imgui::Key::Enter)
                    | ui.shortcut(imgui::Key::KeypadEnter)
                {
                    ui.close_current_popup();
                    output = Some(true);
                }
            }
        });
    // Close button has been pressed
    if !opened && output.is_none() {
        output = Some(false);
    }
    output
}

#[allow(clippy::collapsible_if)]
impl GlobalContext {
    fn modifiable(&self) -> bool {
        self.data.ui.mode != MouseMode::ReadOnly
    }
    #[cfg(not(target_os = "windows"))]
    fn build_modal_error_message(&mut self, ui: &Ui) {
        if let Some(error_message) = self.error_message.take() {
            let reply = do_modal_dialog(
                ui,
                &tr!("Error"),
                "error",
                &error_message,
                None,
                Some(&tr!("OK")),
            );
            if reply.is_none() {
                self.error_message = Some(error_message);
            }
        }
    }

    // Clicking Ok in a confirmable_action may trigget a MenuAction
    #[cfg(not(target_os = "windows"))]
    fn build_confirm_message(&mut self, ui: &Ui, menu_action: &mut Option<MenuAction>) {
        if let Some(action) = self.confirmable_action.take() {
            let reply = do_modal_dialog(
                ui,
                &action.title,
                "Confirm",
                &action.message,
                Some(&tr!("Cancel")),
                Some(&tr!("Continue")),
            );
            match reply {
                Some(true) => *menu_action = Some(action.action),
                Some(false) => (),
                None => self.confirmable_action = Some(action),
            }
        }
    }

    fn build_about(&mut self, ui: &Ui) {
        if !self.about_visible {
            return;
        }
        ui.window_config(lbl_id(tr!("About..."), "about"))
            .open(&mut self.about_visible)
            .flags(imgui::WindowFlags::NoResize | imgui::WindowFlags::AlwaysAutoResize)
            .with(|| {
                let sz_full = ui.get_content_region_avail();
                let f = ui.get_font_size();
                let logo_height = f * 8.0;
                let logo_rect = ui.get_custom_rect(self.logo_rect).unwrap().rect;
                let logo_scale = logo_height / logo_rect.h as f32;
                let logo_width = logo_rect.w as f32 * logo_scale;
                advance_cursor_pixels(ui, (sz_full.x - logo_width) / 2.0, 0.0);
                ui.image_with_custom_rect_config(self.logo_rect, logo_scale)
                    .build();
                ui.with_push(FontAndSize(self.font_default, self.font_big_size), || {
                    center_text(ui, &tr!("Papercraft"), sz_full.x);
                });

                advance_cursor(ui, 0.0, 1.0);

                // This shouldn't be needed, maybe a bug in tr!?
                let v = &self.current_version;
                center_text(ui, &tr!("Version {}", v), sz_full.x);
                center_text(ui, "Papercraft customization by IvRogoz", sz_full.x);
                center_url(
                    ui,
                    env!("CARGO_PKG_REPOSITORY"),
                    "fork_url",
                    None,
                    sz_full.x,
                );
                advance_cursor(ui, 0.0, 0.5);

                // Version check
                match &self.check_version_status {
                    CheckVersionStatus::Checking => {
                        ui.with_disabled(true, || {
                            center_button(ui, tr!("Checking..."), "check_version", sz_full.x);
                        });
                    }
                    _ => {
                        if center_button(
                            ui,
                            tr!("Check for new version"),
                            "check_version",
                            sz_full.x,
                        ) {
                            self.check_version_status = CheckVersionStatus::Checking;
                            std::thread::spawn({
                                let proxy = self.proxy.event_proxy().clone();
                                move || {
                                    let version = check_version();
                                    let _ = proxy.run_idle(|this, args| {
                                        this.new_version_result(version);
                                        args.window.ping_user_input();
                                    });
                                }
                            });
                        }
                    }
                }
                match &self.check_version_status {
                    CheckVersionStatus::Error(err) => {
                        ui.with_push((imgui::ColorId::Text, imgui::Color::RED), || {
                            ui.text_wrapped(err);
                        });
                    }
                    CheckVersionStatus::Current => {
                        ui.with_push((imgui::ColorId::Text, imgui::Color::GREEN), || {
                            center_text(ui, &tr!("Already using latest version"), sz_full.x);
                        });
                    }
                    CheckVersionStatus::Newer(version, url) => {
                        center_url(
                            ui,
                            &tr!("New version {} available!", version),
                            "new_version_link",
                            Some(url),
                            sz_full.x,
                        );
                    }
                    _ => {
                        advance_cursor(ui, 0.0, 1.0);
                    }
                }

                center_text(
                    ui,
                    &tr!("Papercraft is a tool to unwrap 3D models"),
                    sz_full.x,
                );
                advance_cursor(ui, 0.0, 0.5);
                ui.with_push(FontAndSize(self.font_default, self.font_small_size), || {
                    center_url(
                        ui,
                        "Original Papercraft by Rodrigo Rivas Costa",
                        "upstream_url",
                        Some("https://github.com/rodrigorc/papercraft"),
                        sz_full.x,
                    );
                });
            });
    }

    fn build_license(&mut self, ui: &Ui) {
        if !self.license_visible {
            return;
        }
        ui.window_config(lbl_id(tr!("License"), "license"))
            .open(&mut self.license_visible)
            .flags(imgui::WindowFlags::NoResize | imgui::WindowFlags::AlwaysAutoResize)
            .with(|| {
                ui.text("© Copyright 2024 - Rodrigo Rivas Costa");
                ui.text("This program comes with absolutely no warranty.");
                ui.text("You may redistribute this program under the GNU General Public License,\nversion 3 or later.");
                if ui.text_link(lbl("Read the GNU General Public License")) {
                    let _ = opener::open_browser("https://www.gnu.org/licenses/gpl-3.0.html");
                }
            });
    }

    fn new_version_result(&mut self, version: Result<(Version, String)>) {
        self.check_version_status = match version {
            Ok((ver, url)) => {
                if ver > self.current_version {
                    CheckVersionStatus::Newer(ver, url)
                } else {
                    CheckVersionStatus::Current
                }
            }
            Err(err) => CheckVersionStatus::Error(err.to_string()),
        };
    }

    // Returns true if the action has just been done successfully
    #[cfg(not(target_os = "windows"))]
    fn build_modal_file_action(&mut self, ui: &Ui) {
        if let Some(mut file_operation) = self.file_operation.take() {
            if let FileOperationStep::New = file_operation.step {
                file_operation.step = FileOperationStep::WaitForStart(Instant::now());
                ui.open_popup(id("wait"));
            }

            let title = file_operation.action.title();
            let mut res = None;
            // Build the modal itself
            ui.set_next_window_size(vec2(150.0, 0.0), imgui::Cond::Once);
            ui.popup_modal_config(lbl_id(title, "wait"))
                .flags(imgui::WindowFlags::NoResize)
                .with(|| {
                    ui.text(&tr!("Please, wait..."));
                    if let FileOperationStep::Done(done_res) = &file_operation.step {
                        ui.close_current_popup();
                        res = Some(done_res);
                    }
                });

            match res {
                None => {
                    // keep the action pending, for now.
                    self.file_operation = Some(file_operation);
                }
                Some(Ok(())) => {}
                Some(Err(e)) => {
                    self.error_message = Some(format!("{e:?}"));
                    ui.open_popup(id("error"));
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn update_file_operation(&mut self) {
        let Some(mut operation) = self.file_operation.take() else {
            return;
        };
        match operation.step {
            FileOperationStep::Done(Ok(())) => {}
            FileOperationStep::Done(Err(error)) => self.error_message = Some(format!("{error:#}")),
            FileOperationStep::New => {
                operation.step = FileOperationStep::WaitForStart(Instant::now());
                self.file_operation = Some(operation);
            }
            _ => self.file_operation = Some(operation),
        }
    }

    fn build_workspace_tools(
        &mut self,
        ui: &Ui,
        has_model: bool,
        blocked: bool,
    ) -> Option<MenuAction> {
        use menu::Command;
        use workspace::ToolIcon;

        let unfold = if self.data.can_undo_unfold() {
            (ToolIcon::Undo, Command::Undo, "unfold", "Undo unfold", "")
        } else {
            (ToolIcon::Unfold, Command::Unfold, "unfold", "Unfold", "")
        };
        let project = [
            (ToolIcon::Open, Command::Open, "open", "Open...", "Ctrl+O"),
            (ToolIcon::Save, Command::Save, "save", "Save", "Ctrl+S"),
            (
                ToolIcon::Import,
                Command::Import,
                "import",
                "Import model...",
                "",
            ),
        ];
        let model = [
            (
                ToolIcon::Faces,
                Command::ModelFaces,
                "faces",
                "3D faces",
                "",
            ),
            (
                ToolIcon::Edges,
                Command::ModelLines,
                "lines",
                "3D lines",
                "D",
            ),
            (
                ToolIcon::Textures,
                Command::Textures,
                "textures",
                "Textures",
                "T",
            ),
            (
                ToolIcon::ResetViews,
                Command::ResetViews,
                "reset_views",
                "Reset views",
                "",
            ),
            (
                ToolIcon::Dimensions,
                Command::Dimensions,
                "dimensions",
                "Show dimensions",
                "",
            ),
            (
                ToolIcon::Reference,
                Command::Reference,
                "reference",
                "Fit reference",
                "",
            ),
            (
                ToolIcon::Scale,
                Command::ScaleModel,
                "scale_model",
                "Scale model by axis",
                "",
            ),
        ];
        let unfold_group = [unfold];
        let editing = [
            (
                ToolIcon::Pieces,
                Command::Pieces,
                "pieces",
                "Pieces",
                "1 / F5",
            ),
            (ToolIcon::Seams, Command::Seams, "seams", "Seams", "2 / F6"),
            (
                ToolIcon::GlueTabs,
                Command::GlueTabs,
                "tabs",
                "Glue tabs",
                "3 / F7",
            ),
        ];
        let layout = [
            (ToolIcon::Undo, Command::Undo, "undo", "Undo", "Ctrl+Z"),
            (
                ToolIcon::Repack,
                Command::Repack,
                "repack",
                "Repack pieces",
                "Ctrl+R",
            ),
            (
                ToolIcon::Export,
                Command::ExportSheets,
                "export",
                "Generate Printable...",
                "Ctrl+P",
            ),
        ];
        let alignment = [
            (
                ToolIcon::AlignLeft,
                Command::AlignLeft,
                "align_left",
                "Align left edges",
                "",
            ),
            (
                ToolIcon::AlignCenter,
                Command::AlignCenter,
                "align_center",
                "Align horizontal centers",
                "",
            ),
            (
                ToolIcon::AlignRight,
                Command::AlignRight,
                "align_right",
                "Align right edges",
                "",
            ),
            (
                ToolIcon::AlignTop,
                Command::AlignTop,
                "align_top",
                "Align top edges",
                "",
            ),
            (
                ToolIcon::AlignMiddle,
                Command::AlignMiddle,
                "align_middle",
                "Align vertical centers",
                "",
            ),
            (
                ToolIcon::AlignBottom,
                Command::AlignBottom,
                "align_bottom",
                "Align bottom edges",
                "",
            ),
        ];
        let spacing = [
            (
                ToolIcon::SpaceHorizontally,
                Command::SpaceHorizontally,
                "space_horizontal",
                "Space evenly horizontally",
                "",
            ),
            (
                ToolIcon::SpaceVertically,
                Command::SpaceVertically,
                "space_vertical",
                "Space evenly vertically",
                "",
            ),
        ];

        let mut action = None;
        workspace::toolbar(ui, |tools| {
            let top = [&project[..], &model[..], &unfold_group[..]];
            let bottom = [&editing[..], &layout[..], &alignment[..], &spacing[..]];
            for (row, groups) in [&top[..], &bottom[..]].into_iter().enumerate() {
                if row > 0 {
                    tools.start_row();
                }
                for group in groups {
                    tools.start_group();
                    for &(icon, command, key, label, shortcut) in *group {
                        let state = command.state(self);
                        let disabled = blocked
                            || !state.enabled
                            || !has_model && !matches!(command, Command::Open | Command::Import);
                        let title = tr!(label);
                        let hint = if shortcut.is_empty() {
                            title
                        } else {
                            format!("{title} ({shortcut})")
                        };
                        ui.with_disabled(disabled, || {
                            if tools.icon_button(
                                self.toolbar_icons[icon as usize],
                                key,
                                state.checked,
                                &hint,
                            ) {
                                action = Some(command.action(self));
                            }
                        });
                    }
                }
                if row == 0 {
                    ui.with_disabled(blocked || !self.modifiable(), || {
                        tools.checkbox(&tr!("Auto size"), &mut self.auto_size);
                    });
                }
            }
        });
        action
    }

    fn build_display_options(&self, ui: &Ui, disabled: bool) -> Option<MenuAction> {
        use menu::Command;

        let mut action = None;
        let mut checkbox = |command: Command, label: String| {
            let state = command.state(self);
            let mut checked = state.checked;
            ui.with_disabled(disabled || !state.enabled, || {
                if ui.checkbox(lbl(label), &mut checked) {
                    action = Some(command.action(self));
                }
            });
        };

        let current = self.data.papercraft().options();
        let mut options = current.clone();
        let editable = !disabled && self.modifiable();
        let mut enable_labels = false;
        checkbox(Command::ShowFlaps, tr!("Flaps"));
        ui.with_disabled(!editable, || {
            let mut edge_ids =
                self.data.ui.show_texts && options.edge_id_position != EdgeIdPosition::None;
            if ui.checkbox(lbl(tr!("Edge IDs")), &mut edge_ids) {
                options.edge_id_position = if edge_ids {
                    match current.edge_id_position {
                        EdgeIdPosition::None => EdgeIdPosition::Inside,
                        position => position,
                    }
                } else {
                    EdgeIdPosition::None
                };
                enable_labels |= edge_ids;
            }
            ui.checkbox(lbl(tr!("Fold angles")), &mut options.show_fold_angle);
            ui.checkbox(lbl(tr!("Page numbers")), &mut options.show_page_number);
            let mut names = self.data.ui.show_texts && options.show_part_name;
            if ui.checkbox(lbl(tr!("Part names")), &mut names) {
                options.show_part_name = names;
                enable_labels |= names;
            }
        });
        checkbox(Command::Grid, tr!("Grid"));
        checkbox(Command::Guides, tr!("Guides"));
        checkbox(Command::Overlaps, tr!("Highlight overlaps"));
        ui.with_disabled(!editable, || {
            let mut bleed = options.outline_padding_mm > 0.0;
            if ui.checkbox(lbl(tr!("Outline padding")), &mut bleed) {
                options.outline_padding_mm = if bleed { 1.0 } else { 0.0 };
            }
            ui.checkbox(
                lbl(tr!("Print transparency")),
                &mut options.preserve_texture_alpha,
            );
            let mut hide_flat = options.hidden_line_angle > 0.0;
            if ui.checkbox(lbl(tr!("Hide nearly flat folds")), &mut hide_flat) {
                options.hidden_line_angle = if hide_flat { 3.0 } else { 0.0 };
            }
            ui.with_disabled(!hide_flat, || {
                ui.set_next_item_width(62.0);
                let mut angle = options.hidden_line_angle;
                if ui
                    .input_float_config(lbl(tr!("Threshold (deg)")), &mut angle)
                    .build()
                    && angle.is_finite()
                {
                    options.hidden_line_angle = angle.clamp(0.01, 180.0);
                }
            });
        });
        ui.separator();
        checkbox(Command::Textures, tr!("Textures"));
        checkbox(Command::Paper, tr!("Pages"));
        checkbox(Command::ModelLines, tr!("3D lines"));
        checkbox(Command::Xray, tr!("X-ray selection"));
        if self.show_reference {
            ui.with_disabled(disabled, || {
                let mut height = self.reference_height;
                ui.set_next_item_width(72.0);
                if ui
                    .input_float_config(lbl(tr!("Reference height (mm)")), &mut height)
                    .build()
                    && height.is_finite()
                {
                    action = Some(MenuAction::SetReferenceHeight(height.clamp(100.0, 4000.0)));
                }
            });
        }
        if &options != current || enable_labels {
            Some(MenuAction::ApplyDisplayOptions {
                options: Box::new(options),
                enable_labels,
            })
        } else {
            action
        }
    }

    fn build_ui(&mut self, ui: &Ui) -> Option<MenuAction> {
        let mut menu_action = self.build_menu_and_shortcuts(ui);
        let blocked = self.menu_input_blocked(ui);
        #[cfg(target_os = "windows")]
        if let Some(confirmed) = self.confirmed_menu_action.take() {
            menu_action = Some(confirmed);
        }
        let has_model = !self.data.papercraft().model().is_empty();
        if let Some(action) = self.build_workspace_tools(ui, has_model, blocked) {
            menu_action = Some(action);
        }
        let display_title = tr!("Display options");
        let sidebar_width =
            workspace::display_options_width(ui.get_content_region_avail().x, ui.get_font_size());
        if sidebar_width.is_none()
            && let Some(Some(action)) = ui
                .collapsing_header_config(lbl(&display_title))
                .with(|| self.build_display_options(ui, blocked || !has_model))
        {
            menu_action = Some(action);
        }

        let status_text = if !has_model {
            if self.modifiable() {
                tr!("Open a project or import a 3D model to get started.")
            } else {
                tr!("Open a project to get started.")
            }
        } else {
            match self.data.ui.mode {
                MouseMode::Face => tr!(
                    "Click blank paper to clear. Drag a box to select, Shift to add, Ctrl to remove. Drag a piece to move it, or Shift-drag to rotate it."
                ),
                MouseMode::Edge => tr!(
                    "Edge mode. Click on an edge to split/join pieces. Shift-click to join a full strip of quads. Alt-click to auto-join pieces."
                ),
                MouseMode::Flap => tr!(
                    "Flap mode. Click on an edge to swap the side of a flap. Shift-click to hide a flap."
                ),
                MouseMode::ReadOnly => tr!(
                    "View mode. Click to highlight a piece. Move the mouse over an edge to highlight the matching pair."
                ),
            }
        };
        #[cfg(target_os = "windows")]
        let status_text = self
            .file_operation
            .as_ref()
            .map(|op| op.action.title())
            .unwrap_or(status_text);
        let status_text = if has_model {
            let document = self.data.papercraft();
            let (min, max) = document.model().bounding_box();
            let size = (max - min) * document.options().scale;
            format!(
                "{status_text}    |    W {:.0} × H {:.0} × D {:.0} mm    {}",
                size.x,
                size.y,
                size.z,
                tr!("{} parts", document.islands().count()),
            )
        } else {
            status_text
        };

        let space = ui.get_content_region_avail();
        let repository_label = "GitHub";
        let repository_size = ui.calc_text_size(repository_label);
        let gap = ui.style().ItemSpacing;
        let status_space = space.x - repository_size.x - gap.x;
        let footer_inline = status_space >= 8.0 * ui.get_font_size();
        let status_width = if footer_inline { status_space } else { space.x }.max(1.0);
        let status_height = ui.calc_text_size_ex(&status_text, false, status_width).y;
        let footer_height = if footer_inline {
            status_height.max(repository_size.y)
        } else {
            status_height + gap.y + repository_size.y
        };
        let workspace_height = space.y - footer_height - ui.style().ItemSpacing.y;
        let splitter_width = (ui.get_font_size() / 2.0).max(8.0);
        let mut workspace_drawn = false;

        if workspace_height > 1.0 {
            ui.with_push(
                (
                    (
                        imgui::StyleVar::ItemSpacing,
                        imgui::StyleValue::Vec2(vec2(4.0, 4.0)),
                    ),
                    (
                        imgui::StyleVar::WindowPadding,
                        imgui::StyleValue::Vec2(vec2(0.0, 0.0)),
                    ),
                ),
                || {
                    ui.child_config(lbl("main_area"))
                        .size(vec2(0.0, workspace_height))
                        .window_flags(
                            imgui::WindowFlags::NoScrollbar | imgui::WindowFlags::NoScrollWithMouse,
                        )
                        .with(|| {
                            let gap = ui.style().ItemSpacing.x;
                            let sidebar_space = sidebar_width.map_or(0.0, |width| width + gap);
                            let available = ui.get_content_region_avail().x
                                - sidebar_space
                                - splitter_width
                                - 2.0 * gap;
                            if available <= 2.0 {
                                return;
                            }
                            workspace_drawn = true;

                            let scene_width = workspace::scene_width(
                                available,
                                self.scene_fraction,
                                ui.get_font_size(),
                            );
                            let scene = self.build_scene(ui, scene_width, has_model);

                            ui.same_line();
                            ui.invisible_button_config("vsplitter")
                                .size(vec2(
                                    splitter_width,
                                    ui.get_content_region_avail().y.max(1.0),
                                ))
                                .build();
                            let splitter_active = ui.is_item_active();
                            let splitter_hovered = ui.is_item_hovered();
                            let min = ui.get_item_rect_min();
                            let max = ui.get_item_rect_max();
                            let center = (min.x + max.x) * 0.5;
                            let color = if splitter_active || splitter_hovered {
                                ui.set_mouse_cursor(imgui::MouseCursor::ResizeEW);
                                imgui::ColorId::ButtonActive
                            } else {
                                imgui::ColorId::Separator
                            };
                            ui.window_draw_list().add_rect_filled(
                                vec2(center - 1.0, min.y),
                                vec2(center + 1.0, max.y),
                                ui.style().color(color),
                                0.0,
                                imgui::DrawFlags::empty(),
                            );
                            if splitter_active {
                                let fraction = (scene_width + ui.io().MouseDelta.x) / available;
                                self.scene_fraction =
                                    workspace::scene_width(available, fraction, ui.get_font_size())
                                        / available;
                            }

                            ui.same_line();
                            let paper = self.build_paper(ui, available - scene_width, has_model);
                            if let Some(width) = sidebar_width {
                                ui.same_line();
                                if let Some(Some(action)) = workspace::display_options_panel(
                                    ui,
                                    width,
                                    &display_title,
                                    || self.build_display_options(ui, blocked || !has_model),
                                ) {
                                    menu_action = Some(action);
                                }
                            }

                            let scale = ui.io().display_scale();
                            let sz_scene = scale * scene;
                            let sz_paper = scale * paper;
                            if sz_scene != self.sz_scene && sz_scene.x > 1.0 && sz_scene.y > 1.0 {
                                self.add_rebuild(RebuildFlags::SCENE_FBO);
                                self.sz_scene = sz_scene;
                                self.data.ui.trans_scene.persp = cgmath::perspective(
                                    Deg(60.0),
                                    sz_scene.x / sz_scene.y,
                                    1.0,
                                    100.0,
                                );
                                self.data.ui.trans_scene.persp_inv =
                                    self.data.ui.trans_scene.persp.invert().unwrap();
                            }
                            if sz_paper != self.sz_paper && sz_paper.x > 1.0 && sz_paper.y > 1.0 {
                                self.add_rebuild(RebuildFlags::PAPER_FBO);
                                self.sz_paper = sz_paper;
                                self.data.ui.trans_paper.ortho =
                                    util_3d::ortho2d(sz_paper.x, sz_paper.y);
                            }
                        });
                },
            );
        }
        if !workspace_drawn {
            self.scene_ui_status = Canvas3dStatus::default();
            self.paper_ui_status = Canvas3dStatus::default();
        }
        let muted = ui.style().color(imgui::ColorId::TextDisabled);
        let footer_start = ui.get_cursor_pos().x;
        ui.with_push(
            (
                (imgui::ColorId::Text, muted),
                imgui::TextWrapPos(footer_start + status_width),
            ),
            || ui.text(&status_text),
        );
        if footer_inline {
            ui.same_line();
            let mut link_pos = ui.get_cursor_pos();
            link_pos.x = footer_start + space.x - repository_size.x;
            ui.set_cursor_pos(link_pos);
        }
        if ui.text_link(lbl(repository_label)) {
            let _ = opener::open_browser(env!("CARGO_PKG_REPOSITORY"));
        }

        self.build_config_dialog(ui);
        self.build_options_dialog(ui);
        #[cfg(not(target_os = "windows"))]
        {
            self.build_modal_error_message(ui);
            self.build_modal_file_action(ui);
            self.build_confirm_message(ui, &mut menu_action);
        }
        #[cfg(target_os = "windows")]
        self.update_file_operation();
        self.build_about(ui);
        self.build_license(ui);

        menu_action
    }

    fn build_config_dialog(&mut self, ui: &Ui) {
        let Some(config) = self.config_opened.as_mut() else {
            return;
        };
        let mut opened = true;
        let mut applied = false;
        ui.set_next_window_size(vec2(400.0, 200.0), imgui::Cond::Once);
        ui.window_config(lbl_id(tr!("Settings"), "settings"))
            .open(&mut opened)
            .flags(imgui::WindowFlags::NoScrollbar | imgui::WindowFlags::AlwaysAutoResize)
            .with(|| {
                let mut cur = LANGUAGES
                    .iter()
                    .find(|(s, _)| *s == config.locale)
                    .unwrap_or(&LANGUAGES[0]);
                ui.align_text_to_frame_padding();
                ui.text(&tr!("Language"));
                ui.same_line();
                if ui.combo(lbl_id("", "language"), LANGUAGES, |(_, n)| *n, &mut cur) {
                    config.locale = String::from(cur.0);
                    applied = true;
                }
                ui.align_text_to_frame_padding();
                ui.text(&tr!("Theme"));
                ui.same_line();
                if ui.combo(
                    lbl_id("", "theme"),
                    [false, true],
                    |b| {
                        if b {
                            tr!("Theme" => "Light")
                        } else {
                            tr!("Theme" => "Dark")
                        }
                    },
                    &mut config.light_mode,
                ) {
                    applied = true;
                }
            });
        if applied {
            self.config_applied = Some(config.clone());
        }
        if !opened {
            self.config_opened = None;
        }
    }
    fn build_options_dialog(&mut self, ui: &Ui) {
        let Some(options) = self.options_opened.take() else {
            return;
        };
        let modifiable = self.modifiable();
        let mut options_opened = true;
        ui.set_next_window_size(
            if modifiable {
                vec2(650.0, 400.0)
            } else {
                vec2(300.0, 100.0)
            },
            imgui::Cond::Once,
        );
        ui.window_config(lbl_id(tr!("Document properties"), "options"))
            .open(&mut options_opened)
            .flags(imgui::WindowFlags::NoScrollbar)
            .with_always(|opened| {
                if opened {
                    if modifiable {
                        let (keep_opened, apply) =
                            self.build_full_options_inner_dialog(ui, options);
                        self.options_opened = keep_opened;
                        if let Some(apply_options) = apply {
                            // Don't apply the options immediately because we are in the middle of a render,
                            // and that could cause inconsistencies
                            self.options_applied = Some((Box::new(apply_options), true));
                        }
                    } else {
                        self.build_read_only_options_inner_dialog(ui, &options);
                        self.options_opened = Some(options);
                    }
                } else {
                    self.options_opened = Some(options);
                }
            });

        // If the window was closed with the X
        if !options_opened {
            self.options_opened = None;
        }
    }

    fn build_read_only_options_inner_dialog(&self, ui: &Ui, options: &PaperOptions) {
        let n_pieces = self.data.papercraft().num_islands();
        let n_flaps = self
            .data
            .papercraft()
            .model()
            .edges()
            .filter(|(e, _)| {
                matches!(
                    self.data.papercraft().edge_status(*e),
                    paper::EdgeStatus::Cut(_)
                )
            })
            .count();
        let bbox = self.data.papercraft().model().bounding_box();
        let model_size = (bbox.1 - bbox.0) * options.scale;
        let Vector3 { x, y, z } = model_size;
        let size = format!("{x:.0} × {y:.0} × {z:.0}");
        ui.text(&tr!(
            "Number of pieces: {0}\nNumber of flaps: {1}\nReal size (mm): {2}",
            n_pieces,
            n_flaps,
            size
        ));
    }

    fn build_full_options_inner_dialog(
        &mut self,
        ui: &Ui,
        mut options: PaperOptions,
    ) -> (Option<PaperOptions>, Option<PaperOptions>) {
        let size = Vector2::from(ui.get_content_region_avail());
        let font_sz = ui.get_font_size();
        ui.child_config(lbl("options"))
            .size(vec2(size.x, -self.option_button_height))
            .window_flags(imgui::WindowFlags::HorizontalScrollbar)
            .with(|| {
                ui.tree_node_config(lbl_id(tr!("Model"), "model"))
                    .flags(imgui::TreeNodeFlags::Framed)
                    .with(|| {
                        // Model scale and size
                        build_length(
                            ui,
                            &mut options.scale,
                            &tr!("Scale"),
                            "",
                            0.0,
                            font_sz * 3.0,
                            "scale",
                        );

                        let bbox = self.data.papercraft().model().bounding_box();
                        let unscaled_size = bbox.1 - bbox.0;
                        let Vector3 {
                            x: mut size_x,
                            y: mut size_y,
                            z: mut size_z,
                        } = unscaled_size * options.scale;

                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 3.0));

                        ui.text(&tr!("Real size (mm)"));
                        ui.same_line();

                        ui.set_next_item_width(font_sz * 3.0);
                        ui.with_disabled(unscaled_size.x == 0.0, || {
                            if ui
                                .input_float_config(lbl_id("", "size_x"), &mut size_x)
                                .display_format(imgui::FloatFormat::F(0))
                                .build()
                            {
                                if size_x > 0.0 {
                                    options.scale = size_x / unscaled_size.x;
                                }
                            }
                        });

                        ui.same_line_ex(imgui::SameLine::Spacing(0.0));
                        ui.text("×");
                        ui.same_line_ex(imgui::SameLine::Spacing(0.0));

                        ui.set_next_item_width(font_sz * 3.0);
                        ui.with_disabled(unscaled_size.y == 0.0, || {
                            if ui
                                .input_float_config(lbl_id("", "size_y"), &mut size_y)
                                .display_format(imgui::FloatFormat::F(0))
                                .build()
                            {
                                if size_y > 0.0 {
                                    options.scale = size_y / unscaled_size.y;
                                }
                            }
                        });

                        ui.same_line_ex(imgui::SameLine::Spacing(0.0));
                        ui.text("×");
                        ui.same_line_ex(imgui::SameLine::Spacing(0.0));

                        ui.set_next_item_width(font_sz * 3.0);
                        ui.with_disabled(unscaled_size.z == 0.0, || {
                            if ui
                                .input_float_config(lbl_id("", "size_z"), &mut size_z)
                                .display_format(imgui::FloatFormat::F(0))
                                .build()
                            {
                                if size_z > 0.0 {
                                    options.scale = size_z / unscaled_size.z;
                                }
                            }
                        });

                        // Fix the scale to a sane value
                        options.scale = options.scale.max(0.0);

                        // Texture options
                        ui.with_disabled(!self.data.papercraft().model().has_textures(), || {
                            ui.checkbox(lbl_id(tr!("Textured"), "textured"), &mut options.texture);
                            ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 3.0));
                            ui.checkbox(
                                lbl_id(tr!("Texture filter"), "tex_filter"),
                                &mut options.tex_filter,
                            );
                        });

                        ui.tree_node_config(lbl_id(tr!("Flaps"), "flaps")).with(|| {
                            static FLAP_STYLES: &[FlapStyle] = &[
                                FlapStyle::Textured,
                                FlapStyle::HalfTextured,
                                FlapStyle::White,
                                FlapStyle::None,
                            ];
                            fn fmt_flap_style(s: FlapStyle) -> String {
                                match s {
                                    FlapStyle::Textured => tr!("FlapStyle" => "Textured"),
                                    FlapStyle::HalfTextured => tr!("FlapStyle" => "Half textured"),
                                    FlapStyle::White => tr!("FlapStyle" => "White"),
                                    FlapStyle::None => tr!("FlapStyle" => "None"),
                                }
                            }

                            ui.align_text_to_frame_padding();
                            ui.text(&tr!("Style"));
                            ui.same_line();
                            ui.set_next_item_width(font_sz * 8.0);
                            ui.combo(
                                lbl_id("", "style"),
                                FLAP_STYLES.iter().copied(),
                                fmt_flap_style,
                                &mut options.flap_style,
                            );

                            ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 2.0));

                            ui.align_text_to_frame_padding();
                            ui.text(&tr!("Shadow"));
                            ui.same_line();
                            ui.set_next_item_width(font_sz * 4.0);
                            ui.slider_float_config(
                                lbl_id("", "shadow"),
                                &mut options.shadow_flap_alpha,
                            )
                            .range(0.0, 1.0)
                            .display_format(imgui::FloatFormat::F(2))
                            .build();

                            ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 2.0));

                            ui.checkbox(
                                lbl_id(tr!("Double flap"), "doubleflap"),
                                &mut options.flap_double,
                            );

                            build_length(
                                ui,
                                &mut options.flap_width,
                                &tr!("Width"),
                                &tr!("mm"),
                                0.0,
                                font_sz * 3.0,
                                "width",
                            );
                            options.flap_width = options.flap_width.max(0.0);

                            ui.same_line_ex(imgui::SameLine::OffsetFromStart(
                                font_sz * (12.0 + 1.5),
                            ));

                            build_length(
                                ui,
                                &mut options.flap_angle,
                                &tr!("Angle"),
                                &tr!("deg"),
                                0.0,
                                font_sz * 3.0,
                                "angle",
                            );
                            options.flap_angle = options.flap_angle.clamp(0.0, 180.0);
                        });
                        ui.tree_node_config(lbl_id(tr!("Folds"), "folds")).with(|| {
                            static FOLD_STYLES: &[FoldStyle] = &[
                                FoldStyle::Full,
                                FoldStyle::FullAndOut,
                                FoldStyle::Out,
                                FoldStyle::In,
                                FoldStyle::InAndOut,
                                FoldStyle::None,
                            ];
                            fn fmt_fold_style(s: FoldStyle) -> String {
                                match s {
                                    FoldStyle::Full => tr!("FoldStyle" => "Full line"),
                                    FoldStyle::FullAndOut => {
                                        tr!("FoldStyle" => "Full & out segment")
                                    }
                                    FoldStyle::Out => tr!("FoldStyle" => "Out segment"),
                                    FoldStyle::In => tr!("FoldStyle" => "In segment"),
                                    FoldStyle::InAndOut => tr!("FoldStyle" => "Out & in segment"),
                                    FoldStyle::None => tr!("FoldStyle" => "None"),
                                }
                            }

                            ui.align_text_to_frame_padding();
                            ui.text(&tr!("Style"));
                            ui.same_line();
                            ui.set_next_item_width(font_sz * 8.0);
                            ui.combo(
                                lbl_id("", "style"),
                                FOLD_STYLES.iter().copied(),
                                fmt_fold_style,
                                &mut options.fold_style,
                            );

                            ui.same_line_ex(imgui::SameLine::OffsetFromStart(
                                font_sz * (12.0 + 1.5),
                            ));
                            ui.set_next_item_width(font_sz * 5.5);
                            ui.with_disabled(
                                matches!(options.fold_style, FoldStyle::None | FoldStyle::Full),
                                || {
                                    build_length(
                                        ui,
                                        &mut options.fold_line_len,
                                        &tr!("Length"),
                                        &tr!("mm"),
                                        0.0,
                                        font_sz * 3.0,
                                        "length",
                                    );
                                    options.fold_line_len = options.fold_line_len.max(0.0);
                                },
                            );
                            ui.set_next_item_width(font_sz * 5.5);
                            ui.with_disabled(matches!(options.fold_style, FoldStyle::None), || {
                                // These don't use LineConfig in Options for historic reasons.
                                let mut fold_line = LineConfig {
                                    thick: options.fold_line_width,
                                    color: options.fold_line_color.0,
                                };
                                build_line_config(
                                    ui,
                                    &mut fold_line,
                                    &tr!("Line"),
                                    &tr!("mm"),
                                    font_sz * 4.0,
                                    font_sz * 3.0,
                                    "color",
                                );
                                options.fold_line_width = fold_line.thick.max(0.0);
                                options.fold_line_color.0 = fold_line.color;

                                ui.align_text_to_frame_padding();
                                ui.text(&tr!("Patterns:"));
                                ui.same_line();
                                ui.text_disabled("(?)");
                                ui.with_item_tooltip(|| {
                                    ui.with_push(imgui::TextWrapPos(font_sz * 20.0), || {
                                        ui.text(&tr!("Patterns are written as a list of numbers, each a length in millimeters (with 0.1 mm precision) representing the lengths of \"dash-space-dash-space\"."));
                                    });
                                });
                                ui.same_line();
                                ui.text(&tr!("Mountains"));
                                ui.same_line();
                                ui.set_next_item_width(font_sz * 8.0);
                                let mut mpat = options.fold_pattern_mountain.to_string();
                                if ui.input_text_config(lbl_id("", "mountain_pattern"), &mut mpat)
                                    .build()
                                {
                                    if let Ok(dash) = mpat.parse() {
                                        options.fold_pattern_mountain = dash;
                                    }
                                }
                                ui.same_line();
                                ui.text(&tr!("Valleys"));
                                ui.same_line();
                                ui.set_next_item_width(font_sz * 8.0);
                                let mut mpat = options.fold_pattern_valley.to_string();
                                if ui.input_text_config(lbl_id("", "valley_pattern"), &mut mpat)
                                    .build()
                                {
                                    if let Ok(dash) = mpat.parse() {
                                        options.fold_pattern_valley = dash;
                                    }
                                }
                            });

                            build_length(
                                ui,
                                &mut options.hidden_line_angle,
                                &tr!("Hidden fold angle"),
                                &tr!("deg"),
                                0.0,
                                font_sz * 3.0,
                                "hiddenangle",
                            );
                            options.hidden_line_angle = options.hidden_line_angle.clamp(0.0, 180.0);
                        });
                        ui.tree_node_config(lbl_id(tr!("Cuts"), "cuts")).with(|| {
                            {
                                let mut cut_line = LineConfig {
                                    thick: options.cut_line_width,
                                    color: options.cut_line_color.0,
                                };
                                build_line_config(
                                    ui,
                                    &mut cut_line,
                                    &tr!("Rims"),
                                    &tr!("mm"),
                                    font_sz * 4.0,
                                    font_sz * 3.0,
                                    "rim_color",
                                );
                                options.cut_line_width = cut_line.thick.max(0.0);
                                options.cut_line_color.0 = cut_line.color;
                            }
                            {
                                let mut tab_line = LineConfig {
                                    thick: options.tab_line_width,
                                    color: options.tab_line_color.0,
                                };
                                build_line_config(
                                    ui,
                                    &mut tab_line,
                                    &tr!("Tabs"),
                                    &tr!("mm"),
                                    font_sz * 4.0,
                                    font_sz * 3.0,
                                    "tab_color",
                                );
                                options.tab_line_width = tab_line.thick.max(0.0);
                                options.tab_line_color.0 = tab_line.color;
                            }
                        });
                        ui.tree_node_config(lbl_id(tr!("Information"), "info"))
                            .with(|| {
                                self.build_read_only_options_inner_dialog(ui, &options);
                            });
                    });
                ui.tree_node_config(lbl_id(tr!("Layout"), "layout"))
                    .flags(imgui::TreeNodeFlags::Framed)
                    .with(|| {
                        let mut i = options.pages as _;
                        ui.align_text_to_frame_padding();
                        ui.text(&tr!("Pages"));
                        ui.same_line();
                        ui.set_next_item_width(font_sz * 5.5);
                        ui.input_int_config(lbl_id("", "pages"), &mut i).build();
                        options.pages = i.clamp(1, 1000) as _;

                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 1.5));

                        let mut i = options.page_cols as _;
                        ui.align_text_to_frame_padding();
                        ui.text(&tr!("Columns"));
                        ui.same_line();
                        ui.set_next_item_width(font_sz * 5.5);
                        ui.input_int_config(lbl_id("", "cols"), &mut i).build();
                        options.page_cols = i.clamp(1, 1000) as _;

                        ui.set_next_item_width(font_sz * 11.0);
                        ui.checkbox(
                            lbl_id(tr!("Print Papercraft signature"), "signature"),
                            &mut options.show_self_promotion,
                        );

                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 3.0));
                        ui.set_next_item_width(font_sz * 11.0);
                        ui.checkbox(
                            lbl_id(tr!("Print page number"), "page_num"),
                            &mut options.show_page_number,
                        );

                        static EDGE_ID_POSITIONS: &[EdgeIdPosition] = &[
                            EdgeIdPosition::None,
                            EdgeIdPosition::Outside,
                            EdgeIdPosition::Inside,
                        ];
                        fn fmt_edge_id_position(s: EdgeIdPosition) -> String {
                            match s {
                                EdgeIdPosition::None => tr!("EdgeIdPos" => "None"),
                                EdgeIdPosition::Outside => tr!("EdgeIdPos" => "Outside"),
                                EdgeIdPosition::Inside => tr!("EdgeIdPos" => "Inside"),
                            }
                        }
                        ui.align_text_to_frame_padding();
                        ui.text(&tr!("Edge id position"));
                        ui.same_line();
                        ui.set_next_item_width(font_sz * 6.0);
                        ui.combo(
                            lbl_id("", "edge_id_pos"),
                            EDGE_ID_POSITIONS.iter().copied(),
                            fmt_edge_id_position,
                            &mut options.edge_id_position,
                        );

                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 1.5));

                        ui.with_disabled(options.edge_id_position == EdgeIdPosition::None, || {
                            build_length(
                                ui,
                                &mut options.edge_id_font_size,
                                &tr!("Edge id font size"),
                                &tr!("pt"),
                                0.0,
                                font_sz * 3.0,
                                "edgefont",
                            );
                            options.edge_id_font_size = options.edge_id_font_size.clamp(1.0, 72.0);
                        });

                        ui.checkbox(
                            lbl_id(tr!("Piece names only"), "only_islands"),
                            &mut options.island_name_only,
                        );
                    });
                ui.tree_node_config(lbl_id(tr!("Paper size"), "papersize"))
                    .flags(imgui::TreeNodeFlags::Framed)
                    .with(|| {
                        build_length(
                            ui,
                            &mut options.page_size.0,
                            &tr!("Width"),
                            &tr!("mm"),
                            0.0,
                            font_sz * 3.0,
                            "width",
                        );
                        options.page_size.0 = options.page_size.0.max(1.0);
                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 1.5));
                        build_length(
                            ui,
                            &mut options.page_size.1,
                            &tr!("Height"),
                            &tr!("mm"),
                            0.0,
                            font_sz * 3.0,
                            "height",
                        );
                        options.page_size.1 = options.page_size.1.max(1.0);
                        ui.same_line_ex(imgui::SameLine::Spacing(font_sz * 1.5));
                        let mut resolution = options.resolution as f32;
                        build_length(
                            ui,
                            &mut resolution,
                            &tr!("Resolution"),
                            &tr!("dpi"),
                            0.0,
                            font_sz * 3.0,
                            "dpi",
                        );
                        options.resolution = (resolution as u32).max(1);

                        struct PaperSize {
                            name: &'static str,
                            size: Vector2,
                        }

                        static PAPER_SIZES: &[PaperSize] = &[
                            PaperSize {
                                name: "A4",
                                size: vec2(210.0, 297.0),
                            },
                            PaperSize {
                                name: "A3",
                                size: vec2(297.0, 420.0),
                            },
                            PaperSize {
                                name: "Letter",
                                size: vec2(215.9, 279.4),
                            },
                            PaperSize {
                                name: "Legal",
                                size: vec2(215.9, 355.6),
                            },
                        ];

                        let portrait = options.page_size.1 >= options.page_size.0;
                        let paper_size = vec2(options.page_size.0, options.page_size.1);
                        let paper_size = PAPER_SIZES.iter().find(|s| {
                            s.size == paper_size || s.size == vec2(paper_size.y, paper_size.x)
                        });
                        ui.set_next_item_width(font_sz * 8.0);
                        ui.combo_config(lbl_id("", "Paper"))
                            .preview_value_opt(paper_size.map(|p| p.name))
                            .with(|| {
                                for op in PAPER_SIZES {
                                    if ui
                                        .selectable_config(lbl(op.name))
                                        .selected(paper_size.is_some_and(|p| std::ptr::eq(p, op)))
                                        .build()
                                    {
                                        options.page_size = (op.size.x, op.size.y);
                                        if !portrait {
                                            std::mem::swap(
                                                &mut options.page_size.0,
                                                &mut options.page_size.1,
                                            );
                                        }
                                    }
                                }
                            });
                        let mut new_portrait = portrait;
                        if ui
                            .radio_button_config(lbl_id(tr!("Portrait"), "portrait"), portrait)
                            .build()
                        {
                            new_portrait = true;
                        }
                        if ui
                            .radio_button_config(lbl_id(tr!("Landscape"), "landscape"), !portrait)
                            .build()
                        {
                            new_portrait = false;
                        }
                        if portrait != new_portrait {
                            std::mem::swap(&mut options.page_size.0, &mut options.page_size.1);
                        }
                    });

                ui.tree_node_config(lbl_id(tr!("User interface"), "ui"))
                    .flags(imgui::TreeNodeFlags::Framed)
                    .with(|| {
                        ui.child_config(lbl_id("", "w3d"))
                            .size(vec2(290.0, 0.0))
                            .child_flags(imgui::ChildFlags::AutoResizeY)
                            .window_flags(imgui::WindowFlags::NoScrollbar)
                            .with(|| {
                                ui.tree_node_config(lbl_id(tr!("3D view"), "3d"))
                                    .flags(
                                        imgui::TreeNodeFlags::SpanFullWidth
                                            | imgui::TreeNodeFlags::DefaultOpen,
                                    )
                                    .with(|| {
                                        build_color(
                                            ui,
                                            &mut options.scene_bg_color.0,
                                            &tr!("Background"),
                                            font_sz * 6.0,
                                            "bg",
                                            ColorEditFlags::NoAlpha,
                                        );
                                        build_line_config(
                                            ui,
                                            &mut options.line3d_normal,
                                            &tr!("Folds"),
                                            &tr!("px"),
                                            font_sz * 6.0,
                                            font_sz * 3.0,
                                            "normal",
                                        );
                                        build_line_config(
                                            ui,
                                            &mut options.line3d_rim,
                                            &tr!("Rims"),
                                            &tr!("px"),
                                            font_sz * 6.0,
                                            font_sz * 3.0,
                                            "rim",
                                        );
                                        build_line_config(
                                            ui,
                                            &mut options.line3d_rim_tab,
                                            &tr!("Rims with tab"),
                                            &tr!("px"),
                                            font_sz * 6.0,
                                            font_sz * 3.0,
                                            "rimtab",
                                        );
                                        build_line_config(
                                            ui,
                                            &mut options.line3d_cut,
                                            &tr!("Cuts"),
                                            &tr!("px"),
                                            font_sz * 6.0,
                                            font_sz * 3.0,
                                            "cut",
                                        );
                                    });
                            });

                        ui.same_line();

                        ui.child_config(lbl_id("", "wpaper"))
                            .size(vec2(290.0, 0.0))
                            .child_flags(imgui::ChildFlags::AutoResizeY)
                            .window_flags(imgui::WindowFlags::NoScrollbar)
                            .with(|| {
                                ui.tree_node_config(lbl_id(tr!("Paper view"), "paper"))
                                    .flags(
                                        imgui::TreeNodeFlags::SpanFullWidth
                                            | imgui::TreeNodeFlags::DefaultOpen,
                                    )
                                    .with(|| {
                                        build_color(
                                            ui,
                                            &mut options.paper_bg_color.0,
                                            &tr!("Background"),
                                            font_sz * 6.0,
                                            "bg",
                                            ColorEditFlags::NoAlpha,
                                        );
                                        build_color(
                                            ui,
                                            &mut options.paper_color.0,
                                            &tr!("Paper"),
                                            font_sz * 6.0,
                                            "paper",
                                            ColorEditFlags::NoAlpha,
                                        );
                                        build_color(
                                            ui,
                                            &mut options.paper_highlight_color.0,
                                            &tr!("Highlight"),
                                            font_sz * 6.0,
                                            "paper_hl",
                                            ColorEditFlags::empty(),
                                        );

                                        ui.align_text_to_frame_padding();
                                        ui.text(&tr!("Margins"));
                                        ui.with_push(imgui::Indent(1.0 * font_sz), || {
                                            build_length(
                                                ui,
                                                &mut options.margin.0,
                                                &tr!("top"),
                                                &tr!("mm"),
                                                font_sz * 6.0,
                                                font_sz * 3.0,
                                                "top",
                                            );
                                            build_length(
                                                ui,
                                                &mut options.margin.1,
                                                &tr!("left"),
                                                &tr!("mm"),
                                                font_sz * 6.0,
                                                font_sz * 3.0,
                                                "left",
                                            );
                                            build_length(
                                                ui,
                                                &mut options.margin.2,
                                                &tr!("right"),
                                                &tr!("mm"),
                                                font_sz * 6.0,
                                                font_sz * 3.0,
                                                "right",
                                            );
                                            build_length(
                                                ui,
                                                &mut options.margin.3,
                                                &tr!("bottom"),
                                                &tr!("mm"),
                                                font_sz * 6.0,
                                                font_sz * 3.0,
                                                "bottom",
                                            );
                                        });
                                    });
                            });

                        if center_button(
                            ui,
                            tr!("Reset to UI defaults"),
                            "default",
                            ui.get_content_region_avail().x,
                        ) {
                            options.set_ui_defaults();
                        }
                    });
            });

        let mut options_opened = Some(options);
        let mut apply_options = None;

        let pos1 = Vector2::from(ui.get_cursor_screen_pos());
        ui.separator();
        if ui
            .button_config(lbl_id(tr!("OK"), "ok"))
            .size(vec2(100.0, 0.0))
            .build()
        {
            apply_options = options_opened.take();
        }
        ui.same_line();
        if ui
            .button_config(lbl_id(tr!("Cancel"), "cancel"))
            .size(vec2(100.0, 0.0))
            .build()
        {
            options_opened = None;
        }
        ui.same_line();
        if ui
            .button_config(lbl_id(tr!("Apply"), "apply"))
            .size(vec2(100.0, 0.0))
            .build()
        {
            apply_options.clone_from(&options_opened);
        }
        // Compute the height of the buttons to avoid having an external scrollbar
        let pos2 = Vector2::from(ui.get_cursor_screen_pos());
        self.option_button_height = pos2.y - pos1.y;

        (options_opened, apply_options)
    }

    fn check_modified(&self) -> WithConfirm {
        if self.data.is_modified() {
            WithConfirm::Requested
        } else {
            WithConfirm::Confirmed
        }
    }

    fn has_native_menu(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.native_menu.is_some()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    fn menu_input_blocked(&self, ui: &Ui) -> bool {
        let blocked = ui.is_blocking_modal();
        #[cfg(target_os = "windows")]
        let blocked = blocked
            || self.file_dialog.is_some()
            || self.file_operation.is_some()
            || self.confirmable_action.is_some()
            || self.confirmed_menu_action.is_some()
            || self.error_message.is_some()
            || self.quit_requested.is_some();
        blocked
    }

    fn build_menu_and_shortcuts(&mut self, ui: &Ui) -> Option<MenuAction> {
        let mut menu_action = None;
        if !self.has_native_menu() {
            menu_action = menu::draw_imgui(ui, self)
                .filter(|_| !self.menu_input_blocked(ui))
                .map(|command| command.action(self));
        }

        #[cfg(target_os = "windows")]
        if self.native_menu.is_some() {
            if self.menu_input_blocked(ui) {
                self.native_commands.clear();
            } else {
                menu_action = self
                    .native_commands
                    .pop_front()
                    .filter(|command| command.state(self).enabled)
                    .map(|command| command.action(self));
                if !self.native_commands.is_empty() {
                    let _ = self.proxy.run_idle(|_, args| args.window.ping_user_input());
                }
            }
        }

        // Modal pop-ups should disable the shortcuts
        if !self.menu_input_blocked(ui) {
            if self.scale_tool && ui.shortcut_ex(imgui::Key::Escape, imgui::InputFlags::RouteGlobal)
            {
                self.scale_tool = false;
                self.scene_tools.cancel();
            }
            if self.modifiable() {
                // face mode
                if ui.shortcut_ex(imgui::Key::F5, imgui::InputFlags::RouteGlobal)
                    || ui.shortcut_ex(imgui::Key::Num1, imgui::InputFlags::RouteGlobal)
                {
                    self.set_mouse_mode(MouseMode::Face);
                }
                // edge mode
                if ui.shortcut_ex(imgui::Key::F6, imgui::InputFlags::RouteGlobal)
                    || ui.shortcut_ex(imgui::Key::Num2, imgui::InputFlags::RouteGlobal)
                {
                    self.set_mouse_mode(MouseMode::Edge);
                }
                // flap mode
                if ui.shortcut_ex(imgui::Key::F7, imgui::InputFlags::RouteGlobal)
                    || ui.shortcut_ex(imgui::Key::Num3, imgui::InputFlags::RouteGlobal)
                {
                    self.set_mouse_mode(MouseMode::Flap);
                }
                // undo
                if ui.shortcut_ex(
                    (imgui::KeyMod::Ctrl, imgui::Key::Z),
                    imgui::InputFlags::RouteGlobal,
                ) {
                    menu_action = Some(MenuAction::Undo);
                }
                // in/decrease island labels
                if ui.shortcut_ex(imgui::Key::PageUp, imgui::InputFlags::RouteGlobal) {
                    menu_action = Some(MenuAction::MoveLabels(MoveInOrderDirection::Backward));
                }
                if ui.shortcut_ex(imgui::Key::PageDown, imgui::InputFlags::RouteGlobal) {
                    menu_action = Some(MenuAction::MoveLabels(MoveInOrderDirection::Forward));
                }
                // move islands to front/back of order
                if ui.shortcut_ex(imgui::Key::Home, imgui::InputFlags::RouteGlobal) {
                    menu_action = Some(MenuAction::MoveLabels(MoveInOrderDirection::Start));
                }
                if ui.shortcut_ex(imgui::Key::End, imgui::InputFlags::RouteGlobal) {
                    menu_action = Some(MenuAction::MoveLabels(MoveInOrderDirection::End));
                }
                // toggle snap mode
                if ui.shortcut_ex(imgui::Key::S, imgui::InputFlags::RouteGlobal) {
                    self.data.ui.snap ^= true;
                }
                // repack pieces
                if ui.shortcut_ex(
                    (imgui::KeyMod::Ctrl, imgui::Key::R),
                    imgui::InputFlags::RouteGlobal,
                ) {
                    menu_action = Some(MenuAction::RepackIslands {
                        alphabetically: false,
                    });
                }
            }
            // quit
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl, imgui::Key::Q),
                imgui::InputFlags::RouteGlobal,
            ) {
                menu_action = Some(MenuAction::Quit(self.check_modified()));
            }
            // open
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl, imgui::Key::O),
                imgui::InputFlags::RouteGlobal,
            ) {
                menu_action = Some(MenuAction::Open(self.check_modified()));
            }
            // save
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl, imgui::Key::S),
                imgui::InputFlags::RouteGlobal,
            ) {
                if self.modifiable() && !self.data.papercraft().model().is_empty() {
                    menu_action = Some(MenuAction::Save);
                }
            }
            // save as ...
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl | imgui::KeyMod::Shift, imgui::Key::S),
                imgui::InputFlags::RouteGlobal,
            ) {
                if !self.data.papercraft().model().is_empty() {
                    menu_action = Some(MenuAction::SaveAs);
                }
            }
            // update with new model
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl, imgui::Key::I),
                imgui::InputFlags::RouteGlobal,
            ) {
                if self.modifiable() {
                    menu_action = Some(MenuAction::UpdateModel(self.check_modified()));
                }
            }
            //generate paper printable
            if ui.shortcut_ex(
                (imgui::KeyMod::Ctrl, imgui::Key::P),
                imgui::InputFlags::RouteGlobal,
            ) {
                menu_action = Some(MenuAction::GeneratePrintable);
            }
            // toggle 3D x-ray
            if ui.shortcut_ex(imgui::Key::X, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::XraySelection));
            }
            // toggle paper overlap highlight
            if ui.shortcut_ex(imgui::Key::H, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(
                    ViewSetting::HighlightOverlaps,
                ));
            }
            // toggle drawing paper layout
            if ui.shortcut_ex(imgui::Key::P, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::DrawPaper));
            }
            // toggle showing texture
            if self.data.papercraft().options().texture
                && ui.shortcut_ex(imgui::Key::T, imgui::InputFlags::RouteGlobal)
            {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::ShowTextures));
            }
            // toggle 3D model edge lines
            if ui.shortcut_ex(imgui::Key::D, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::Show3dLines));
            }
            // toggle showing paper flaps
            if ui.shortcut_ex(imgui::Key::B, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::ShowFlaps));
            }
            // toggle showing paper piece labels
            if ui.shortcut_ex(imgui::Key::E, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleViewSetting(ViewSetting::ShowTexts));
            }
            // show/hide document properties
            if ui.shortcut_ex(imgui::Key::Enter, imgui::InputFlags::RouteGlobal) {
                menu_action = Some(MenuAction::ToggleDocProperties {
                    ignore_changes: false,
                });
            }
        }
        menu_action
    }

    fn build_scene(&mut self, ui: &Ui, width: f32, has_model: bool) -> Vector2 {
        let size = workspace::pane(ui, "scene", width, || {
            let scale = ui.io().display_scale();
            let origin = ui.get_cursor_screen_pos();
            let pos = scale * origin;
            let dsp_size = scale * ui.io().display_size();

            canvas3d(ui, &mut self.scene_ui_status);
            if !has_model {
                workspace::empty_canvas(ui, &tr!("No model loaded"));
                return;
            }

            let x = pos.x as i32;
            let y = (dsp_size.y - pos.y) as i32;
            let size = scale * ui.get_item_rect_size();
            let width = size.x as i32;
            let height = size.y as i32;

            let draw_list = ui.window_draw_list();
            draw_list.add_callback({
                move |this| {
                    unsafe {
                        // blit the FBO to the real FB

                        let _read_fb_binder = BinderReadFramebuffer::bind(&this.gl_fixs.fbo_scene);
                        this.gl_fixs.gl.blit_framebuffer(
                            0,
                            0,
                            width,
                            height,
                            x,
                            y - height,
                            x + width,
                            y,
                            glow::COLOR_BUFFER_BIT,
                            glow::NEAREST,
                        );
                    }
                }
            });
            if self.show_dimensions || self.scale_tool || self.show_reference {
                let papercraft = self.data.papercraft();
                let bounds = papercraft.model().bounding_box();
                let document_scale = papercraft.options().scale;
                let canvas_size = ui.get_item_rect_size();
                let transform = &self.data.ui.trans_scene;
                if self.show_reference {
                    scene_tools::SceneTools::draw_reference(
                        ui,
                        bounds,
                        transform,
                        origin,
                        canvas_size,
                        document_scale,
                        self.reference_height,
                    );
                }
                if self.show_dimensions || self.scale_tool {
                    let interactive =
                        self.scale_tool && self.modifiable() && !self.menu_input_blocked(ui);
                    let result = self.scene_tools.draw(
                        ui,
                        bounds,
                        transform,
                        origin,
                        canvas_size,
                        document_scale,
                        interactive,
                    );
                    if result.consumed {
                        self.scene_ui_status = Canvas3dStatus::default();
                    }
                    if let Some((axis, ratio)) = result.edit {
                        self.apply_model_axis_scale(ui, axis, ratio);
                    }
                }
            }
        });
        if !has_model || size.is_none_or(|size| size.x <= 1.0 || size.y <= 1.0) {
            self.scene_ui_status = Canvas3dStatus::default();
        }
        size.unwrap_or_else(Vector2::zero)
    }

    fn build_paper(&mut self, ui: &Ui, width: f32, has_model: bool) -> Vector2 {
        let size = workspace::pane(ui, "paper", width, || {
            let scale = ui.io().display_scale();
            let pos = scale * ui.get_cursor_screen_pos();
            let dsp_size = scale * ui.io().display_size();

            canvas3d(ui, &mut self.paper_ui_status);
            if !has_model {
                workspace::empty_canvas(ui, &tr!("No paper layout"));
                return;
            }

            let x = pos.x as i32;
            let y = (dsp_size.y - pos.y) as i32;
            let size = scale * ui.get_item_rect_size();
            let width = size.x as i32;
            let height = size.y as i32;

            let draw_list = ui.window_draw_list();
            draw_list.add_callback({
                move |this| {
                    unsafe {
                        // blit the FBO to the real FB
                        let _read_fb_binder = BinderReadFramebuffer::bind(&this.gl_fixs.fbo_paper);
                        this.gl_fixs.gl.blit_framebuffer(
                            0,
                            0,
                            width,
                            height,
                            x,
                            y - height,
                            x + width,
                            y,
                            glow::COLOR_BUFFER_BIT,
                            glow::NEAREST,
                        );
                    }
                }
            });
            if let Some(rect) = self.data.pre_selection_rectangle() {
                if !rect.is_null() {
                    let sel_a = (pos
                        + self
                            .data
                            .ui
                            .trans_paper
                            .paper_unclick(self.sz_paper, rect.a))
                        / scale;
                    let sel_b = (pos
                        + self
                            .data
                            .ui
                            .trans_paper
                            .paper_unclick(self.sz_paper, rect.b))
                        / scale;
                    draw_list.add_rect_filled(
                        sel_a,
                        sel_b,
                        Color::new(0.25, 0.25, 0.25, 0.5),
                        4.0,
                        imgui::DrawFlags::empty(),
                    );
                    draw_list.add_rect(
                        sel_a,
                        sel_b,
                        Color::new(0.2, 0.2, 1.0, 1.0),
                        4.0,
                        2.0,
                        imgui::DrawFlags::empty(),
                    );
                }
            }
            if let Some((p0, p1, sel0)) = self.data.snapping_edge() {
                let p0 = (pos + self.data.ui.trans_paper.paper_unclick(self.sz_paper, p0)) / scale;
                let p1 = (pos + self.data.ui.trans_paper.paper_unclick(self.sz_paper, p1)) / scale;

                let c = Color::new(0.2, 0.2, 1.0, 0.50);
                let v = (p1 - p0).normalize_to(5.0);
                let p = vec2(-v.y, v.x);
                let mut v0 = -v;
                let mut v1 = v;
                if sel0 {
                    v0 *= -1.0;
                } else {
                    v1 *= -1.0;
                }

                draw_list.path_line_to(p0 - p + v0);
                draw_list.path_line_to(p1 - p + v1);
                draw_list.path_line_to(p1 + p + v1);
                draw_list.path_line_to(p0 + p + v0);
                draw_list.path_fill_convex(c);
                draw_list.add_circle_filled(if sel0 { p0 } else { p1 }, 10.0, c, 0);
            }
        });
        if !has_model || size.is_none_or(|size| size.x <= 1.0 || size.y <= 1.0) {
            self.paper_ui_status = Canvas3dStatus::default();
        }
        size.unwrap_or_else(Vector2::zero)
    }

    fn open_confirmation_dialog(
        &mut self,
        _ui: &Ui,
        title: &str,
        message: &str,
        action: MenuAction,
    ) {
        self.confirmable_action = Some(ConfirmableAction {
            title: title.to_owned(),
            message: message.to_owned(),
            action,
        });
        #[cfg(not(target_os = "windows"))]
        _ui.open_popup(id("Confirm"));
    }

    fn run_menu_action(&mut self, ui: &Ui, menu_action: MenuAction) {
        if !self.modifiable() && menu_action.requires_editable_document() {
            return;
        }
        // Preprocess the action:
        let menu_action = match (menu_action, &self.file_name) {
            // a Save without a default file name is converted into a SaveAs
            (MenuAction::Save, None) => MenuAction::SaveAs,
            (action, _) => action,
        };

        match menu_action {
            MenuAction::Open(WithConfirm::Requested) => {
                self.open_confirmation_dialog(
                    ui,
                    &tr!("Load model"),
                    &tr!("The model has not been saved, continue anyway?"),
                    MenuAction::Open(WithConfirm::Confirmed),
                );
            }
            MenuAction::Open(WithConfirm::Confirmed) => {
                self.request_file_dialog(ui, FileAction::OpenCraft);
            }
            MenuAction::Save => {
                // file_name can't be None, filtered before
                if let Some(f) = &self.file_name {
                    self.file_operation = Some(FileOperation::new(FileAction::SaveAsCraft, f));
                }
            }
            MenuAction::SaveAs => {
                self.request_file_dialog(ui, FileAction::SaveAsCraft);
            }
            MenuAction::ImportModel(WithConfirm::Requested) => {
                self.open_confirmation_dialog(
                    ui,
                    &tr!("Import model"),
                    &tr!("The model has not been saved, continue anyway?"),
                    MenuAction::ImportModel(WithConfirm::Confirmed),
                );
            }
            MenuAction::ImportModel(WithConfirm::Confirmed) => {
                self.request_file_dialog(ui, FileAction::ImportModel);
            }
            MenuAction::UpdateModel(WithConfirm::Requested) => {
                self.open_confirmation_dialog(ui,
                    &tr!("Update model"),
                    &tr!("This model is not saved and this operation cannot be undone.\nContinue anyway?"),
                    MenuAction::UpdateModel(WithConfirm::Confirmed),
                );
            }
            MenuAction::UpdateModel(WithConfirm::Confirmed) => {
                self.request_file_dialog(ui, FileAction::UpdateObj);
            }
            MenuAction::ExportObj => {
                self.request_file_dialog(ui, FileAction::ExportObj);
            }
            MenuAction::GeneratePrintable => {
                self.request_file_dialog(ui, FileAction::GeneratePrintable);
            }
            MenuAction::ResetViews => {
                self.data.reset_views(self.sz_scene, self.sz_paper);
                self.add_rebuild(RebuildFlags::PAPER_REDRAW | RebuildFlags::SCENE_REDRAW);
            }
            MenuAction::Unfold => {
                if self.modifiable() {
                    let flags = self.data.auto_unfold(self.auto_size);
                    if let Some(options) = &mut self.options_opened {
                        *options = self.data.papercraft().options().clone();
                    }
                    self.add_rebuild(flags | RebuildFlags::PAGES);
                }
            }
            MenuAction::ToggleScaleTool => {
                self.scale_tool ^= true;
                self.scene_tools.cancel();
            }
            MenuAction::SetReferenceHeight(height) => self.reference_height = height,
            MenuAction::ApplyDisplayOptions {
                options,
                enable_labels,
            } => {
                if enable_labels {
                    self.data.ui.show_texts = true;
                    self.add_rebuild(RebuildFlags::PAPER | RebuildFlags::ISLANDS);
                }
                if options.as_ref() != self.data.papercraft().options() {
                    if let Some(pending) = &mut self.options_opened {
                        *pending = options.as_ref().clone();
                    }
                    self.options_applied = Some((options, true));
                }
            }
            MenuAction::Undo => {
                match self.data.undo_action() {
                    UndoResult::Model => {
                        self.add_rebuild(RebuildFlags::all());
                    }
                    UndoResult::ModelAndOptions(options) => {
                        // If the "Options" window is opened, just overwrite the values
                        if let Some(o) = self.options_opened.as_mut() {
                            *o = options.as_ref().clone();
                        }
                        self.options_applied = Some((options, false));
                    }
                    UndoResult::Geometry => {
                        if let Err(error) = self.refresh_model_geometry() {
                            self.report_editor_error(ui, error);
                        }
                    }
                    UndoResult::False => {}
                }
            }
            MenuAction::MoveLabels(direction) => {
                //move islands down: towards A, up: towards Z+
                //move islands to front: A, back: Z+
                let undo = self.data.move_selected_islands(direction);
                if !undo.is_empty() {
                    self.data.push_undo_action(undo);
                    self.add_rebuild(
                        RebuildFlags::PAPER | RebuildFlags::ISLANDS | RebuildFlags::SHOW_TEXTS,
                    );
                }
            }
            MenuAction::ReorderLabels => {
                let undo = self.data.reorder_islands();
                if !undo.is_empty() {
                    self.data.push_undo_action(undo);
                    self.add_rebuild(
                        RebuildFlags::PAPER | RebuildFlags::ISLANDS | RebuildFlags::SHOW_TEXTS,
                    );
                }
            }
            MenuAction::Quit(confirm) => {
                // This is handled in the main loop
                self.quit_requested = Some(confirm);
            }
            MenuAction::ToggleSettings => {
                self.config_opened = match self.config_opened {
                    Some(_) => None,
                    None => Some(self.config.clone()),
                };
            }
            MenuAction::ToggleAbout => self.about_visible ^= true,
            MenuAction::ToggleLicense => self.license_visible ^= true,
            MenuAction::ToggleSnap => self.data.ui.snap ^= true,
            MenuAction::SetMouseMode(mode) => self.set_mouse_mode(mode),
            MenuAction::ToggleDocProperties { ignore_changes } => {
                match &self.options_opened {
                    // Open properties
                    None => {
                        self.options_opened = Some(self.data.papercraft().options().clone());
                    }
                    // Selecting the menu discards the changes, as if Cancel is pressed.
                    // The hotkey closes the options only if nothing was changed, else you
                    // should press Ok or Cancel.
                    Some(op) if ignore_changes || op == self.data.papercraft().options() => {
                        self.options_opened = None;
                    }
                    // keep as is
                    _ => {}
                }
            }
            MenuAction::RepackIslands { alphabetically } => {
                self.pack_islands(alphabetically);
            }
            MenuAction::ArrangePieces(arrangement) => {
                let undo = self.data.arrange_pieces(arrangement);
                if !undo.is_empty() {
                    self.data.push_undo_action(undo);
                    self.add_rebuild(RebuildFlags::PAPER | RebuildFlags::SELECTION);
                }
            }
            MenuAction::ToggleViewSetting(ViewSetting::ShowTextures) => {
                self.data.ui.show_textures ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW | RebuildFlags::SCENE_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::Show3dFaces) => {
                self.data.ui.show_3d_faces ^= true;
                self.add_rebuild(RebuildFlags::SCENE_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::Show3dLines) => {
                self.data.ui.show_3d_lines ^= true;
                self.add_rebuild(RebuildFlags::SCENE_REDRAW | RebuildFlags::SCENE_EDGE);
            }
            MenuAction::ToggleViewSetting(ViewSetting::ShowFlaps) => {
                self.data.ui.show_flaps ^= true;
                self.add_rebuild(RebuildFlags::PAPER);
            }
            MenuAction::ToggleViewSetting(ViewSetting::XraySelection) => {
                self.data.ui.xray_selection ^= true;
                self.add_rebuild(RebuildFlags::SELECTION);
            }
            MenuAction::ToggleViewSetting(ViewSetting::ShowTexts) => {
                self.data.ui.show_texts ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW);
                if self.data.ui.show_texts {
                    self.add_rebuild(RebuildFlags::ISLANDS | RebuildFlags::PAPER);
                }
            }
            MenuAction::ToggleViewSetting(ViewSetting::DrawPaper) => {
                self.data.ui.draw_paper ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::HighlightOverlaps) => {
                self.data.ui.highlight_overlaps ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::Grid) => {
                self.data.ui.show_grid ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::Guides) => {
                self.data.ui.show_margins ^= true;
                self.add_rebuild(RebuildFlags::PAPER_REDRAW);
            }
            MenuAction::ToggleViewSetting(ViewSetting::Dimensions) => self.show_dimensions ^= true,
            MenuAction::ToggleViewSetting(ViewSetting::Reference) => self.show_reference ^= true,
        }
    }

    fn request_file_dialog(&mut self, _ui: &Ui, action: FileAction) {
        let (folder, name, selected_filter) = if action == FileAction::GeneratePrintable
            && !self.last_export.as_os_str().is_empty()
        {
            (
                self.last_export
                    .parent()
                    .unwrap_or_else(|| Path::new(""))
                    .to_owned(),
                self.last_export.file_name().unwrap_or_default().to_owned(),
                self.last_export_filter,
            )
        } else {
            (self.last_path.clone(), Default::default(), None)
        };
        let request = file_dialog::Request::new(action, folder, name, selected_filter);
        #[cfg(target_os = "windows")]
        {
            self.file_dialog = Some(request);
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.file_dialog = Some(FileDialog::from_request(request));
            _ui.open_popup(id("file_dialog_modal"));
        }
    }

    #[cfg(target_os = "windows")]
    fn show_pending_system_dialog(
        &mut self,
        window: &mut easy_imgui_window::MainWindowWithRenderer,
    ) {
        use file_dialog::windows;

        let owner = window.main_window().window();
        if let Some(error) = self.error_message.take() {
            windows::show_error(owner, &error);
        } else if let Some(action) = self.confirmable_action.take() {
            match windows::confirm(owner, &action) {
                Ok(true) => self.confirmed_menu_action = Some(action.action),
                Ok(false) => {}
                Err(error) => windows::show_error(owner, &format!("{error:#}")),
            }
        } else if let Some(request) = self.file_dialog.take() {
            match windows::show(owner, &request) {
                Ok(Some(operation)) => {
                    if let Some(folder) = operation.file_name.parent() {
                        folder.clone_into(&mut self.last_path);
                    }
                    self.file_operation = Some(operation);
                }
                Ok(None) => {}
                Err(error) => windows::show_error(owner, &format!("{error:#}")),
            }
        } else {
            return;
        }
        window.ping_user_input();
    }

    #[cfg(not(target_os = "windows"))]
    fn run_file_dialog_modal(&mut self, ui: &Ui) {
        if let Some(mut fd) = self.file_dialog.take() {
            let dsp_size = ui.io().display_size();
            let min_size = 0.25 * dsp_size;
            let max_size = 0.90 * dsp_size;
            ui.set_next_window_size_constraints(min_size, max_size);
            ui.set_next_window_size(0.75 * dsp_size, imgui::Cond::Once);
            ui.popup_modal_config(lbl_id(&fd.title, "file_dialog_modal"))
                .close_button(true)
                .with(|| {
                    let mut finish_file_dialog = false;
                    let full_path = fd.chooser.selected_entry().map(|e| fd.chooser.path().join(&e.name));
                    // The selected file has changed: cancel any previous thumbnail and start a new one
                    if fd.preview_file != full_path {
                        // Cancel the previous load, if any
                        fd.thumbnail_cancellation_guard = None;
                        // Prepare the new file
                        fd.preview_file = full_path;

                        // Skip directories
                        if let Some(preview_file) = &fd.preview_file {
                            let ct = CancellationToken::default();
                            fd.thumbnail_cancellation_guard = Some(CancellationGuard(ct.clone()));
                            std::thread::spawn({
                                let preview_file = preview_file.clone();
                                let proxy = self.proxy.event_proxy().clone();
                                move || {
                                    let image = load_thumbnail(&preview_file, &ct).ok();
                                    let _ = proxy.run_idle(move |this, args| {
                                        if this.thumbnail_loaded(preview_file, ct, image) {
                                            args.window.ping_user_input();
                                        }
                                    });
                                }
                            });
                        }
                    }
                    let chooser_options = filechooser::UiParameters::new(&self.filechooser_atlas)
                        .with_preview(&fd.tex);
                    let res = fd.chooser.do_ui(ui, chooser_options);

                    match res {
                        filechooser::Output::Continue => {}
                        filechooser::Output::Cancel => {
                            finish_file_dialog = true;
                        }
                        filechooser::Output::Ok => {
                            let file_format = fd.chooser.active_filter();
                            let file = fd.chooser.full_path(filters::ext(file_format));
                            if let Some(path) = file.parent() {
                                path.clone_into(&mut self.last_path);
                            }
                            let action = if fd.action == FileAction::OpenCraft && fd.chooser.read_only() {
                                FileAction::OpenCraftReadOnly
                            } else {
                                fd.action
                            };
                            // A confirmation dialog is shown if the user:
                            // * Tries to open a file that doesn't exist.
                            // * Tries to save a file that does exist.
                            match (action.is_save(), file.exists()) {
                                (true, true) | (false, false) => {
                                    ui.open_popup(id("FileDialogConfirm"));
                                    fd.confirm = Some(file);
                                }
                                _ => {
                                    finish_file_dialog = true;
                                    self.file_operation = Some(FileOperation::new_with_file_format(action, file, file_format));
                                }
                            }
                        }
                    }

                    if let Some(confirm_name) = fd.confirm.take() {
                        let name = confirm_name.file_name().unwrap_or_default().to_string_lossy();
                        let reply = if fd.action.is_save() {
                            do_modal_dialog(ui,
                                &tr!("Overwrite?"), "FileDialogConfirm",
                                &tr!("The file '{}' already exists!\nWould you like to overwrite it?", name),
                                Some(&tr!("Cancel")),
                                Some(&tr!("Continue")),
                                )
                        } else {
                            do_modal_dialog(ui,
                                &tr!("Error!"), "FileDialogConfirm",
                                &tr!("The file '{}' doesn't exist!", name),
                                Some(&tr!("OK")), None)
                        };
                        match reply {
                            Some(true) => {
                                finish_file_dialog = true;
                                self.file_operation = Some(FileOperation::new_with_file_format(fd.action, confirm_name, fd.chooser.active_filter()));
                            }
                            Some(false) => {}
                            None => { fd.confirm = Some(confirm_name); }
                        }
                    }
                    if finish_file_dialog {
                        ui.close_current_popup();
                        // Store the text up to the end of the render
                        if let Some((tex, _)) = fd.tex.take() {
                            self.textures_to_delete.push(tex);
                        }
                    } else {
                        self.file_dialog = Some(fd);
                    }
                });
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn thumbnail_loaded(
        &mut self,
        full_path: PathBuf,
        ct: CancellationToken,
        maybe_img: Option<image::RgbaImage>,
    ) -> bool {
        if maybe_img.is_some() {
            log::info!("Thumbnail loaded {}", full_path.display());
        }
        match self.file_dialog.as_mut() {
            // If the datadialog is still opened and the proper file selected
            Some(fd)
                if fd
                    .thumbnail_cancellation_guard
                    .as_ref()
                    .is_some_and(|ctc| ctc.0 == ct) =>
            {
                fd.tex = match maybe_img {
                    None => None,
                    Some(img) => {
                        let gl = &self.gl_fixs.gl;
                        let ntex = glr::Texture::generate(gl).unwrap();
                        unsafe {
                            gl.bind_texture(glow::TEXTURE_2D, Some(ntex.id()));
                            gl.tex_image_2d(
                                glow::TEXTURE_2D,
                                0,
                                glow::RGBA8 as i32,
                                img.width() as i32,
                                img.height() as i32,
                                0,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                glow::PixelUnpackData::Slice(Some(img.as_bytes())),
                            );
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);

                            gl.bind_texture(glow::TEXTURE_2D, None);
                        }
                        Some((ntex, vec2(img.width() as f32, img.height() as f32)))
                    }
                };
                true
            }
            _ => {
                log::error!("Thumbnail discarded {}", full_path.display());
                false
            }
        }
    }

    fn run_mouse_actions(&mut self, ui: &Ui) {
        let plus = ui.is_key_down(imgui::Key::KeypadAdd);
        let minus = ui.is_key_down(imgui::Key::KeypadSubtract);
        let mods = ui.key_mods();

        let mouse_pos = self.scene_ui_status.mouse_pos;
        if self.scene_ui_status.action != Canvas3dAction::None {
            'zoom: {
                let dz = match ui.io().MouseWheel {
                    x if x < 0.0 || minus => 1.0 / 1.1,
                    x if x > 0.0 || plus => 1.1,
                    _ => break 'zoom,
                };
                let flags = self.data.scene_zoom(self.sz_scene, mouse_pos, dz);
                self.add_rebuild(flags);
            }
        }
        let flags = match &self.scene_ui_status.action {
            Canvas3dAction::Hovering => self.data.scene_hover_event(self.sz_scene, mouse_pos, mods),
            Canvas3dAction::Pressed(MouseButton::Left)
            | Canvas3dAction::Dragging(MouseButton::Left) => self
                .data
                .scene_button1_click_event(self.sz_scene, mouse_pos),
            Canvas3dAction::Pressed(MouseButton::Right)
            | Canvas3dAction::Dragging(MouseButton::Right) => self
                .data
                .scene_button2_click_event(self.sz_scene, mouse_pos),
            Canvas3dAction::DoubleClicked(MouseButton::Left) => {
                self.data.scene_button1_dblclick_event(
                    self.sz_scene,
                    mouse_pos,
                    mods,
                    self.gl_view.paper_vertices.data(),
                )
            }
            Canvas3dAction::Released(MouseButton::Left) => {
                self.data
                    .scene_button1_release_event(self.sz_scene, mouse_pos, mods)
            }
            _ => RebuildFlags::empty(),
        };
        self.add_rebuild(flags);

        let mouse_pos = self.paper_ui_status.mouse_pos;
        if self.paper_ui_status.action != Canvas3dAction::None {
            'zoom: {
                let dz = match ui.io().MouseWheel {
                    x if x < 0.0 || minus => 1.0 / 1.1,
                    x if x > 0.0 || plus => 1.1,
                    _ => break 'zoom,
                };
                let flags = self.data.paper_zoom(self.sz_paper, mouse_pos, dz);
                self.add_rebuild(flags);
            }
        }
        let flags = match &self.paper_ui_status.action {
            Canvas3dAction::Hovering => self.data.paper_hover_event(self.sz_paper, mouse_pos, mods),
            Canvas3dAction::Clicked(MouseButton::Left)
            | Canvas3dAction::DoubleClicked(MouseButton::Left) => self
                .data
                .paper_button1_click_event(self.sz_paper, mouse_pos, mods, self.modifiable()),
            Canvas3dAction::Released(MouseButton::Left) => {
                self.data
                    .paper_button1_release_event(self.sz_paper, mouse_pos, mods)
            }
            Canvas3dAction::Pressed(MouseButton::Right)
            | Canvas3dAction::Dragging(MouseButton::Right) => {
                self.data.paper_button2_event(self.sz_paper, mouse_pos)
            }
            Canvas3dAction::Pressed(MouseButton::Left) => {
                self.data.paper_button1_grab_event(
                    self.sz_paper,
                    mouse_pos,
                    None,
                    mods,
                    /*dragging*/ false,
                    self.gl_view.paper_vertices.data(),
                )
            }
            Canvas3dAction::Dragging(MouseButton::Left) => {
                self.data.paper_button1_grab_event(
                    self.sz_paper,
                    mouse_pos,
                    Some(self.paper_ui_status.mouse_pos_on_drag),
                    mods,
                    /*dragging*/ true,
                    self.gl_view.paper_vertices.data(),
                )
            }
            Canvas3dAction::DragEnd(MouseButton::Left) => {
                self.data.paper_button1_drag_complete_event()
            }
            _ => RebuildFlags::empty(),
        };
        self.add_rebuild(flags);
    }

    fn add_rebuild(&mut self, flags: RebuildFlags) {
        self.rebuild.insert(flags);
    }
    fn set_mouse_mode(&mut self, mode: MouseMode) {
        self.data.ui.mode = mode;
        self.add_rebuild(
            RebuildFlags::SELECTION | RebuildFlags::SCENE_REDRAW | RebuildFlags::PAPER_REDRAW,
        );
    }

    fn title(&self, with_unsaved_check: bool) -> String {
        let unsaved = if with_unsaved_check && self.data.is_modified() {
            "*"
        } else {
            ""
        };
        let app_name = tr!("Papercraft");
        match &self.file_name {
            Some(f) => {
                let name = if let Some(name) = f.file_name() {
                    name.to_string_lossy()
                } else {
                    f.as_os_str().to_string_lossy()
                };
                format!("{unsaved}{name} - {app_name}")
            }
            None => {
                if unsaved.is_empty() {
                    app_name
                } else {
                    format!("{unsaved} - {app_name}")
                }
            }
        }
    }
    fn updated_title(&mut self) -> Option<&str> {
        let new_title = self.title(true);
        if new_title == self.title {
            None
        } else {
            self.title = new_title;
            Some(&self.title)
        }
    }
    fn run_file_action(&mut self, imgui: &imgui::Context, action: &FileOperation) -> Result<()> {
        let file_name: &Path = &action.file_name;
        if !self.modifiable() {
            if matches!(action.action, FileAction::UpdateObj | FileAction::ImportModel) {
                anyhow::bail!("Cannot update a read-only project");
            }
            if action.action.is_save() && let Some(source) = self.file_name.as_deref() {
                project_file::check_copy_target(source, file_name)?;
            }
        }
        match action.action {
            FileAction::OpenCraft => {
                self.open_craft(file_name)?;
                self.file_name = Some(file_name.to_owned());
            }
            FileAction::OpenCraftReadOnly => {
                self.open_craft(file_name)?;
                self.data.ui.mode = MouseMode::ReadOnly;
                self.file_name = Some(file_name.to_owned());
            }
            FileAction::SaveAsCraft => {
                let mut thumbnail = self.create_thumbnail();
                // PNG files are not premultiplied, but the redered framebuffer is
                demultiply_image(&mut thumbnail);
                self.save_as_craft(file_name, Some(thumbnail))?;
                if self.modifiable() {
                    self.data.mark_saved();
                    self.file_name = Some(file_name.to_owned());
                }
            }
            FileAction::ImportModel => {
                let is_native = self.import_model(file_name)?;
                if is_native {
                    // just like "open"
                    self.file_name = Some(file_name.to_owned());
                } else {
                    self.data.mark_unsaved();
                    self.file_name = None;
                }
            }
            FileAction::UpdateObj => {
                self.update_obj(file_name)?;
            }
            FileAction::ExportObj => self.export_obj(file_name)?,
            FileAction::GeneratePrintable => {
                self.generate_printable(imgui, file_name, action.file_format)?;
            }
        }
        Ok(())
    }
    fn open_craft(&mut self, file_name: &Path) -> Result<()> {
        let fs = std::fs::File::open(file_name)
            .with_context(|| tr!("Error opening file {}", file_name.display()))?;
        let fs = std::io::BufReader::new(fs);
        let papercraft = std::panic::catch_unwind(|| Papercraft::load(fs))
            .map_err(|_| anyhow::anyhow!("Invalid Papercraft archive"))?
            .with_context(|| tr!("Error loading file {}", file_name.display()))?;
        self.load_papercraft(papercraft)?;
        self.data.reset_views(self.sz_scene, self.sz_paper);
        if let Some(o) = self.options_opened.as_mut() {
            *o = self.data.papercraft().options().clone();
        }
        self.rebuild = RebuildFlags::all();
        Ok(())
    }

    fn create_thumbnail(&self) -> image::RgbaImage {
        const IMG_WIDTH: i32 = 256;
        const IMG_HEIGHT: i32 = 256;

        // Render the scene to a new framebuffer. We could just capture the current scene,
        // but then the camera view and render options would be arbitrary.
        let gl = &self.gl_fixs.gl;
        let fbo = glr::Framebuffer::generate(gl).unwrap();
        let rbo = glr::Renderbuffer::generate(gl).unwrap();
        let rboz = glr::Renderbuffer::generate(gl).unwrap();

        let fb_binder = BinderFramebuffer::bind(&fbo);

        unsafe {
            let rb_binder = glr::BinderRenderbuffer::bind(&rbo);
            gl.renderbuffer_storage(rb_binder.target(), glow::RGBA8, 1, 1);
            gl.framebuffer_renderbuffer(
                fb_binder.target(),
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(rbo.id()),
            );
            rb_binder.rebind(&rboz);
            gl.renderbuffer_storage(rb_binder.target(), glow::DEPTH_COMPONENT, 1, 1);
            gl.framebuffer_renderbuffer(
                fb_binder.target(),
                glow::DEPTH_ATTACHMENT,
                glow::RENDERBUFFER,
                Some(rboz.id()),
            );

            let multisample = renderbuffer_storage_antialias(
                gl,
                IMG_WIDTH,
                IMG_HEIGHT,
                &fb_binder,
                &[(&rbo, glow::RGBA8), (&rboz, glow::DEPTH_COMPONENT)],
            );
            drop(rb_binder);

            let sz = vec2(IMG_WIDTH as f32, IMG_HEIGHT as f32);
            let (mut trans_scene, _) = default_transformations(
                self.data.ui.trans_scene.obj,
                sz,
                sz,
                self.data.papercraft().options(),
            );
            // Give the thumbnail a nice flare with an angle
            trans_scene.rotation = util_3d::Quaternion::from_axis_angle(
                Vector3::new(1.0, 0.0, 0.0).normalize(),
                Deg(20.0),
            ) * util_3d::Quaternion::from_axis_angle(
                Vector3::new(0.0, 1.0, 0.0).normalize(),
                -Deg(40.0),
            );
            // Render the scene upside down to make the image easier to export
            trans_scene.persp.y.y *= -1.0;
            trans_scene.recompute_obj();

            // we inverted Y but not X, so we are in the mirror universe
            gl.front_face(glow::CW);

            let gl_view = GlView::new(self.data.papercraft(), &self.gl_model, gl).unwrap();

            gl.viewport(0, 0, IMG_WIDTH, IMG_HEIGHT);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            render_scene(
                &self.gl_fixs,
                &trans_scene,
                /* view_size */
                vec2(1.0, 1.0), // this is to compute the line width, not used in thumbnails
                /* show_textures */ true,
                /* show_faces */ true,
                &self.gl_model,
                &gl_view,
            );

            // Restore the normal non-mirror universe
            gl.front_face(glow::CCW);

            // Create a non-multisample FBO, if needed, and blit the rendered image
            let (fbo_noaa, rbo_noaa, fb_binder_read);
            if multisample > 0 {
                drop(fb_binder);

                fbo_noaa = glr::Framebuffer::generate(gl).unwrap();
                rbo_noaa = glr::Renderbuffer::generate(gl).unwrap();
                fb_binder_read = BinderReadFramebuffer::bind(&fbo);
                let fb_binder_draw = BinderDrawFramebuffer::bind(&fbo_noaa);
                let rb_binder = BinderRenderbuffer::bind(&rbo_noaa);
                gl.renderbuffer_storage(rb_binder.target(), glow::RGBA8, IMG_WIDTH, IMG_HEIGHT);
                gl.framebuffer_renderbuffer(
                    fb_binder_draw.target(),
                    glow::COLOR_ATTACHMENT0,
                    glow::RENDERBUFFER,
                    Some(rbo_noaa.id()),
                );
                gl.blit_framebuffer(
                    0,
                    0,
                    IMG_WIDTH,
                    IMG_HEIGHT,
                    0,
                    0,
                    IMG_WIDTH,
                    IMG_HEIGHT,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
                fb_binder_read.rebind(&fbo_noaa);
            }

            // Read the image
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            let mut pixbuf = image::RgbaImage::new(IMG_WIDTH as u32, IMG_HEIGHT as u32);
            gl.read_pixels(
                0,
                0,
                IMG_WIDTH,
                IMG_HEIGHT,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixbuf)),
            );
            pixbuf
        }
    }

    fn save_as_craft(&self, file_name: &Path, thumbnail: Option<image::RgbaImage>) -> Result<()> {
        project_file::save(file_name, |writer| self.data.papercraft().save(writer, thumbnail))
            .with_context(|| tr!("Error saving file {}", file_name.display()))
    }
    fn import_model(&mut self, file_name: &Path) -> Result<bool> {
        let (papercraft, is_native) = import_model_file(file_name)?;
        self.load_papercraft(papercraft)?;
        self.data.reset_views(self.sz_scene, self.sz_paper);
        if let Some(o) = self.options_opened.as_mut() {
            *o = self.data.papercraft().options().clone();
        }
        self.rebuild = RebuildFlags::all();
        Ok(is_native)
    }
    fn update_obj(&mut self, file_name: &Path) -> Result<()> {
        let (mut new_papercraft, _) = import_model_file(file_name)?;
        new_papercraft.update_from_obj(self.data.papercraft());

        // Preserve the main user visible settings...
        let prev_ui = self.data.ui.clone();
        self.load_papercraft(new_papercraft)?;
        self.rebuild = RebuildFlags::all();
        // ...except the trans_scene.obj
        // that actually depends on the new loaded model.
        let obj = self.data.ui.trans_scene.obj;
        self.data.ui = prev_ui;
        self.data.ui.trans_scene.set_object(obj);
        self.data.mark_unsaved();
        Ok(())
    }

    fn export_obj(&self, file_name: &Path) -> Result<()> {
        export_model_file(self.data.papercraft(), file_name)
            .with_context(|| tr!("Error exporting to {}", file_name.display()))?;
        Ok(())
    }

    fn pack_islands(&mut self, alphabetically: bool) {
        let undo = self.data.pack_islands_sorted(alphabetically);
        if !undo.is_empty() {
            if let Some(options) = &mut self.options_opened {
                options.pages = self.data.papercraft().options().pages;
            }
            self.data.push_undo_action(undo);
            self.add_rebuild(RebuildFlags::PAGES | RebuildFlags::PAPER | RebuildFlags::SELECTION);
        }
    }

    fn save_backup_on_panic(&self) {
        log::info!("Crashing! trying to backup the current document");
        if !self.data.is_modified() {
            log::info!("backup not needed");
            return;
        }
        let mut dir = std::env::temp_dir();
        dir.push(format!("crashed-{}.craft", std::process::id()));
        log::error!(
            "Papercraft panicked! Saving backup at \"{}\"",
            dir.display()
        );
        if let Err(e) = self.save_as_craft(&dir, None) {
            log::error!("backup failed with {e:?}");
        } else {
            log::error!("backup complete");
        }
    }
    /// Replaces the document, rebuilding the GL objects that belong to it.
    fn load_papercraft(&mut self, papercraft: Papercraft) -> Result<()> {
        // Prepare the replacement before changing any part of the current document.
        let model = GlModel::new(&papercraft, &self.gl_fixs.gl)?;
        let view = GlView::new(&papercraft, &model, &self.gl_fixs.gl)?;
        let data = PapercraftContext::new(papercraft);
        self.gl_view = view;
        self.gl_model = model;
        self.data = data;
        self.scale_tool = false;
        self.scene_tools.cancel();
        Ok(())
    }

    fn refresh_model_geometry(&mut self) -> Result<()> {
        let papercraft = self.data.papercraft();
        let model = GlModel::new(papercraft, &self.gl_fixs.gl)?;
        let view = GlView::new(papercraft, &model, &self.gl_fixs.gl)?;
        let (min, max) = papercraft.model().bounding_box();
        let extent = max - min;
        let longest = extent.x.max(extent.y).max(extent.z);
        let scale = if longest > 0.0 { longest.recip() } else { 1.0 };
        self.gl_model = model;
        self.gl_view = view;
        let scene = &mut self.data.ui.trans_scene;
        scene.set_object(
            util_3d::Matrix4::from_scale(scale)
                * util_3d::Matrix4::from_translation(-(min + max) * 0.5),
        );
        self.add_rebuild(RebuildFlags::all());
        Ok(())
    }

    fn apply_model_axis_scale(&mut self, ui: &Ui, axis: usize, ratio: f32) {
        let Some(previous) = self.data.scale_axis(axis, ratio) else {
            return;
        };
        match self.refresh_model_geometry() {
            Ok(()) => self
                .data
                .push_undo_action(vec![UndoAction::AxisScale(previous)]),
            Err(error) => {
                self.data.restore_axis_scale(previous);
                self.report_editor_error(ui, error);
            }
        }
    }

    fn report_editor_error(&mut self, _ui: &Ui, error: anyhow::Error) {
        self.error_message = Some(format!("{error:#}"));
        #[cfg(not(target_os = "windows"))]
        _ui.open_popup(id("error"));
    }

    /// Applies the new options to the document and updates the option-derived
    /// GL objects.
    fn set_papercraft_options(&mut self, options: PaperOptions, push_undo_action: bool) {
        let old_options = self.data.set_papercraft_options(options, push_undo_action);
        let new_options = self.data.papercraft().options();
        self.gl_model.set_options(new_options);
        self.gl_view.set_options(&old_options, new_options);
    }

    /// Prepares the document and rebuilds the GL objects for a render.
    fn rebuild_views(&mut self, rebuild: RebuildFlags, text_builder: &impl TextBuilder) {
        self.data.prepare_render(rebuild);
        let inputs = self.data.render_inputs();
        if rebuild.contains(RebuildFlags::PAGES) {
            self.gl_view.pages_rebuild(&inputs);
        }
        if rebuild.contains(RebuildFlags::PAPER) {
            self.gl_view.paper_rebuild(
                &inputs,
                text_builder,
                rebuild.contains(RebuildFlags::SHOW_TEXTS),
            );
        }
        if rebuild.contains(RebuildFlags::SELECTION) {
            self.gl_view.selection_rebuild(&inputs);
        }
        if rebuild.intersects(RebuildFlags::SCENE_EDGE | RebuildFlags::SELECTION) {
            self.gl_view.scene_edge_rebuild(&inputs, &self.gl_model);
        }
    }

    fn pre_render_flags(&mut self, ui: &Ui, rebuild: RebuildFlags) {
        let text_helper = TextHelper {
            ui,
            font_id: self.font_default,
            font_render_size: self.font_render_size,
        };
        self.rebuild_views(rebuild, &text_helper);
    }
}

fn render_scene(
    gl_fixs: &GlFixedObjects,
    trans_scene: &Transformation3D,
    view_size: Vector2,
    show_textures: bool,
    show_faces: bool,
    gl_model: &GlModel,
    gl_view: &GlView,
) {
    let gl = &gl_fixs.gl;

    let light0 = Vector3::new(-0.5, -0.4, -0.8).normalize() * 0.55;
    let light1 = Vector3::new(0.8, 0.2, 0.4).normalize() * 0.25;

    let mut u = Uniforms3D {
        m: trans_scene.persp * trans_scene.view,
        mnormal: trans_scene.mnormal, // should be transpose of inverse
        lights: [light0, light1],
        tex: 0,
        texturize: 0,
        view_size,
    };
    unsafe {
        gl.enable(glow::BLEND);
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.blend_func_separate(
            glow::SRC_ALPHA,
            glow::ONE_MINUS_SRC_ALPHA,
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
        );

        gl.bind_vertex_array(Some(gl_fixs.vao.id()));
        if show_textures && let Some(tex) = &gl_model.textures {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(tex.id()));
            u.texturize = 1;
        }

        if show_faces {
            gl_fixs.prg_scene_solid.draw(
                &u,
                (&gl_model.vertices, &gl_view.vertices_sel),
                glow::TRIANGLES,
            );
        }

        gl_fixs.prg_scene_line.draw(
            &u,
            (
                &gl_model.scene_vertices_edge,
                &gl_view.scene_vertices_edge_status,
            ),
            glow::TRIANGLES,
        );

        gl.bind_vertex_array(None);
    }
}

fn render_paper(
    gl_fixs: &GlFixedObjects,
    imgui: &imgui::RawContext,
    ui: &UiSettings,
    options: &PaperOptions,
    gl_model: &GlModel,
    gl_view: &GlView,
) {
    let gl = &gl_fixs.gl;

    let mut u = Uniforms2D {
        m: ui.trans_paper.ortho * ui.trans_paper.mx,
        tex: 0,
        texturize: 0,
        preserve_texture_alpha: options.preserve_texture_alpha as i32,
        notex_color: Rgba::new(0.75, 0.75, 0.75, 1.0),
        min_line_width: 0.0,
    };

    unsafe {
        if ui.draw_paper {
            let bg = options.paper_bg_color.0;
            gl.clear_color(bg.r, bg.g, bg.b, bg.a);
            // Out-of-paper area counts as a big imaginary piece, for overlapping purposes.
            // The stencil starts with 1 and is reduced to 0 when drawing the pages.
            gl.clear_stencil(1);
        } else {
            let bg = options.paper_color.0;
            gl.clear_color(bg.r, bg.g, bg.b, bg.a);
            // If pages are not drawn, then out-of-paper doesn't count as an overlap.
            // The stencil starts with 0 directly
            gl.clear_stencil(0);
        }
        gl.stencil_mask(0xff);
        gl.stencil_func(glow::ALWAYS, 0, 0);
        gl.disable(glow::STENCIL_TEST);

        gl.clear(glow::COLOR_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);

        gl.enable(glow::BLEND);
        gl.blend_func_separate(
            glow::SRC_ALPHA,
            glow::ONE_MINUS_SRC_ALPHA,
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
        );

        gl.bind_vertex_array(Some(gl_fixs.vao.id()));
        if let (Some(tex), true) = (&gl_model.textures, ui.show_textures) {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(tex.id()));
            u.texturize = 1;
        }

        // The paper
        if ui.draw_paper {
            gl.enable(glow::STENCIL_TEST);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::ZERO);

            gl_fixs
                .prg_paper_solid
                .draw(&u, &gl_view.paper_vertices_page, glow::TRIANGLES);

            gl.disable(glow::STENCIL_TEST);

            if ui.show_grid {
                gl_fixs
                    .prg_paper_line
                    .draw(&u, &gl_view.paper_vertices_grid, glow::TRIANGLES);
            }
            if ui.show_margins {
                gl_fixs
                    .prg_paper_line
                    .draw(&u, &gl_view.paper_vertices_margin, glow::TRIANGLES);
            }
        }

        if u.texturize != 0 && options.outline_padding_mm > 0.0 {
            gl_fixs
                .prg_paper_solid
                .draw(&u, &gl_view.paper_vertices_bleed, glow::TRIANGLES);
            if ui.show_flaps {
                gl_fixs.prg_paper_solid.draw(
                    &u,
                    &gl_view.paper_vertices_flap_bleed,
                    glow::TRIANGLES,
                );
            }
        }

        // Keep the cut, tab and fold strokes at least one pixel wide on the canvas.
        let pixel_in_paper_mm = ui.trans_paper.mx[0][0].recip();
        if pixel_in_paper_mm.is_finite() {
            u.min_line_width = pixel_in_paper_mm;
        }

        // Line Flaps
        if ui.show_flaps {
            gl_fixs
                .prg_paper_line
                .draw(&u, &gl_view.paper_vertices_flap_edge, glow::TRIANGLES);
        }

        gl.enable(glow::STENCIL_TEST);
        gl.stencil_op(glow::KEEP, glow::KEEP, glow::INCR);

        // Solid Flaps
        if ui.show_flaps {
            gl_fixs
                .prg_paper_solid
                .draw(&u, &gl_view.paper_vertices_flap, glow::TRIANGLES);
        }
        gl.disable(glow::STENCIL_TEST);

        // Borders
        gl_fixs
            .prg_paper_line
            .draw(&u, &gl_view.paper_vertices_edge_cut, glow::TRIANGLES);

        gl.enable(glow::STENCIL_TEST);

        // Textured faces
        gl_fixs.prg_paper_solid.draw(
            &u,
            (
                &gl_model.vertices,
                &gl_view.vertices_sel,
                &gl_view.paper_vertices,
            ),
            glow::TRIANGLES,
        );

        gl.disable(glow::STENCIL_TEST);

        // Shadow Flaps
        u.texturize = 0;
        if ui.show_flaps {
            u.notex_color = Rgba::new(0.0, 0.0, 0.0, 0.0);
            gl_fixs
                .prg_paper_solid
                .draw(&u, &gl_view.paper_vertices_shadow_flap, glow::TRIANGLES);
            u.notex_color = Rgba::new(0.75, 0.75, 0.75, 1.0);
        }

        // Creases
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_1D, Some(gl_view.tex_fold_mountain.id()));

        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_1D, Some(gl_view.tex_fold_valley.id()));
        gl_fixs.prg_paper_line_dash.draw(
            (&u, &Uniforms2DDash { tex_2: 1 }),
            (
                &gl_view.paper_vertices_edge_crease,
                &gl_view.paper_vertices_edge_kind,
            ),
            glow::TRIANGLES,
        );

        // Selected edge
        u.min_line_width = 0.0;
        if !gl_view.paper_vertices_edge_sel.is_empty() {
            gl_fixs
                .prg_paper_line
                .draw(&u, &gl_view.paper_vertices_edge_sel, glow::TRIANGLES);
        }

        // Draw the highlight overlap if "1 < STENCIL"
        gl.enable(glow::STENCIL_TEST);
        gl.stencil_op(glow::KEEP, glow::KEEP, glow::KEEP);

        if ui.highlight_overlaps {
            // Draw the overlapped highlight if "1 < STENCIL"
            let uq = UniformQuad {
                color: options.paper_highlight_color.to_rgba(),
            };
            gl.stencil_func(glow::LESS, 1, 0xff);
            gl_fixs
                .prg_quad
                .draw(&uq, glr::NilVertexAttrib(3), glow::TRIANGLES);

            // Draw the highlight dim if "1 >= STENCIL"
            let uq = UniformQuad {
                color: Rgba::new(1.0, 1.0, 1.0, 0.9),
            };
            gl.stencil_func(glow::GEQUAL, 1, 0xff);
            gl_fixs
                .prg_quad
                .draw(&uq, glr::NilVertexAttrib(3), glow::TRIANGLES);
        } else {
            // If highlight is disabled draw the overlaps anyway, but dimmer, or else it would be invisible
            let mut color = options.paper_highlight_color.to_rgba();
            color.a /= 2.0;
            let uq = UniformQuad { color };
            gl.stencil_func(glow::LESS, 1, 0xff);
            gl_fixs
                .prg_quad
                .draw(&uq, glr::NilVertexAttrib(3), glow::TRIANGLES);
        }

        gl.disable(glow::STENCIL_TEST);

        // Draw the texts
        gl.active_texture(glow::TEXTURE0);
        for (ut, pt) in gl_view
            .paper_text
            .iter()
            .filter(|_| ui.show_texts)
            .chain(&gl_view.paper_annotations)
        {
            gl.bind_texture(
                glow::TEXTURE_2D,
                Renderer::unmap_tex(
                    imgui
                        .io()
                        .font_atlas()
                        .get_texture_by_unique_id(*ut)
                        .unwrap(),
                ),
            );
            gl_fixs.prg_text.draw(&u, pt, glow::TRIANGLES);
        }
    }
}

#[derive(Debug)]
struct Canvas3dStatus {
    mouse_pos: Vector2,
    // When a dragging action, the position of the first click
    mouse_pos_on_drag: Vector2,
    action: Canvas3dAction,
}

impl Default for Canvas3dStatus {
    fn default() -> Self {
        Self {
            mouse_pos: Vector2::zero(),
            mouse_pos_on_drag: Vector2::zero(),
            action: Canvas3dAction::None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Canvas3dAction {
    // The mouse is nowhere to be seen.
    None,
    // The mouse is moved over the canvas without pressing buttons
    Hovering,
    // A button has just been clicked
    Clicked(MouseButton),
    // A button is held pressed, but without moving
    Pressed(MouseButton),
    // A pressed button has been released
    Released(MouseButton),
    // A button has just been double-clicked, this replaces the second Clicked.
    DoubleClicked(MouseButton),
    // The mouse is being dragged while a button is pressed, it is converted from a Pressed.
    Dragging(MouseButton),
    // The Drag has ended (Released is not generated)
    DragEnd(MouseButton),
}

fn canvas3d<A>(ui: &imgui::Ui<A>, st: &mut Canvas3dStatus) {
    let sz = ui.get_content_region_avail();
    ui.invisible_button_config("canvas3d").size(sz).build();
    let hovered = ui.is_item_hovered();
    let pos = ui.get_item_rect_min();
    let scale = ui.io().display_scale();
    let mouse_pos = scale * (ui.get_mouse_pos() - pos);
    let mut mouse_pos_on_drag = mouse_pos;

    let tracking_press = !matches!(
        st.action,
        Canvas3dAction::None | Canvas3dAction::Released(_) | Canvas3dAction::DragEnd(_)
    );
    let action = match &st.action {
        Canvas3dAction::Dragging(bt) => {
            if ui.is_mouse_dragging(*bt) {
                Canvas3dAction::Dragging(*bt)
            } else {
                Canvas3dAction::DragEnd(*bt)
            }
        }
        _ if !hovered => Canvas3dAction::None,
        _ if ui.is_mouse_dragging(MouseButton::Left) => {
            if tracking_press {
                Canvas3dAction::Dragging(MouseButton::Left)
            } else {
                Canvas3dAction::None
            }
        }
        _ if ui.is_mouse_dragging(MouseButton::Right) => {
            if tracking_press {
                Canvas3dAction::Dragging(MouseButton::Right)
            } else {
                Canvas3dAction::None
            }
        }
        _ if ui.is_mouse_double_clicked(MouseButton::Left) => {
            Canvas3dAction::DoubleClicked(MouseButton::Left)
        }
        _ if ui.is_mouse_double_clicked(MouseButton::Right) => {
            Canvas3dAction::DoubleClicked(MouseButton::Right)
        }
        _ if ui.is_mouse_clicked(MouseButton::Left) => Canvas3dAction::Clicked(MouseButton::Left),
        _ if ui.is_mouse_clicked(MouseButton::Right) => Canvas3dAction::Clicked(MouseButton::Right),
        _ if !tracking_press => Canvas3dAction::Hovering,
        _ if ui.is_mouse_released(MouseButton::Left) => Canvas3dAction::Released(MouseButton::Left),
        _ if ui.is_mouse_released(MouseButton::Right) => {
            Canvas3dAction::Released(MouseButton::Right)
        }
        _ if ui.is_mouse_down(MouseButton::Left) => Canvas3dAction::Pressed(MouseButton::Left),
        _ if ui.is_mouse_down(MouseButton::Right) => Canvas3dAction::Pressed(MouseButton::Right),
        _ => Canvas3dAction::Hovering,
    };

    if let Canvas3dAction::Dragging(bt) | Canvas3dAction::DragEnd(bt) = action {
        mouse_pos_on_drag =
            scale * (imgui::im_to_v2(ui.io().MouseClickedPos[bt.bits() as usize]) - pos);
    }

    *st = Canvas3dStatus {
        mouse_pos,
        mouse_pos_on_drag,
        action,
    };
}

fn premultiply_image(img: &mut image::RgbaImage) {
    for p in img.pixels_mut() {
        let a = u32::from(p.0[3]);
        for i in &mut p.0[0..3] {
            *i = (u32::from(*i) * a / 255) as u8;
        }
    }
}

fn demultiply_image(img: &mut image::RgbaImage) {
    use std::num::{NonZeroU8, NonZeroU32};

    for p in img.pixels_mut() {
        let Some(a) = NonZeroU8::new(p.0[3]) else {
            // If alpha is 0 we don't know the real color (divide by zero).
            // Common wisdom says to use transparent black, that is (0, 0, 0, 0), but that
            // may cause dark fringes around edges in some viewers (I suspect they do some blurring or rescaling or something)
            // and the transparent black gets mixed with non-transparent-non-black pixels.
            // Since background paper is almost always white, using a white transparent would cause white fringes instead, that are much less noticeable, in general.
            // If they still annoy you, don't use PDFs for images!
            p.0 = [255, 255, 255, 0];
            continue;
        };
        let a = NonZeroU32::from(a);
        for i in &mut p.0[0..3] {
            *i = (u32::from(*i) * 255 / a).clamp(0, 255) as u8;
        }
    }
}

fn load_image_from_memory(data: &[u8], premultiply: bool) -> Result<image::RgbaImage> {
    let image = image::load_from_memory_with_format(data, image::ImageFormat::Png)?;
    let mut image = image.into_rgba8();
    if premultiply {
        premultiply_image(&mut image);
    }
    Ok(image)
}

fn advance_cursor(ui: &Ui, x: f32, y: f32) {
    let fx = ui.get_font_size();
    let fy = ui.get_text_line_height_with_spacing();
    advance_cursor_pixels(ui, fx * x, fy * y);
}
fn advance_cursor_pixels(ui: &Ui, x: f32, y: f32) {
    let mut pos = ui.get_cursor_screen_pos();
    pos.x += x;
    pos.y += y;
    ui.set_cursor_screen_pos(pos);
}
fn center_text(ui: &Ui, s: &str, w: f32) {
    let ss = ui.calc_text_size(s);
    advance_cursor_pixels(ui, ((w - ss.x) / 2.0).max(0.0), 0.0);
    ui.text(s);
}

fn center_button(ui: &Ui, s: String, id: &str, w: f32) -> bool {
    let ss = ui.calc_text_size(&s);
    let pad_x = ui.style().FramePadding.x;
    let mut pos = ui.get_cursor_screen_pos();
    pos.x += (w - ss.x) / 2.0 - pad_x;
    ui.set_cursor_screen_pos(pos);
    ui.button(lbl_id(s, id))
}

fn center_url(ui: &Ui, s: &str, id: &str, cmd: Option<&str>, w: f32) {
    let ss = ui.calc_text_size(s);
    advance_cursor_pixels(ui, ((w - ss.x) / 2.0).max(0.0), 0.0);
    if ui.text_link(lbl_id(s, id)) {
        let _ = opener::open_browser(cmd.unwrap_or(s));
    }
}

fn same_line_align(ui: &Ui, start: f32, x: f32) {
    ui.same_line();
    let p1 = ui.get_cursor_screen_pos();
    ui.set_cursor_screen_pos(vec2(p1.x.max(start + x), p1.y));
}

fn build_color(
    ui: &Ui,
    color: &mut Color,
    label: &str,
    label_len: f32,
    id: &str,
    extra_flags: ColorEditFlags,
) {
    let x0 = ui.get_cursor_screen_pos().x;
    ui.align_text_to_frame_padding();
    ui.text(label);
    same_line_align(ui, x0, label_len);
    ui.color_edit_4_config(lbl_id("", id), color)
        .flags(ColorEditFlags::NoInputs | ColorEditFlags::NoLabel | extra_flags)
        .build();
}

fn build_length(
    ui: &Ui,
    value: &mut f32,
    label: &str,
    units: &str,
    label_len: f32,
    value_len: f32,
    id: &str,
) {
    let x0 = ui.get_cursor_screen_pos().x;
    ui.align_text_to_frame_padding();
    ui.text(label);
    same_line_align(ui, x0, label_len);
    ui.set_next_item_width(value_len);
    ui.input_float_config(lbl_id(units, id), value)
        .display_format(imgui::FloatFormat::G)
        .build();
}

fn build_line_config(
    ui: &Ui,
    line: &mut LineConfig,
    label: &str,
    units: &str,
    label_len: f32,
    value_len: f32,
    id: &str,
) {
    build_color(
        ui,
        &mut line.color,
        label,
        label_len,
        &format!("{id}_c"),
        ColorEditFlags::empty(),
    );
    ui.same_line();
    ui.set_next_item_width(value_len);
    ui.input_float_config(lbl_id(units, format!("{id}_m")), &mut line.thick)
        .display_format(imgui::FloatFormat::G)
        .build();
    line.thick = line.thick.max(0.0);
}

pub fn cut_to_contour(mut cuts: Vec<(Vector2, Vector2)>) -> Vec<Vector2> {
    // Order the vertices in a closed loop
    let mut res = Vec::with_capacity(cuts.len());
    while let Some(mut p) = cuts.pop() {
        res.push(p.0);
        while let Some((next, _)) = cuts
            .iter()
            .enumerate()
            .map(|(idx, (v0, _))| (idx, v0.distance2(p.1)))
            .min_by_key(|(_, a)| TotalF32(*a))
        {
            p = cuts.swap_remove(next);
            res.push(p.0);
        }
        // the last point should connect to the first
    }
    res
}

enum TextAlign {
    Near,
    Center,
    Far,
}

struct PrintableText {
    size: f32,
    pos: Vector2,
    angle: Rad<f32>,
    align: TextAlign,
    text: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[inline(never)]
unsafe fn install_crash_backup(
    event_loop: winit::event_loop::EventLoopProxy<easy_imgui_window::AppEvent<Box<GlobalContext>>>,
) {
    // This is quite unsafe, maybe even UB, but we are crashing anyway, and we are trying to save
    // the user's data, what's the worst that could happen?
    use signal_hook::consts::signal::*;
    use signal_hook::iterator::Signals;
    std::thread::spawn(move || {
        let sigs = vec![SIGHUP, SIGINT, SIGTERM];
        let Ok(mut signals) = Signals::new(sigs) else {
            return;
        };
        let signal = signals.into_iter().next().unwrap();
        log::error!(
            "Got signal {}",
            signal_hook::low_level::signal_name(signal).unwrap_or(&signal.to_string())
        );

        // Lock the main loop
        if event_loop.send_user(MainLoopEvent::Crash).is_ok() {
            let ctx = unsafe { &*CTX.load(std::sync::atomic::Ordering::Acquire) };
            ctx.save_backup_on_panic();
            std::process::abort();
        }
    });
}

// In a non-POSIX (Windows) system, there is no signal hook.
// The actual type of the argument doesn't matter, so make it generic to avoid having to keep it
// synchronized with the one above.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
unsafe fn install_crash_backup<T>(_: T) {}

//impl imgui::UiBuilder for Box<GlobalContext> {
impl GlobalContext {
    fn build_fonts(&mut self, atlas: &mut imgui::FontAtlas) {
        self.add_rebuild(RebuildFlags::all());

        self.font_default = atlas.add_font(imgui::FontInfo::new(MPLUS_TTF));
        self.font_default_size = 18.0;
        self.font_big_size = 28.0;
        self.font_small_size = 12.0;
        let options = self.data.papercraft().options();

        // Nominal size for the font used by the renderer. It is scaled with the output resolution.
        self.font_render_size =
            (4.0 * options.edge_id_font_size * options.resolution as f32 / 72.0).round();

        self.logo_rect = atlas.add_custom_rect([LOGO_IMG.width(), LOGO_IMG.height()], |img| {
            img.copy_from(&*LOGO_IMG, 0, 0).unwrap();
        });
        self.toolbar_icons = workspace::build_toolbar_icons(atlas);

        #[cfg(not(target_os = "windows"))]
        {
            self.filechooser_atlas = filechooser::build_custom_atlas(atlas);
        }
    }
}
impl imgui::UiBuilder for Box<GlobalContext> {
    fn do_ui(&mut self, ui: &Ui) {
        //ui.show_demo_window(None);
        ui.set_next_window_pos(vec2(0.0, 0.0), imgui::Cond::Always, vec2(0.0, 0.0));
        let vw = ui.get_main_viewport();
        let sz = vw.size(); //&ui.get_content_region_avail();
        ui.set_next_window_size(sz, imgui::Cond::Always);
        let mut flags = imgui::WindowFlags::NoDecoration
            | imgui::WindowFlags::NoResize
            | imgui::WindowFlags::NoBringToFrontOnFocus;
        if !self.has_native_menu() {
            flags |= imgui::WindowFlags::MenuBar;
        }
        ui.window_config(lbl("papercraft"))
            .flags(flags)
            .push_for_begin((
                imgui::StyleVar::WindowPadding,
                imgui::StyleValue::Vec2(vec2(0.0, 0.0)),
            ))
            .with(|| {
                if let Some(cmd_file_operation) = self.cmd_file_operation.take() {
                    self.file_operation = Some(cmd_file_operation);
                }

                let menu_action = self.build_ui(ui);
                if let Some(menu_action) = menu_action {
                    self.run_menu_action(ui, menu_action);
                }
                #[cfg(target_os = "windows")]
                if self.menu_input_blocked(ui) {
                    self.scene_ui_status = Canvas3dStatus::default();
                    self.paper_ui_status = Canvas3dStatus::default();
                } else {
                    self.run_mouse_actions(ui);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    self.run_mouse_actions(ui);
                    self.run_file_dialog_modal(ui);
                }

                match self.quit_requested {
                    Some(WithConfirm::Requested) => {
                        self.quit_requested = None;
                        self.open_confirmation_dialog(
                            ui,
                            &tr!("Quit?"),
                            &tr!("The model has not been saved, continue anyway?"),
                            MenuAction::Quit(WithConfirm::Confirmed),
                        );
                    }
                    _ => (),
                }
            });

        #[cfg(target_os = "windows")]
        if let Some(menu) = &self.native_menu {
            menu.sync(self, self.menu_input_blocked(ui));
        }

        // Check if the atlas textures are still valid.
        let text_ok = self
            .gl_view
            .paper_text
            .iter()
            .chain(&self.gl_view.paper_annotations)
            .all(|&(ut, _)| ui.io().font_atlas().check_texture_unique_id(ut));
        if !text_ok {
            // If not, rebuild the texts, paper that contains the texts.
            self.rebuild |= RebuildFlags::PAPER;
        }

        if self.data.ui.show_texts {
            // SHOW_TEXTS is handled a bit differently.
            self.rebuild |= RebuildFlags::SHOW_TEXTS;
        }

        // Check if there is a file operation ready
        if let Some(op) = self.file_operation.as_mut()
            && let FileOperationStep::WaitForStart(instant) = op.step
            && instant.elapsed() > Duration::from_millis(250)
        {
            op.step = FileOperationStep::ReadyToStart;
            if op.action == FileAction::GeneratePrintable {
                // Rebuild everything, to build a printable, just in case.
                // It must be done during the ImGui frame to be able to create glyphs.
                // Doing it in just the very last frame we are sure that all atlas textures are
                // valid during the export.
                self.rebuild = RebuildFlags::all();
            }
        }

        self.pre_render_flags(ui, self.rebuild);
    }
    fn pre_render(&mut self, imgui: &mut imgui::CurrentContext<'_>) {
        if self.rebuild.intersects(RebuildFlags::ANY_REDRAW_SCENE) {
            if self.rebuild.contains(RebuildFlags::SCENE_FBO) {
                let fbo = BinderFramebuffer::bind(&self.gl_fixs.fbo_scene);
                renderbuffer_storage_antialias(
                    &self.gl_fixs.gl,
                    self.sz_scene.x as i32,
                    self.sz_scene.y as i32,
                    &fbo,
                    &[
                        (&self.gl_fixs.rbo_scene_color, glow::RGBA8),
                        (&self.gl_fixs.rbo_scene_depth, glow::DEPTH_COMPONENT),
                    ],
                );
            }
            let vp = glr::PushViewport::new(&self.gl_fixs.gl);
            let _fb_binder = BinderFramebuffer::bind(&self.gl_fixs.fbo_scene);
            vp.viewport(0, 0, self.sz_scene.x as i32, self.sz_scene.y as i32);
            unsafe {
                let bg = self.data.papercraft().options().scene_bg_color.0;
                self.gl_fixs.gl.clear_color(bg.r, bg.g, bg.b, bg.a);
                self.gl_fixs.gl.clear_depth_f32(1.0);
                self.gl_fixs
                    .gl
                    .clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            }
            let scale = imgui.io().display_scale();
            render_scene(
                &self.gl_fixs,
                &self.data.ui.trans_scene,
                self.sz_scene / (2.0 * scale),
                self.data.ui.show_textures,
                self.data.ui.show_3d_faces,
                &self.gl_model,
                &self.gl_view,
            );
        }

        if self.rebuild.intersects(RebuildFlags::ANY_REDRAW_PAPER) {
            if self.rebuild.contains(RebuildFlags::PAPER_FBO) {
                let fbo = BinderFramebuffer::bind(&self.gl_fixs.fbo_paper);
                renderbuffer_storage_antialias(
                    &self.gl_fixs.gl,
                    self.sz_paper.x as i32,
                    self.sz_paper.y as i32,
                    &fbo,
                    &[
                        (&self.gl_fixs.rbo_paper_color, glow::RGBA8),
                        (&self.gl_fixs.rbo_paper_stencil, glow::STENCIL_INDEX),
                    ],
                );
            }
            let vp = glr::PushViewport::new(&self.gl_fixs.gl);
            let _fb_binder = BinderFramebuffer::bind(&self.gl_fixs.fbo_paper);
            vp.viewport(0, 0, self.sz_paper.x as i32, self.sz_paper.y as i32);
            render_paper(
                &self.gl_fixs,
                imgui,
                &self.data.ui,
                self.data.papercraft().options(),
                &self.gl_model,
                &self.gl_view,
            );
        }
        self.rebuild = RebuildFlags::empty();
    }
}

/// Computes the `PrintableText` for an island.
/// The `contour` can be provided as an optimization.
fn printable_island_name(
    papercraft: &Papercraft,
    i_island: IslandKey,
    args: &PaperDrawFaceArgs,
    extra: &PaperDrawFaceArgsExtra,
) -> PrintableText {
    let options = papercraft.options();
    let edge_id_font_size = options.edge_id_font_size * 25.4 / 72.0; // pt to mm
    let island = papercraft.island_by_key(i_island).unwrap();

    let pos = match options.edge_id_position {
        // On top (None should not happen)
        EdgeIdPosition::None | EdgeIdPosition::Outside => {
            let mut top = vec2(f32::MAX, f32::MAX);
            let perimeter = papercraft.island_perimeter(i_island);
            for peri in perimeter.iter() {
                args.lines_by_cut_info(
                    extra.cut_info().unwrap(),
                    peri.i_edge(),
                    peri.face_sign(),
                    |p0, _| {
                        if p0.y < top.y {
                            top = p0;
                        }
                    },
                );
            }
            top - vec2(0.0, edge_id_font_size)
        }
        // In the middle
        EdgeIdPosition::Inside => {
            let (flat_face, total_area) = papercraft.get_biggest_flat_face(island);
            // Compute the center of mass of the flat-face, that will be the
            // weighted mean of the centers of masses of each single face.
            let center: Vector2 = flat_face
                .iter()
                .map(|(i_face, area)| {
                    let vv: Vector2 = extra.vertices_for_face(*i_face).into_iter().sum();
                    vv * *area
                })
                .sum();
            // Don't forget to divide the center of each triangle by 3!
            let center = center / total_area / 3.0;
            center + vec2(0.0, edge_id_font_size)
        }
    };
    PrintableText {
        size: 2.0 * edge_id_font_size,
        pos,
        angle: Rad(0.0),
        align: TextAlign::Center,
        text: String::from(island.name()),
    }
}

struct TextHelper<'a> {
    // To use the imgui fonts we need a Ui.
    ui: &'a Ui,
    font_id: imgui::FontId,
    font_render_size: f32,
}

trait TextBuilder {
    fn make_text(
        &self,
        p: &PrintableText,
        vs: &mut Vec<(TextureUniqueId, Vec<util_gl::MVertexText>)>,
    );
}

impl TextBuilder for TextHelper<'_> {
    fn make_text(
        &self,
        pt: &PrintableText,
        vs: &mut Vec<(TextureUniqueId, Vec<util_gl::MVertexText>)>,
    ) {
        let ttf = &*MPLUS_FONT_TTF;
        let baked_font = self
            .ui
            .get_font_baked(self.font_id, self.font_render_size, Some(1.0));

        let font_scale = ttf.scaler(pt.size);
        let atlas_font_scale = ttf.legacy_scaler(self.font_render_size);

        let mut x = 0.0;
        let width = || {
            font_scale.scale(ttf_subset::measure_text(
                &pt.text,
                ttf,
                ttf_subset::LigatureSource::default(),
            ))
        };
        let x_offset = match pt.align {
            TextAlign::Near => 0.0,
            TextAlign::Center => -width() / 2.0,
            TextAlign::Far => -width(),
        };

        let matrix =
            // Position of the whole text
            Matrix3::from_translation(pt.pos)
            // Rotation of the whole text
            * Matrix3::from(cgmath::Matrix2::from_angle(pt.angle))
            // Alignment of the text
            * Matrix3::from_translation(vec2(x_offset, 0.0))
            // The quads use atlas_font metrics, convert to proper font size
            * Matrix3::from_scale(font_scale.factor() / atlas_font_scale.factor())
            ;

        //let mut custom = 0xe000;
        let glyphs =
            ttf_subset::encode_glyphs(&pt.text, ttf, ttf_subset::LigatureSource::default(), None);
        let mut prev_glyph_id = None;
        for glyph_id in glyphs {
            let c = match ttf.unmap_glyph(glyph_id) {
                Some(ttf_subset::Char(c)) => c,
                None => continue,
                /*
                // TODO: add_remap_codepoint_to_glyph is not available yet
                let ff = self.ui.get_font(self.font_id);
                ff.add_remap_codepoint_to_glyph(char::from_u32(custom as u32).unwrap(), 0, g.0 as i32);
                custom += 1;
                custom - 1
                */
            };
            let glyph = baked_font.find_glyph(char::try_from(c as u32).unwrap());
            let unique_id = self.ui.io().font_atlas().current_texture_unique_id();
            if let Some(kern) = prev_glyph_id.and_then(|prev| ttf.kerning(prev, glyph_id)) {
                x += atlas_font_scale.scale(kern);
            }
            let mut p0 = glyph.p0();
            let mut p1 = glyph.p1();
            p0.x += x;
            p1.x += x;
            // vertical Y refers to the baseline
            p0.y -= baked_font.Ascent;
            p1.y -= baked_font.Ascent;

            let mut vertices = [
                util_gl::MVertexText {
                    pos: p0,
                    uv: glyph.uv0(),
                },
                util_gl::MVertexText {
                    pos: vec2(p1.x, p0.y),
                    uv: vec2(glyph.uv1().x, glyph.uv0().y),
                },
                util_gl::MVertexText {
                    pos: vec2(p0.x, p1.y),
                    uv: vec2(glyph.uv0().x, glyph.uv1().y),
                },
                util_gl::MVertexText {
                    pos: vec2(p0.x, p1.y),
                    uv: vec2(glyph.uv0().x, glyph.uv1().y),
                },
                util_gl::MVertexText {
                    pos: vec2(p1.x, p0.y),
                    uv: vec2(glyph.uv1().x, glyph.uv0().y),
                },
                util_gl::MVertexText {
                    pos: p1,
                    uv: glyph.uv1(),
                },
            ];
            for v in &mut vertices {
                let p = matrix.transform_point(Point2::from_vec(v.pos)).to_vec();
                v.pos.x = p.x;
                v.pos.y = p.y;
            }

            if let Some(vs) = vs.iter_mut().find(|v| v.0 == unique_id) {
                vs.1.extend(vertices);
            } else {
                vs.push((unique_id, vertices.into()));
            }
            x += atlas_font_scale.scale(ttf.glyph_advance_width(glyph_id));
            prev_glyph_id = Some(glyph_id);
        }
    }
}

mod filters {
    use easy_imgui_filechooser::{Filter, FilterId, Pattern};
    use tr::tr;

    const ALL_FILES: FilterId = FilterId(0);
    const ALL_MODELS: FilterId = FilterId(1);
    const CRAFT: FilterId = FilterId(2);
    const WAVEFRONT: FilterId = FilterId(3);
    const PEPAKURA: FilterId = FilterId(4);
    const STL: FilterId = FilterId(5);
    pub const PDF: FilterId = FilterId(6);
    const SVG: FilterId = FilterId(7);
    const PNG: FilterId = FilterId(8);
    const GLTF: FilterId = FilterId(9);
    pub const SVG_MULTIPAGE: FilterId = FilterId(10);

    pub fn ext(filter: Option<FilterId>) -> Option<&'static str> {
        let ext = match filter? {
            CRAFT => "craft",
            WAVEFRONT => "obj",
            PEPAKURA => "pdo",
            STL => "stl",
            PDF => "pdf",
            SVG | SVG_MULTIPAGE => "svg",
            PNG => "png",
            GLTF => "glb",
            _ => return None,
        };
        Some(ext)
    }

    pub fn craft() -> Filter {
        Filter {
            id: CRAFT,
            text: tr!("Papercraft") + " (*.craft)",
            globs: vec![Pattern::new("*.craft").unwrap()],
        }
    }

    pub fn all_models() -> Filter {
        Filter {
            id: ALL_MODELS,
            text: tr!("All models") + " (*.obj *.pdo *.stl *.gltf *.glb)",
            globs: vec![
                Pattern::new("*.obj").unwrap(),
                Pattern::new("*.pdo").unwrap(),
                Pattern::new("*.stl").unwrap(),
                Pattern::new("*.gltf").unwrap(),
                Pattern::new("*.glb").unwrap(),
            ],
        }
    }

    pub fn wavefront() -> Filter {
        Filter {
            id: WAVEFRONT,
            text: tr!("Wavefront") + " (*.obj)",
            globs: vec![Pattern::new("*.obj").unwrap()],
        }
    }

    pub fn pepakura() -> Filter {
        Filter {
            id: PEPAKURA,
            text: tr!("Pepakura") + " (*.pdo)",
            globs: vec![Pattern::new("*.pdo").unwrap()],
        }
    }

    pub fn stl() -> Filter {
        Filter {
            id: STL,
            text: tr!("Stl") + " (*.stl)",
            globs: vec![Pattern::new("*.stl").unwrap()],
        }
    }

    pub fn gltf() -> Filter {
        Filter {
            id: GLTF,
            text: tr!("glTF") + " (*.glb *.gltf)",
            globs: vec![
                Pattern::new("*.glb").unwrap(),
                Pattern::new("*.gltf").unwrap(),
            ],
        }
    }

    pub fn pdf() -> Filter {
        Filter {
            id: PDF,
            text: tr!("PDF documents") + " (*.pdf)",
            globs: vec![Pattern::new("*.pdf").unwrap()],
        }
    }

    pub fn svg() -> Filter {
        Filter {
            id: SVG,
            text: tr!("SVG images") + " (*.svg)",
            globs: vec![Pattern::new("*.svg").unwrap()],
        }
    }

    pub fn svg_multipage() -> Filter {
        Filter {
            id: SVG_MULTIPAGE,
            text: tr!("Inkscape SVG multipage") + " (*.svg)",
            globs: vec![Pattern::new("*.svg").unwrap()],
        }
    }

    pub fn png() -> Filter {
        Filter {
            id: PNG,
            text: tr!("PNG images") + " (*.png)",
            globs: vec![Pattern::new("*.png").unwrap()],
        }
    }

    pub fn all_files() -> Filter {
        Filter {
            id: ALL_FILES,
            text: tr!("All files"),
            globs: vec![],
        }
    }
}

static MAX_ANTIALIAS: LazyLock<i32> = LazyLock::new(|| {
    std::env::var("PAPERCRAFT_ANTIALIAS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(i32::MAX)
});

fn renderbuffer_storage_antialias<T: glr::BinderFBOTarget>(
    gl: &GlContext,
    width: i32,
    height: i32,
    fbo: &glr::BinderFramebufferT<T>,
    rbos: &[(&glr::Renderbuffer, u32)],
) -> i32 {
    unsafe {
        let rb_binder = BinderRenderbuffer::bind(rbos[0].0);
        for samples in MULTISAMPLES {
            gl.get_error(); //clear error
            if *samples > *MAX_ANTIALIAS {
                continue;
            }

            for (rbo, internal_format) in rbos {
                rb_binder.rebind(rbo);
                gl.renderbuffer_storage_multisample(
                    rb_binder.target(),
                    *samples,
                    *internal_format,
                    width,
                    height,
                );
            }
            if gl.get_error() == 0
                && gl.check_framebuffer_status(fbo.target()) == glow::FRAMEBUFFER_COMPLETE
            {
                log::debug!("antialias samples {}", *samples);
                return *samples;
            }
        }

        for (rbo, internal_format) in rbos {
            rb_binder.rebind(rbo);
            gl.renderbuffer_storage(rb_binder.target(), *internal_format, width, height);
        }
        log::debug!("antialias samples 0");
        0
    }
}

fn check_version() -> Result<(Version, String)> {
    let cli = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;

    let req = cli
        .get(concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest"))
        .build()?;
    let res = cli.execute(req)?.error_for_status()?;
    if !res.status().is_redirection() {
        log::warn!("Version check: expected a redirect, got {}", res.status());
        anyhow::bail!(tr!("Unknown version"));
    }
    let location = res
        .headers()
        .get(&reqwest::header::LOCATION)
        .ok_or_else(|| {
            log::warn!("Version check: no location header");
            anyhow::anyhow!(tr!("Unknown version"))
        })?
        .to_str()?;
    log::info!("Latest release at {location}");
    let slash = location.rfind('/').ok_or_else(|| {
        log::warn!("Version check: no version in '{location}'");
        anyhow::anyhow!(tr!("Unknown version"))
    })?;
    let version = &location[slash + 1..];
    let version = version.strip_prefix("v").unwrap_or(version);
    Ok((Version::new(version), String::from(location)))
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn read_only_blocks_updates_and_save_but_allows_a_copy() {
        assert!(MenuAction::Save.requires_editable_document());
        for confirm in [WithConfirm::Confirmed, WithConfirm::Requested] {
            assert!(MenuAction::UpdateModel(confirm).requires_editable_document());
        }
        assert!(!MenuAction::SaveAs.requires_editable_document());
        assert!(!MenuAction::GeneratePrintable.requires_editable_document());
    }
}
