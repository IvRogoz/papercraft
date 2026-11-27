use std::sync::LazyLock;

use easy_imgui_window::easy_imgui::{
    self as imgui, Color, ColorId, CustomRectIndex, Vector2, id, lbl, lbl_id, vec2,
};
use image::{GenericImage, GenericImageView};

const ICON_TILE: u32 = 48;
const TOOL_ICON_SIZE: f32 = 32.0;

#[derive(Clone, Copy)]
pub enum ToolIcon {
    Pieces,
    Seams,
    GlueTabs,
    Open,
    Import,
    Save,
    Export,
    Undo,
    Repack,
    ResetViews,
    Unfold,
    Dimensions,
    Scale,
    Reference,
    Faces,
    Edges,
    Textures,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    SpaceHorizontally,
    SpaceVertically,
}

pub type ToolbarIcons = [CustomRectIndex; ToolIcon::SpaceVertically as usize + 1];

pub fn build_toolbar_icons(atlas: &mut imgui::FontAtlas) -> ToolbarIcons {
    static EDIT_ICONS: LazyLock<image::RgbaImage> =
        LazyLock::new(|| crate::load_image_from_memory(include_bytes!("icons.png"), true).unwrap());
    static ACTION_ICONS: LazyLock<image::RgbaImage> = LazyLock::new(|| {
        crate::load_image_from_memory(include_bytes!("toolbar-icons.png"), true).unwrap()
    });
    std::array::from_fn(|index| {
        let (image, x, y) = match index {
            0 => (&*EDIT_ICONS, 0, 0),
            1 => (&*EDIT_ICONS, ICON_TILE, 0),
            2 => (&*EDIT_ICONS, 0, ICON_TILE),
            _ => (&*ACTION_ICONS, (index as u32 - 3) * ICON_TILE, 0),
        };
        atlas.add_custom_rect([ICON_TILE; 2], |atlas_image| {
            atlas_image
                .copy_from(&*image.view(x, y, ICON_TILE, ICON_TILE), 0, 0)
                .unwrap();
        })
    })
}

fn rgb(value: u32) -> Color {
    Color::new(
        ((value >> 16) & 0xff) as f32 / 255.0,
        ((value >> 8) & 0xff) as f32 / 255.0,
        (value & 0xff) as f32 / 255.0,
        1.0,
    )
}

pub fn apply_theme(style: &mut imgui::style::Style, light: bool) {
    if light {
        style.set_colors_light();
    } else {
        style.set_colors_dark();
    }

    style.WindowPadding = imgui::v2_to_im(vec2(12.0, 10.0));
    style.FramePadding = imgui::v2_to_im(vec2(10.0, 6.0));
    style.ItemSpacing = imgui::v2_to_im(vec2(7.0, 8.0));
    style.WindowRounding = 0.0;
    style.ChildRounding = 0.0;
    style.FrameRounding = 0.0;
    style.PopupRounding = 0.0;
    style.GrabRounding = 0.0;
    style.ScrollbarRounding = 0.0;
    style.TabRounding = 0.0;
    style.FrameBorderSize = 1.0;

    for (slot, light_color, dark_color) in [
        (ColorId::Text, 0x172533, 0xe8eef5),
        (ColorId::TextLink, 0x075399, 0x8fc9ff),
        (ColorId::TextDisabled, 0x526579, 0xa4b2c2),
        (ColorId::WindowBg, 0xe3e7ec, 0x20262d),
        (ColorId::ChildBg, 0xf0f2f5, 0x2a323c),
        (ColorId::PopupBg, 0xffffff, 0x202c3a),
        (ColorId::MenuBarBg, 0xe3e7ec, 0x2a323c),
        (ColorId::Border, 0xa8b2bd, 0x495565),
        (ColorId::Separator, 0xa8b2bd, 0x495565),
        (ColorId::Button, 0xdfe7f0, 0x2b3a4d),
        (ColorId::ButtonHovered, 0xcddeee, 0x38516a),
        (ColorId::ButtonActive, 0xbbd6ee, 0x466885),
        (ColorId::Header, 0xc9deef, 0x2b455f),
        (ColorId::HeaderHovered, 0xb4d7f0, 0x325577),
        (ColorId::HeaderActive, 0xa6c9e9, 0x365e83),
    ] {
        style.set_color(slot, rgb(if light { light_color } else { dark_color }));
    }
}

