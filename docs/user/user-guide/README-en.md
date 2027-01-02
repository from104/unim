# UNIM User Manual (English)

> UNIM 0.5.3 — Universal Next-generation Input Method
> A Rust-based input method engine for fluid Korean/English typing.
> Goal of this document: get a first-time user to type one Korean syllable within five minutes.

---

## 1. What is UNIM (30-second pitch)

<!-- @platform:linux -->
- **IME** (Input Method Editor): the system component that translates alphabet keystrokes into Korean syllables and shows them in your application. Other examples: ibus-hangul, fcitx-hangul, kime, nimf.
<!-- @endplatform -->
<!-- @platform:windows -->
- **IME** (Input Method Editor): the system component that translates alphabet keystrokes into Korean syllables and shows them in your application. The Microsoft IME bundled with Windows is the obvious example; UNIM is an alternative you can use in its place.
<!-- @endplatform -->
<!-- @platform:linux -->
- **🐧 What sets UNIM apart on Linux**: a single Rust core plugged into five environments — GTK, Qt, XIM, Wayland, and the GNOME Shell. The exact same composition rules, hanja popup, and AutoTypeFix run regardless of whether you are typing in a terminal, a browser, a text editor, or an IDE.
<!-- @endplatform -->
<!-- @platform:windows -->
- **🪟 What sets UNIM apart on Windows**: the very same Rust core, plugged into Windows through **TSF**. Notepad, Chrome, Word, your terminal — the same composition rules, the same hanja popup, the same AutoTypeFix, and the same `config.json` format as the Linux build. Two copies of the input method are installed, one for 64-bit apps and one for 32-bit apps, so 32-bit-only programs such as KakaoTalk and Hancom Office work too.
<!-- @endplatform -->
- **30-second summary**: "Toggle Korean mode → type Korean → Hanja key for Chinese characters → ㄱㄴㄷ for special characters → automatic recovery when you accidentally typed in the wrong mode." That is the entire user-facing value proposition.

<!-- @platform:linux -->
> Acronyms expanded: **IM Module** (Input Method Module) — toolkit-specific adapter (one per GTK/Qt/etc) that lets an app delegate keystrokes to the IME. **DBus** (Desktop Bus) — the Linux desktop's inter-process communication bus; UNIM uses it to talk between the daemon and the frontends. **XIM** (X Input Method) — the oldest IME protocol, dating back to X11. **Wayland** — modern display protocol; IM handling differs from X11.
<!-- @endplatform -->
<!-- @platform:windows -->
> Acronyms expanded: **TSF** (Text Services Framework) — the standard input-method framework on Windows since XP. An input method is built as a COM component called a **TIP** (Text Input Processor) and registered with the OS; UNIM ships two of them, `unim_tsf.dll` for 64-bit apps and `unim_tsf32.dll` for 32-bit apps. **IMM32** (Input Method Manager 32) — the older, pre-TSF input API. Console-style apps (WezTerm, for instance) and apps that do their own input handling still go through it. **CUAS** (Cicero Unaware Application Support) — the Windows compatibility layer that relays those IMM32 calls to TSF. UNIM honors that contract, which is why Korean composition stays intact in apps like WezTerm and Telegram.
<!-- @endplatform -->

---

## 2. Quick Start (5 minutes)

### 2.1 Install

<!-- @platform:linux -->
> **🐧 Linux** — supported: **Ubuntu 24.04 or newer, Debian 13 or newer, Fedora 43 or newer, RHEL 10 family (needs EPEL), amd64.**

#### Method 1 — automatic install script (recommended)

A single line registers the signed UNIM repository (`unim.atit.dev/linux`) and installs via `apt` or `dnf`. New versions then arrive with `sudo apt upgrade` or `sudo dnf upgrade`. After upgrading Ubuntu or Debian to a new release, run the command below once more to switch the repository to that release (Fedora switches by itself).

On distributions that cannot use the repository, on image-based systems (`rpm-ostree`), with a pinned version and with `--no-repo`, it downloads the packages from GitHub Releases instead. The repository is verified by its **GPG signature** and downloaded packages by **SHA256 checksum**. On a mismatch it aborts without installing anything (no partial install).

```bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh | bash
```

To pin a specific version:

```bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh | UNIM_VERSION=v0.5.3 bash
```

If you don't trust `curl | bash`, download the script first, read it, then run it:

```bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh -o install.sh
less install.sh && bash install.sh
```

#### Method 2 — manual download from Releases

