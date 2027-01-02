<p align="center">
  <img src="assets/unim-logo%20v2.svg" alt="" width="96" height="96">
</p>

<h1 align="center">UNIM</h1>

<p align="center">
  <strong>A Korean input method that fixes Hangul↔English typing mistakes for you</strong>
</p>

<p align="center">
  <a href="../LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="version 0.5.3" src="https://img.shields.io/badge/version-0.5.3-informational">
  <a href="https://github.com/microsoft/winget-pkgs/tree/master/manifests/f/from104/UNIM/0.5.3"><img alt="WinGet 0.5.3" src="https://img.shields.io/badge/winget-0.5.3-0078D4"></a>
  <img alt="Linux · Windows" src="https://img.shields.io/badge/platform-Linux%20(deb%2Frpm)%20%C2%B7%20Windows%20(MSI)-success">
  <img alt="Rust 1.95+" src="https://img.shields.io/badge/rust-1.95%2B-orange">
  <a href="../.github/CONTRIBUTING.md"><img alt="contributions welcome" src="https://img.shields.io/badge/contributions-welcome-brightgreen"></a>
</p>

<p align="center"><a href="../README.md">한국어</a></p>

---

A Korean input method (IME) written in Rust, with one identical engine on
Linux (GTK3/4, Qt5/6, XIM, Wayland, GNOME Shell) and Windows 10/11 (TSF).

## Features

- **Automatic Hangul↔English typo correction** — a mistyped `dkssud` becomes `안녕`,
  a mistyped `ㅗ디ㅣㅐ` becomes `hello`. Both directions are corrected, no retyping needed.
- **One engine, one set of settings, two platforms** — composition rules, keyboard
  layouts, and typo-correction behavior are identical on Linux and Windows.
- **Hanja, symbols, and emoji from a single key** — one key (the Hanja key or `F9`)
  switches mode automatically and picks a candidate in as few as two extra keystrokes,
  with no separate character-map app or search box. Hanja conversion works on a whole
  word too, not just a single syllable, and on a word you already wrote: just put the
  cursor on it — no selection needed (in apps that report the surrounding text to the
  input method — see the limits below).
- **Voice input (new in 0.5.0, optional on Linux, included on Windows)** — press
  `Ctrl+Shift+Insert` and speak; the text is typed into the focused field. Recognition runs
  **entirely on your computer**: nothing is sent anywhere. The speech model (about 40 MB to 1.4 GB)
  is not bundled; you download it once from the settings app (or with
  `unim-cli voice model download`), after a consent dialog that shows the source, license
  and size. On Windows (x64 only) it is part of the UNIM installer and stays out of sight until you
  download a model. On Linux it is a separate package; the one-line install script asks whether to
  install it too, and `--with-voice` / `--no-voice` skip the question.
- **Screen keyboard (new in 0.5.3)** — types into the app you are using by mouse, touch, dwell,
  one or two switches, or a gamepad; Korean composition and typo correction work as on a real keyboard.
- **Typing on the numeric keypad (new in 0.5.3)** — phone layouts for Korean (Cheonjiin, Naratgul,
  Sky) and English (abc, def, …). Off by default.
- **25 built-in Korean layouts (19 new in 0.5.3)**, including galma layouts such as 3-P3 and
  Sin-Sebeolsik, and your own Korean or English layouts made in Keymap Studio.
- **Text snippets** — register an abbreviation and type it followed by `..`
  to replace it with your text; `Shift+Backspace` right after undoes it.
- **Dubeolsik without Shift** — a 2-set Korean layout that never needs the
  Shift key, alongside Sebeolsik 390/391/no-shift and Ahnmatae.
- Designed around minimizing keystrokes and letting the software fix mistakes
  instead of the user.

## Install

**Linux** (amd64: Ubuntu 24.04+, Debian 13+, Fedora 43+, RHEL 10 family with EPEL):

```bash
curl -fsSL https://raw.githubusercontent.com/from104/unim/main/install.sh | bash
```

This registers the signed UNIM repository (`unim.atit.dev/linux`), so new versions arrive with
`sudo apt upgrade` or `sudo dnf upgrade`. Where the repository cannot be used, and with `--no-repo`,
it downloads the packages from GitHub Releases instead.

**Windows 10/11** (x64), in PowerShell:

```powershell
irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
```

