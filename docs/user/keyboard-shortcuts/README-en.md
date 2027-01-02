# Keyboard Shortcuts Guide

<!-- @platform:linux -->
**🐧 Linux**

UNIM shortcuts are captured by different actors depending on your desktop / compositor environment. This document explains how to enable them on each environment.
<!-- @endplatform -->
<!-- @platform:windows -->
**🪟 Windows**

On Windows, UNIM runs as a **TSF** (Text Services Framework — the standard Windows mechanism for plugging an input method into applications) input method. There is no step for registering a desktop-wide shortcut the way Linux compositors require (the exceptions are the voice input and screen keyboard shortcuts, which you can change in the settings app). Instead UNIM intercepts keys **inside the application you are typing in**, or you drive it from the language bar in the taskbar. This document covers only the parts that **differ on Windows**.

Keys handled by the input engine itself — popup navigation, commit, cancel, backspace during composition — are **identical to Linux**. See [user manual §6 Key cheat sheet](../user-guide/README-en.md#6-key-cheat-sheet) for that list.
<!-- @endplatform -->

> Korean original: [`README.md`](README.md)

---

## Screen keyboard and numeric keypad shortcuts

| Shortcut | Action | Where to change it |
|----------|--------|--------------------|
| `Ctrl+Shift+F12` | Show or hide the screen keyboard | Screen keyboard shortcut in the settings app, `unim-cli config set screen-keyboard-keys` |
| `Ctrl+Shift+F11` | Turn typing with the numeric keypad (Korean and English) on or off; with no layout chosen it starts with Cheonjiin | Numeric keypad typing shortcut in the settings app, `unim-cli config set keypad-keys` |

When an app uses the same keys, UNIM gets them first. If they clash, choose another combination or clear the field; a cleared shortcut goes to the app. See the user guide, [§5.13](../user-guide/README-en.md#513-screen-keyboard) and [§4.8](../user-guide/README-en.md#48-hangul-on-the-numeric-keypad-cheonjiin-naratgul-sky).

---

<!-- @platform:linux -->
## GNOME only — manual conversion shortcuts (on by default)

On GNOME Shell (`unim-gnome-extension`), the three shortcuts below are **on by default with no setup required.** No other desktop/compositor (KDE, Sway, Hyprland, etc.) has them — this is a GNOME-only feature, registered directly with the Shell via `Main.wm.addKeybinding` by the GNOME extension.

| Shortcut | Action | Example |
|--------|------|------|
| `Super+K` | Convert the selected text to the opposite of Korean/English and replace it (direction decided automatically) | `gksrmf` → `한글` |
| `Shift+Super+K` | Convert the selected text **Korean → English** and replace it | `ㅗ디ㅣㅐ` → `hello` |
| `Super+E` | Read the selection and register it in the reverse (Korean→English) AutoTypeFix auto-correction dictionary | select `ㅎㅑㅅ` → registered as `git` |

All three need **text to be selected first**. They are distinct from the automatic correction in [4.4 AutoTypeFix](../user-guide/README-en.md#44-autotypefix) — they are **manual conversions the user triggers directly**. If you use `Super` combos for something else, or hit a conflict, open the extension's preferences to rebind or disable them:

```bash
gnome-extensions prefs unim-gnome@from104.github.io
```

Rebind or clear `Super+K` / `Shift+Super+K` in the "Conversion shortcuts" group, and `Super+E` in the "Register auto-correction dictionary" group.

---

## Emoji popup shortcut (register it yourself)

The emoji popup opens when you press the **Hanja key** (or `F9`) with nothing being composed and nothing selected. If the cursor touches a Korean word, the Hanja candidates for that word come up first.

UNIM does not register a dedicated shortcut for it. If you want a single shortcut such as `Super+.`, **register the command `unim-cli trigger emoji_popup` yourself** in your desktop's or compositor's shortcut settings. This applies to X11 and Wayland, GNOME and KDE alike. The examples below use `Super+.` (Meta+`.`), but any key works.

### Common command

```bash
unim-cli trigger emoji_popup
```

Internally this calls the daemon's DBus interface `org.atit.unim.InputMethod` via the `TriggerAction` RPC. When the daemon receives the signal, it shows the emoji popup at the most recently active input context (the text widget you used last).

Future actions (e.g. `hanja_popup`) will follow the same `unim-cli trigger <action>` pattern.

---

## Per-environment registration

### KDE Plasma 6 (Wayland)

1. Open **System Settings** → **Shortcuts** → **Custom Shortcuts**
2. Bottom-left **Edit** → **New** → **Global Shortcut** → **Command/URL**
3. Name: `Trigger UNIM emoji popup` (any name)
4. **Trigger** tab → press `Meta+.`
5. **Action** tab → **Command/URL**: `unim-cli trigger emoji_popup`
6. **Apply**

> Plasma 5 works the same way (paths: `System Settings → Shortcuts → Custom Shortcuts`).

### Hyprland

Add to `~/.config/hypr/hyprland.conf`:

```ini
bind = SUPER, period, exec, unim-cli trigger emoji_popup
```

The config auto-reloads; force it with `hyprctl reload`.

### Sway

Add to `~/.config/sway/config`:

```
bindsym Mod4+period exec unim-cli trigger emoji_popup
```

`Mod4` is the Super (Windows) key. Apply with `swaymsg reload`.

### Wayfire

Add the following to the `[command]` section of `~/.config/wayfire.ini`:

```ini
[command]
binding_emoji = <super> KEY_DOT
command_emoji = unim-cli trigger emoji_popup
```

The config auto-reloads on save.

### GNOME

1. **Settings** → **Keyboard** → **View and Customize Shortcuts**
2. **Custom Shortcuts** → **Add Shortcut**
3. **Name**: `UNIM Emoji Popup`
4. **Command**: `unim-cli trigger emoji_popup`
5. **Set Shortcut**: press `Super+.` → **Add**

> Some `Super` combos are reserved by GNOME. If there is a conflict, try a different combo (e.g. `Ctrl+Alt+E`).

### X11 + arbitrary WM (xbindkeys)

If your window manager has no shortcut settings of its own, you can use `xbindkeys`.

Add to `~/.xbindkeysrc`:

```
"unim-cli trigger emoji_popup"
  Mod4 + period
```

Apply:

```bash
xbindkeys -p   # stop existing instance
xbindkeys      # start again
```

---

## Verifying it works

After registering the shortcut, watch the daemon log:

```bash
journalctl --user -f | grep unim
```

Or if you run it as a systemd service:

```bash
journalctl --user -u unim-daemon -f
```

A successful press should produce something like:

```
[DBus] TriggerAction(emoji_popup) received
```

If you don't see that message:

- Check the CLI path with `which unim-cli`
- Run `unim-cli trigger emoji_popup` directly in a terminal and verify there are no errors
- Confirm the daemon is running: `systemctl --user status unim-daemon`
- Check for shortcut conflicts in your compositor (another app may already own the combo)

---

## In-app shortcuts for the layout tools

The key you registered above is a desktop-global shortcut, but the two layout tools that ship with
UNIM have their own shortcuts that work **only inside their windows** (no compositor registration
needed). For usage details see
[user manual §5.12](../user-guide/README-en.md#512-keyboard-layout-tools-keymap-studio--typing-practice).

### unim-keymap-studio (view / edit layouts)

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

### unim-typing-practice (typing practice)

| Key | Action |
| --- | ------ |
| F1 | Help |
| Ctrl + R | Restart |
| Ctrl + Shift + C | Copy results |
| Ctrl + 1 | Practice view |
| Ctrl + 2 | Results view |
| Ctrl + O | Import material from file |
| Ctrl + Shift + V | Import material from clipboard |

---

## Notes

- Future actions follow the same `unim-cli trigger <action>` pattern and can be registered the same way.

Related docs:
- [`crates/apps/unim-cli/SPEC.md`](../../../crates/apps/unim-cli/SPEC.md) — CLI specification
- [`crates/linux/unim-daemon/SPEC.md`](../../../crates/linux/unim-daemon/SPEC.md) — daemon DBus interface
- [`crates/linux/unim-gnome-extension/SPEC.md`](../../../crates/linux/unim-gnome-extension/SPEC.md) — GNOME extension shortcut handling
<!-- @endplatform -->
<!-- @platform:windows -->
## Windows — shortcuts UNIM intercepts directly

The Windows build of UNIM runs without a background daemon: it is a single **TSF TIP** (Text Input Processor — an input method module built to the TSF spec). There is nothing to register with a desktop shortcut system; UNIM intercepts the key below **inside the application you are typing in**. No setup on your part.

| Shortcut | Action | Example |
| -------- | ------ | ------- |
| `Ctrl + Shift + Space` | Convert the selected text to **the opposite of Korean/English** and replace it | `gksrmf` → `한글` |

Select the text first; with nothing selected the key does nothing. UNIM **decides the direction** (English→Korean or Korean→English) on its own, so there is no separate key per direction. Think of it as the two GNOME keys `Super+K` / `Shift+Super+K` merged into one.

UNIM also intercepts these keys, only when they apply: `Ctrl+Z` right after an automatic correction, and `Backspace` once you have deleted back to it (back to what you typed), `Shift+Backspace` right after a snippet expands (undo), and `Ctrl+Shift+F8` while snippets are on (add-snippet window).

`Ctrl + Shift + Space` is separate from the **automatic** correction in [4.4 AutoTypeFix](../user-guide/README-en.md#44-autotypefix) — it is a **manual conversion you trigger yourself**. Select a word that automatic correction left alone and press it.

> This key only works inside an app where UNIM is the active input method. If another input method is selected, the key goes to that one first.

### Voice input hotkey (`Ctrl + Shift + Insert`) — a global hotkey

Once you have downloaded a voice recognition model in the settings app, **`Ctrl + Shift + Insert`** turns voice input on and off from any app, in Korean or English mode; while listening, `Esc` also stops it. Unlike the key above, this one is a **desktop-wide hotkey** registered by the voice program itself (Windows `RegisterHotKey`), so it works wherever you are. If another program already uses it, a notice appears; change the combination in the settings app, Voice Input card, "Voice input toggle shortcut". See the [user guide: Voice input (Windows)](../user-guide/README-en.md#voice-input-windows). (On Linux the default is the same `Ctrl+Shift+Insert`; there the engine handles it and the key is not passed on to the app.)

---

## Windows — using the language bar (tray indicator)

The Korean/English indicator next to the taskbar clock (`한` / `A`) is UNIM's language bar. It is not a keyboard shortcut, but it is the always-available route to settings and help, so it belongs here.

| Action | Result |
| ------ | ------ |
| **Left click** | Toggle Korean/English |
| **Right click** | Menu: `Korean layout` · `English layout` · `Voice model` (when one is downloaded) · `Switch Korean/English` · `Set as Default Input Method` · `Settings` · `Help` · `About` · `Restart UNIM` |

> ⚠️ Left click **toggles Korean/English — it does not open settings**. To open the settings window you must **right click → `Settings`**.

The menu's **`Help`** entry opens this very manual (`unim-help-ko.html` / `unim-help-en.html`) in your default browser. If you press it from a low-integrity app and nothing opens, the settings window appears instead; press its **[Help]** button once more to reach the manual.

---

## Windows — opening the settings window

| Method | Steps |
| ------ | ----- |
| **A. Language bar** (recommended) | Right click `한` / `A` next to the clock → **`Settings`** |
| **B. Start menu** | Start menu → **UNIM** folder → **`UNIM Settings`** |
| **C. Run directly** | `C:\Program Files\UNIM\unim-settings.exe` |

Every setting, shortcut changes included, can be made in the settings window above. The command-line tool `unim-cli` is installed too, so `unim-cli config set` also works.

---

## Windows — there is no global emoji popup shortcut

On Linux you can register the command `unim-cli trigger emoji_popup` as a desktop shortcut to open the emoji popup. **The Windows build has no such route**, because the command goes through the daemon and DBus (the Linux inter-process communication standard), and Windows has neither.

The keys that open the emoji, Hanja and special-character popups on Windows are **handled by the engine, so they are exactly the same as on Linux.** For those keys, and for navigating / committing / cancelling inside a popup, see [user manual §6 Key cheat sheet](../user-guide/README-en.md#6-key-cheat-sheet).

---

## Windows — shortcut conflicts

On Windows, both the OS itself and other input methods can claim a key before UNIM sees it.

| Situation | Symptom | What to do |
| --------- | ------- | ---------- |
| You press `Win` + `.` | The **built-in Windows emoji panel** appears, not UNIM's | This is expected. Use the popup keys from the cheat sheet above |
| You press `Alt` + `Shift` or `Win` + `Space` | The **OS switches input language** (UNIM ↔ another input method) | This is a different thing from toggling Korean/English inside UNIM. Don't confuse the two |
| Another Korean input method is also installed | The Korean/English and Hanja keys go to that input method instead of UNIM | Right click the language bar → **`Set as Default Input Method`** |

Apart from the keys it uses itself, UNIM passes `Ctrl` / `Alt` / `Win` combos straight through to the application. So it does not conflict with an app's own shortcuts (`Ctrl+C`, `Ctrl+S`, and so on).

---

## Windows — notes

- The **layout tools** (`unim-keymap-studio` · `unim-typing-practice`) are included in the Windows installer as well.
- 32-bit applications such as KakaoTalk and Hancom are served by the 32-bit module (`unim_tsf32.dll`) installed alongside; key behavior is the same as the 64-bit one.
- If no shortcut responds at all, UNIM may simply not be active in that application. Check the [troubleshooting guide](../troubleshooting/README-en.md) first.

Related docs:
- [User manual](../user-guide/README-en.md) — base key table and popup usage
- [Troubleshooting](../troubleshooting/README-en.md) — when keys don't respond
<!-- @endplatform -->