Grab every `unim*_<version>-1_{amd64,all}.deb` plus `SHA256SUMS` from [Releases](https://github.com/from104/unim/releases) into the same directory, verify, and install.

```bash
# Verify checksums (13 packages; 14 with the optional voice input package unim-voice)
# --ignore-missing: skip packages you did not download (e.g. unim-voice)
sha256sum -c --ignore-missing SHA256SUMS

# Install (apt resolves dependencies automatically)
sudo apt install ./unim*.deb

# Remove IBus (avoids conflict on GNOME)
sudo apt remove ibus

# Register UNIM as the system IME (Debian/Ubuntu standard tool)
im-config -n unim
```

Log out and back in once so the new environment variables propagate to your shell.

#### Method 3 — from source (Arch/Fedora/others)

```bash
git clone https://github.com/from104/unim.git
cd unim
make build           # Builds Rust workspace + GTK3/4 + Qt5/6 IM modules in one shot
sudo make install PREFIX=/usr
sudo make install-systemd PREFIX=/usr
systemctl --user daemon-reload
systemctl --user enable --now unim-daemon.service
```

Source builds need `cargo` 1.95+, GTK4/libadwaita headers, and Qt5/Qt6 dev packages. Package names vary by distro; see [troubleshooting/build-failure](../troubleshooting/README-en.md#build-failure).
<!-- @endplatform -->

<!-- @platform:windows -->
> **🪟 Windows** — supported: **Windows 10 / 11 (64-bit x64/AMD64 only; Windows on ARM and 32-bit Windows are not supported).** A single administrator (UAC) approval is needed at install time (a second one if you also install voice input with `UNIM_VOICE`).
>
> Windows support grew substantially in 0.4.0 on top of TSF, and it is used daily on the maintainer's own machine. It has not, however, been through the same breadth of hardware and application combinations as the Linux side. Please report anything you run into on [GitHub Issues](https://github.com/from104/unim/issues).

#### Method A — install script (recommended)

One line in PowerShell (or Windows Terminal):

```powershell
irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
```

This downloads the latest MSI (`unim-<version>-x64.msi`) from GitHub Releases, **SHA256-verifies it against `SHA256SUMS-msi`** (re-checked once more inside the elevated process, which substantially narrows the verify→install tamper window), and installs it via `msiexec`. On any checksum mismatch it aborts without installing anything.

```powershell
# Update (skips the download if already up to date)
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/from104/unim/main/install.ps1))) -Update

# Check install state / latest version only (changes nothing)
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/from104/unim/main/install.ps1))) -Check

# Pin a specific version (that release must ship SHA256SUMS-msi)
$env:UNIM_VERSION='v0.5.3'; irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
```

#### Method B — run the MSI yourself

Download `unim-<version>-x64.msi` from [Releases](https://github.com/from104/unim/releases) and double-click it. To check the download by hand, compare it against `SHA256SUMS-msi` from the same release.

```powershell
# Hash the downloaded MSI (must match the value in SHA256SUMS-msi)
Get-FileHash .\unim-0.5.3-x64.msi -Algorithm SHA256
```

> **SmartScreen warning**: the MSI is not code-signed yet, so you may see "Windows protected your PC". Choose **More info → Run anyway**.

#### What gets installed, and what to do next

Everything lands in `C:\Program Files\UNIM\`:

| File | Role |
|------|------|
| `unim_tsf.dll` | The input method itself, for 64-bit apps (TSF TIP) |
| `unim_tsf32.dll` | The same, for 32-bit apps — KakaoTalk, Hancom Office, etc. |
| `unim_gui.dll` | The library the next four apps share to draw their windows |
| `unim-settings.exe` | The settings window (see §5) |
| `unim-osk.exe` | The screen keyboard and the keypad layout window (§5.13, §4.8) |
| `unim-keymap-studio.exe` | Keymap studio (layout editor) |
| `unim-typing-practice.exe` | Typing practice |
| `unim-cli.exe` | Command-line tool |
| `unim-popup-win.exe` | Renderer for the hanja / special-character / emoji popups (starts at login) |
| `voice\` | The voice input program and its recognition engines |
| `vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll` | Visual C++ runtime |
| `help\unim-help-en.html`, `help\unim-help-ko.html` | This offline manual |
| `register-tsf.bat`, `unregister-tsf.bat` | Helpers for re-registering the input method by hand |
| `LICENSE.txt`, `NOTICE.txt`, `LICENSES\` | License notices |

**Reboot (or log out and back in)** once the install finishes — apps that were already running need it to pick up the new input method. On that first login the **first-run wizard (`unim-settings`) opens automatically** and walks you through setting UNIM as your default input method. If you close it early it reappears at the next login; to reopen it by hand, launch **UNIM → UNIM Settings** from the Start menu, or run `"C:\Program Files\UNIM\unim-settings.exe" --first-run`.

The Start menu gains a **UNIM** folder with five entries:

- **UNIM Settings** — the settings window
- **UNIM Keymap Studio** — view and edit layouts
- **UNIM Typing Practice** — typing practice
- **UNIM Screen Keyboard** — the screen keyboard
- **Uninstall UNIM** — removal

#### Updating

The `-Update` one-liner above is the easiest route. Running a newer MSI directly works too — it is the same product, so **you do not need to uninstall the old version first** (it upgrades in place).

#### Uninstalling

Any of these three works; each removes the files, the Start-menu entries, and the input-method registration together.

- **Settings → Apps → Installed apps**, then remove UNIM
- Start menu → **UNIM → Uninstall UNIM**
- `msiexec /x` from an elevated PowerShell (rarely needed — the two options above figure out the product code for you)

> **Voice input is removed together with UNIM** (it has been part of UNIM since 0.5.2). Downloaded recognition models, however, stay in `%LOCALAPPDATA%\unim\models\` (40 MB to 1.4 GB); delete that folder yourself if you no longer need them.

> `unregister-tsf.bat` is **not an uninstaller.** It only unregisters the input method's COM entries; your files and settings stay put. For full removal, use one of the three methods above.
<!-- @endplatform -->

<!-- @platform:linux -->
### 2.2 Environment variables (any desktop without GNOME extension)

For KDE Plasma, XFCE, Sway, Hyprland, etc., add three lines to `~/.xprofile` or `/etc/environment`:

```bash
export GTK_IM_MODULE=unim
export QT_IM_MODULE=unim
export XMODIFIERS="@im=unim"
```

Log out and back in. On Debian-family distros, `im-config -n unim` does the same in one command.

### 2.3 GNOME + Wayland users

On GNOME Shell, the `unim-gnome-extension` is responsible for key interception and popup rendering. You enable the extension instead of setting environment variables.

```bash
gnome-extensions enable unim-gnome@from104.github.io
```

Disable or remove IBus to avoid conflicts:

```bash
sudo apt remove ibus
```

The extension's `enable-ime` option (the extension handles Korean input itself) is on by default since 0.5.2. If you turned it off yourself, it stays off.

#### Updating on GNOME

- **From 0.5.1 or older**: log out and back in once after installing.
- **From 0.5.2 or newer**: no re-login needed. When you pause typing for a moment, the extension, daemon, popup and voice service switch to the new version by themselves; the focused field and the Korean/English mode carry over.
- When an update replaces the daemon and an X11 app, or an app using UNIM's GTK or Qt module, is open, UNIM does not switch by itself but asks with a **"Switch now"** notification. After switching, those apps cannot type Korean until you restart them, so finish what you are doing first.
- If you missed the notification, choose **Restart UNIM (switch to the new version)** in the UNIM panel menu.

#### Restarting UNIM

If Korean stops working, or the popup or voice input seems stuck, choose **Restart UNIM** in the UNIM menu of the panel (GNOME) or the tray (KDE, Xfce and others). The daemon, popup and voice service start afresh without logging out, and on GNOME the extension restarts too. If a new version is installed, that version starts.

Afterwards, X11 apps and apps using UNIM's GTK or Qt module must be restarted before they can type Korean. When such apps may be open, a dialog asks first.
<!-- @endplatform -->

<!-- @platform:windows -->
### 2.2 Windows — picking UNIM from the input-method list

Unlike Linux, Windows needs no environment variables. The MSI registers the input method with the OS, so after a reboot **UNIM shows up in your Korean input-method list.**

1. Click the language indicator near the clock (`한` / `A`, or `KOR`), or press **`Windows` + `Space`**.
2. Pick **UNIM** from the list.
3. If UNIM is not listed, open **Settings → Time & language → Language & region** and confirm **Korean** is installed. Add it if it is missing, then log out and back in.

> **Making UNIM your default**: if picking it every time gets old, use **Set as Default Input Method** — either in the first-run wizard (§5) or from the language-bar right-click menu.

### 2.3 Windows — the language bar (tray indicator)

Your current mode is shown as a letter near the clock — **`한`** in Korean mode, **`A`** in English mode.

- **Left-click** → toggle Korean/English
- **Right-click** → menu: **Korean layout** · **English layout** · **Voice model** (when one is downloaded) · **Switch Korean/English** · **Set as Default Input Method** · **Settings** · **Help** · **About** · **Restart UNIM**
- **Restart UNIM** → starts afresh the program behind the candidate popup, notices, voice input and the screen keyboard shortcut. Use it when the popup does not appear or voice input is stuck. The input method itself runs inside each app and starts afresh only when you restart that app.

> ⚠️ Easy to trip over: the settings window is on **right-click → Settings**. Left-click toggles the mode, it does not open settings.

> On Windows 11 the language bar appears as a tray icon, which may be tucked into the overflow area (the `^` button). To keep it visible, turn it on under **Settings → Personalization → Taskbar → Other system tray icons**.
<!-- @endplatform -->

### 2.4 First Korean keystroke (60 seconds)

<!-- @platform:linux -->
1. Open a text editor (e.g. GNOME Text Editor, Kate).
2. Press **Hangul** (or right `Alt` if your keyboard has no Hangul key) — the tray icon switches to "한".
3. Type `dkssud` → "안녕" appears.
4. Press **Hanja** (or F9) — a popup with `安寧` candidates appears. Pick with digits 1–9.
5. Press Hangul again to switch back to English mode.
<!-- @endplatform -->
<!-- @platform:windows -->
1. Open Notepad.
2. Press **Hangul** (or **right Alt**) — the language bar switches from `A` to "한".
3. Type `dkssud` → "안녕" appears.
4. Press **Hanja** (or F9) — a popup with `安寧` candidates appears. Pick with digits 1–9.
5. Press Hangul again to switch back to English mode.
<!-- @endplatform -->

If all five steps work, you are done. If not, head to [troubleshooting](../troubleshooting/README-en.md).

---

## 2.5 Popup behavior overview

<!-- @platform:linux -->
**🐧 Linux** — since UNIM 0.3.0, hanja, special-character, and emoji popups are rendered by a single service: **`unim-popup-service`**.

| Environment | Popup renderer | Notes |
|-------------|---------------|-------|
| GNOME Wayland | GNOME Extension `popup_view.js` (St widget) | Mutter does not support wlr-layer-shell; extension renders directly |
| GNOME X11 / KDE / Xfce / X11 WM | `unim-popup-service` GTK4 window | Auto-launched via D-Bus activation |
| Wayland (KDE Plasma 6 / Sway / labwc / Hyprland) | Not available yet | The released packages lack the `gtk4-layer-shell` feature |

**Single source of truth**: regardless of environment, the daemon's `PopupRender` payload (cells, header, footer, tabs, highlight) is the single view-model delivered to all renderers. Only the rendering implementation differs.

**Outside-click dismiss**: clicking outside the popup closes it, and the click event is passed through to the window below. If a popup closes unexpectedly, this is intended behavior — see [troubleshooting](../troubleshooting/README-en.md).

**Wayland other than GNOME**: typing Korean works, but the Hanja, special-character and emoji popups and the voice bar cannot be relied on yet. The released packages lack the `gtk4-layer-shell` feature needed to place a window without taking the focus. On Sway the popup closes as soon as it opens. Use an X11 session or GNOME if you need the popups. For each environment, see [troubleshooting §G environment matrix](../troubleshooting/README-en.md#g-environment-matrix).
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows** — the input method itself (`unim_tsf.dll`) does not draw the hanja, special-character, or emoji popups. A **separate process, `unim-popup-win.exe`**, does. The input method only says *what* to show (candidates, header, footer, tabs, highlight) and the renderer draws it, which is why the popup looks and behaves the same no matter which app you summon it from.

- The renderer **starts automatically when you log in** (an autostart entry named `UnimPopupRenderer` is registered at install time). Seeing `unim-popup-win.exe` resident in Task Manager is normal.
- If it is not running for any reason, the input method relaunches it the moment a popup is first needed. So killing the process is recoverable — the next Hanja keypress brings it back.
- Stopping it only removes the popups; **Korean composition itself keeps working.**

> **Can I disable it in Task Manager?** Removing it from startup does no harm to typing, but the first Hanja keypress then has a short delay while the renderer launches. Leaving it alone is recommended.
<!-- @endplatform -->

---

## 3. Per-environment setup

<!-- @platform:linux -->
**🐧 Linux** — which path UNIM takes depends on your desktop environment and the app's toolkit.

| Environment | Install method | IM module | Popup owner | Watch out for |
|------|----------|---------|----------|--------|
| **X11 + GTK apps** | `GTK_IM_MODULE=unim` | gtk3/gtk4 IM module | `unim-popup-service` (GTK4, D-Bus auto-activation) | — |
| **X11 + Qt apps** | `QT_IM_MODULE=unim` | qt5/qt6 IM plugin | Same | On Plasma, prefer Qt mode |
| **X11 + legacy (Emacs, xterm)** | `XMODIFIERS=@im=unim` | xim frontend | `unim-popup-service` | The XIM frontend draws the composing text itself in a small window (over-the-spot) |
| **GNOME + Wayland** | Enable GNOME extension | (apps speak text-input-v3 directly) | GNOME Extension | IBus removal mandatory |
| **KDE Plasma 6 + Wayland** | System Settings → Keyboard → Virtual Keyboard → **UNIM** | wayland (input-method-v1) | Not available yet (§2.5) | KWin starts the input method itself and grants the protocol only to that process |
| **Sway/Hyprland (Wayland)** | env vars + Wayland frontend | wayland | Not available yet (§2.5) | Compositor must support input-method-v2 |

> Detect your environment: `echo $XDG_SESSION_TYPE` (x11/wayland), `echo $XDG_CURRENT_DESKTOP` (GNOME/KDE/sway).

### 3.1 Flatpak/Snap apps that fail to type Korean

In a Wayland session, Flatpak/Snap apps (Telegram, VS Code) have no UNIM IM module inside their sandbox. If the host's `QT_IM_MODULE=unim` reaches them, Qt apps find no input method (Qt older than 6.7, or `QT_IM_MODULES` unset).

**Automatic handling**: when `unim-daemon` detects a Wayland session, it sets a Flatpak global override once at startup that empties the IM environment variables. Flatpak apps then use the Wayland text-input path to the compositor's input method (the GNOME extension, or `unim-wayland` on KDE and Sway).

**Manual override** (if the auto setup did not run):

```bash
flatpak override --user --env=QT_IM_MODULE= --env=GTK_IM_MODULE=
```

**Flatpak apps in an X11 session**: the daemon sets no override in an X11 session.

- GTK apps (GTK3, GTK4) type Korean with `GTK_IM_MODULE` set to `unim`, `ibus` or empty.
- Qt apps type Korean only with `QT_IM_MODULE=ibus`. The sandbox has no UNIM Qt plugin, so `unim` finds no input method, and an empty value leaves Qt with no input method on X11. With `ibus`, Qt's IBus plugin reaches `unim-daemon` through the IBus portal. Apply it to one app:

```bash
flatpak override --user --env=QT_IM_MODULE=ibus <app ID>
```

List app IDs with `flatpak list --app --columns=application`. A per-app override takes precedence over the global one and also works in a Wayland session. To undo it, run `flatpak override --user --unset-env=QT_IM_MODULE <app ID>`. If the host sets `QT_IM_MODULES`, Qt 6.7 and later read it first, so add `--env=QT_IM_MODULES=ibus` to the same command.

> If a real `ibus-daemon` is running, it owns the IBus portal and this path bypasses UNIM. The setting above applies only when UNIM is the only input method.

Snap has no global override mechanism. Add a conditional snippet to `~/.profile` that empties the IM vars on GNOME+Wayland — see [Troubleshooting §13](../troubleshooting/README-en.md#13-korean-broken-in-snap-apps).
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows** — there are no environment variables and no per-desktop setup. What varies is **which input API the app uses**, and that decides which part of UNIM handles it. All three cases are automatic; there is nothing for you to choose.

| App type | Examples | Handled by |
|----------|----------|-----------|
| **64-bit apps** (most of them) | Notepad, Chrome, Word, Windows Terminal | `unim_tsf.dll` (TSF) |
| **32-bit apps** | KakaoTalk, Hancom Office | `unim_tsf32.dll` (32-bit TSF) |
| **Console / IMM32-style apps** | WezTerm, Telegram | TSF via the CUAS compatibility layer |

> **Why two copies?** Windows loads a different input-method component for 64-bit and 32-bit applications. Getting Korean to work in 32-bit-only programs (KakaoTalk, Hancom, …) therefore requires registering a separate 32-bit input method. UNIM registers both at install time, so this is invisible to you.

> **The IMM32 `.ime` route is not used**: registering an input method the very old way (as an `.ime` file) became meaningless on Windows 11, so it was dropped in 0.4.0. Apps that still call the old IMM32 API reach UNIM through the third row above — the compatibility layer (CUAS) that Windows provides.

### 3.1 When Korean fails in one particular app

Apps handle input differently, so a problem can show up in just one of them. Narrow it down in this order.

1. **Does it work in Notepad?** If it does, UNIM itself is fine and the issue is with that specific app.
2. **Is the app 32-bit?** Open Task Manager → **Details** tab and look for a `(32 bit)` suffix on the process name. If it is 32-bit and not working, the 32-bit registration may have come undone — run `C:\Program Files\UNIM\register-tsf.bat` from an elevated command prompt, then log out and back in.
3. **Still stuck?** Check [troubleshooting](../troubleshooting/README-en.md), and if that does not help, report the app name and version on [GitHub Issues](https://github.com/from104/unim/issues). On Windows, compatibility varies from app to app, so per-app reports are especially useful.
<!-- @endplatform -->

---

## 4. Daily use

### 4.1 Korean/English mode toggle

<!-- @platform:linux -->
| Key | Action | Note |
|----|------|------|
| Hangul key | Toggle mode | Key code varies by keyboard |
| Right Alt (RightAlt) | Toggle mode | On by default; handy on keyboards with no Hangul key. Works on every environment, including GTK/Qt/GNOME |
| Tray icon click | Toggle (mouse) | `unim-indicator` lives in the tray |

> **Changing the layout or voice model quickly**: open "Korean Layout", "English Layout", "Numeric Keypad" or "Voice Model" in the UNIM menu of the tray icon or the GNOME panel and pick one. It is saved right away. Only downloaded voice models are listed, and a new one is used the next time you turn voice input on.
<!-- @endplatform -->
<!-- @platform:windows -->
| Key | Action | Note |
|----|------|------|
| Hangul key | Toggle mode | Key code varies by keyboard |
| Right Alt (RightAlt) | Toggle mode | On by default; handy on keyboards with no Hangul key |
| Language-bar left-click | Toggle (mouse) | The `한` / `A` indicator near the clock |
<!-- @endplatform -->

> **Mode share** (`mode_sharing` setting, CLI key `mode-sharing`): "Share globally" or "Separate per app". **Share globally is the default** — switching mode in one window instantly syncs every window. Switch to "Separate per app" if you want your terminal to stay in English while your text editor stays in Korean.

<!-- @platform:windows -->
> On Windows every app is a separate process, so UNIM shares the mode through a small per-login-session store: the last Korean/English switch (key, language bar, auto-English, auto-correct) is applied when you focus another window and when a new app opens (not in the middle of composing, and not in password fields). Sandboxed Microsoft Store (UWP) apps cannot reach that store, so they keep their own mode. Elevated (administrator) apps share normally.
<!-- @endplatform -->

> **Per-app forced mode** (`app_rules` setting, CLI key `app-rules`): makes certain apps always start in Korean or English. Add one line per app (pattern and mode) on the "Per-app Forced Mode" card in the settings app. A rule is applied once, the first time UNIM sees the app; with "Share globally" a later switch in another window carries over to the app again, so it works best together with "Separate per app". From the CLI, pass a JSON list: `unim-cli config set app-rules '[{"app_pattern":"wezterm","default_category":"English"}]'` (`default_category` is `Korean` or `English`).

<!-- @platform:linux -->
> The app pattern is a case-sensitive substring match against the window ID (window_id) or client name, e.g. `firefox`, `org.gnome`.
<!-- @endplatform -->
<!-- @platform:windows -->
> The app pattern is a case-insensitive substring match against the executable name, e.g. `kakaotalk`, `hwp.exe`, `wezterm`. It is applied the first time you enter a text field after the app starts. If you are composing or the field is a password field, it waits for the next text field. After you change the rules, they apply to apps started afterwards. On Windows the command-line tool is `C:\Program Files\UNIM\unim-cli.exe` (added to PATH at install; run `unim-cli` from a new terminal); in Windows PowerShell put `\` before each double quote in the JSON: `'[{\"app_pattern\":\"kakaotalk\",\"default_category\":\"Korean\"}]'`.
<!-- @endplatform -->

<!-- @platform:linux -->
> **Accessibility — turn on the toggle beep if you type without watching the screen**: Linux has no screen-reader announcement for mode switches, and the toggle beep itself **defaults to off** (a deliberate choice to avoid false positives). If you type without watching the screen, we recommend turning it on:
> ```bash
> unim-cli config set toggle-announce-beep true
> ```
> On and off are announced with different pitches.
>
> **Note: this beep can go silent depending on the mode-share setting.** The beep that fires from a tray-icon or GNOME-extension mode change only plays in "Share globally" mode (`crates/linux/unim-dbus/src/engine_worker.rs:1766-1772`). Switch to "Separate per app" and a tray toggle no longer actually changes the focused window's mode (by design — it avoids sending a false signal), so this beep path goes silent. If you rely on the beep to confirm a language switch, be aware that switching to "Per-app" costs you this signal from tray/extension interactions.
<!-- @endplatform -->
<!-- @platform:windows -->
> **Accessibility — screen readers and the toggle sound**: on Windows, a Korean/English switch **is announced to screen readers (NVDA, Narrator)**, and the text you are composing along with the candidate window are exposed so a screen reader can read them.
>
> On top of that you can enable a **mode-switch sound** — two high beeps for Korean, one low beep for English. It **defaults to off** (a deliberate choice to avoid false positives); turn it on on the **Accessibility** page of the settings window (§5). If you type without watching the screen, turning it on is recommended.
<!-- @endplatform -->

<!-- @platform:linux -->
> **Toggling with Right Alt**: Add `RightAlt` to the `toggle_keys` setting to switch Korean/English with the right Alt key. GTK, Qt, and the GNOME extension used to filter Right Alt themselves, so it did nothing there (XIM and pure Wayland already worked); the toggle decision is now unified in the daemon, so it behaves the same everywhere. AltGr layouts (right Alt used as AltGr) are unaffected. Note that at the moment of toggling the application may also receive the Alt input (e.g. menu-bar focus in some apps); if you don't want that side effect, remove `RightAlt` from `toggle_keys`.
<!-- @endplatform -->
<!-- @platform:windows -->
> **Toggling with Right Alt**: on keyboards without a Hangul key (many US-layout laptops), **right Alt** switches Korean/English. AltGr layouts (right Alt used as AltGr) are unaffected. Note that at the moment of toggling the application may also receive the Alt input (e.g. menu-bar focus in some apps); if you don't want that side effect, remove `RightAlt` from the `toggle_keys` list in your settings.
<!-- @endplatform -->

> **Key-name spelling**: `toggle_keys` takes key names UNIM knows, **one name per entry** (defaults: `Korean`, `RightAlt`). Unlike the AutoTypeFix hotkeys (§4.4), the toggle key does not accept modifier combinations (`Ctrl+X`). The CLI and the settings app warn about names they cannot parse when saving, and the daemon logs the parse failure — the value is still stored, but the dead key no longer disappears silently.

### 4.2 Hanja conversion

1. Type the Korean to convert (e.g. `한국`).
2. Press **Hanja** (or F9).
3. A 9-cell grid popup appears: `韓國`, `漢國`, …
4. Pick with digits 1–9, navigate with arrow keys, Enter to commit, ESC to cancel.
5. With more than nine single-character candidates, press **`.` (period)** to toggle to a 9×9=81-cell expanded grid. The ⊞/⊟ icon in the corner reflects the current mode. (Candidates for words of two or more characters are fixed at a nine-item list, so `.` does nothing there.)

This is the basic flow for "the characters you just typed". The full usage — **words you already wrote** (just put the cursor on them) and **selected ranges** — follows right below in "Hanja conversion at a glance" and "Step-by-step tutorial".

> **Choosing the Hanja key**: `hanja_keys` defaults to `Hanja`, `F9`. Like the toggle key (§4.1) it takes single key names only — no modifier combinations. The CLI and the settings app warn about names they cannot parse when saving, and the daemon logs the parse failure.

<!-- DRAFT: based on docs/dev/specs/HANJA_WORD_SPEC.md v1.6 (design confirmed 2026-10-12). Not implemented or measured yet (spec §6.5); finalize the per-app table after measurement. -->

#### Hanja conversion at a glance

One key (`Hanja` or `F9`) handles **three situations**. Which one you get depends on **the state at the moment you press it**. You never pick a mode.

| Situation | State before you press the key | What the key does | Key sequence |
|---|---|---|---|
| **Word being typed** | You are typing Hangul. The last syllable is still composing | Hanja candidates for the word you just typed | type → `Hanja` → digit |
| **Word at the cursor** | You finished typing and nothing is selected. The cursor is at the end of, inside, or at the start of a Hangul word | Hanja candidates for the word the cursor touches | place cursor → `Hanja` → digit |
| **Selected range** | A Hangul word is selected | Hanja candidates for the selected word | select → `Hanja` → digit |

**Diagram description**: in all three situations "대한민국" becomes "大韓民國". `|` marks the cursor and `[ ]` marks the selection.

```text
Situation 1  Word being typed   대한민국|    -> Hanja -> digit 1 -> 大韓民國|
Situation 2  Word at the cursor 대한|민국    -> Hanja -> digit 1 -> 大韓民國|
Situation 3  Selected range     [대한민국]   -> Hanja -> digit 1 -> 大韓民國|
```

The key checks the situation in this order and does the first one that matches.

1. You are composing a syllable → **word being typed**. (If only one consonant is composing you get the special-character popup — see [4.3](#43-special-characters).)
2. You are not composing and a Hangul word is selected → **selected range**.
3. You are not composing, nothing is selected, and the cursor touches a Hangul word → **word at the cursor**.
4. None of the above → **emoji popup**. (See [When the emoji popup appears](#when-the-emoji-popup-appears). A selection that does not match a dictionary word also goes straight to emoji; it does not fall through to 3.)

> **Saving keystrokes**: to convert a word you already wrote, the "selection" approach needs several `Shift`+`←` presses per word. The "word at the cursor" approach only needs the cursor on the word, so it saves those presses: once the cursor is in place, one `Hanja` and one digit per word.

#### Step-by-step tutorial

##### 1. Convert the word you just typed

This is the fastest way. Press the key **right after finishing the word, before a space or a particle**.

1. Type the whole word, e.g. `대한민국` — the last syllable "국" must still be composing.
2. Press `Hanja`. If the word is in the dictionary, the whole word appears as a candidate.
3. Press a digit `1`–`9`. It commits immediately. (You can also move with the arrow keys and press `Enter`.)

**Diagram description**: type the word, then press the Hanja key and digit 1 straight away; the Hangul becomes hanja.

```text
Type      대한민국|                  last syllable "국" is composing
Hanja     대한민국|   popup: 「대한민국」 → 한자   1 大韓民國  2 …
Digit 1   大韓民國|
```

- The popup header `「대한민국」` is the text about to be replaced. Check it is what you intended.
- Press `Hanja` again while the popup is open and the target **shrinks from the front** to the next shorter dictionary word, e.g. `대한민국` → `민국` → `국`.
- If you already typed the space, this method no longer applies. Go to the next step.

##### 2. Go back to a word you already wrote (start, middle or end)

You do not need to select anything. **Put the cursor on the word** and press `Hanja`. The cursor can be at the end, in the middle or at the start of the word.

1. Place the cursor on the word with the mouse or arrow keys. (`Ctrl`+`←`/`→` moves by word and takes fewer presses.)
2. Press `Hanja`. The **longest word** that the cursor touches appears as a candidate.
3. Press a digit `1`–`9`. The whole word becomes hanja and the cursor lands after it.

| Cursor position | Document (`\|` is the cursor) | After pressing `Hanja` |
|---|---|---|
| End of word | `만세 대한민국\|` | candidates for 「대한민국」 |
| Middle of word | `만세 대한\|민국` | candidates for 「대한민국」 (2 syllables before and 2 after the cursor are replaced together) |
| Start of word | `만세 \|대한민국` | candidates for 「대한민국」 |

**Diagram description**: all three documents become "만세 大韓民國" after the Hanja key and digit 1.

```text
End of word     만세 대한민국|   -> Hanja -> digit 1 -> 만세 大韓民國|
Middle of word  만세 대한|민국   -> Hanja -> digit 1 -> 만세 大韓民國|
Start of word   만세 |대한민국   -> Hanja -> digit 1 -> 만세 大韓民國|
```

Good to know:

- **If neither side of the cursor is Hangul, this method is not used.** Example: `대한민국 |` (a space before the cursor). The emoji popup opens instead. Press `←` once to put the cursor at the end of the word, then press the key again.
- **At the very start of an input field or paragraph (before the first character) this method does not work.** It is a safety rule that prevents losing text to a selection the app did not report. Move the cursor to the end of the word instead.
- Words break at spaces, punctuation, digits, Latin letters, hanja, lone jamo (ㄱ, ㅏ, …), emoji and line breaks. Only the **run of Hangul** around the cursor is searched.
- On confirm, UNIM deletes the matching characters around the cursor and inserts the hanja. It does not use the app's selection.

##### 3. Pick the length you want in a compound word

The dictionary holds long words and the shorter words inside them. For example `국어교육` also splits into `국어` and `교육`. The first popup shows the **longest word**. If that is not the length you want, press `Hanja` **again for the next candidate**.

**Order rules**

1. Longer words come first.
2. At equal length: the word that **ends** right at the cursor, then the word that **starts** right at the cursor, then a word that **straddles** the cursor (the one starting further left first).
3. Pressing `Hanja` once more after the last candidate closes the hanja popup and opens the **emoji popup**. It does not loop back to the first one.
4. While the popup is open the candidate list does not change.

**Diagram description**: the table lists what each press of `Hanja` targets, in order, using UNIM's built-in dictionary. The dictionary also contains less familiar words such as `어교` (魚膠) and `한민` (韓民), so words like these that straddle the cursor show up in the middle of the order.

| Document (`\|` is the cursor) | Target on press 1, 2, 3 … | Characters replaced |
|---|---|---|
| `국어교육\|` | 국어교육 → 교육 → 육 → (emoji) | 4, then 2, then 1 characters before the cursor |
| `국어\|교육` | 국어교육 → 국어 → 교육 → 어교 → 어 → 교 → (emoji) | 2 before + 2 after → 2 before → 2 after → 1 before + 1 after → 1 before → 1 after |
| `대한\|민국` | 대한민국 → 대한 → 민국 → 한민 → 한 → 민 → (emoji) | 2 before + 2 after → 2 before → 2 after → 1 before + 1 after → 1 before → 1 after |

Example: to convert only "국어" in `국어|교육`, press `Hanja` twice, then a digit. The popup header shows the current target as `「국어」`.

> **Re-pressing while typing behaves differently.** In a popup opened while you were still typing, pressing `Hanja` again does not cycle as above; the target **shrinks from the front** (`대한민국` → `민국` → `국`). The word at the cursor follows the cycle rule above. A selected range is converted as a whole, so pressing again keeps the same popup.

##### 4. Convert just one character

There are three ways.

- **While typing**: with the popup open, press `Hanja` repeatedly until the target shrinks to one character: `대한민국` → `민국` → `국`.
- **Word at the cursor**: press `Hanja` repeatedly until a one-character candidate comes up. One-character candidates are near the end of the order (5th and 6th for `대한|민국` in the table above).
- **By selection**: select only the one character with `Shift`+`←`, then press `Hanja`. This works only in apps that support selection conversion (see [Differences by app](#differences-by-app)).

In a one-character candidate popup you can press `.` (period) to open the 9×9=81-cell expanded grid when there are many candidates. Popups for words of two or more characters are fixed at a nine-item list, and `.` does nothing there.

##### 5. Choose the range by selecting (supported apps)

Use this when you want to fix the range exactly by eye. Selecting costs one extra `Shift`+arrow press per character, so if the word you want is within the first two or three candidates of the cursor method, pressing `Hanja` again takes fewer key presses.

1. Select exactly the Hangul word with the mouse or `Shift`+arrow keys.
2. Press `Hanja`.
3. Confirm with a digit `1`–`9` (or arrows + `Enter`). The selected range becomes hanja as it is.

**Diagram description**: the selected "대한민국" becomes "大韓民國" with the Hanja key and digit 1.

```text
Select    만세 [대한민국] 만만세
Hanja     popup: 「대한민국」 → 한자
Digit 1   만세 大韓民國| 만만세
```

- The selection must **exactly match a Hangul dictionary word** to get the hanja popup. Otherwise (Latin letters or digits mixed in, only spaces, 19 or more characters, not in the dictionary) the emoji popup opens. Confirming an emoji replaces the selection with it; press `Esc` to keep the selection.
- Spaces at the edges of the selection are left alone.
- **Some apps do not support selection conversion.** In those apps use the **cursor-on-word method (step 2)** instead. The table in [Differences by app](#differences-by-app) shows which apps support what.

##### 6. Cancel

- `Esc` closes the popup and **changes nothing**. If you were typing, your letters stay as they were. The selection and cursor position are untouched too.
- Clicking outside the popup also closes it, and the click is passed through to the window underneath.
- If you press a key the popup does not handle (an ordinary letter key, say), the popup closes and the key is typed as usual.

#### Differences by app

The same `Hanja` key does different things depending on whether the app tells the input method **the surrounding text and the cursor position**. Apps fall into three groups.

<!-- @platform:linux -->
**🐧 Linux**

| Group | Typical environment / app | Word being typed | Word at the cursor | Selected range |
|---|---|---|---|---|
| **Everything works** | Apps connected through the UNIM input-method modules (X11 sessions etc. — see [3. Per-environment setup](#3-per-environment-setup)): GTK4 apps, Qt5/Qt6 apps (including the KDE build of LibreOffice), ordinary text fields and text areas of GTK3 apps | yes | yes | yes |
| **Apps going through the GNOME (Wayland) extension** | GTK4, Qt6, Chromium-based | yes | yes (right after moving the cursor, the emoji popup may appear until the app reports the new position) | only right after selecting |
| | GTK3 apps, LibreOffice | yes | yes (emoji while a selection may still exist) | no — use the cursor method |
| | Firefox | yes | no (emoji — Firefox reports the cursor position late, so this is blocked to avoid replacing the wrong word) | no |
| **Only the word just typed** | Terminals (GNOME Terminal etc.), XIM apps, Chromium/Electron apps running on X11 | yes | no (the key opens the emoji popup) | no |
| | Pure Wayland (KDE Plasma, Sway, etc.) | not yet (no popup, §2.5) | not yet | not yet |

- In **special widgets of GTK3 apps** (anything other than ordinary text fields and text areas) both selection and cursor methods rest and the emoji popup opens. The LibreOffice document window in an X11 session and web input fields in Firefox and Thunderbird belong here. In those places press `Hanja` right after typing the word (word being typed).
- In any app, hanja conversion is **turned off in password fields**.
- "no" in the table means "the key opens the emoji popup". No text is deleted or changed.
- The "only the word just typed" group exists because the app, or its input method protocol (XIM etc.), does not tell the input method the surrounding text. No UNIM setting can change that. The reason and workarounds are in [FAQ Q37](../faq/README-en.md#q37-some-apps-cannot-convert-words-i-already-typed).
<!-- @endplatform -->
<!-- @platform:windows -->
**🪟 Windows**

| Group | Typical environment / app | Word being typed | Word at the cursor | Selected range |
|---|---|---|---|---|
| **Everything works** | Notepad, WordPad, Word, Chrome and other apps connected through TSF | yes | yes | yes |
| **Qt apps among old-input-method (IMM32) apps** | Telegram, etc. | yes | only when the whole space-separated chunk is a dictionary word | same |
| **Only the word just typed** | Other old-input-method (IMM32) apps | yes | no (the key opens the emoji popup) | no |

- **Old-input-method apps show the input method only the characters being composed.** The input method cannot see text you already wrote, so press `Hanja` right after typing the word, before adding a particle or a space. The reason is in [FAQ Q37](../faq/README-en.md#q37-some-apps-cannot-convert-words-i-already-typed).
- In **Qt apps such as Telegram**, UNIM asks the app for "the word at the cursor", selects it and then replaces it. So:
  - Only a whole space-separated chunk is converted. A chunk with a particle attached, such as `학교에서`, is not in the dictionary and is not converted.
  - After converting or cancelling, the cursor is at the end of the word.
  - To clear the selection UNIM types the word once more, so that input shows up in the app's undo (`Ctrl`+`Z`) history. Pressing `Hanja` after text to open the emoji popup also retypes the word once before the emoji popup opens.
  - If you close the popup by clicking elsewhere, the word may stay selected. Typing then replaces the word, so clear the selection with an arrow key first.
  - While the popup is open, `Delete` and `Ctrl`+`X` go to the app and delete the selected word.
  - The retyped word takes the formatting the app gives new input (bold etc. may be lost).
  - With the cursor after the space that follows a word, nothing is converted. Press `←` to the end of the word first.
  - Of the Qt apps, only Telegram has been checked.
- In a few old-input-method apps that do not draw the composing text themselves, even the word just typed may convert one character only.
- In old-input-method apps, characters are committed per syllable even with [word-unit commit](#46-word-unit-commit-composition-commit-granularity) turned on. Hanja conversion of the word just typed still works.
- 32-bit apps such as Hancom Office and KakaoTalk, Electron apps and consoles (Command Prompt, Windows Terminal) have not been checked yet. Please tell us how they behave ([README — Known limitations and help wanted](https://github.com/from104/unim/blob/main/docs/README-en.md#known-limitations-and-help-wanted)).
- Where conversion does not work the emoji popup opens; no text is deleted or changed.
- Hanja conversion is turned off in password fields.
<!-- @endplatform -->

#### When the emoji popup appears

If you press `Hanja` and get the emoji popup instead of hanja, it is one of the cases below. **This is not an error.** UNIM skipped the hanja conversion on purpose to protect your text.

| Situation | Reason | What to do |
|---|---|---|
| Neither side of the cursor is Hangul (after a space, after punctuation, end of line, next to Latin letters or digits) | There is no word to convert | Press `←` to the end of the word and press the key again |
| The cursor is at the very start of the field or paragraph | Safety rule (prevents losing text) | Move the cursor to the end of the word |
| The word is not in the dictionary (proper nouns, new words) | No candidates | Convert one character at a time ([step 4](#4-convert-just-one-character)) |
| A selection that mixes non-Hangul, only spaces, or is not in the dictionary | A selection must exactly match a Hangul dictionary word | Shrink or clear the selection and use the cursor method |
| Right after `Shift`+arrows, `Ctrl`+`A`, `Shift`+click, dragging or double-click (apps going through the GNOME extension) | The app may hold a selection it did not report. Converting then could erase that selection too | Press an arrow key without `Shift`, or click, to clear the selection |
| Right after switching windows or clicking (apps going through the GNOME extension) | The app has not reported the new cursor position yet | Press an arrow key once, then press the key again |
| You kept pressing `Hanja` in the popup and passed the last candidate | By design, so the key alone can reach the emoji popup | If you still need hanja, close with `Esc` and start over |
| You are not composing in a terminal, XIM app, or anywhere the surrounding text is not reported | The input method cannot see text you already wrote | Press the key right after typing the word (while composing) |

> **Confirming an emoji can erase a selection.** If text is selected when the emoji popup opens, confirming an emoji replaces that selection with the emoji. Press `Esc` to close the popup and keep the selection.

#### If something goes wrong

Common problems are collected in the [FAQ](../faq/README-en.md#q32-only-one-character-changes-instead-of-the-whole-word).

- Only **one character** changes instead of the word
- The **emoji** popup appears instead of hanja
- Dragging a selection in **LibreOffice** does nothing
- A word with a **particle** attached
- The word of the length I want is not the first candidate

#### Page navigation (mouse / keyboard)

When candidates exceed one page (9 cells or 81 cells), the footer shows **◀ / ▶** buttons.

```text
[◀]  page 2 / 5  [▶]  ⊞
```

- **Mouse left-click** ◀ : previous page, ▶ : next page. Pressing ▶ on the last page wraps to the first; ◀ on the first page wraps to the last.
- **Keyboard** `←` / `Page Up` : previous page, `→` / `Page Down` : next page. Same wrap-around.
- If all candidates fit on a single page, the ◀/▶ buttons are **hidden** (avoids the "controls visible but inactive" confusion).
- The cursor's row/column is preserved across page changes — e.g. with the 81-cell grid, focusing cell (3, 4) and pressing ▶ lands you at cell (3, 4) of the next page.

> **Acronym**: *cursor* here means the highlighted cell currently holding keyboard focus (rendered as a background highlight).

##### Right-click

<!-- @platform:linux -->
The ◀ / ▶ page buttons and right-click work the same in the GNOME extension and the popup service.
<!-- @endplatform -->
<!-- @platform:windows -->
Here is everything the mouse can do in the popup.
<!-- @endplatform -->

<!-- @platform:linux -->
- **Right-click on a Hanja candidate**: toggles its ★ bookmark, the same as Space on the keyboard.
- In the special-character and emoji popups, right-click has no function.
<!-- @endplatform -->
<!-- @platform:windows -->
On Windows a single process draws every popup (§2.5), so nothing varies from app to app.

- **Left-click**: clicking a cell commits that candidate. Clicking ◀ / ▶ in the footer changes page.
- **Right-click**: **does nothing at all** — deliberately. Clicking it by accident will not close the popup or commit a candidate.

> On Linux, right-clicking a Hanja candidate toggles its bookmark. Windows has no such function. Use **Space** to bookmark and **`←` / `→`** (or the ◀ / ▶ buttons) to change page.
<!-- @endplatform -->

#### Bookmarks ☆/★

You can star frequently used Hanja. With a candidate focused, **Space** toggles ☆ (unbookmarked) ↔ ★ (bookmarked).

<!-- @platform:linux -->
The `HanjaCandidatesReordered` DBus signal refreshes every open popup instantly.
<!-- @endplatform -->
<!-- @platform:windows -->
Every open popup refreshes instantly.
<!-- @endplatform -->

When you toggle, the candidate list reorders and the cursor follows the affected hanja:

- **★ on**: the hanja is *promoted* to the top of page 1 (the ★-group), and the cursor moves to that position (page 1, row 1).
- **☆ off**: the hanja is *demoted* back to its lexicographic home and the cursor jumps to that home position (often on a different page). The destination cell **flashes Catppuccin yellow `#f9e2af` for 140 ms** so you immediately notice "I unstarred this and it landed here".

> **Why is there flash on un-bookmark but not on bookmark?** Bookmarking always lands on page 1 row 1, which is a predictable, eye-catching location — no extra hint needed. Un-bookmarking can jump to *any* page, so the flash is what tells you where the candidate went.

#### Hanja output format

You can change the string format inserted on confirm — go to [Settings] › [Hanja Output Format] and choose **漢字**, **한자(漢字)**, or **漢字(한자)**. The same format applies to both word conversion and single-syllable conversion.

<!-- @platform:linux -->
From the CLI: `unim-cli config set hanja-output-format hangul-hanja`.
<!-- @endplatform -->

#### Word bookmarks

Word candidates can be bookmarked the same way syllable candidates are — **Space** toggles ☆/★. Bookmarks are reused **only within the popup for the same word** — starring an order inside the "대한민국" popup only affects that word's popup, not any other word's.

#### Hanja User Dictionary

Register **names, organisations and technical terms** that are missing from the built-in hanja dictionary as `hangul → hanja (+ meaning)`. They then show up as candidates in every hanja conversion (single syllable, the word you just typed, a selection, the word around the cursor), exactly like built-in words. Example: `서기현 → 徐基鉉`.

**Add / edit / delete — settings window**: use the "Hanja User Dictionary" page (§5.8). Type the hangul, press Enter, type the hanja, press Enter, and it is saved. It is easiest to type the hangul and then press the Hanja key to swap it in one character at a time. Click a row to edit it; delete takes one click and can be undone for 5 seconds.

<!-- @platform:linux -->
**Add / edit / delete — `unim-cli`**:

```bash
unim-cli dict hanja add 서기현 徐基鉉 --meaning "my name"   # add (meaning is optional)
unim-cli dict hanja list                                   # show all (list 서기현 for one word)
unim-cli dict hanja edit 서기현 徐基鉉 --meaning "me"        # edit (--hangul / --hanja too)
unim-cli dict hanja remove 서기현 徐基鉉                    # remove one (omit the hanja for all of that hangul)
unim-cli dict hanja clear                                  # empty it (asks first)
unim-cli dict hanja path                                   # file location
```
<!-- @endplatform -->

- **Candidate order**: bookmarks (★) → user dictionary → built-in dictionary. A hanja that appears in both is shown once, at the user-dictionary position. User entries can be bookmarked with ★ too.
- **When it applies**: from the **next Hanja key press** after saving — no restart or re-login. A popup that is already open is left alone; the next one picks up the change.
- **Meaning**: if left empty, the per-character meanings are joined automatically (`surname Seo · site gi · …`). Registering the same pair as a built-in entry moves that hanja to the front, and your meaning is used if you wrote one.
- **Input rules**:
  - Hangul: completed syllables only, 1–18 characters (no bare jamo, spaces, digits or Latin letters).
  - Hanja: must have the **same number of characters** as the hangul (one-to-one), and every character must be a hanja. Hangul, Latin letters, `〇` and `々` are rejected.
  - Meaning: up to 60 characters, no line breaks.
  - The same `hangul → hanja` pair can only be registered once. One hangul may have several hanja.
- **File**: <!-- @platform:linux -->`~/.config/unim/hanja-userdict.json`<!-- @endplatform --><!-- @platform:windows -->`%APPDATA%\unim\hanja-userdict.json`<!-- @endplatform --> — everything is stored only there, so **back it up** (§8). You may edit it by hand, but if it becomes unreadable the dictionary is switched off and neither the settings window nor the CLI will overwrite it. "Archive and start fresh" in the settings window (or `clear`) keeps the broken file as `.broken-<date>` and starts a new one.

> This dictionary is for **hanja conversion**. It is separate from the "Auto-correction Dictionary" used by typo correction (§5.7).

### 4.3 Special characters

In Korean mode, type a single jamo (consonant) and then press the Hanja key. The category depends on the consonant.

| Jamo | Category | Examples |
|------|---------|------|
| ㄱ | Symbols | `!`, `@`, `÷`, `≠`, `∞` |
| ㄴ | Brackets | `「」`, `『』`, `≪≫` |
| ㄷ | Math | `∂`, `∇`, `√`, `∫` |
| ㄹ | Units | `＄`, `％`, `℃`, `€` |
| ㅁ | Shapes | `■`, `□`, `●`, `○` |
| ㅂ | Lines | `─`, `│`, `┌`, `┐` |
| ㅅ | Hangul symbols | `㉠`, `㉮`, `㈀`, `㈎` |
| ㅇ | Circled | `①`, `ⓐ` |
| ㅈ | Roman numerals | `Ⅰ`, `Ⅱ`, `ⅰ` |
| ㅊ | Fractions, superscripts and subscripts | `½`, `¼`, `²`, `₁` |
| ㅋ | Parenthesized digits | `⑴`, `⑵` |
| ㅌ | Parenthesized letters | `⒜`, `⒝` |
| ㅍ | Greek | `Α`, `β`, `γ` |
| ㅎ | Misc | `●`, `♨`, `☏` |
| ㄲ | Extended Latin | `Æ`, `Ø`, `ß`, `œ` |
| ㄸ | Hiragana | `あ`, `い`, `う` |
| ㅃ | Katakana | `ア`, `イ`, `ウ` |
| ㅆ | Cyrillic | `Б`, `Д`, `Ж` |

Example: type `ㅁ`, press Hanja, pick `□` from the shapes grid → `□` is committed.

### 4.4 AutoTypeFix

Auto-recovers text typed in the wrong mode. Two directions:

- **Forward (English→Korean)**: you thought you were in Korean mode but were actually in English, so `gksrmf` came out — replaced with `한글` as soon as the keys clearly read as Korean, usually while you are still typing the word. If it is not clear yet (e.g. `thro`, as in "throw"), UNIM waits for the next key; when you then press Space it corrects the word at that point (`thro␣` → `소개 `). Enter and Tab do not trigger a correction.
- **Reverse (Korean→English)**: opposite — `ㅗ디ㅣㅐ` becomes `hello`.

English words followed by a Korean particle are corrected in two parts. If you meant to type `GUI는` in Korean mode and only the first part was turned into English, the particle becomes Korean again when you press Space.

There are two ways to correct:

- **Model correction** (default): a small model built into UNIM decides between Korean and English. It runs only on this computer and never sends what you type. Words of one or two keys are often ambiguous and may be left alone.
- **Rule correction**: goes by an English dictionary and syllable counts. If you prefer it, turn off "Model correction" in the settings app or run:

```bash
unim-cli config set auto-typefix-method rules
```

You can undo an unwanted correction in two ways. Either one also restores the Korean/English mode you were in.

- **`Backspace`**: delete back to the corrected spot, then press it once more to get back what you typed. This works even if you typed a few more letters before noticing. For example, if `dks` became `안` and you went on to `안녀`, delete back to `안` and press `Backspace` once more to get `dks`.
- **`Ctrl+Z`**: press it right after the correction, before any other key.

`Backspace` can undo a correction for up to 15 presses, enough to come back after typing about two more words. If you hold `Backspace` down, move the cursor with a click, an arrow key or Enter, or pause for more than 10 seconds, it only deletes. GTK and XIM apps do not report held keys, so if you type just one more letter and then hold `Backspace`, UNIM may undo the correction first and then keep deleting. If UNIM cannot confirm that the corrected text is right before the cursor, it passes the key to the app. This happens in apps that do not show the text before the cursor to input methods, such as the old Notepad in Windows 10. There, `Backspace` undoes a correction only right after it happens, while the syllable is still being composed. After more typing it just deletes.

#### Typing without the Korean/English key

You can type both languages without pressing the Korean/English key. This is off by default. Turn it on with "Type without the Korean/English key" on the Typo Correction page or with:

```bash
unim-cli config set auto-typefix-keyless true
```

- Each time you finish a word with Space, it is set to the likelier language, whatever the current mode. Clear cases change while you are still typing.
- It works best with Dubeolsik. Sebeolsik and Anmatae get more words wrong.
- One-letter words and text that often mixes Korean and English can come out wrong. Undo with `Backspace` or `Ctrl+Z`.
- The Korean/English key still works.
- It does nothing in password fields.

#### Personal learning (suppressed words)

UNIM remembers words whose correction you undo and does not correct them again. You can turn this off with "Personal learning" in the advanced settings of the Typo Correction page.

1. Undo a correction with `Backspace` or `Ctrl+Z`. When you finish the word, the whole word is registered as **Tentative**. Other words that start the same way are still corrected.
2. Deleting the corrected text, switching modes and typing the same word again also registers it. The second correction is then suppressed.
3. In the GUI's "Suppressed Words" page, select an entry and press **Activate Permanently** to promote Tentative → **Confirmed**. After 4 hours (the default; adjustable between 1 and 12), Tentative auto-flips to **Inactive**. An Inactive entry is removed 30 days after it was last triggered; the word is learned again if you undo it again.
4. Model correction uses these records. Even after an entry expires, the same word is corrected only when the case is clearer.

A record holds only the keys of the word you undid and stays in the file below on this computer. It is never sent anywhere, and nothing typed in password fields is recorded. You can delete entries on the "Suppressed Words" page.

<!-- @platform:linux -->
**Storage**: `~/.config/unim/typefix-blacklist.json`. The daemon hot-reloads on mtime change.
<!-- @endplatform -->
<!-- @platform:windows -->
**Storage**: `%APPDATA%\unim\typefix-blacklist.json`. Changes to the file are picked up automatically a moment later.
<!-- @endplatform -->

> **Auto-correction dictionary (reverse whitelist)** — new in 0.2.0. Select text and use a shortcut to call the `RegisterUserDictFromSelection` DBus method, registering an English-side entry. Manage entries in the GUI's "Auto-correction Dictionary" page.

#### Toggle hotkeys — turn correction on/off with a single key

A shortcut can turn AutoTypeFix on or off instantly. **The master toggle defaults to `Shift+F8`**; the forward- and reverse-only shortcuts are empty (assign them only if you want them). Three of them, set separately:

- **Master toggle**: turns all of AutoTypeFix (the master switch) on/off.
- **Forward toggle** (a.k.a. "정방향" in some Korean labels): turns only forward (English→Korean) correction on/off.
- **Reverse toggle**: turns only reverse (Korean→English) correction on/off.

<!-- @platform:linux -->
Set them from the CLI:

```bash
# The default (master toggle = Shift+F8)
unim-cli config set auto-typefix-toggle-keys "Shift+F8"

# Forward / reverse on F10 and F11 respectively
unim-cli config set auto-typefix-forward-toggle-keys F10
unim-cli config set auto-typefix-reverse-toggle-keys F11

# Multiple keys, comma-separated (any of them toggles)
unim-cli config set auto-typefix-toggle-keys "Shift+F8,Ctrl+Left"

# Clear — an empty value consumes no key
unim-cli config set auto-typefix-toggle-keys ""
```

<!-- @endplatform -->
<!-- @platform:windows -->
Set them in the settings window — **Settings (§5) → Typo Correction → "Toggle hotkeys"**, which holds all three fields. Separate multiple keys with commas (`Shift+F8,Ctrl+Left`); leave a field empty to disable that shortcut.
<!-- @endplatform -->

In the Slint settings app (`unim-settings`, including Windows) the three fields are gathered side by side in the **"Toggle hotkeys"** group on the **Type Correction** page (5.5).

> - **Modifier combinations are supported** — write them as `Shift+F8`, `Ctrl+Left`, `Ctrl+Shift+F7` (`Ctrl`/`Control`, `Alt`, `Super`/`Win`/`Meta`, `Shift`; case- and order-insensitive). A bare name like `F10` fires on that key alone, as before. `+` is the canonical separator; when a spec contains no `+` at all, `-` is accepted too (`Ctrl-F8` = `Ctrl+F8`). Mixing them (`Ctrl+Shift-F8`) is invalid.
> - **It fires only on an exact modifier match.** Combinations you did not configure (e.g. `Shift+F10` for the context menu) are not intercepted and reach the application unchanged.
> - The default is `Shift+F8` — F9–F11 are avoided because some keyboards lose them to media functions or remapping (cut/copy/paste) before they reach the OS. It does not clash with the hanja/emoji key (bare `F9`), and an F9 combo like `Shift+F9` leaves the bare-`F9` popup intact.
> - Key names must be ones UNIM knows, such as `F1`–`F12` (`ScrollLock`, `Pause`, `PrintScreen`, and `Menu` are not recognized). The CLI and the settings app warn about names they cannot parse when saving, and the daemon logs the parse failure — nothing is dropped silently.
> - Clear the list (`""`) to disable a shortcut; it then consumes no key.
> - On GNOME (Wayland), Ctrl/Alt/Super combinations such as `Ctrl+Left` work too — the UNIM extension forwards toggle combos to the engine.
> - On Windows (TSF), combination specs behave exactly as on Linux — the default `Shift+F8` works as-is.
> - Toggling only forward on while the master switch is off flips the flag but produces no correction until the master switch is on again (the master gates everything). The forward/reverse toggles change only each direction's flag.
> - Accessibility note: with `toggle-announce-beep` enabled, this toggle also announces its state with a differential beep (two high beeps = on / one low beep = off), just like the Korean/English switch sound — **on both Windows and Linux** (on Linux the daemon plays the tone via whichever of `paplay`/`pw-cat`/`aplay` it finds on PATH; if none exist, it's a silent no-op). Default is off — see the accessibility note in [4.1](#41-koreanenglish-mode-toggle).

<!-- @platform:linux -->
##### Voice input toggle hotkey (Linux)

Press **`Ctrl+Shift+Insert`** to turn voice input on, and press it again to turn it off (works in both Korean and English mode; the key is not passed on to the app). Voice input needs the **`unim-voice` package, installed separately** (it is not part of the default install: `install.sh` asks once before installing whether to add it (`--with-voice` installs it without asking, `--no-voice` skips it without asking), or download `unim-voice_*.deb` / `unim-voice-*.rpm` from Releases and run `sudo apt install ./unim-voice_*.deb` / `sudo dnf install ./unim-voice-*.rpm`), and the speech model file is not in the package, so you download it once (see "Getting a recognition model" below). Also, the hotkey does nothing in password/PIN fields. Change the key in the settings app's "Voice Input" group or from the CLI (comma-separated for several keys, empty = disabled). Scripts can do the same with `unim-cli voice toggle` (`start` and `stop` also exist). While voice input is listening, pressing **`Esc`** also stops it (what you already said is kept). If you are mid-composition or a Hanja/special-character popup is open, Esc closes that first and voice keeps listening.

**Typing a key stops voice input**: pressing a letter, number, symbol, Space, Backspace/Delete, Enter, Tab, an arrow key, Home/End, PageUp/PageDown, or a Ctrl/Alt/Super shortcut turns listening off. Text already entered stays, but the last part that has not been entered yet (speech still being recognised) is dropped. The key itself works as usual in the app and Korean composition is not interrupted. Moving to another input field or window also stops it. A lone Shift/Ctrl/Alt/Super, the Han/Eng and Hanja keys, F1-F12 and media/volume keys are ignored and it keeps listening. Mouse clicks: on GNOME (with the extension) a click inside the same field also stops it; on other setups only a click that moves to another field or window stops it (a click that merely moves the cursor inside the same field cannot be detected). To keep listening while you type, set "Voice Input -> When you type during voice input" to "Keep listening" in the settings app, or run `unim-cli config set voice-key-interrupt continue` (default `stop`).

The compute device that runs speech recognition is set in the settings app (Voice input, Compute device) or with `unim-cli config set voice-backend auto|gpu|cpu`. The default, `auto`, uses the GPU when there is a dedicated graphics card and the CPU otherwise, including on PCs with only integrated graphics (which are slower than the CPU; choose `gpu` to use them anyway). The CPU is just as accurate as the GPU but much slower (a few seconds for 10 seconds of speech). If the GPU cannot be used (no GPU, or the installed unim-voice was built without GPU support), the settings app locks this item and the CPU is used. A change takes effect the next time you turn voice input on.

The recognition engine and model are chosen in the settings app (Voice input, Recognition engine and Recognition model). The engine is the inference library that turns speech into text: `transcribe-cpp` (GGUF models) and `sherpa-onnx` (ONNX models, CPU only). The unim-voice in the release packages (deb, rpm and the Windows MSI) includes both. All downloadable models currently use `transcribe-cpp`, so `sherpa-onnx`, which has no model to choose, is left out of the engine lists in the settings app and the CLI (the engine stays so that models can be added later). Choosing an engine narrows the model list and the automatic choice to that engine's models, and choosing a model of another engine switches the engine to match. On the command line use `unim-cli config set voice-engine auto|transcribe-cpp` and `unim-cli config set voice-model <id>`; `unim-cli voice model list` shows the ids. A GGUF file placed in the model folder (below) can be chosen as the `local:<file name>` model. The default, `auto`, picks by the compute device actually used: Cohere Transcribe 2.0 on a dedicated graphics card, Qwen3-ASR 0.6B on a CPU (including PCs with only integrated graphics), and otherwise whichever downloaded model it finds. If the chosen model file is missing, automatic selection is used. A change takes effect the next time you turn voice input on.

A small **voice bar** (a microphone button and a gear button) stays on screen. The microphone button turns voice input on and off just like the hotkey; while listening, the bar grows into the big bar (sound level and recognized text) and shrinks back when done. You can drag the bar and it remembers its spot (pressing or dragging it never takes keyboard focus away from the field you are typing in). The gear button opens a small window where you can switch the **microphone**, the **microphone volume** (this changes the computer's input device volume itself), the **start/stop beep**, and the **compute device** right away. If you do not want the small bar, turn off the settings app's "Voice input, Show the voice bar on screen" (the big bar still appears while listening). The same items are available from the CLI: `unim-cli config set voice-bar-visible true|false`, `voice-beep true|false` (beep when voice input starts and stops), and `voice-microphone <device name>` (empty = system default; list names with `pactl list short sources`). If the chosen microphone is unplugged, the system default microphone is used. The microphone and beep settings are re-read every time voice input starts.

```bash
unim-cli config set voice-toggle-keys "Ctrl+Shift+Insert,Super+F10"
unim-cli voice toggle
```

##### Getting a recognition model

Speech recognition runs **only on your computer**: neither your voice nor the recognized text leaves it. The internet is used once, to download the model file. If you turn voice input on with no model at all, the voice bar says "No voice model yet / Click to download in Settings", and clicking the bar opens the settings app.

| Model | Recommended for | Size | License |
|---|---|---|---|
| **Cohere Transcribe 2.0** (`cohere-transcribe-2.0`, Q4_K_M) | PCs with a dedicated graphics card (recommended; most accurate) | about 1.4 GB | Apache-2.0 |
| **Qwen3-ASR 0.6B** (`qwen3-asr-0.6b`, Q8_0) | CPU only, or integrated graphics only (recommended) | about 850 MB | Apache-2.0 |
| **Cohere Transcribe 2.0 Nano** (`cohere-transcribe-2.0-nano`, Q4_K_M) | Light and fast | about 335 MB | Apache-2.0 |
| **Qwen3-ASR 0.6B dysarthria** (`qwen3-asr-0.6b-ko-dysarthria`, Q6_K) | Tuned for dysarthric speech | about 690 MB | Apache-2.0 |
| **Whisper large-v3-turbo dysarthria** (`whisper-large-v3-turbo-ko-dysarthria`, Q5_0) | Tuned for dysarthric speech | about 586 MB | MIT |
| **TinyASR** (`tinyasr-ko`) | Smallest and lightest; less accurate than Qwen3-ASR 0.6B | about 40 MB | GPL-3.0 or later |

The Cohere and Qwen3 models come from the `handy-computer` repositories on Hugging Face, and the dysarthria models from the official `PL-HFT` repositories, and TinyASR from `dkaraush/tinyasr` on GitHub. The automatic selection order is Cohere 2.0, Qwen3-ASR 0.6B, Whisper dysarthria, Nano, then TinyASR on a graphics card, and Qwen3-ASR 0.6B, Nano, TinyASR, then Cohere 2.0 on a CPU (Cohere 2.0 and Whisper dysarthria take more than ten times the speaking time on a CPU). The Qwen3 dysarthria model is not a candidate for `auto`; choose it in Recognition model. The two Qwen3 models and Whisper dysarthria accept at most 29.5 seconds at a time, so longer speech is split at pauses. The consent dialog shows the publisher's attribution notice (below) before the download. The file version is pinned, and after the download the file is checked against its checksum (sha256). You can download just one, or several and let `auto` choose.

The Cohere models write numbers as digits; the Qwen3 models sometimes write them as Korean words.

- **Settings app**: under "Voice input", in "Recognition model files", press **"Download…"** next to a model. A consent dialog shows the model name, source, license, size and destination folder. Read it and press the "Download (size)" button to start. The model that suits this computer is marked "Recommended".
- **CLI**: `unim-cli voice model list` shows the models and their state (not downloaded / interrupted / installed); `unim-cli voice model download <id>` downloads one. In a terminal it prints the same details and asks "download?"; where it cannot ask (scripts), add `--yes` to say you have read them.
- **Folder**: `~/.local/share/unim/models/`. You may also drop a file with the same name in there yourself, and a model installed in a system folder shows as "installed (system)".
- **Resuming**: if you cancel or the connection drops, the part already downloaded is kept. Press "Resume…" (in the CLI, run the same command again) to continue.
- **Deleting**: "Delete" in the settings app, or `unim-cli voice model remove <id>` (add `--yes` to skip the question). To use it again you must download it again. The voice service restarts by itself after a download or removal, so there is nothing else to do.
- **Proxy**: if you are behind one, set the `HTTPS_PROXY` environment variable in the terminal (or session) you download from.
- On a metered connection (mobile hotspot, etc.), remember it is about 40 MB to 1.4 GB. Stopping halfway is fine.

```bash
unim-cli voice model list
unim-cli voice model download cohere-transcribe-2.0-nano      # or cohere-transcribe-2.0
unim-cli voice model remove cohere-transcribe-2.0-nano --yes
```

If the download fails, see [Troubleshooting: voice model](../troubleshooting/README-en.md#15-1-no-voice-model-yet-appears-or-the-model-download-fails).

##### Per-model options

In the settings app, pick a model under Voice input, Model options, and that model's options appear below it. Options the model does not support are hidden. Changes take effect the next time voice input starts.

| Option | Values | Default | Shown for |
|---|---|---|---|
| Punctuation | Keep · Remove at sentence end · Remove all | Keep | All models |
| Transcription language | Korean · English · Auto-detect | Korean | Cohere 2.0 · Nano · Qwen3 0.6B base (the dysarthria models are Korean only) |
| Number conversion | Model default · On · Off | Model default | Models with a number conversion switch (none in the catalog today; shown for models you add yourself) |
| Use keywords | On · Off | On | Models that accept keywords (see [Voice keywords](#voice-keywords)) |

If a period at the end of every pause gets in the way, choose Remove at sentence end. Commas and points between digits (`3,000`, `1.5`) are kept. From the CLI:

```bash
unim-cli voice model option qwen3-asr-0.6b                          # current values and choices
unim-cli voice model option qwen3-asr-0.6b --punctuation strip_end  # keep · strip_end · strip_all
unim-cli voice model option cohere-transcribe-2.0 --language auto   # ko · en · auto
unim-cli voice model option qwen3-asr-0.6b --keywords off           # on · off
```

##### Voice keywords

List words that are often misheard, such as names, group names and technical terms, and the recognition model is told about them in advance. Add them in the settings app under Voice input, Voice keywords; separate several with commas. A changed list is used the next time voice input starts.

| Model | Keywords |
|---|---|
| Qwen3-ASR 0.6B, Qwen3 dysarthria, Whisper dysarthria, TinyASR | Used |
| Cohere Transcribe 2.0, 2.0 Nano | Not used (the model has no input for keywords) |

- Up to 100 keywords, 40 characters each. Whisper and TinyASR use only the first part of a long list, so put the important words first.
- Keywords are hints, so a word can still be misheard. A list of words you rarely say can make recognition slightly worse, so add only words you say often that are misheard.
- Keywords are stored in `config.json` and passed only to the recognition model on this computer.

```bash
unim-cli voice keyword add 가치이룸센터 "운영위원회, D-Bus"
unim-cli voice keyword list
unim-cli voice keyword remove D-Bus
unim-cli voice keyword clear --yes
```

###### Attribution notice for the dysarthria models

The two dysarthria models are for dictation, transcription support and research. They are not to be used alone for clinical or diagnostic purposes. The publisher (PL-HFT) requires the following notice, reproduced verbatim in Korean (an English version is in section 7 of each model card).

> [음성인식 모델 및 학습 데이터 출처 고지]
> - 사용 모델: PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF)
> - 기반 모델 및 라이선스: Qwen/Qwen3-ASR-0.6B-hf (Copyright Alibaba Qwen Team) 기반 파생 모델로 Apache License 2.0에 따라 배포됩니다.
> - 학습 데이터 출처: 본 모델은 과학기술정보통신부의 재원으로 한국지능정보사회진흥원(NIA)의 지원을 받아 구축된 AI 허브(aihub.or.kr)의 "구음장애 음성인식 데이터" 및 "자유대화 음성(일반남여)"를 활용하여 학습된 2차 저작물입니다. 원천 데이터에 대한 일체의 권리는 데이터 구축 수행기관·참여기관 및 한국지능정보사회진흥원에 있으며, 본 모델에는 원천 음성·전사 데이터가 포함되어 있지 않습니다.

> [음성인식 모델 및 학습 데이터 출처 고지]
> - 사용 모델: PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF)
> - 기반 모델 및 라이선스: openai/whisper-large-v3-turbo (Copyright (c) 2022 OpenAI) 기반 파생 모델로 MIT 라이선스에 따라 배포됩니다.
> - 학습 데이터 출처: 본 모델은 과학기술정보통신부의 재원으로 한국지능정보사회진흥원(NIA)의 지원을 받아 구축된 AI 허브(aihub.or.kr)의 "구음장애 음성인식 데이터" 및 "자유대화 음성(일반남여)"를 활용하여 학습된 2차 저작물입니다. 원천 데이터에 대한 일체의 권리는 데이터 구축 수행기관·참여기관 및 한국지능정보사회진흥원에 있으며, 본 모델에는 원천 음성·전사 데이터가 포함되어 있지 않습니다.
<!-- @endplatform -->

<!-- @platform:windows -->
##### Voice input (Windows)

Windows has the same voice input as Linux. Speech is recognized **only on this computer** and typed into the focused field; audio is never sent to the internet. Since 0.5.2 it is **installed together with UNIM** (up to 0.5.1 it was a separate installer). It is for **x64 (AMD64) Windows 10/11 only** (Windows on ARM and 32-bit Windows are not supported). Use the settings app. `unim-cli` also ships on Windows since 0.5.1 and can download models and change settings, but `voice toggle/start/stop` do not work on Windows; use the hotkey or the voice bar.

1. Install UNIM. Voice input comes with it; the voice bar and hotkey do not appear until you download a recognition model. If the separate "UNIM Voice Input" of 0.5.1 or older is installed, upgrading UNIM removes it and installs the new version in its place. Downloaded models and settings are kept. **Do not install an old `unim-voice-<version>-x64.msi` again**; it can replace new files with old ones.
2. **Restart apps that were already running** (or sign out and back in, or reboot). Apps that were running while you installed or updated UNIM keep the old input-method DLL until restarted, so they may not receive dictated text.
3. In the settings app, on the Voice Input page, press **Download…** next to a model under **Recognition model files** to download a recognition model once. It is downloaded only after you review the name, source, license and size and agree, and it is stored in `%LOCALAPPDATA%\unim\models\`. The model that fits this computer is recommended: Cohere Transcribe 2.0 (Q4_K_M, about 1.4 GB) is chosen automatically only when the computer has a dedicated (non-integrated) Vulkan graphics card; with only a CPU or integrated graphics, Qwen3-ASR 0.6B (Q8_0, about 850 MB) is used. The voice bar appears a few seconds after the download finishes. You can change the model later in the same card under "Recognition model" (the gear panel on the voice bar does not have it).

**Using it**: toggle it with the default hotkey **`Ctrl+Shift+Insert`** (works in Korean and English mode). `Esc` also stops it while listening. If another app already uses that key, change it in the Voice Input card under "Voice input toggle shortcut". A small voice bar (microphone and gear buttons) stays on screen and grows into a large bar showing the sound level and recognized text while listening. The gear button switches the microphone, microphone volume, beep and compute device right away; the small bar can be hidden with "Show the voice bar on screen". Typing or moving to another field while listening stops it (this can be changed under "When you type during voice input").

- **Dictated text is not entered into password fields**, including Chromium password fields. This is intended.
- Text is also not entered when no text field is focused, when the foreground window has changed, or when a single result is longer than 4096 characters.
- If the microphone is blocked by Windows privacy settings, the voice bar shows a notice. Click it to open the Windows microphone privacy settings and allow microphone access.
- If voice input does not work, see [Troubleshooting — Voice input (Windows)](../troubleshooting/README-en.md#15-2-windows--voice-input-does-not-work).
<!-- @endplatform -->

#### Password-field auto-protection

In password and PIN fields, AutoTypeFix **turns off automatically.** When the app reports "this field is a password" (`content_purpose`), UNIM stops both forward and reverse correction while you are in that field, and also clears any keystroke-observation buffer and undo history already accumulated. This keeps a password typed like `dkssud` from being auto-corrected into Korean and corrupted.

- It returns to normal the moment you leave the field. Any on/off state you set manually is preserved — password protection is only a temporary safety layer laid on top of it.
<!-- @platform:linux -->
- This protection works when the app reports the field as a password. Some environments do not report it (legacy XIM apps, and some Wayland compositors/web forms that do not send content-purpose), so auto-detection may fail there → see [FAQ](../faq/README-en.md) Q9.
- **Reports are wanted.** Which applications report password fields correctly, and which do not, is not yet well mapped — on Linux and Windows alike — so per-application handling is incomplete. If you find an app where correction fires inside a password field, report it with the **app name and version** on [GitHub Issues](https://github.com/from104/unim/issues) and it can be added to the handled list.
<!-- @endplatform -->
<!-- @platform:windows -->
- If you chose an English layout other than QWERTY (Dvorak, Colemak, one you made yourself and so on), password fields use it too. What you type there is never remembered or logged. If the first field you enter after starting an app is a password field, it may still use the Windows layout; click another text field once and come back. If you change the layout while you are in a password field, leave the field and come back for it to take effect.
- This protection works when the app reports the field as a password. Some apps do not report it (programs that handle input themselves, and some web forms that do not mark the field as a password), so auto-detection may fail there → see [FAQ](../faq/README-en.md) Q9.
- **Reports are wanted.** Which applications report password fields correctly, and which do not, is not yet well mapped — on Windows and Linux alike — so per-application handling is incomplete. If you find an app where correction fires inside a password field, report it with the **app name and version** on [GitHub Issues](https://github.com/from104/unim/issues) and it can be added to the handled list.
<!-- @endplatform -->

### 4.5 Auto-English-Mode

Opt-in feature for vim command mode (`Esc`), CLI slash commands (`/`), etc. Off by default.

- Enable: GUI → "Keys & Switching" page → "Auto-English-Mode" card → toggle ON.
- Trigger keys: defaults to `Escape`, `Slash`. Add virtual names like `ShiftSemicolon` (:) or `ShiftSlash` (?) if you need them.
- Behavior: in Korean mode, pressing a trigger key (1) commits the current preedit, (2) permanently switches to English mode, (3) forwards the trigger key itself to the application.

> If your toggle key collides with a trigger key, the toggle wins (its branch comes first in `press_key`). Password fields are unaffected (they force English already).

> **Trigger spelling**: write triggers as `key:<key name>` or `char:<character>` (e.g. `key:Escape`, `char:/`). The older prefix-less form (`Escape`) is still recognized, and modifier combinations such as `key:Ctrl+B` are allowed. The CLI and the settings app warn about specs they cannot parse when saving, and the daemon logs the parse failure — nothing is dropped silently.

### 4.6 Word-unit commit (composition-commit granularity)

By default, UNIM commits **per syllable** — a syllable is finalized as soon as it is complete. Set this to **word unit** instead and composition accumulates as underlined preedit through a word boundary (space, punctuation) before committing all at once. `BackSpace` during composition still steps back one jamo at a time, and this meshes more naturally with AutoTypeFix's reverse correction (4.4).

There are three values.

- **Syllable**: always commit per syllable. Most predictable.
- **Word**: accumulate per word in every target app.
- **Smart (default)**: word-unit only in apps listed in `word-mode-apps`, syllable-unit everywhere else. The default list is just `winword.exe` (Windows), so on Linux, with nothing added, this is effectively **syllable-unit with no regression**.

> **This does not apply to English input — by design.** The commit unit governs **Hangul
> composition** only. So when you mix the two, only the Hangul stretches are underlined and
> English commits the moment you type it. Uneven underlining is that, not a broken setting.
>
> The underline under Hangul shows a **composition in progress** — `ㅎ+ㅏ+ㄴ` becoming `한`.
> English has nothing to compose, since one key is already one letter, and so nothing to show.
> Underlining English too would make the application treat those letters as "not yet committed",
> which **stops autocomplete, spell check, and live search, and breaks single-letter shortcuts**
> (keys like `j` or `t` in browsers and editors). It costs a lot and gains nothing, so it is not done.

> **Legacy-input apps on Windows do not support word mode.** Apps that take input through IMM32,
> such as KakaoTalk, Hancom Hangul and Telegram, compose by syllable even when the setting is "word".
> That path handles only one composing character, so a whole word left in composition breaks the
> display or ends the composition. These apps draw the composing character themselves, so it may
> appear as an inverted block instead of an underline.

**Turning it on**

<!-- @platform:linux -->
```bash
# Global word-unit
unim-cli config set commit-unit word

# Smart + specific apps only (e.g. LibreOffice)
unim-cli config set commit-unit smart
unim-cli config set word-mode-apps "winword.exe,soffice"

unim-cli config set hanja-output-format hangul-hanja
```

In the settings GUI, pick it from the **Korean commit unit** combo on the Input Behavior page. `word-mode-apps` is edited under "Word-mode apps" on the same page or via CLI/`config.json` (exact match, case-insensitive). Example Linux app ID: LibreOffice is `soffice` — app IDs can be checked in the log when Mode share is set to Per-app.
<!-- @endplatform -->
<!-- @platform:windows -->
Pick it from the **Korean commit unit** combo on the **Input Behavior** page of the settings window (§5).

With **Smart** (the default), word-unit applies **only in MS Word (`winword.exe`)** and every other app stays syllable-unit. To add another app, put its **executable name** in the "Word-mode apps" list (exact match, in lowercase). You can find the executable name in Task Manager → **Details** tab.

`%APPDATA%\unim\config.json` is safe to edit by hand; it is picked up shortly after saving. The relevant part (`commit_unit` is `Syllable` / `Word` / `Smart`, `hanja_output_format` is `Hanja` / `HangulHanja` / `HanjaHangul`, both capitalized):

```json
{
  "engine": {
    "korean": {
      "commit_unit": "Smart",
      "hanja_output_format": "Hanja",
      "word_mode_apps": ["winword.exe"]
    }
  }
}
```
<!-- @endplatform -->

**When it doesn't apply (safety net)**

<!-- @platform:linux -->
- **Terminals** (ghostty, kitty, wezterm, alacritty, foot, gnome-terminal, konsole, xterm, etc.): preedit is fragile there, so it's always syllable-unit.
- **XIM** (legacy xterm-family apps): structurally cannot support word-unit — always syllable-unit.
- **Pure Wayland / Flatpak/Snap (ibus)**: app identification isn't available yet, so these are currently excluded (syllable-unit).
- **With moachigi (chord input) enabled**: incompatible with word-unit, so it always falls back to syllable-unit.
<!-- @endplatform -->
<!-- @platform:windows -->
- **Apps not in the "Word-mode apps" list** (while on Smart): syllable-unit. In other words, out of the box nothing but MS Word is affected.
- **Do not combine with moachigi (chord input)**: Windows does not switch to syllable-unit by itself, so set the commit unit to "syllable" when moachigi is on.
- **Apps that take input through the legacy IMM32 path** (KakaoTalk, Hancom Hangul, Telegram and others): syllable-unit even when the commit unit is "word".
<!-- @endplatform -->

> In word-unit mode, AutoTypeFix's reverse correction (Korean→English) only replaces the composition — it never touches already-committed text. In all of the excluded cases above, UNIM automatically falls back to syllable-unit, so it's safe to leave word-unit turned on without worrying about data loss.

---

### 4.7 Text snippets (abbreviations)

Register text you use often under a short abbreviation, then type the abbreviation followed by `..` to replace it with that text. For example, if `mail` holds your e-mail address, `mail..` becomes the address.

| Task | How |
|------|------|
| Add | Press `Ctrl+Shift+F8` to open the add window. Text you had selected goes into the abbreviation field. The Snippets page in the settings app works too |
| Use | `abbreviation..` — the abbreviation must follow a space, a line start or punctuation other than `_` |
| Undo | `Shift+Backspace` right after the replacement. Once you type another key it can no longer be undone |

- With no snippets registered, nothing happens. Snippets are applied before AutoTypeFix.
- They are off in password fields. Abbreviations and texts are never logged.
- An abbreviation is 2 to 32 characters: Hangul, English letters, digits and the symbols `- _ + = / : ; , ! ? @ # $ % ^ & * ~ |`. The text can have up to 255 characters and no line breaks. The trigger is 1 to 4 ASCII symbols.
- Older entries that break these rules are kept but do not expand. Select an entry marked ⚠ in the snippet list in Settings and fix it to use it again.
- Command line: `unim-cli snippet add mail "me@example.com"`, `unim-cli snippet list`, `unim-cli snippet export file.tsv`.
<!-- @platform:windows -->
- IMM32 apps (KakaoTalk, Hancom Hangul, Telegram and others) never show committed text to the input method, so UNIM remembers what you just typed. In these apps type the two dots of `..` within 0.25 seconds of each other, and do not move or press the mouse while typing the abbreviation. Texts with tabs do not expand.
- Standard legacy fields (WinForms and others) do not expand snippets. When nothing expands, what you typed stays as is.
<!-- @endplatform -->

### 4.8 Hangul on the numeric keypad (Cheonjiin, Naratgul, Sky)

Types Hangul on the numeric keypad with a phone layout. Choose a layout in the settings app under Layout, "Numeric keypad layout", to turn it on. The usual Korean layout keeps working.

The 7 8 9 keys act as the top phone row (1 2 3). On Cheonjiin, `한` is `2` `2` `7` `8` `5`. Set "Key arrangement" to "Same digit" to match the digits on a phone instead.

| Keypad key | What it does |
|------|------|
| `0`-`9` `.` `*` | The twelve keys of the layout. The picture on the settings page shows the letters on each key |
| `+` | Commits while composing, otherwise types a space. Use it to start a new letter with the same key |
| `-` | Undoes one press. When nothing is being composed, deletes the previous character |
| `/` | Switches Korean/English. In English the keypad uses the English layout below |
| `Enter` | New line |

- `Ctrl+Shift+F11` turns typing on the numeric keypad on and off. When it is off, the keypad types digits in both Korean and English. The layout you chose is kept; if you have not chosen one, Cheonjiin is turned on. "Numeric Keypad" in the tray, GNOME panel and Windows language indicator menus also turns it on and off or picks a layout. Change the shortcut under "Numeric keypad typing shortcut" in the settings app, or leave it empty for none.
- While you type, a small see-through window in the corner shows the layout. Press `Num Lock` twice quickly, or press "−" in the window, to fold it into a small button; do it again to unfold. Drag its top row, except "−", to move it. You can also press its keys. Press the layout name in the top row to choose the Hangul layout (Cheonjiin, Naratgul or Sky). To never show it, turn off "Show the layout in a small window" in the settings app.
- Keys you press on the physical keypad light up in this window, except in password fields. To turn this off, open the screen keyboard's Settings and turn off "Show keys you press on the keyboard". Set how see-through the window is with "Small window opacity" (50 to 100%) in the settings app.
<!-- @platform:linux -->
- The window comes with the screen keyboard (`unim-osk`) package. On Wayland, pressing `Num Lock` twice works only if the keyboard has a Num Lock light.
<!-- @endplatform -->
<!-- @platform:windows -->
- On Windows the window shows whenever NumLock is on in a mode where the keypad types letters, even outside text fields.
<!-- @endplatform -->
- Works only while NumLock is on. In password fields the keypad types digits.
- While Hanja or symbol candidates are open, digits pick a candidate, `0` goes to the next page and `/` cancels.
- Set a time under "New letter after a pause" to make the same key start a new letter after that pause.
- AutoTypeFix does not change text typed on the numeric keypad.
<!-- @platform:windows -->
- In apps that cannot compose two syllables at once, such as KakaoTalk and consoles, consonants that fit as a final come first.
<!-- @endplatform -->

#### English on the numeric keypad

While typing on the numeric keypad is on, the keypad becomes a phone keypad in English mode. There is nothing else to turn on. To type digits, turn keypad typing off (`Ctrl+Shift+F11`) or use the number row.

| Keypad key (same position) | What it does |
|------|------|
| `8` `9` `4` `5` `6` `1` `2` `3` | abc, def, ghi, jkl, mno, pqrs, tuv, wxyz. Press again for the next letter; the key's digit comes last |
| `7` | `'` `-` `@` `/` `:` `_` `"` `(` `)` and the digit |
| `.` | `.` `,` `?` `!` |
| `0` | Space. Press again for the digit 0 |
| `*` | Switches the case of the letter you are typing. With Caps Lock on, letters start in upper case |
| `+` | Commits the letter you are typing. Use it to type another letter from the same key ("cab"). With no letter pending, types a space |
| `-` | Deletes the letter you are typing, or the previous character |
| `/` | Switches Korean/English |

"hello" is `4` `4` `9` `9` `5` `5` `5` `+` `5` `5` `5` `6` `6` `6`. Key arrangement, "New letter after a pause" and the small layout window are shared with Hangul.

---

## 5. Settings GUI Tour

**`unim-settings`** (Slint, a single codebase shared by Linux and Windows) is the one entry point for settings. That means the pages below (eleven in builds with voice input, ten otherwise) are **identical on both operating systems** — only the way you open the window differs.

<!-- @platform:linux -->
**🐧 Opening it on Linux** — the "UNIM Settings" app-menu item, the first-run wizard, and the tray menu all launch this same executable. You can also start it from a terminal.

```bash
unim-settings &
```

> **About the legacy GTK dialog**: the old GTK4+libadwaita settings window (`unim-settings-gtk`) was removed in 0.5.0 — `unim-settings` above is the only settings app. The Qt dialog (`unim-gui-qt`) has already been retired; the tray icon is now owned by `unim-indicator`, and the hanja/special-char/emoji popups are owned by `unim-popup-service`, each running as its own process (see §2.5).
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Opening it on Windows** — three ways, whichever suits you.

| Route | Steps |
|-------|-------|
| **A. Language bar** (recommended) | **Right-click** the `한` / `A` indicator near the clock → **Settings** |
| **B. Start menu** | Start menu → **UNIM** folder → **UNIM Settings** |
| **C. Windows language settings** | Settings → Time & language → Language & region → Korean → keyboard options → UNIM |

> ⚠️ Left-clicking the language bar **toggles Korean/English**. Settings is on **right-click → Settings**.
>
> To launch it directly: `C:\Program Files\UNIM\unim-settings.exe`.

> **There is no Save button**: changes apply and are written to disk immediately. Just close the window when you're done.
>
> **One exception — if you are in the middle of composing a syllable when you switch layouts**: the new layout applies **after the current composition ends** (not one syllable but until the underline disappears — up to the word boundary in word-commit mode). This is deliberate, so the switch never breaks the character you are typing. To see the change right away, end the composition with Space or `Esc` first.
>
> The **[Help]** button at the bottom of the sidebar opens this manual in your default browser. The **[About]** button next to it shows the app version.
<!-- @endplatform -->

Typing in "Search settings" at the top right shows the matching items from all settings pages, whichever page is open. Titles and descriptions are matched. The word lists of Suppressed Words, Auto-correction Dictionary and Hanja User Dictionary are not searched. Clearing the search returns to the page you were on.

Eleven pages (left-hand navigation; "Voice Input" appears only in builds that support voice input):

### 5.1 Page 1 — Layout

<!-- screenshot: settings-layout -->

| Card | Widget | Note |
|------|------|---------|
| **Layout** | Korean layout / English layout | e.g. `ko_2bulstd` (Dubeolsik standard) — see §7.1. The sun-arae layout carries a "recommended" badge |
| **Layout** | Groups in the Korean layout list | Layouts are sorted into Dubeolsik / Sebeolsik / Sebeolsik galma / Sebeolsik moachigi by themselves. Click a group title or use ← and → to fold it. Layouts you added are marked "Mine" |
| **Layout** | Edit | Opens the chosen Korean or English layout in Keymap Studio. Built-in layouts cannot be changed, so you get a copy. Once saved, it shows up in the list right away |
| **Layout** | Add a layout from a file | Pick a layout file (`.json`) that you downloaded or exported from Keymap Studio, and it appears in the list for its language right away. If a layout with the same name exists, you are asked before it is replaced |
| **Layout options** | Per-layout rule set | Shown only when the selected layout has options. Layout-specific dynamic options (e.g. Sebeolsik 390's "sun-arae batchim") appear here |
| **Splitting double consonants** | Lone double consonant: follow layout / on / off | When only a double consonant made by tapping the same consonant twice is being composed, Space commits two single consonants (ㄱㄱ). Shown only for layouts with double-initial rules (Sebeolsik, 2-set no-shift). The default "follow layout" uses the layout's value (off in every built-in layout) |
| **Numeric keypad layout** | Type letters on the numeric keypad / Key arrangement / New letter after a pause / Show the layout in a small window | Types Hangul on the numeric keypad with Cheonjiin, Naratgul or Sky, and English with phone-style multi-tap (§4.8). Off by default |
| **Moachigi (chord input)** | Enable moachigi / Bidirectional jamo combine / chord-window slider | Shown only for layouts that support moachigi |

### 5.2 Page 2 — Input Behavior

<!-- screenshot: settings-input -->

| Card | Widget | Note |
|------|------|---------|
| **Input behavior** | Korean commit unit | `Syllable` / `Word` / `Smart` — see [4.6](#46-word-unit-commit-composition-commit-granularity) |
|  | Hanja output format | `漢字`/`한자(漢字)`/`漢字(한자)` — applies to both single-syllable and word conversion, see [4.2](#42-hanja-conversion) |
|  | Word-mode apps | Apps that compose by word when "Korean commit unit" is Smart (comma-separated, exact match). Default `winword.exe` — see [4.6](#46-word-unit-commit-composition-commit-granularity) |
|  | Initial mode | Korean or English when the daemon starts |
|  | Mode share | `Share globally` (default) / `Separate per app` — see [4.1](#41-koreanenglish-mode-toggle) |

### 5.3 Page 3 — Keys & Switching

<!-- screenshot: settings-keys -->

| Card | Widget | Note |
|------|------|---------|
| **Key settings** | Korean/English toggle key / Hanja conversion key | — |
| **Auto-English-Mode** | Enable switch + trigger keys | Off by default — see [4.5](#45-auto-english-mode) |
| **Per-app forced mode** | Per-app rules | Add rules so specific apps (substring of the window/client name on Linux, of the executable name on Windows) always start in a given mode. Most useful when Mode share = Separate per app |

### 5.4 Page 4 — Accessibility

<!-- screenshot: settings-accessibility -->

| Card | Widget | Note |
|------|------|---------|
| **Accessibility** | One-click presets ("One-hand use" / "Relaxed timing") + individual switches | See below |

> **Accessibility presets**: "One-hand use" applies the Sebeolsik-noshift layout + a non-modifier toggle key + moachigi off + auto-repeat suppression, all at once. "Relaxed timing" applies auto-repeat suppression + a wider typo-correction detection window + (on layouts that support it) a wider moachigi chord window. Either preset can still be fine-tuned afterward with the individual switches.
>

<!-- @platform:linux -->
> **Suppress Composition Key Auto-repeat (accessibility)**: When you hold a key down, the OS re-fires it rapidly (auto-repeat); enabling this option makes the daemon ignore those repeats. It is meant for users with motor disabilities who tend to hold keys too long (e.g. tremor), and it is **now enforced by the daemon on both Windows and Linux** (Linux enforcement was previously missing; fixed in v0.4.0). Suppression applies to the **Korean/English toggle key and character keys in Korean mode**; repeats of editing keys (Backspace, arrows) and direct English typing are left alone. Wayland, Qt5/6, and the GNOME extension detect repeats precisely; the GTK3/4, XIM, and ibus-compatible paths approximate with an 80 ms time window, so the first repeat may slip through and, if your system key-repeat interval is set longer than 80 ms, repeats may not be filtered (in either case it errs toward suppressing less, fail-safe). The default is off; you can also enable it with `unim-cli config set ignore-key-repeat true`. GNOME extension users: applies after re-login.
>
> **Emoji input** has no separate switch — it shares the hanja-popup path and is always on; on Linux you can also register a desktop shortcut for it (there is no default one) — see the [keyboard shortcuts guide](../keyboard-shortcuts/README-en.md#emoji-popup-shortcut-register-it-yourself).
>
> **GNOME-extension-only settings** (whether the panel indicator is shown, the manual conversion shortcuts, etc.) live in `gnome-extensions prefs unim-gnome@from104.github.io`, not in this app — see the [keyboard shortcuts guide's GNOME section](../keyboard-shortcuts/README-en.md).
<!-- @endplatform -->
<!-- @platform:windows -->
> **Suppress Composition Key Auto-repeat (accessibility)**: When you hold a key down, the OS re-fires it rapidly (auto-repeat); enabling this option makes the input method ignore those repeats. It is meant for users with motor disabilities who tend to hold keys too long (e.g. tremor), and it works **the same way as on Linux**. Suppression applies to the **Korean/English toggle key and character keys in Korean mode**; repeats of editing keys (Backspace, arrows) and direct English typing are left alone. The default is off.
>
> **Emoji input** has no separate switch — it shares the hanja-popup path and is always on. Press the **Hanja key (or F9)** while you are not composing, nothing is selected, and the cursor does not touch a Hangul word, and the emoji popup appears (in the other cases hanja conversion takes priority — see [4.2](#42-hanja-conversion)). The same key thus serves three purposes depending on context: **hanja, special characters, and emoji**.
<!-- @endplatform -->

### 5.5 Page 5 — Typo Correction

<!-- screenshot: settings-typefix -->

| Group | Widget | Note |
|------|------|------|
| **Enable** | Enable AutoTypeFix | Master switch. OFF stops both forward and reverse |
| **Enable** | Model correction | OFF uses rule correction, based on an English dictionary and syllable counts. "Correction strength" below only affects rule correction |
| **Enable** | Type without the Korean/English key | Off by default — see 4.4 |
| **Correction strength** | Conservative / Standard / Aggressive presets | Tunes thresholds, minimum word length, and detection window all at once. The "Advanced settings" section below still lets you fine-tune individual values |
| **Direction** | Enable forward / Enable reverse | Each can be toggled independently — see 4.4 |
| **Toggle hotkeys** | Master on/off, Forward on/off, Reverse on/off (three fields, one group) | Toggle instantly with the assigned key. Leave empty to disable. Modifier combos like `Shift+F9` are allowed — see 4.4 |
| **Advanced settings** (collapsible) | Korean-syllable threshold (1–6, default 2) / English minimum word length (2–8, default 3) / forward & reverse detection windows (ms) / Tentative expiry (hours) / Observation timeout (sec) — all sliders | The "Correction strength" presets above cover most cases |
| **Options** (inside Advanced) | Skip English words / Skip complete syllables / Personal learning / Auto-correction dictionary only | — |
| — | Restore defaults | Resets AutoTypeFix settings to their initial values (undo within 5 seconds) |

### 5.6 Page 6 — Suppressed Words

<!-- screenshot: settings-blacklist -->

A single list shows **Tentative**, **Confirmed**, and **Inactive** suppressions together (distinguished by a status badge, unlike the old GTK dialog's three separate sections). Select an entry and choose **Confirm** (promotes to Confirmed) or **Delete**; **Clear all** empties the whole list (undo within 5 seconds).

> Even if the daemon updates the file, the GUI refreshes immediately. No manual reload needed.

### 5.7 Page 7 — Auto-correction Dictionary (reverse whitelist)

<!-- screenshot: settings-userdict -->

Enter a **word** and an optional **note**, then **Add**, to register an English ↔ Korean-jamo-sequence mapping. E.g. `wave` ↔ `ㅈㅁㅍㄷ`. Select an entry below and **Delete** to remove it. Reverse correction prefers auto-correction dictionary entries.

### 5.8 Page 8 — Hanja User Dictionary

<!-- screenshot: settings-hanja-userdict -->

The dictionary used for hanja conversion (§4.2 "Hanja User Dictionary"). It is the eighth item in the sidebar, right after "Auto-correction Dictionary". Type the hangul, hanja and an optional meaning and press Enter to add; while you type, anything that breaks the rules is explained under the field. Click a row to load it into the form and edit it; **Delete selected** can be undone for 5 seconds. If the file is unreadable, the list is replaced by the error and its path, and only "Archive and start fresh" is available. Changes made with `unim-cli` show up in the list within a few seconds.

---

### 5.9 Page 9 — Notifications (situation toasts)

Short 1-2 second notifications for **input-method situations that are easy to miss**, such as auto-fix firing or the Korean/English toggle being blocked in a password field. They never take focus, disappear on their own and are not kept in the notification list (GNOME).

| Item | Description |
|------|-------------|
| Enable situation notifications | Master switch (on by default). When off, none of the events below produce a notification |
| Display duration | 500-5000 ms (default 2000). **Not applied to GNOME notification banners** (GNOME shows them for a time set by the shell) |
| Notification language | `Auto` (decided from the locale variables `LC_ALL` > `LC_MESSAGES` > `LANG`) / `Korean` / `English`. The variables may be empty depending on the session, so choosing explicitly is more reliable |
| Position | Windows only - the screen corner for the toast (default bottom-right) |
| Show text before/after correction | **Off** by default (only "Auto-fixed" is shown). When on, `{before} → {after}` and the word are shown |
| Notification events | Auto-fixed, auto-fix skipped, temporary exclusion learned, entered password field, left password field, language toggle blocked, mode changed, auto-fix turned on/off, feature results (GNOME extension). The first seven (except left password field and mode changed) are on by default |

> ⚠️ **Turn on "Show text before/after correction" with care.** Where password fields cannot be detected, such as XIM, part of a password may appear on the notification, in the notification server and on the lock screen. In fields that are detected as password fields, no notification containing typed text is ever created, regardless of this switch.
>
> **The "entered password field" notification is shown once per field** and again after 10 minutes. In apps where one window is one input field (browsers), moving to another site's password field in the same window within 10 minutes of the first notification is not announced.

The CLI works too: `unim-cli config set notify-enabled false`, `notify-duration-ms`, `notify-language`, `notify-show-text`, `notify-corner`, `notify-events` (comma-separated).

### 5.10 Page 10 — Snippets

<!-- screenshot: settings-snippets -->

Add, edit and delete abbreviations and their texts (§4.7). You can search, sort by column, and import or export a file. The on/off switch, the trigger (default `..`), the add and undo shortcuts and the apps where snippets stay off are set here too.

### 5.11 Page 11 — Voice Input

<!-- screenshot: settings-voice -->

The last page; it appears in the sidebar only in builds that support voice input. Download and pick the recognition model files in the "Voice Input" card. Shortcuts and usage are under "Voice input toggle hotkey (Linux)" and "Voice input (Windows)" in [4.4](#44-autotypefix).

<!-- @platform:windows -->

## 5.12 Keyboard-layout tools (Keymap Studio / Typing Practice)

**🪟 Included in the Windows installer (MSI) since 0.5.1.** Open **UNIM Keymap Studio** (view and edit layouts) and **UNIM Typing Practice** from the Start menu. Screens and features match the Linux versions (the Linux section below applies as written).

- Layouts saved by Keymap Studio go to `%APPDATA%\unim\layouts\` and are chosen on the Layout page of the settings window. The import and export dialogs open in your Documents folder.
- Typing Practice uses the layout named in the UNIM config file (there is no daemon on Windows). Corpus files are picked with the standard Windows open dialog.

<!-- @endplatform -->

<!-- @platform:linux -->
## 5.12 Keyboard-layout tools (Keymap Studio / Typing Practice)

Separate from the settings GUI, two companion tools ship with UNIM for viewing, editing,
and practicing layouts. Each registers in the app list with its own icon
(`io.github.from104.unim.KeymapStudio`, `io.github.from104.unim.TypingPractice`).

```bash
unim-keymap-studio &      # view / edit layouts
unim-typing-practice &    # typing practice
```

### 5.12.1 unim-keymap-studio — view / edit layouts

<!-- screenshot: keymap-studio -->

See which jamo/characters each key produces for Korean/English layouts, and build your own.

- **Three-stage header dropdown**: narrow down by "language > source > layout". E.g. Korean >
  User > `my_3bul_variant`.
- **Five tabs**: Basic (metadata) · Keymap (per-key mapping grid) · Combos (jamo-combination
  rules) · Extended (rule_set toggles) · Try typing (below). The **Combos** and **Extended** tabs appear **only for
  Korean layouts** (English layouts have no jamo-combination concept).
- **Try typing**: type with your edits right away, without saving. Use your keyboard or press the keys on
  screen; the layout and the Korean/English state your system uses do not change. Keys are read by their
  QWERTY position. Rule sets and lone double-consonant
  unpacking follow what the layout stores, not your settings, and symbols a Korean layout leaves out come
  from QWERTY. Chord layouts get a "Type chords" switch.
  AutoTypeFix, Hanja conversion and snippets do not work here.
- **Header-right buttons**: [Help] (F1) · [Settings] · [Menu]. The version is under [Menu] → "About".
- **Save policy**: built-in layouts are read-only, so only "Save As" is offered. User layouts
  support both "Save" and "Save As". A new user layout is written as JSON under
  `~/.config/unim/layouts/`, which the daemon auto-scans so it shows up in the settings GUI's
  layout list.
  If you edit one of those JSON files by hand, the change is picked up the next time you type (UNIM checks the layout
  folder at most once a second).

#### Shortcuts

| Key | Action |
| --- | ------ |
| F1 | Help |
| Ctrl + N | New layout |
| Ctrl + D | Duplicate current layout |
| Ctrl + S | Save (user layouts) |
| Ctrl + Shift + S | Save As |
| Ctrl + E | Export |
| Ctrl + I | Import |
| Ctrl + 1 / 2 / 3 / 4 / 5 | Switch tab (Basic / Keymap / Combos / Extended / Try typing) |

### 5.12.2 unim-typing-practice — typing practice

<!-- screenshot: typing-practice -->

Practice typing with the currently **active layout** (the one the daemon uses). It auto-reloads
when you switch layouts.

- **Metrics**: WPM (words per minute), CPM (characters per minute), accuracy, and a **typo
  heatmap** that colors the on-screen keyboard to show which keys you mistype most.
- **Practice material**: built-in words/sentences, plus import from a file (Ctrl+O) or the
  clipboard (Ctrl+Shift+V).
- Shares the **same five-row keyboard widget** as Keymap Studio, so the layout looks consistent.
- The version is under [Menu] → "About" in the header.

#### Shortcuts

| Key | Action |
| --- | ------ |
| F1 | Help |
| Ctrl + R | Restart |
| Ctrl + Shift + C | Copy results |
| Ctrl + 1 | Practice view |
| Ctrl + 2 | Results view |
| Ctrl + O | Import material from file |
| Ctrl + Shift + V | Import material from clipboard |
<!-- @endplatform -->

---

## 5.13 Screen Keyboard

An on-screen keyboard that types into the app you are using. Open **UNIM Screen Keyboard** from the app list, with [Open] on the Accessibility page of the settings app, or with "On-Screen Keyboard" in the tray or GNOME menu. The command is `unim-osk` (`--show`, `--hide`, `--toggle`); `Ctrl+Shift+F12` opens and closes it. Change that shortcut under "Screen keyboard shortcut" in the settings app, or with `unim-cli config set screen-keyboard-keys "Super+F10"`; leave it empty for none.

It sends **keys**, not characters, so Korean composition, Hanja, AutoTypeFix and snippets work exactly as on a physical keyboard. The keys show your current layout, and the app you are typing in stays active.

- **Layout**: pick full, compact, one-hand or number pad at the top. On the last two, press "Layout" to step through them. Sebeolsik keys are coloured by initial, vowel and final.
- **Keys you press**: while the screen keyboard is open, keys pressed on your physical keyboard light up in the same place. Only keys that reach UNIM are shown, and none in password fields. UNIM cannot recognize a password prompt in a terminal, such as the one from `sudo`, so if someone can see your screen, turn off "Show keys you press on the keyboard" under Settings.
- **Shift, Ctrl, Alt**: press once for the next key only, twice to lock until pressed again. For dragging or games that need a key held down, use "Keep held". Held keys are released by themselves after a set time.
- **View only**: shows the layout without sending keys. "See-through" and "Click-through" let you keep it over another window. Opening the screen keyboard again turns click-through off.
- **Ways to press** (under Settings): dwell click, type on press instead of release, minimum press time, ignore repeated presses, scanning with one or two switches, gamepad buttons as switches.
- **Looks**: key size, text size, opacity (50 to 100%), light, dark or high contrast, reduced motion, sound or flash on press.

Good to know:

- If it overlaps the voice bar, move either one. Press "Move" for the next position, or drag "Move" or any part of the toolbar without a button to put the screen keyboard anywhere.
- It is not available on the login and lock screens. Use the operating system's own on-screen keyboard there.
- The screen keyboard cannot tell whether a field is a password field. If someone can see your screen, turn off "Highlight pressed keys".
<!-- @platform:linux -->
- On GNOME Wayland the UNIM GNOME extension must be enabled. On KDE only a `unim-osk` installed from the package may send keys.
- In a Wayland session the window needs XWayland. GNOME and KDE include it; on Sway, labwc and others keep XWayland enabled.
- "Open in text fields" works only in apps that type through UNIM.
<!-- @endplatform -->
<!-- @platform:windows -->
- Keys do not reach apps running as administrator. The screen keyboard tells you when that happens. Keys you press in those apps do not light up either.
- In apps whose text UNIM cannot read, such as Command Prompt, terminals and KakaoTalk, snippets typed on the screen keyboard do not expand, because a moving pointer may mean the cursor has moved. Use a physical keyboard there.
- "Open in text fields" is not available on Windows.
<!-- @endplatform -->

---

## 6. Key cheat sheet

<!-- @platform:linux -->
**🐧 Linux**

| Situation | Key | Result |
|------|----|------|
| Anywhere | Hangul (or right Alt) | Toggle mode |
| Korean mode, after typed jamos | Hanja (F9) | Hanja popup (word being typed) |
| Not composing, a Hangul word selected | Hanja (F9) | Hanja popup for the selected word (§4.2) |
| Not composing, nothing selected, cursor touches a Hangul word | Hanja (F9) | Hanja popup for the word at the cursor (§4.2) |
| Hanja popup (word at the cursor) | Hanja (F9) | Next candidate — emoji popup after the last one (§4.2) |
| Hanja popup (word being typed) | Hanja (F9) | Shrink from the front to a shorter word (§4.2) |
| Hanja popup | 1–9 | Direct select |
| Hanja popup | Arrows | Move focus |
| Hanja popup | `←`/`→` or PageUp/PageDown | Page navigation (wrap-around) |
| Hanja popup | Mouse ◀ / ▶ | Page navigation (wrap-around, hidden on single page) |
| Hanja popup | Right-click on a candidate | Toggle ★ bookmark (see §4.2) |
| Hanja popup | Enter | Commit focused |
| Hanja popup | ESC | Cancel |
| Hanja popup | `.` | 9 ↔ 81 grid toggle (single-character candidates only) |
| Hanja popup | Space | Bookmark ☆/★ (un-bookmark flashes destination cell 140 ms) |
| Korean mode, lone consonant | Hanja (F9) | Special-char popup |
| Otherwise not composing (cursor does not touch a Hangul word) | Hanja (F9) | Emoji popup (§4.2) |
| Composing | BackSpace | Delete last jamo |
| After unwanted forward correction | BS + Hangul | Trigger Tentative learning |
| With Auto-English on | `Esc` or `/` | Force English + pass key |
<!-- @endplatform -->
<!-- @platform:windows -->
**🪟 Windows**

| Situation | Key | Result |
|------|----|------|
| Anywhere | Hangul (or right Alt) | Toggle mode |
| Korean mode, after typed jamos | Hanja (F9) | Hanja popup (word being typed) |
| Not composing, a Hangul word selected | Hanja (F9) | Hanja popup for the selected word (§4.2) |
| Not composing, nothing selected, cursor touches a Hangul word | Hanja (F9) | Hanja popup for the word at the cursor (§4.2) |
| Hanja popup (word at the cursor) | Hanja (F9) | Next candidate — emoji popup after the last one (§4.2) |
| Hanja popup (word being typed) | Hanja (F9) | Shrink from the front to a shorter word (§4.2) |
| Korean mode, lone consonant | Hanja (F9) | Special-char popup |
| Otherwise not composing (cursor does not touch a Hangul word) | Hanja (F9) | Emoji popup (§4.2) |
| Hanja popup | 1–9 | Direct select |
| Hanja popup | Arrows | Move focus |
| Hanja popup | `←`/`→` or PageUp/PageDown | Page navigation (wrap-around) |
| Hanja popup | Mouse ◀ / ▶ | Page navigation (wrap-around, hidden on single page) |
| Hanja popup | Mouse left-click (a candidate cell) | Select that candidate |
| Hanja popup | Mouse left-click (outside the popup) | Dismiss — the click passes through to the window below |
| Hanja popup | **Mouse right-click** | **No action** (deliberate — it neither dismisses the popup nor commits a candidate) |
| Hanja popup | Enter | Commit focused |
| Hanja popup | ESC | Cancel |
| Hanja popup | `.` | 9 ↔ 81 grid toggle (single-character candidates only) |
| Hanja popup | Space | Bookmark ☆/★ (un-bookmark flashes destination cell 140 ms) |
| Composing | BackSpace | Delete last jamo |
| After unwanted forward correction | BS + Hangul | Trigger Tentative learning |
| With Auto-English on | `Esc` or `/` | Force English + pass key |
<!-- @endplatform -->

---

<!-- @platform:windows -->
## 7. Changing settings by hand

The **settings window (§5)** is the supported way to change settings. On the command line you can use `unim-cli config set` (included in the installer since 0.5.1), and editing the config file directly works too.

### 7.1 Supported layouts

Pick one on the **Layout** page of the settings window.

- Korean: Dubeolsik standard (`ko_2bulstd`), Dubeolsik no-shift (`ko_2bul_noshift`), Sebeolsik 390, Sebeolsik 391, Sebeolsik no-shift, Ahnmatae, 3-P3, 3-P2, Sin-Sebeolsik P2, 3-87, 3-89, Ahn Jong-hyeok No-shift, 3-95 (Kim Chang-yong), 3-2011, 3-2012, Hangul Munhwawon 314, 3-2014, 3-2015, 3-2015M, 3-2015P, 3-18Na, Sin-Sebeolsik 1995, Sin-Sebeolsik 2003, Sin-Sebeolsik 2012, Sin-Sebeolsik 2015
- English: QWERTY, Dvorak, Colemak, Colemak-DH, Workman

### 7.2 Editing the config file

Open `%APPDATA%\unim\config.json` in Notepad or any text editor. Pasting `%APPDATA%\unim` into the Explorer address bar takes you straight to the folder.

```powershell
# Open the settings folder in Explorer
explorer "$env:APPDATA\unim"

# Or open the file directly in Notepad
notepad "$env:APPDATA\unim\config.json"
```

Saving is enough — the change **is picked up shortly afterwards**, with no reboot and no restarting the input method.

> ⚠️ The file is JSON: keep every `"key": value` pair inside the braces, put commas between pairs (but not after the last one), and keep a copy of the file before you edit it. If the file becomes unparseable, UNIM falls back to its default settings. Settings files from 0.5.1 or earlier (`config.yaml`) are converted to `config.json` once on first start; the old file is left in place.
<!-- @endplatform -->

<!-- @platform:linux -->
## 7. CLI usage (`unim-cli`)

Converts between Korean text and keystrokes, and manages settings, layouts, word lists and snippets. `unim-cli --help` lists the commands and `unim-cli <command> --help` explains one.

### 7.1 Conversion filter

```bash
echo "dkssudgktpdy" | unim-cli                # English → Korean (default)
echo "안녕하세요"   | unim-cli -d              # Korean → English
echo "ekswn"       | unim-cli -k 2bul         # Dubeolsik (default)
echo "j;ax"        | unim-cli -k 390          # Sebeolsik 390
unim-cli -o out.txt input.txt                 # File I/O (both may be the same file)
unim-cli convert --text dkssud                # Convert the given text
```

Supported layouts:
- Korean: `2bul`, `390`, `391`, `noshift` (Sebeolsik no-shift), `anmatae` (Ahnmatae). For any other built-in or user layout, give its name (e.g. `-k ko_3bul_p3`); `unim-cli layout list` shows the names
- English: `qwerty`, `dvorak`, `colemak`, `colemak_dh`, `workman`

### 7.2 Settings management

```bash
# Show every setting, or just one
unim-cli config show
unim-cli config get korean-layout

# List keys and accepted values, put a setting back to its default
unim-cli config keys
unim-cli config unset auto-typefix

# Set a value — key names take kebab-case (hyphens) only
unim-cli config set auto-typefix true
unim-cli config set auto-typefix-tentative-expiry-hours 6
unim-cli config set auto-english true

# Korean commit unit (syllable/word/smart) — see 4.6
unim-cli config set commit-unit word

# Hanja output format — see 4.2
unim-cli config set hanja-output-format hangul-hanja

# Numeric keypad layout (off, ko_pad_cheonjiin, ko_pad_naratgul, ko_pad_sky) — see 4.8
unim-cli config set korean-keypad-layout ko_pad_cheonjiin

# AutoTypeFix toggle hotkeys (comma-separated; modifier combos allowed) — see 4.4
unim-cli config set auto-typefix-toggle-keys "Shift+F8"
unim-cli config set auto-typefix-forward-toggle-keys F10
unim-cli config set auto-typefix-reverse-toggle-keys F11

# Layout profile management
unim-cli layout list                    # built-in + user profiles
unim-cli layout describe ko_3bul390     # profile details
unim-cli layout validate my.json        # validate a custom layout
```

> `unim-cli config reset` resets every setting. It asks first and keeps the current file as `config.json.backup-…`.
>
> Setting changes apply to the daemon immediately. config.json ↔ `unim-cli` ↔ the settings GUI (`unim-settings`) are kept in sync at all three points by design.

### 7.3 Scripts and AI agents

Add `--json` to any command to get exactly one JSON object on standard output.

```bash
unim-cli config keys --json                       # accepted values and default of every key
unim-cli config set auto-typefix false --json
# {"ok":true,"data":{"key":"auto-typefix","value":false,"changed":[…]},"warnings":[]}
unim-cli config set auto-typefx true --json       # ok is false on failure
# {"ok":false,"error":{"code":"unknown_key","message":"…","hint":"…"},"warnings":[]}
```

- Exit codes: 0 success, 1 failure, 2 wrong usage. If any of several items fails, the exit code is 1
- Decide by `error.code`. `message` is for people and depends on the language
- Commands that delete or reset need `-y` when not run in a terminal
- Several commands may run at the same time without losing each other's changes
<!-- @endplatform -->

---

## 8. Config files / backup

<!-- @platform:linux -->
| File | Purpose | Back up? |
|------|------|----------|
| `~/.config/unim/config.json` | General settings | YES |
| `~/.config/unim/typefix-blacklist.json` | Learned suppressions | YES |
| `~/.config/unim/typefix-userdict.json` | Reverse auto-correction dict | YES |
| `~/.config/unim/hanja-userdict.json` | Hanja user dictionary (your own hangul→hanja entries) | YES |
| `~/.config/unim/layouts/*.json` | Custom layouts | YES |
| `~/.config/unim/snippets.toml` | Snippets | YES |
| `~/.local/share/unim/hanja-bookmarks.json` | Hanja bookmarks | YES |
| `~/.config/unim/emoji-recent.json` | Recently used emoji | Optional |
| `~/.config/unim/osk.json`, `osk-pad.json` | Screen keyboard settings, keypad window position | Optional |
| `~/.unim-errors.log` | Debug log (`UNIM_DEVELOP=1`) | NO |

```bash
tar -czf unim-backup-$(date +%F).tar.gz -C ~/.config unim
cp ~/.local/share/unim/hanja-bookmarks.json .   # if you have Hanja bookmarks
tar -xzf unim-backup-2026-04-26.tar.gz -C ~/.config
mkdir -p ~/.local/share/unim && cp hanja-bookmarks.json ~/.local/share/unim/
systemctl --user restart unim-daemon
```
<!-- @endplatform -->

<!-- @platform:windows -->
Everything lives under **`%APPDATA%\unim\`** — usually `C:\Users\<you>\AppData\Roaming\unim\`. `AppData` is a hidden folder, so pasting `%APPDATA%\unim` into the Explorer address bar is the quickest way there.

| File | Purpose | Back up? |
|------|------|----------|
| `config.json` | General settings (layout, mode, type correction, …) | YES |
| `typefix-blacklist.json` | Learned suppressions | YES |
| `typefix-userdict.json` | Reverse auto-correction dictionary | YES |
| `hanja-userdict.json` | Hanja user dictionary (your own hangul→hanja entries) | YES |
| `layouts\*.json` | Custom layouts | YES |
| `snippets.toml` | Snippets | YES |
| `hanja-bookmarks.json` | Hanja bookmarks | YES |
| `emoji-recent.json` | Recently used emoji | Optional |
| `osk.json`, `osk-pad.json` | Screen keyboard settings, keypad window position | Optional |

```powershell
# Back up everything to a dated zip on your Desktop
Compress-Archive -Path "$env:APPDATA\unim" `
  -DestinationPath "$env:USERPROFILE\Desktop\unim-backup-$(Get-Date -Format yyyy-MM-dd).zip"

# Restore — overwrites the existing files
Expand-Archive -Path "$env:USERPROFILE\Desktop\unim-backup-2026-07-27.zip" `
  -DestinationPath $env:APPDATA -Force
```

> **Log out and back in** after a restore to be certain everything took effect. Individual file edits are picked up automatically, but a bulk restore is safer with a fresh login.

> **Uninstalling UNIM leaves this folder behind.** To wipe your settings completely, delete `%APPDATA%\unim` after uninstalling. Conversely, leaving it in place means a reinstall picks your settings right back up.
<!-- @endplatform -->

---

## 9. Next steps

- Something off → [troubleshooting](../troubleshooting/README-en.md)
- Compare with other IMEs / migration → [FAQ](../faq/README-en.md)
- Per-release changes → [changelog](../../CHANGELOG-en.md)
- Want to contribute → [`.github/CONTRIBUTING.md`](../../../.github/CONTRIBUTING.md)
- Behavior spec → [`docs/dev/architecture/IME_BEHAVIOR.md`](../../dev/architecture/IME_BEHAVIOR.md), [`POPUP_SPEC.md`](../../dev/specs/POPUP_SPEC.md)

---

Doc version: 0.5.3 / 2027-01-01 / License: same as the project.
