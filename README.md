![Papercraft showing a green toy racer beside its unfolded sheets](docs/papercraft-workspace.png)

# Papercraft

Papercraft unfolds 3D models into printable patterns you can cut, fold, and glue. IvRogoz's edition adds a Windows desktop workspace with native menus and file dialogs, two icon toolbars, and side-by-side 3D and paper views.

## Download

Download the Windows x64 ZIP, extract it, and run `papercraft.exe`. [GitHub Releases](https://github.com/IvRogoz/papercraft/releases/latest)

## Quick start

1. Use **File → Import model** to open a GLB, glTF, OBJ, STL, or PDO. Try the [toy racer](examples/kenney-toy-racer.glb). Use **File → Open** for a saved `.craft` project.
2. Choose **Sheets → Unfold** to join faces and lay out the pieces. **Auto size** can shrink pieces that are too large for the sheet.
3. Use **Pieces (F5)** to move parts. Click blank paper to clear the selection. Shift-drag a box to add to the selection and Ctrl-drag a box to remove from it. Use the alignment and spacing tools to arrange selected parts.
4. Choose **File → Generate Printable** to export PDF, PNG, or SVG sheets.

The [examples directory](examples/) includes the racer shown above and nine more ready-to-import Kenney models. [Model sources and licenses](examples/MODEL-SOURCES.md)

## Build from source

Papercraft uses Rust and OpenGL. On Windows, build from a Visual Studio Developer PowerShell with the C++ tools, Windows SDK, and LLVM/libclang available.

```powershell
$env:RC = "rc.exe"
cargo build --release --locked
```

The executable is at `target/release/papercraft.exe`. See the [changelog](CHANGELOG.md) for changes in this edition.

## Credits and license

IvRogoz maintains this edition. The original Papercraft was created by Rodrigo Rivas Costa and its contributors. [Original Papercraft project and documentation](https://github.com/rodrigorc/papercraft)

The included Pikachu project is based on Low-Poly Pikachu by Agustin “Flowalistik” Arroyo, licensed CC BY-NC-SA 4.0. [Low-Poly Pikachu](https://www.printables.com/model/243-low-poly-pikachu)

Papercraft is distributed under the GPL-3.0-or-later license. [License](LICENSE)
