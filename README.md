# WinSnowRoll

![Snow lying along the top edge of a window, two snowmen on the taskbar and flakes falling over the desktop](docs/screenshot.png)

A desktop snow overlay for Windows 11. Snow falls from the top of the screen, settles along the
top edges of the visible windows and the taskbar as one continuous, soft blanket, and never
drifts down in front of a window. The settled snow can be gathered into snowballs, which can be
rolled along an edge to pick up more, thrown, and stacked into snowmen.

It comes in two editions that behave the same and share one set of settings:

| | Native edition (`rust/`) | WPF edition (repository root) |
|---|---|---|
| Language | Rust, raw Win32, **no dependencies** | C#/.NET 8, WPF (no XAML) |
| Needs | nothing at run time | .NET 8 Desktop Runtime |
| Size | one executable, about 300 KB | `WinSnowRoll.exe` + `.dll` |
| CPU, default snowfall, 1080p | about 7 % of one core | about 25–30 % of one core |
| CPU with nothing to animate | 0 % | about 0.8 % |

The native edition is the one to run day to day; the WPF edition stays as the original design
and needs no compiler beyond what Visual Studio ships.

## Native edition

### Download

The [releases page](https://github.com/dpagett-cloud/WinSnowRoll/releases/latest) has the native
edition ready built: download `WinSnowRoll.exe` and run it. It is a single file with no installer
and no dependencies, for 64-bit Windows 10 1703 or later. The executable is not code-signed, so
SmartScreen asks you to confirm the first time you run it.

### Build and run

```powershell
cd rust                           # from the repository root
.\build.cmd                       # builds rust\bin\WinSnowRoll.exe
cargo test                        # unit tests (engine, geometry, settings, surfaces)
.\bin\WinSnowRoll.exe
```

Requirements: the Rust toolchain from <https://rustup.rs> (stable, `x86_64-pc-windows-msvc`)
and the Visual Studio C++ Build Tools it installs for linking. `build.cmd` looks for `cargo` in
`%USERPROFILE%\.cargo\bin`, so it need not be on `PATH`. The crate has no dependencies, so the
build downloads nothing and works offline.

Starting the program a second time does not start a second overlay: it asks the running one to
show its settings window. `WinSnowRoll.exe --settings` opens that window directly and without
the notice, whether an overlay is running yet or not.
The two editions enforce this on each other as well, through a mutex of the same name.

### How it works

- A single layered window (`WS_EX_LAYERED`) covers the virtual screen. It is drawn by a small
  software rasteriser into a 32-bit DIB section and pushed with `UpdateLayeredWindow`.
- The picture is kept from frame to frame: each frame only repaints the rectangles that changed,
  then pushes the window once. Windows has no way to refresh part of a GDI layered window, so
  that one push per frame is the floor of what this costs.
- A high-resolution waitable timer drives the frame loop at 60 Hz while snow is visible and at
  10 Hz otherwise, so an empty overlay costs nothing. (Ordinary window timers are limited to
  40 Hz for a program that is not in the foreground.)
- The windows are enumerated in z-order about three times a second while snow is on screen; what
  that means for the snow is described under *Where the snow falls* below. Windows that are
  hidden, minimised or cloaked, tool windows, and the desktop itself are skipped.
- The overlay is click-through except on the snow itself: hit testing is per point, so a click
  anywhere else always reaches the window below, even in the instant the pointer passes a layer
  of snow.
- The settings window is an ordinary Win32 window with the system's themed controls, laid out in
  code for the monitor's DPI; the snowflake icon is drawn at run time.

Settings are stored in `%LOCALAPPDATA%\WinSnowRoll\settings.txt` (`key = value`, one per line).
On first start the native edition adopts the WPF edition's `settings.json` if there is one.

### Cost

What the native edition spends scales with the number of screen pixels, because the whole
overlay window is copied once per frame. Measured on one machine (1920 x 1080, 16 cores,
percent of one core, settled snow on several window edges):

| Snowfall amount | 140 (default) | 293 |
|---|---|---|
| CPU | about 7 % | about 7 % |

Most of it is the fixed cost of pushing a full-screen window 60 times a second (about 5.5 %);
the flakes themselves cost little, which is why twice the snowfall barely shows. Once nothing is
left on screen (Snowfall amount 0 and the snow melted away) the overlay costs 0 %. A 4K display
has four times the pixels.

## WPF edition

### Build and run (no .NET SDK needed)

The UI is written in C# instead of XAML, so the project compiles with nothing but the Roslyn C#
compiler that ships with Visual Studio or VS Build Tools, against the .NET 8 Desktop Runtime:

```powershell
.\build.cmd                       # from the repository root; .\build.cmd -Configuration Debug also works
.\bin\WinSnowRoll.exe
```

`build.cmd` is a thin wrapper around `build.ps1`, which locates the compiler and the installed
runtime itself, compiles every `.cs` file into `bin\WinSnowRoll.dll`, writes
`bin\WinSnowRoll.runtimeconfig.json` and builds a small `bin\WinSnowRoll.exe` launcher stub so the
app starts by double-click without a console window. The only runtime requirement is the .NET 8
Desktop Runtime (`dotnet .\bin\WinSnowRoll.dll` works too).

### Build with the .NET SDK

The project is still a regular SDK-style project, so with the .NET 8 SDK installed the usual
commands work as well:

```powershell
dotnet build
dotnet run
```

## Settings

Both editions have a settings window with the same settings. This is the native edition's:

![The settings window of the native edition](docs/settings.png)

- **Falling snow**: *flake intensity (amount)*, *fall speed* and *flake size*.
- **Wind**: whether there is a *random wind* at all, and its *strength*.
- **Settled snow and snowballs**: the *maximum snow depth* on an edge, the *build-up speed* (how
  quickly landing flakes accumulate into a layer), the *snowball growth rate* as a ball is rolled,
  and the *maximum snowball size*.
- **Fill now** lays snow on every visible edge at once, **Clear all** removes every flake, layer
  and snowball, and **Randomize settings** picks a new combination.

The window opens from the notification-area icon in either edition; in the native edition,
starting `WinSnowRoll.exe` again while it is running, or with `--settings`, opens it as well.
The native edition keeps its settings in `settings.txt` and the WPF edition in `settings.json`,
both in `%LOCALAPPDATA%\WinSnowRoll\`.

## Controls

- The overlay is transparent and click-through while the pointer is away from snow.
- Hover over settled snow or a snowball to enable interaction and the grab cursor.
- Press on settled snow to gather it into a snowball, then drag it along the edge: it rolls up
  the snow in its path and grows. Release to drop it.
- Throw snowballs quickly to break them into particles.
- Drop one snowball onto another to build two- or three-tier snowmen.
- Use the notification-area icon for **Settings**, **Snow** (on/off), **Clear snow**, and **Exit**
  (in the native edition), or **Settings**, **Clear Snow**, **Toggle Snow**, and **Exit** (WPF).
- **Snowfall amount** ranges from 0 (nothing new falls, what is there stays) to 600.

## Where the snow falls

Both editions:

- Flakes only ever enter from the top edge of the screen. When the snowfall starts, the first
  population waits above the screen, spread over a screen's height, and comes down as a steady
  stream: nothing pops into view in front of a window, and the snowfall builds up over the first
  few seconds instead of starting all at once.
- Snow lands only on what can be seen of a window's top edge. The windows are enumerated in
  z-order, and the part of an edge that lies behind a window in front gets no snow. If a window
  comes to be covered completely, the snow already on it stays where it is, out of sight, until
  it is uncovered again.
- A window's sides are walls. A flake that the wind blows sideways under a window's top edge is
  stopped at the window's side and goes on falling along it, so even in a strong wind nothing
  drifts down in front of a window. The one exception is snow thrown off an edge when its window
  moves or closes: that is already below the edges around it and falls in front of them.
- A flake that arrives already within the snow lying on an edge — below its surface but above
  the edge itself — lands at once instead of falling through it. A new one can start there where
  deep snow lies on an edge close to the top of the screen.
- The taskbar is landed on like a window.

## How the settled snow is modelled

Both editions share one model. Snow lying on an edge is kept as a depth per pixel column, not
as separate heaps: every flake that lands adds a wide, low, soft bump about 90 pixels across, so
neighbouring landings merge into one continuous layer with a gently undulating crest. The layer
is drawn column by column, white at the crest and shading towards a cool grey at its base, which
gives it the look of a blanket with some thickness. It rounds off over the last few pixels
before the end of a visible stretch of edge.

- A layer that receives nothing for a minute melts away gradually; a window that closes or moves
  drops its snow as a burst of flakes.
- Snow keeps no cliff: where the layer is steeper than about 45° — where snow was just scooped
  out or a ball rolled through —, the excess slides into the lower neighbour a few times a
  second, so troughs soften and the ridges between two scoops slump instead of standing as
  spikes.
- A snowball rests on the layer, sunk a little way into it, and follows the surface as snow
  builds up or melts under it. Snow landing on a resting ball makes it grow instead.
- Picking snow up takes it from about 14 pixels around the pointer. A ball rolling along an edge
  picks up a fixed share (about 90 %) of the snow in its path per pass, however fast it is
  dragged and however the drag is split into mouse events; half of what it takes ends up in the
  ball.

## Project files

### Native edition (`rust/`)

- `Cargo.toml`, `build.rs`, `WinSnowRoll.manifest` — crate definition; the manifest asks for
  themed common controls and per-monitor DPI awareness
- `src/main.rs` — entry point
- `src/app.rs` — the overlay, tray and settings windows, the frame loop, start-up and shutdown
- `src/engine.rs` — the simulation: flakes, the settled snow on each edge, snowballs, stacking,
  pointer interaction
- `src/surfaces.rs` — finds the landing surfaces (z-order-aware) and the windows' sides that
  stop drifting flakes
- `src/renderer.rs`, `src/raster.rs`, `src/geom.rs` — the pixel buffer and its push to the
  screen, anti-aliased ellipses and the column-by-column snow layer, rectangles and their merging
- `src/frame_timer.rs` — the 60 Hz / 10 Hz clock
- `src/settings.rs`, `src/settings_ui.rs` — settings, their file, and the settings window
- `src/tray.rs`, `src/icon.rs` — notification-area icon and menu, the drawn snowflake
- `src/ffi.rs` — the Win32 declarations
- `build.cmd` — the build script

### WPF edition (repository root)

- `WinSnowRoll.csproj` — .NET 8 WPF + Windows Forms project (no XAML; the UI is created in code)
- `App.cs` — startup and tray lifetime
- `OverlayWindow.cs` — transparent virtual-screen overlay and Win32 hook
- `SettingsWindow.cs` — settings sliders and actions
- `SnowEngine.cs` — flakes, snowballs, collision, and interaction
- `SnowLayer.cs` — the snow settled on one window edge: a depth per pixel column
- `SnowCanvas.cs` — retained-mode WPF rendering; each layer is painted into a small pixel
  buffer, only where it changed
- `SnowSettings.cs` — settings shared by the overlay and the settings window
- `Win32/NativeMethods.cs` — window enumeration, DWM bounds, DPI, and click-through interop
- `TrayManager.cs`, `AppIcon.cs` — notification-area icon and menu, the drawn snowflake
- `build.ps1` / `build.cmd` — SDK-free build

Both editions target Windows 11 (the native edition needs Windows 10 1703 or later for its DPI
functions). Desktop window detection is best-effort because Win32 window styles and DWM
behavior vary between applications.

`backup/WinSnowRoll-original.zip` holds the original SDK-style project (XAML included) from
before the code-only conversion. `docs/` holds the screenshots in this file.

## Licence

Released under the Apache License, Version 2.0; the full text is in [LICENSE](LICENSE).
