# opendeck-app-launcher

**App Launcher** is a plugin for [OpenDeck](https://github.com/nekename/OpenDeck) that turns a Stream Deck key into a launcher for any installed app or Steam game, **with sharp icons**. Pick the app from a searchable list in the key's settings, then press the key to start it. It is a small native Linux binary with no runtime dependencies.

![launch animation: a spark runs round the border while the app starts](docs/preview.gif)

![keys: apps with their theme icons, Steam games with library art, an empty key and an uninstalled app](docs/keys.png)

⬇️ **Download ready-to-install zip:** [`AppLauncher.zip`](https://github.com/MSpiechowicz/opendeck-app-launcher/releases/latest/download/AppLauncher.zip) (always the latest version; release notes and older versions are on the [Releases page](https://github.com/MSpiechowicz/opendeck-app-launcher/releases/latest)). See [Installation](#installation) below.

## Why another launcher

Launchers that take an app's icon by name often end up with a 32 or 48 px file stretched to the key, which looks blurry. App Launcher looks harder:

- **Apps**: it follows your icon theme the way the desktop does (for example breeze-dark → breeze → hicolor) and always takes the **SVG**, or else the **largest PNG**. Single-colour SVG icons, drawn in `currentColor`, would come out black on a dark key, so they are painted light.
- **Steam games**: Steam often installs only a tiny icon for a game, or none at all. App Launcher instead uses the **library art Steam already keeps on disk** (banner, logo and box cover). Nothing is downloaded.
- **Border colour**: each key's border takes the **dominant colour of the app's own icon** (or the game's logo), so a deck of launchers matches its apps.

## What it does

| Key | |
|---|---|
| **App** | The app's icon, large and centred, with an optional name below. The border is in the icon's own colour. |
| **Steam game** | The game's banner art fills the key with its logo on top, or its **box cover** if you choose it. |
| **Press** | Starts the app, or **switches to it if it is already open** (KDE Plasma; see below). The key gives a little squish and a white spark runs round the border twice. A second press within 0.7 s is ignored, so one tap never opens two windows. |
| **Can't start** | The key flashes red: the app's command failed, or the app has been uninstalled. An uninstalled app's key says **Not installed**. |

The app is started the way your desktop menu would start it:
- from the `Exec=` line of its `.desktop` file,
- in a terminal for `Terminal=true` apps,
- in its `Path=` working directory,
- detached from OpenDeck.

AppImage and Flatpak variables that OpenDeck itself may run with are removed first, so they can't break the app.

**Switching to an open app (KDE Plasma).** Many apps open a new window on every launch: Chrome/Chromium web apps (PWAs such as YouTube Music), Firefox, file managers. So before launching, the plugin asks KWin whether a window of the app is already open, matching by desktop file, window class and so on. If one is open, the plugin brings that window up instead of starting another copy. To get a new window on every press, turn on **Start another copy instead of switching to it** under **Advanced**.

On Wayland an app also may not raise its own window unless the app that has focus hands it an activation token, and OpenDeck runs in the background. So when the plugin does launch, it also loads a short temporary KWin script:
- It restores and focuses the app's existing window right away. This covers single-instance apps such as Discord in the tray.
- If a new window of the app opens within 1.5 s (a new Firefox window, a game), it focuses that one instead.

On other desktops both steps are skipped and every press launches the app.

### Settings (property inspector)

- A **live preview** of the key, the icon source it uses (for example `SVG` or `256 px PNG`), and **Launch now**.
- **Application**: every installed app with its icon. Search by name (local or English), description or keywords, and filter by **All / Apps / Games**. New apps show up the next time you open the settings.
- **Game art** (Steam games only): **Banner + logo** or **Box cover**.
- **Name**: show it on the key or not, and an optional custom name. Long names shrink to fit and end with "…" if they still don't fit.
- **Advanced**:
  - **Extra arguments** added to the app's command (for example `--private-window`).
  - **Start another copy instead of switching to it** (off by default).
  - **Custom icon** (PNG, JPEG or SVG, up to 400 KB).

## Requirements

- Linux (x86_64 or aarch64, glibc ≥ 2.35) + OpenDeck ≥ 6.0
- recommended: `rsvg-convert` (librsvg, installed on most desktops).
  - The plugin uses it to shrink Steam art and large icons once, and caches the results in `~/.cache/opendeck-applauncher`.
  - Without it everything still works, but Steam game keys skip the launch animation and the app list loads more slowly.

Apps are found in the standard places: `~/.local/share/applications`, `$XDG_DATA_DIRS`, and the Flatpak and Snap export folders. Steam art is read from `~/.local/share/Steam`, `~/.steam/steam` or the Flatpak Steam folder.

## Installation

### Option A: from the zip

1. **Download the zip:** [`AppLauncher.zip`](https://github.com/MSpiechowicz/opendeck-app-launcher/releases/latest/download/AppLauncher.zip).
   It always points to the latest release. The [Releases page](https://github.com/MSpiechowicz/opendeck-app-launcher/releases/latest) has the version number, release notes and older versions.
2. **Install it in OpenDeck:** open OpenDeck and go to **Plugins → Install from file**, then pick the downloaded zip.
   Don't unpack it first. The zip has the `io.github.mspiechowicz.applauncher.sdPlugin/` folder at its root, which is the layout OpenDeck expects.
3. **Put it on a key:** find the **App Launcher** category in the action list and drag **Launch App** onto a key. You don't need to restart anything.
4. **Choose the app:** select the key to open its settings and click the app in the list.

To update, download the newer zip and install it the same way.

### Option B: from source (git clone)

Needs a Rust toolchain ([rustup](https://rustup.rs)).

```bash
# 1. Clone the repo, build the binary into the plugin folder and link it into OpenDeck
git clone https://github.com/MSpiechowicz/opendeck-app-launcher.git
cd opendeck-app-launcher
./build-zip.sh   # builds the binary and copies it into the plugin folder
ln -s "$PWD/io.github.mspiechowicz.applauncher.sdPlugin" ~/.config/opendeck/plugins/

# (or copy the folder instead of linking it:
#  cp -r io.github.mspiechowicz.applauncher.sdPlugin ~/.config/opendeck/plugins/ )

# 2. Restart OpenDeck
pkill -x opendeck || true
setsid opendeck >/dev/null 2>&1 &
```

Then add **Launch App** to a key, as in step 3 above. With a symlink, `git pull`, `./build-zip.sh` and an OpenDeck restart are all you need to update.

> The folder is named after the plugin UUID (`io.github.mspiechowicz.applauncher`), because OpenDeck requires the directory name to match the UUID in `manifest.json`.

### Troubleshooting

- **An app is missing from the list:** the list shows the same apps as your desktop menu. Apps with `NoDisplay=true`, or whose `TryExec` program isn't installed, are left out.
- **The key flashes red:** the app's command could not be started. Try **Launch now** in the settings, and check the `Exec=` line of its `.desktop` file.
- **A Steam game shows its small icon instead of art:** Steam hasn't downloaded art for it yet. Open the game in the Steam library once, then reopen the key's settings.

## Releases (automatic)

Every push to `main` that changes the plugin folder, the Rust sources (or `build-zip.sh`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml), which:

1. works out the next version with `tools/next-version.py` from the [Conventional Commits](https://www.conventionalcommits.org/) messages since the last tag: `fix:` and anything else bump the patch number, `feat:` bumps minor, and `type!:` or `BREAKING CHANGE` bumps major. If you raise `Version` in `manifest.json` yourself, that version is used as it is.
2. writes the version into `manifest.json` and commits it back to `main` (`chore(release): vX.Y.Z`),
3. builds `dist/AppLauncher.zip` and publishes it as GitHub Release `vX.Y.Z`.

Local commands:

```bash
./build-zip.sh                  # dist/AppLauncher.zip (the version comes from manifest.json)
tools/make-icons.sh             # renders every icon SVG to PNG (1x + @2x) and docs/store-icon.png
python3 tools/next-version.py   # prints the version the next release would get
```

## How it works

The plugin is a Rust binary built on the [`openaction`](https://crates.io/crates/openaction) crate, which handles the OpenAction WebSocket protocol.

- `src/apps.rs` reads the `.desktop` files, resolves each icon through the icon theme, reads Steam's library art and picks the accent colour from the icon. It decodes PNGs with a tiny built-in decoder and reads SVGs as text.
- `src/render.rs` is a pure frame renderer: given a key model and the launch progress, it returns a 144×144 SVG with the icon or art embedded. The settings panel's preview is drawn by the plugin with the same renderer.
- The plugin pushes each frame with `setImage`, at about 15 fps and only while the launch animation runs.
- `src/launch.rs` turns a `.desktop` entry into a command and starts it detached, with any AppImage/Flatpak environment of OpenDeck cleared first (`src/sys.rs`).

## Repo layout

```
├── .github/workflows/release.yml # test, build, auto version + zip + GitHub Release on push to main
├── Cargo.toml / Cargo.lock      # Rust package
├── src/
│   ├── main.rs                  # OpenAction action, per-key state, launch animation
│   ├── apps.rs                  # .desktop scan, icon-theme lookup, Steam art, accent colour
│   ├── launch.rs                # Exec= parsing and detached launch
│   ├── focus.rs                 # KDE: raise/restore the app's window after launch (KWin script)
│   ├── raster.rs                # optional rsvg-convert downscaling with a disk cache
│   ├── render.rs                # key frames (SVG)
│   └── sys.rs                   # environment helpers: clean desktop env, PATH, base64
├── tests/protocol.rs            # fake OpenDeck driving the real binary with a fake installed app
├── build-zip.sh                 # builds the binary and packages dist/AppLauncher.zip
├── docs/                        # preview GIF, key sheet, store icon
├── tools/
│   ├── next-version.py          # next release version from Conventional Commits
│   └── make-icons.sh            # SVG -> PNG icons
└── io.github.mspiechowicz.applauncher.sdPlugin/
    ├── manifest.json            # plugin + action definition
    ├── <target>/bin/applauncher # the binary (built, not in git)
    ├── pi/inspector.html        # settings panel: searchable app grid, preview, options
    ├── icon.svg / icon.png      # plugin icon (+ @2x)
    └── icons/                   # action list icon + default key image (SVG + PNG)
```

## License

See [LICENSE](LICENSE).
