use std::{ffi::OsString, path::PathBuf};

use easy_imgui_filechooser::{Filter, FilterId};
use tr::tr;

use crate::{FileAction, filters};

#[cfg(target_os = "windows")]
pub mod windows;

pub struct Request {
    pub action: FileAction,
    pub title: String,
    pub folder: PathBuf,
    pub name: OsString,
    pub filters: Vec<Filter>,
    pub selected_filter: Option<FilterId>,
}

impl Request {
    pub fn new(
        action: FileAction,
        folder: PathBuf,
        name: OsString,
        selected_filter: Option<FilterId>,
    ) -> Self {
        let (title, mut formats) = match action {
            FileAction::OpenCraft | FileAction::OpenCraftReadOnly => {
                (tr!("Open..."), vec![filters::craft()])
            }
            FileAction::SaveAsCraft => (tr!("Save as..."), vec![filters::craft()]),
            FileAction::ImportModel | FileAction::UpdateObj => {
                let title = if action == FileAction::ImportModel {
                    tr!("Import model...")
                } else {
                    tr!("Update with new model...")
                };
                (
                    title,
                    vec![
                        filters::all_models(),
                        filters::wavefront(),
                        filters::pepakura(),
                        filters::stl(),
                        filters::gltf(),
                    ],
                )
            }
            FileAction::ExportObj => (
                tr!("Export model..."),
                vec![filters::gltf(), filters::wavefront()],
            ),
            FileAction::GeneratePrintable => (
                tr!("Generate Printable..."),
                vec![
                    filters::pdf(),
                    filters::svg(),
                    filters::svg_multipage(),
                    filters::png(),
                ],
            ),
        };
        formats.push(filters::all_files());
        Self {
            action,
            title,
            folder,
            name,
            filters: formats,
            selected_filter,
        }
    }
}