pub fn toolbar<A>(ui: &imgui::Ui<A>, draw: impl FnOnce(&mut Toolbar<'_, A>)) {
    ui.with_push(
        (
            (
                imgui::StyleVar::WindowPadding,
                imgui::StyleValue::Vec2(vec2(4.0, 2.0)),
            ),
            (
                imgui::StyleVar::FramePadding,
                imgui::StyleValue::Vec2(vec2(2.0, 2.0)),
            ),
            (
                imgui::StyleVar::ItemSpacing,
                imgui::StyleValue::Vec2(vec2(4.0, 2.0)),
            ),
            (
                (
                    imgui::StyleVar::FrameBorderSize,
                    imgui::StyleValue::F32(0.0),
                ),
                (ColorId::Button, Color::TRANSPARENT),
            ),
        ),
        || {
            ui.child_config(lbl("edit_toolbar"))
                .child_flags(
                    imgui::ChildFlags::Borders
                        | imgui::ChildFlags::AutoResizeY
                        | imgui::ChildFlags::AlwaysUseWindowPadding,
                )
                .window_flags(
                    imgui::WindowFlags::NoScrollbar | imgui::WindowFlags::NoScrollWithMouse,
                )
                .with(|| draw(&mut Toolbar::new(ui)));
        },
    );
}

pub struct Toolbar<'ui, A> {
    ui: &'ui imgui::Ui<A>,
    right_edge: f32,
    started: bool,
    new_group: bool,
}

impl<'ui, A> Toolbar<'ui, A> {
    fn new(ui: &'ui imgui::Ui<A>) -> Self {
        Self {
            ui,
            right_edge: ui.get_cursor_screen_pos().x + ui.get_content_region_avail().x,
            started: false,
            new_group: false,
        }
    }

    pub fn start_group(&mut self) {
        self.new_group = self.started;
    }

    pub fn start_row(&mut self) {
        self.ui.separator();
        self.started = false;
        self.new_group = false;
    }

    fn place_next(&mut self, width: f32) -> bool {
        let ui = self.ui;
        let style = ui.style();
        let spacing = style.ItemSpacing.x + if self.new_group { 10.0 } else { 0.0 };
        let end = ui.get_item_rect_max();
        let same_row = self.started && end.x + spacing + width <= self.right_edge;
        if same_row {
            if self.new_group {
                let x = end.x + spacing / 2.0;
                ui.window_draw_list().add_line(
                    vec2(x, ui.get_item_rect_min().y + 5.0),
                    vec2(x, end.y - 5.0),
                    style.color(ColorId::Separator),
                    1.0,
                );
            }
            ui.same_line_ex(imgui::SameLine::Spacing(spacing));
        }
        self.started = true;
        self.new_group = false;
        same_row
    }

    pub fn checkbox(&mut self, title: &str, value: &mut bool) -> bool {
        let ui = self.ui;
        let width =
            ui.get_frame_height() + ui.style().ItemInnerSpacing.x + ui.calc_text_size(title).x;
        if self.place_next(width) {
            let centered = (TOOL_ICON_SIZE - ui.get_font_size()).max(0.0) * 0.5;
            ui.set_cursor_pos_y(ui.get_cursor_pos().y + centered);
        }
        ui.checkbox(lbl_id(title, "auto_size"), value)
    }

    pub fn icon_button(
        &mut self,
        icon: CustomRectIndex,
        key: &str,
        emphasized: bool,
        hint: &str,
    ) -> bool {
        let ui = self.ui;
        let style = ui.style();
        self.place_next(TOOL_ICON_SIZE + 2.0 * style.FramePadding.x);
        let button = || {
            ui.image_button_with_custom_rect_config(
                id(key),
                icon,
                TOOL_ICON_SIZE / ICON_TILE as f32,
            )
            .build()
        };
        let clicked = if emphasized {
            ui.with_push(
                (
                    (ColorId::Button, style.color(ColorId::HeaderActive)),
                    (ColorId::ButtonHovered, style.color(ColorId::HeaderHovered)),
                    (ColorId::ButtonActive, style.color(ColorId::HeaderActive)),
                ),
                button,
            )
        } else {
            button()
        };
        if !hint.is_empty() {
            ui.with_item_tooltip(|| ui.text(hint));
        }
        clicked
    }
}

pub fn display_options_width(available: f32, font_size: f32) -> Option<f32> {
    let panel_width = (font_size * 19.0).round();
    (available >= panel_width + font_size * 30.0 + 4.0).then_some(panel_width)
}

