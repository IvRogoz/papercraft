# Changelog

## 2.14.2

### Projects and editing

- Saving now finishes writing the new archive before replacing the previous file. If saving fails, the previous copy stays intact.
- Undo correctly tracks unsaved changes when you move back past a save or start editing from an earlier state.
- Read-only projects block Save and model updates, including keyboard shortcuts. **Save As** can write a separate copy while the original stays open in read-only mode.
- Opening a damaged project with invalid model references or page settings reports an error and keeps the current project open.
- Changing the number of columns keeps pieces on their original sheets at the same local positions.
- New cuts receive printable edge numbers. Undoing a join restores the glue tab’s side or hidden state.
- Updating a model refreshes the 3D view and selection coordinates immediately.

### Model import and export

- OBJ export skips unused vertices and writes complete faces even when triangles use separate vertices along a shared edge.
- glTF and GLB export preserve large vertex indices across materials. Import reads normalized 8-bit and 16-bit texture coordinates.
- STL import rotates normals with the model and calculates missing normals from each triangle.

### Printable sheets

- Numbered PNG and SVG files keep dots in the base name, so pages no longer overwrite one another.
- Multipage SVG export stops cleanly on write errors and gives each page’s layers and objects unique IDs.
- SVG export reports errors that occur while writing the last buffered data.
- Printing models with many pieces uses less memory by sharing face coordinates across pieces.

## 2.14.1

- Increased link contrast in About, License, and the GitHub footer in both themes.
- Moved the copyright and GPL notices to Help → License. About lists IvRogoz first and credits the original project below.
- Added five dog models, including a Doberman, Husky, Shiba Inu, Pug, and Cube Dog.

## 2.14.0

### Added

- Native Windows menus and system dialogs for opening, importing, saving, and exporting files.
- A light workspace with two rows of 32 × 32 toolbar icons, a resizable 3D and paper split, and display controls.
- Automatic unfolding with optional sizing and one-step undo, model dimensions, per-axis scale handles, and a fit reference.
- Alignment and even spacing for selected parts, plus grid, guides, labels, fold angles, texture bleed, and print transparency controls.
- Ten self-contained example GLBs, including the toy racer, with their sources and licenses.

### Changed

- Clicking blank paper clears selection. Shift-drag adds parts to a box selection and Ctrl-drag removes them.
- The application and printed sheet footers point to this fork. About lists IvRogoz first and retains the original author credit.

### Fixed

- Packing accounts for a piece's height before placing it in a row, and Repack updates the number of sheets.
- The glTF importer skips zero-area triangles. Cut, fold, and flap strokes stay visible when zoomed out.
