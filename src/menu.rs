use crate::{
    ArrangePieces, GlobalContext, MenuAction, MouseMode, MoveInOrderDirection, Ui, ViewSetting,
};
use tr::tr;

#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Command {
    Open = 1000,
    Save,
    SaveAs,
    Import,
    UpdateModel,
    ExportModel,
    ExportSheets,
    Settings,
    Quit,
    Undo,
    DocumentProperties,
    Pieces,
    Seams,
    GlueTabs,
    Snap,
    PreviousLabel,
    NextLabel,
    FirstLabel,
    LastLabel,
    Repack,
    RepackAlphabetically,
    Relabel,
    Textures,
    ModelFaces,
    ModelLines,
    ShowFlaps,
    Xray,
    Texts,
    Paper,
    Overlaps,
    ResetViews,
    Unfold,
    Dimensions,
    ScaleModel,
    Reference,
    Grid,
    Guides,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    SpaceHorizontally,
    SpaceVertically,
    About,
    License,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemState {
    pub enabled: bool,
    pub checked: bool,
}

impl Command {
    fn arrangement(self) -> Option<ArrangePieces> {
        Some(match self {
            Self::AlignLeft => ArrangePieces::Left,
            Self::AlignCenter => ArrangePieces::Center,
            Self::AlignRight => ArrangePieces::Right,
            Self::AlignTop => ArrangePieces::Top,
            Self::AlignMiddle => ArrangePieces::Middle,
            Self::AlignBottom => ArrangePieces::Bottom,
            Self::SpaceHorizontally => ArrangePieces::SpaceHorizontally,
            Self::SpaceVertically => ArrangePieces::SpaceVertically,
            _ => return None,
        })
    }

    pub fn state(self, app: &GlobalContext) -> ItemState {
        let model = app.data.papercraft().model();
        let editable = app.modifiable();
        let ui = &app.data.ui;
        let enabled = match self {
            Self::Save => editable && !model.is_empty(),
            Self::SaveAs | Self::ExportModel | Self::ExportSheets => !model.is_empty(),
            Self::Import | Self::UpdateModel => editable,
            Self::Undo => editable && app.data.can_undo(),
            Self::Pieces | Self::Seams | Self::GlueTabs | Self::Snap => editable,
            Self::PreviousLabel
            | Self::NextLabel
            | Self::FirstLabel
            | Self::LastLabel
            | Self::Relabel => editable && app.data.has_selected_islands(),
            Self::Repack | Self::RepackAlphabetically | Self::Unfold | Self::ScaleModel => {
                editable && !model.is_empty()
            }
            Self::Textures => app.data.papercraft().options().texture,
            _ => self
                .arrangement()
                .is_none_or(|arrangement| editable && app.data.can_arrange_pieces(arrangement)),
        };
        let checked = match self {
            Self::Settings => app.config_opened.is_some(),
            Self::DocumentProperties => app.options_opened.is_some(),
            Self::Pieces => ui.mode == MouseMode::Face,
            Self::Seams => ui.mode == MouseMode::Edge,
            Self::GlueTabs => ui.mode == MouseMode::Flap,
            Self::Snap => ui.snap,
            Self::Textures => ui.show_textures,
            Self::ModelFaces => ui.show_3d_faces,
            Self::ModelLines => ui.show_3d_lines,
            Self::ShowFlaps => ui.show_flaps,
            Self::Xray => ui.xray_selection,
            Self::Texts => ui.show_texts,
            Self::Paper => ui.draw_paper,
            Self::Overlaps => ui.highlight_overlaps,
            Self::Dimensions => app.show_dimensions,
            Self::ScaleModel => app.scale_tool,
            Self::Reference => app.show_reference,
            Self::Grid => ui.show_grid,
            Self::Guides => ui.show_margins,
            Self::About => app.about_visible,
            Self::License => app.license_visible,
            _ => false,
        };
        ItemState { enabled, checked }
    }