pub fn display_options_panel<A, R>(
    ui: &imgui::Ui<A>,
    width: f32,
    title: &str,
    draw: impl FnOnce() -> R,
) -> Option<R> {
    ui.with_push(
        (
            (
                imgui::StyleVar::WindowPadding,
                imgui::StyleValue::Vec2(vec2(10.0, 8.0)),
            ),
            (
                imgui::StyleVar::FramePadding,
                imgui::StyleValue::Vec2(vec2(4.0, 3.0)),
            ),
            (
                imgui::StyleVar::ItemSpacing,
                imgui::StyleValue::Vec2(vec2(6.0, 6.0)),
            ),
        ),
        || {
            ui.child_config(lbl("display_options"))
                .size(vec2(width, 0.0))
                .child_flags(imgui::ChildFlags::Borders | imgui::ChildFlags::AlwaysUseWindowPadding)
                .with(|| {
                    ui.text(title);
                    ui.separator();
                    draw()
                })
        },
    )
}

pub fn scene_width(available: f32, fraction: f32, font_size: f32) -> f32 {
    let minimum = (font_size * 12.0).min(available * 0.35);
    (available * fraction).clamp(minimum, available - minimum)
}

pub fn pane<A>(
    ui: &imgui::Ui<A>,
    name: &str,
    width: f32,
    canvas: impl FnOnce(),
) -> Option<Vector2> {
    ui.with_push(
        (
            imgui::StyleVar::WindowPadding,
            imgui::StyleValue::Vec2(vec2(0.0, 0.0)),
        ),
        || {
            ui.child_config(lbl(name))
                .size(vec2(width, 0.0))
                .child_flags(imgui::ChildFlags::Borders)
                .window_flags(
                    imgui::WindowFlags::NoScrollbar | imgui::WindowFlags::NoScrollWithMouse,
                )
                .with(|| {
                    let area = ui.get_content_region_avail();
                    if area.x <= 1.0 || area.y <= 1.0 {
                        return vec2(0.0, 0.0);
                    }
                    canvas();
                    ui.get_item_rect_size()
                })
        },
    )
}