Packages and checksums are also on the [releases page](https://github.com/from104/unim/releases).
On Linux, log out and back in afterwards; a setup wizard then helps you make UNIM the default
input method. On GNOME, disable or remove IBus first. See the
[user manual](user/user-guide/README-en.md) for other setups and building from source.

## Known limitations and help wanted

Converting a word **you already wrote** (cursor on it, or selected) needs the app to tell
the input method the text around the cursor. Legacy input method protocols do not, so
there only **the word just typed** can be converted — press the hanja key before adding a
particle or a space. Elsewhere the key opens the emoji popup; no text is changed.

| Where | Word just typed | Word at the cursor / selection |
|---|---|---|
| Windows TSF apps (Notepad, Word, Chrome, …) | yes | yes |
| Windows IMM32 (legacy) apps — Qt apps (measured with Telegram) | yes | only whole space-separated chunks found in the dictionary |
| Windows IMM32 (legacy) apps — other | yes | **no** |
| Linux GTK/Qt input-method modules, GNOME extension | yes | yes (some per-app exceptions) |
| Linux XIM, terminals, Chromium/Electron on X11 | yes | **no** |
| Linux Wayland other than GNOME (KDE, Sway, …) | **not yet** (the popup is not available in the released packages) | **not yet** |

These limits come from the protocols, not from a setting, so we need help to move past them.
Contributions — measurements, design notes or patches — are very welcome:

1. **Windows IMM32 apps other than Qt**: which apps or toolkits answer the
   `IMR_RECONVERTSTRING` / `IMR_DOCUMENTFEED` requests, and whether answering changes
   the app's selection. With those measurements the reconversion path can be extended
   beyond Qt.
2. **Windows apps not yet measured**: 32-bit apps (Hancom Office, KakaoTalk), Electron
   apps, consoles (conhost, Windows Terminal).
3. **XIM**: a client that implements the XIM string-conversion callback, or a way to
   move such apps onto the GTK/Qt modules.
4. **Chromium/Electron on X11**: Chromium's GTK input-method bridge leaves
   `SetSurroundingText` empty — an upstream patch would unlock it.
5. **Pure Wayland**: a way for the input method to learn about pointer or primary-selection
   changes (e.g. data-control) so that "word at the cursor" can be enabled safely.
6. **Firefox on GNOME**: it reports the surrounding text one step late, so the word at the
   cursor falls back to emoji.

The exact rules and evidence are in [`HANJA_WORD_SPEC.md` §2.11](dev/specs/HANJA_WORD_SPEC.md#211-옛-입력-api-의-한계--경로별-정리).
Start with [`.github/CONTRIBUTING.md`](../.github/CONTRIBUTING.md); issues go to [GitHub Issues](https://github.com/from104/unim/issues).

## Code signing policy

The Windows installer (MSI) and the programs in it are **not code-signed** yet. You may see a
SmartScreen warning or an antivirus false positive on install. This is expected; choose
"More info → Run anyway".

Until then, releases can be verified in these ways:

- **Public builds**: every release is built by public GitHub Actions workflows
  ([`windows-msi.yml`](../.github/workflows/windows-msi.yml), [`windows-voice.yml`](../.github/workflows/windows-voice.yml),
  [`linux-deb.yml`](../.github/workflows/linux-deb.yml), [`linux-rpm.yml`](../.github/workflows/linux-rpm.yml)), and anyone can read the build logs.
- **Checksums**: each release carries `SHA256SUMS-msi` (Windows), `SHA256SUMS` (deb) and `SHA256SUMS-rpm` (rpm). The install
  scripts check the hashes before installing.
- **Source**: all source code is public under the [MIT license](../LICENSE).

Code signing is planned via [SignPath Foundation](https://signpath.org)'s free OSS
signing program; the CI pipeline is already wired for it
([`CODE_SIGNING.md`](dev/windows/CODE_SIGNING.md), in Korean). This section will be
updated once signing goes live.

Once approved, signed releases will state: *Free code signing provided by
[SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).* Only the MSI and the
programs built by this repository are signed (`unim-voice.exe` statically links the
open-source sherpa-onnx library); separate third-party DLLs (Microsoft Visual C++ runtime,
transcribe.cpp/ggml) are not.

- **Privacy policy**: This program will not transfer any information to other networked systems unless
  specifically requested by the user or the person installing or operating it. Installed UNIM never
  connects to the network on its own; it contacts Hugging Face or GitHub (and their download servers)
  only when the user asks, in the settings app or on the command line, to download a speech model.
  Speech recognition runs locally.
- **Team roles** (once signing starts): this is a one-person project. Committers, reviewers and
  approvers are all the repository owner, [@from104](https://github.com/from104). Both the GitHub and
  SignPath accounts use two-factor authentication.
- **Uninstall**: on Windows, remove UNIM from Settings → Apps → Installed apps.

## Documentation

- [User manual](user/user-guide/README-en.md)
- [Troubleshooting](user/troubleshooting/README-en.md)
- [FAQ](user/faq/README-en.md)
- [Keyboard shortcuts](user/keyboard-shortcuts/README-en.md)
- [Changelog](CHANGELOG-en.md)
- Offline help in one file: [`docs/help/unim-help-en.html`](help/unim-help-en.html)

## License

MIT. See [LICENSE](../LICENSE). Bundled third-party data keeps its own license; see
[NOTICE](../packaging/legal/NOTICE) and [`packaging/legal/LICENSES/`](../packaging/legal/LICENSES/).