    pub fn action(self, app: &GlobalContext) -> MenuAction {
        match self {
            Self::Open => MenuAction::Open(app.check_modified()),
            Self::Save => MenuAction::Save,
            Self::SaveAs => MenuAction::SaveAs,
            Self::Import => MenuAction::ImportModel(app.check_modified()),
            Self::UpdateModel => MenuAction::UpdateModel(app.check_modified()),
            Self::ExportModel => MenuAction::ExportObj,
            Self::ExportSheets => MenuAction::GeneratePrintable,
            Self::Settings => MenuAction::ToggleSettings,
            Self::Quit => MenuAction::Quit(app.check_modified()),
            Self::Undo => MenuAction::Undo,
            Self::DocumentProperties => MenuAction::ToggleDocProperties {
                ignore_changes: true,
            },
            Self::Pieces => MenuAction::SetMouseMode(MouseMode::Face),
            Self::Seams => MenuAction::SetMouseMode(MouseMode::Edge),
            Self::GlueTabs => MenuAction::SetMouseMode(MouseMode::Flap),
            Self::Snap => MenuAction::ToggleSnap,
            Self::PreviousLabel => MenuAction::MoveLabels(MoveInOrderDirection::Backward),
            Self::NextLabel => MenuAction::MoveLabels(MoveInOrderDirection::Forward),
            Self::FirstLabel => MenuAction::MoveLabels(MoveInOrderDirection::Start),
            Self::LastLabel => MenuAction::MoveLabels(MoveInOrderDirection::End),
            Self::Repack => MenuAction::RepackIslands {
                alphabetically: false,
            },
            Self::RepackAlphabetically => MenuAction::RepackIslands {
                alphabetically: true,
            },
            Self::Relabel => MenuAction::ReorderLabels,
            Self::Textures => MenuAction::ToggleViewSetting(ViewSetting::ShowTextures),
            Self::ModelFaces => MenuAction::ToggleViewSetting(ViewSetting::Show3dFaces),
            Self::ModelLines => MenuAction::ToggleViewSetting(ViewSetting::Show3dLines),
            Self::ShowFlaps => MenuAction::ToggleViewSetting(ViewSetting::ShowFlaps),
            Self::Xray => MenuAction::ToggleViewSetting(ViewSetting::XraySelection),
            Self::Texts => MenuAction::ToggleViewSetting(ViewSetting::ShowTexts),
            Self::Paper => MenuAction::ToggleViewSetting(ViewSetting::DrawPaper),
            Self::Overlaps => MenuAction::ToggleViewSetting(ViewSetting::HighlightOverlaps),
            Self::ResetViews => MenuAction::ResetViews,
            Self::Unfold => MenuAction::Unfold,
            Self::Dimensions => MenuAction::ToggleViewSetting(ViewSetting::Dimensions),
            Self::ScaleModel => MenuAction::ToggleScaleTool,
            Self::Reference => MenuAction::ToggleViewSetting(ViewSetting::Reference),
            Self::Grid => MenuAction::ToggleViewSetting(ViewSetting::Grid),
            Self::Guides => MenuAction::ToggleViewSetting(ViewSetting::Guides),
            Self::AlignLeft
            | Self::AlignCenter
            | Self::AlignRight
            | Self::AlignTop
            | Self::AlignMiddle
            | Self::AlignBottom
            | Self::SpaceHorizontally
            | Self::SpaceVertically => MenuAction::ArrangePieces(self.arrangement().unwrap()),
            Self::About => MenuAction::ToggleAbout,
            Self::License => MenuAction::ToggleLicense,
        }
    }
}

pub enum Entry {
    Item(Command, &'static str, &'static str),
    Submenu(&'static str, &'static [Entry]),
    Separator,
}

use Command::*;
use Entry::*;