pub fn empty_canvas<A>(ui: &imgui::Ui<A>, message: &str) {
    let size = ui.get_item_rect_size();
    let text = ui.calc_text_size(message);
    let offset = vec2(((size.x - text.x) / 2.0).max(8.0), (size.y - text.y) / 2.0);
    ui.window_draw_list().add_text(
        ui.get_item_rect_min() + offset,
        ui.style().color(ColorId::TextDisabled),
        message,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Canvas3dAction, Canvas3dStatus, canvas3d};
    use imgui::MouseButton;

    struct Layout {
        width: f32,
        same_row: bool,
        icons: ToolbarIcons,
        canvas: Canvas3dStatus,
        canvas_test_point: Vector2,
        flaps_visible: bool,
        checkbox_test_point: Vector2,
    }

    impl imgui::UiBuilder for Layout {
        fn do_ui(&mut self, ui: &imgui::Ui<Self>) {
            ui.set_next_window_pos(vec2(0.0, 0.0), imgui::Cond::Always, vec2(0.0, 0.0));
            ui.set_next_window_size(vec2(self.width, 240.0), imgui::Cond::Always);
            ui.window_config(lbl("Workspace"))
                .flags(imgui::WindowFlags::NoDecoration)
                .with(|| {
                    toolbar(ui, |commands| {
                        commands.icon_button(
                            self.icons[ToolIcon::Open as usize],
                            "open",
                            false,
                            "Open",
                        );
                        let first_top = ui.get_item_rect_min().y;
                        let first_right = ui.get_item_rect_max().x;
                        commands.start_group();
                        commands.icon_button(
                            self.icons[ToolIcon::GlueTabs as usize],
                            "tabs",
                            true,
                            "Glue tabs (3 / F7)",
                        );
                        assert_eq!(first_top == ui.get_item_rect_min().y, self.same_row);
                        if self.same_row {
                            assert_eq!(ui.get_item_rect_min().x - first_right, 14.0);
                        }
                        assert!(ui.get_item_rect_max().x <= self.width);
                        let size = ui.get_item_rect_size();
                        assert_eq!(size.x - 2.0 * ui.style().FramePadding.x, 32.0);
                        assert_eq!(size.y - 2.0 * ui.style().FramePadding.y, 32.0);
                        assert_eq!(ui.style().FrameRounding, 0.0);
                        let first_row_bottom = ui.get_item_rect_max().y;
                        commands.start_row();
                        commands.icon_button(
                            self.icons[ToolIcon::Undo as usize],
                            "undo",
                            false,
                            "Undo",
                        );
                        assert!(ui.get_item_rect_min().y > first_row_bottom);
                    });

                    let available = ui.get_content_region_avail().x;
                    let options_width = display_options_width(available, ui.get_font_size());
                    assert_eq!(options_width.is_some(), self.same_row);
                    let canvas_width = options_width
                        .map(|width| {
                            scene_width(
                                available - width - 2.0 * ui.style().ItemSpacing.x,
                                0.5,
                                ui.get_font_size(),
                            )
                        })
                        .unwrap_or(0.0);
                    let mut canvas_size = vec2(0.0, 0.0);
                    let size = pane(ui, "scene", canvas_width, || {
                        canvas_size = ui.get_content_region_avail();
                        canvas3d(ui, &mut self.canvas);
                        self.canvas_test_point = ui.get_item_rect_min() + vec2(12.0, 12.0);
                        empty_canvas(ui, "No model loaded");
                    })
                    .unwrap();
                    assert_eq!(size, canvas_size);
                    assert!(ui.get_item_rect_size().y - size.y <= 2.0);
                    if let Some(width) = options_width {
                        let canvas_right = ui.get_item_rect_max().x;
                        let canvas_top = ui.get_item_rect_min().y;
                        ui.same_line();
                        let paper = pane(ui, "paper", canvas_width, || {
                            assert!(ui.get_cursor_screen_pos().x > canvas_right);
                            ui.invisible_button_config("paper_canvas")
                                .size(ui.get_content_region_avail())
                                .build();
                        })
                        .unwrap();
                        assert_eq!(paper, size);
                        assert_eq!(ui.get_item_rect_min().y, canvas_top);
                        let paper_right = ui.get_item_rect_max().x;
                        ui.same_line();
                        display_options_panel(ui, width, "Display options", || {
                            assert!(ui.get_cursor_screen_pos().x > paper_right);
                            ui.checkbox(lbl("Flaps"), &mut self.flaps_visible);
                            self.checkbox_test_point = ui.get_item_rect_min() + vec2(6.0, 6.0);
                        })
                        .unwrap();
                        assert!(ui.get_item_rect_max().x <= self.width);
                    }
                });
        }
    }

    #[test]
    fn workspace_reflows_without_changing_canvas_measurement() {
        // This context renders draw data in memory, with no OS window or input backend.
        unsafe {
            let mut context = imgui::ContextBuilder::new().set_clipboard(false).build();
            context
                .io_mut()
                .inner()
                .add_backend_flags(imgui::BackendFlags::RendererHasTextures);
            let icons = build_toolbar_icons(context.io_mut().font_atlas_mut());
            for (width, same_row, light) in [(105.0, false, false), (960.0, true, true)] {
                context.set_size(vec2(width, 240.0), 1.0);
                let mut current = context.set_current();
                apply_theme(current.style_mut(), light);
                let mut layout = Layout {
                    width,
                    same_row,
                    icons,
                    canvas: Canvas3dStatus::default(),
                    canvas_test_point: vec2(0.0, 0.0),
                    flaps_visible: true,
                    checkbox_test_point: vec2(0.0, 0.0),
                };
                // The auto-height toolbar may need a sizing frame before drawing.
                current.do_frame(&mut layout, |_| {}, |_| {});
                current.do_frame(
                    &mut layout,
                    |_| {},
                    |draw_data| assert!(draw_data.TotalVtxCount > 0),
                );
                if same_row {
                    layout.canvas.action = Canvas3dAction::DragEnd(MouseButton::Left);
                    let io = current.io_mut().inner();
                    io.AddMousePosEvent(layout.canvas_test_point.x, layout.canvas_test_point.y);
                    io.AddMouseButtonEvent(0, true);
                    current.do_frame(&mut layout, |_| {}, |_| {});
                    assert_eq!(
                        layout.canvas.action,
                        Canvas3dAction::Clicked(MouseButton::Left)
                    );
                    current.io_mut().inner().AddMouseButtonEvent(0, false);
                    current.do_frame(&mut layout, |_| {}, |_| {});
                    assert_eq!(
                        layout.canvas.action,
                        Canvas3dAction::Released(MouseButton::Left)
                    );

                    let io = current.io_mut().inner();
                    io.AddMousePosEvent(layout.checkbox_test_point.x, layout.checkbox_test_point.y);
                    io.AddMouseButtonEvent(0, true);
                    current.do_frame(&mut layout, |_| {}, |_| {});
                    current.io_mut().inner().AddMouseButtonEvent(0, false);
                    current.do_frame(&mut layout, |_| {}, |_| {});
                    assert!(!layout.flaps_visible);
                    assert_eq!(layout.canvas.action, Canvas3dAction::None);
                }
            }
        }
    }
}