pub const BAR: &[Entry] = &[
    Submenu(
        "File",
        &[
            Item(Open, "Open...", "Ctrl+O"),
            Item(Save, "Save", "Ctrl+S"),
            Item(SaveAs, "Save as...", "Ctrl+Shift+S"),
            Separator,
            Item(Import, "Import model...", ""),
            Item(UpdateModel, "Update with new model...", "Ctrl+I"),
            Separator,
            Item(ExportModel, "Export model...", ""),
            Item(ExportSheets, "Generate Printable...", "Ctrl+P"),
            Separator,
            Item(Settings, "Settings...", ""),
            Item(Quit, "Quit", "Ctrl+Q"),
        ],
    ),
    Submenu(
        "Edit",
        &[
            Item(Undo, "Undo", "Ctrl+Z"),
            Separator,
            Item(DocumentProperties, "Document properties", "Enter"),
            Separator,
            Item(Pieces, "Face/Island", "1, F5"),
            Item(Seams, "Split/Join edge", "2, F6"),
            Item(GlueTabs, "Flaps", "3, F7"),
            Item(Snap, "Snap", "S"),
            Submenu(
                "Pieces",
                &[
                    Item(PreviousLabel, "Rename to previous label", "PageUp"),
                    Item(NextLabel, "Rename to next label", "PageDown"),
                    Item(FirstLabel, "Rename to first label", "Home"),
                    Item(LastLabel, "Rename to last label", "End"),
                    Separator,
                    Item(Repack, "Repack pieces", "Ctrl+R"),
                    Item(RepackAlphabetically, "Repack pieces alphabetically", ""),
                    Separator,
                    Item(Relabel, "Relabel from selection", ""),
                ],
            ),
        ],
    ),
    Submenu(
        "Model",
        &[
            Item(ModelFaces, "3D faces", ""),
            Item(Dimensions, "Show dimensions", ""),
            Item(ScaleModel, "Scale model by axis", ""),
            Item(Reference, "Fit reference", ""),
        ],
    ),
    Submenu(
        "Sheets",
        &[
            Item(Unfold, "Unfold", ""),
            Submenu(
                "Align parts",
                &[
                    Item(AlignLeft, "Align left edges", ""),
                    Item(AlignCenter, "Align horizontal centers", ""),
                    Item(AlignRight, "Align right edges", ""),
                    Item(AlignTop, "Align top edges", ""),
                    Item(AlignMiddle, "Align vertical centers", ""),
                    Item(AlignBottom, "Align bottom edges", ""),
                    Separator,
                    Item(SpaceHorizontally, "Space evenly horizontally", ""),
                    Item(SpaceVertically, "Space evenly vertically", ""),
                ],
            ),
            Separator,
            Item(Grid, "Grid", ""),
            Item(Guides, "Guides", ""),
        ],
    ),
    Submenu(
        "View",
        &[
            Item(Textures, "Textures", "T"),
            Item(ModelLines, "3D lines", "D"),
            Item(ShowFlaps, "Flaps", "B"),
            Item(Xray, "X-ray selection", "X"),
            Item(Texts, "Texts", "E"),
            Item(Paper, "Paper", "P"),
            Item(Overlaps, "Highlight overlaps", "H"),
            Separator,
            Item(ResetViews, "Reset views", ""),
        ],
    ),
    Submenu(
        "Help",
        &[Item(About, "About...", ""), Item(License, "License...", "")],
    ),
];

fn caption(label: &str) -> String {
    tr!(label)
}

pub fn draw_imgui(ui: &Ui, app: &GlobalContext) -> Option<Command> {
    fn draw_entries(ui: &Ui, app: &GlobalContext, entries: &[Entry], result: &mut Option<Command>) {
        use crate::imgui::lbl;

        for entry in entries {
            match *entry {
                Item(command, label, shortcut) => {
                    let state = command.state(app);
                    if ui
                        .menu_item_config(lbl(caption(label)))
                        .shortcut(shortcut)
                        .enabled(state.enabled)
                        .selected(state.checked)
                        .build()
                    {
                        *result = Some(command);
                    }
                }
                Submenu(label, entries) => {
                    ui.menu_config(lbl(caption(label)))
                        .with(|| draw_entries(ui, app, entries, result));
                }
                Separator => ui.separator(),
            }
        }
    }

    let mut result = None;
    ui.with_menu_bar(|| draw_entries(ui, app, BAR, &mut result));
    result
}
