# UNIM FAQ (English)

> The questions people actually ask about UNIM 0.5.3.
> Each answer carries at least one line of "why it works that way" so you can use it for your next decision, not just as a fact lookup.

---

## Q1. How is UNIM different from other Korean IMEs?

<!-- @platform:linux -->
**🐧 Linux** — compared with ibus-hangul, fcitx5-hangul, kime, nimf (checked 2026-12)

| Item | UNIM | ibus-hangul | fcitx5-hangul | kime | nimf |
|------|------|-------------|--------------|------|------|
| Core language | Rust | C | C++ | Rust | C |
| Transport | DBus daemon + IM module | IBus daemon | Fcitx daemon | Embedded | Daemon |
| GTK3/4 | ✅ Native IM module | ✅ | ✅ | ✅ | ✅ |
| Qt5/6 | ✅ Native plugin | ✅ | ✅ | ✅ | ✅ |
| XIM | ✅ | ✅ | ✅ | ✅ | ✅ |
| Wayland (input-method-v2) | ✅ | ✅ (IBus) | ✅ | ✅ (not GNOME) | ✅ |
| GNOME Shell direct integration | ✅ Own extension | ✅ (IBus) | △ | ✗ | ✗ |
| Auto Korean↔English typo fix | ✅ AutoTypeFix (forward, reverse, learning) | — | — | — | — |
| Hanja 9-cell / 81-cell grid | ✅ unified | △ | △ | ✗ | △ |
| Hanja bookmarks | ✅ DBus signal sync | ✗ | ✗ | ✗ | ✗ |
| User layouts | ✅ JSON, own editor | ✅ libhangul XML | ✅ libhangul XML | ✅ YAML | ✅ XML |
| Old Hangul | ✗ | ✅ | ✅ | — | ✅ |
| License | MIT | GPL-2.0 | LGPL-2.1 or later | GPL-3.0 | LGPL-3.0 |

`—` means we did not find it in the public sources and documentation, not that it is confirmed missing.

**One-liner**: UNIM's design is "one Rust core plugged into every environment", with typo correction that remembers what you undo, voice input, snippets and a screen keyboard in the same input method. Automatic correction alone is not unique to UNIM: auto-hangul-en (Dubeolsik and QWERTY only) works without a toggle key.
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows** — compared with Microsoft Korean IME, Nalgaeset, Saenaru

| Item | UNIM | Microsoft Korean IME | Nalgaeset (날개셋) | Saenaru (새나루) |
|------|------|----------------------|--------------------|------------------|
| Distribution | MSI installer | Built into Windows | MSI installer | Installer |
| Latest release | 0.5.3 (2026-12) | Updated with Windows | 11.01 (2026-10) | 1.3.0 (2026-10) |
| Open source | ✅ MIT, Rust | ✗ | — | ✅ |
| Input framework | TSF | — | TSF | TSF |
| Auto Korean↔English typo fix | ✅ forward, reverse, learning | — | — | ✅ both directions (English→Korean in Dubeolsik only) |
| Old Hangul | ✗ | ✅ separate Old Hangul IME | ✅ | ✅ |
| 64-bit / 32-bit apps | ✅ / ✅ (`unim_tsf32.dll`, Q30) | ✅ / ✅ (built in) | x64, x86, ARM64 installers | — |
| Korean layouts | 25, including Dubeolsik, Sebeolsik and Anmatae (Q7) | Dubeolsik, Sebeolsik 390 / Final | Dubeolsik, Sebeolsik and more | Dubeolsik, Sebeolsik 390 / Final / Sunarae, Anmatae and more |
| User layouts | ✅ JSON file (same format as Linux, Q7) | — | ✅ design your own | ✅ |
| Hanja word conversion | ✅ in TSF apps; legacy-input apps convert only the word just typed (Q37) | — | ✅ in TSF apps; other apps convert only the last character | ✅ word-unit editing mode |
| Same engine and settings as Linux | ✅ | ✗ | ✗ | ✗ |

`—` means we could not confirm it from public sources (checked 2026-12, without installing them side by side); it does not mean the feature is missing. The Hancom IME ships with Hancom Office and has no public spec we could find, so it is left out.

- **Automatic typo correction is not unique to UNIM.** Saenaru added correction in both directions in 1.3.0. UNIM remembers a word when you undo its correction and leaves it alone from then on, and its English→Korean correction also works with Sebeolsik layouts.
- **Not found in the other IMEs' public documentation**: voice input that runs only on this computer, and the 9-cell / 81-cell Hanja grid with bookmarks.
- **Hanja word-conversion limits come from the app's input framework, not the IME.** Nalgaeset also states that apps without TSF support convert only the last character. UNIM's version of this limit is in Q37.
- **You don't need to remove your old IME.** Windows lets you register several and switch between them (Q2).
- NavilIME (GPL-3.0) is another open-source TSF IME, but it has not been updated since 2020.
<!-- @endplatform -->

---

## Q2. Can UNIM coexist with another IME on the same desktop?

<!-- @platform:linux -->
**🐧 Linux**

**Technically yes, but not recommended.** With two IMEs alive, the OS and toolkit cannot tell where to deliver key events.

- **GNOME**: leaving IBus enabled alongside UNIM causes frequent key drops → uninstall IBus.
  ```bash
  sudo apt remove ibus
  ```
- **KDE**: fcitx5 runs its own daemon and conflicts. Pick exactly one through env vars.
- **Test bench**: separating into VMs/containers is fine for comparison.

> Bottom line: pick exactly one. Cleanly remove the other before installing UNIM.
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows**

**Coexistence is fine here.** Windows is built to keep **several input methods registered side by side** — TSF (Text Services Framework) is the architecture UNIM plugs into — and let you pick one, so there is no "remove everything else first" step like on Linux. The UNIM installer only **adds** UNIM to that list; it never removes an existing input method.

- See the registered list under **Settings → Time & language → Language & region → Korean → Keyboards**.
- Which one comes up first is decided by the **default input method**. Right-click the input indicator in the taskbar and choose **`Set as default IME`** to make UNIM the default.
- That said, when you are **diagnosing a problem**, temporarily disabling other Korean IMEs (Saenaru, Nalgaeset, etc.) and reproducing with UNIM alone makes the cause much easier to isolate.
<!-- @endplatform -->

---

## Q3. Which environments are most stable?

<!-- @platform:linux -->
**🐧 Linux**

Stability tier as of UNIM 0.2.0:

| Environment | Tier | Note |
|------|------|------|
| Ubuntu 24.04 + GNOME(Wayland) + extension | 🟢 A | Recommended; main dev/test environment |
| Ubuntu 24.04 + GNOME(X11) | 🟢 A | Env vars + Standalone popup |
| KDE Plasma 6 (Wayland) | 🟢 B+ | input-method-v1; select UNIM under System Settings → Keyboard → Virtual Keyboard |
| KDE Plasma 6 (X11) | 🟢 B+ | XIM/Qt IM both fine |
| Sway (Wayland) | 🟡 B | Popup positioning slightly off — see [popup spec §8.4](../../dev/specs/POPUP_SPEC.md) |
| Hyprland (Wayland) | 🟡 B | Same |
| XFCE/MATE (X11) | 🟢 B+ | Traditional, solid |
| Pure Wayland (compositor-dependent) | 🟡 B/C | Depends on the compositor's IM protocol support |

**Tier A = "first-time user starting point"**. Once you are familiar, the rest is fine too.
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows**

Windows support landed in v0.4.0. There is not yet enough measured data across machines to grade environments into tiers the way the Linux side does. Here is the support surface that is confirmed today.

| Item | Detail |
|------|--------|
| OS | Windows 10 / 11 (64-bit) |
| Input path | TSF (Text Services Framework) |
| 64-bit apps | `unim_tsf.dll` — Notepad, Edge, Chrome, Word, … |
| 32-bit apps | a separate 32-bit TIP, `unim_tsf32.dll` — KakaoTalk, Hancom, … |
| Console / IMM32-style apps | Hangul composition works in WezTerm, Telegram, and similar |

- **The range of applications tested is narrower than on Linux.** It is in daily production use on the maintainer's machine, but with uncommon apps the documented behavior may differ from what you see.
- On a fresh install, confirm Korean/English toggling and the Hanja popup **in Notepad first**, then widen to other apps. That ordering isolates causes fastest.
- If something misbehaves, report it on [GitHub Issues](https://github.com/from104/unim/issues) with the **app name, your Windows version (`winver`), and whether the app is 32- or 64-bit**.
<!-- @endplatform -->

---

## Q4. How does AutoTypeFix actually work?

Two stages.

### Stage 1 — observation

The engine simulates two virtual tracks (Korean track, English track) for every keystroke regardless of mode. So in English mode, while `gksrmf` arrives, the Korean track is also producing `한글` in parallel.

### Stage 2 — trigger

As soon as the *other* track has produced a meaningful word, propose a correction. Keys that also look like the start of an English word (`thro` for "throw") wait for the next key, and Space is the last chance to correct them (`thro␣` → `소개 `); complete English words are left alone, and Enter/Tab do not trigger it.

- forward: in English mode, Korean track formed letters → `gksrmf` → `한글`.
- reverse: in Korean mode, English track formed a word → `ㅗ디ㅣㅐ` → `hello`.

### Learning (suppression dictionary)

Undoing a correction with `Backspace` or `Ctrl+Z` registers the word as Tentative. If you delete the text, switch modes and type the same word again, the engine suppresses the second correction **and** registers the word. Pressing Confirm in the GUI promotes it to Confirmed (permanent). The record stays on this computer.

---

## Q5-1. When I un-bookmark a hanja, the popup jumps to a different page — is that intended?

**Yes, that is the designed behavior.** Bookmarking (★) promotes a hanja to the top of page 1; un-bookmarking (☆) demotes it back to its lexicographic home. If that home is on a different page, the popup follows.

To make sure you do not miss that jump, the destination cell **flashes Catppuccin yellow (`#f9e2af`) for 140 ms**. The flash answers "I just unstarred it — where did it go?" with a single visual signal.

- Bookmarking (★ on) does not flash: the cursor predictably lands at page 1 row 1, which is hard to miss.
- Un-bookmarking (☆ off) flashes: the destination is unpredictable, so the flash spotlights it.

For mechanics see [user manual §4.2](../user-guide/README-en.md#42-hanja-conversion) and [popup spec §3.6/§3.7](../../dev/specs/POPUP_SPEC.md).

---

## Q5. What's the difference between the 9-cell and 81-cell Hanja popup?

| Item | 9-cell (compact) | 81-cell (expanded) |
|------|----------------|------------------|
| Screen footprint | small | large |
| Visible candidates | 9 | 81 (9×9) |
| Best for | top candidate is the right one | rare hanja, many homophones |
| Toggle key | — | `.` (period) |
| Indicator | ⊟ icon | ⊞ icon |
| Bindings | 1–9 direct, arrows | 1–9 + row jump, arrows |

> With more than 9 candidates, 9-cell paginates with arrow keys; 81-cell unfolds nine pages at once for visual comparison.

---

## Q6. Where are the config files? Backup and restore?

<!-- @platform:linux -->
**🐧 Linux**

### Location

```
~/.config/unim/
├── config.json              # General settings (source of truth)
├── typefix-blacklist.json   # Learned suppressions
├── typefix-userdict.json    # Auto-correction dictionary
├── snippets.toml            # Snippets
├── hanja-userdict.json      # Hanja user dictionary
└── layouts/                 # Custom layouts
    └── my_3bul_variant.json
```

### Backup

```bash
tar -czf ~/unim-backup-$(date +%F).tar.gz -C ~/.config unim
# Hanja bookmarks live in another folder
cp ~/.local/share/unim/hanja-bookmarks.json ~/
```

### Restore

```bash
systemctl --user stop unim-daemon
tar -xzf ~/unim-backup-2026-04-26.tar.gz -C ~/.config
mkdir -p ~/.local/share/unim && cp ~/hanja-bookmarks.json ~/.local/share/unim/
systemctl --user start unim-daemon
```

> The daemon hot-reloads `typefix-blacklist.json` and `typefix-userdict.json` on mtime change, so you can restore them without stopping the daemon. `config.json` caches some keys at start, so a restart is safer for it.
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows**

### Location

```
%APPDATA%\unim\
├── config.json                # General settings (source of truth)
├── typefix-blacklist.json     # Learned suppressions (Suppressed Words tab)
├── typefix-userdict.json      # Reverse auto-correction dictionary (Auto-correction Dictionary tab)
├── snippets.toml              # Snippets
├── hanja-userdict.json        # Hanja user dictionary
├── hanja-bookmarks.json       # Hanja bookmarks
└── layouts\                   # Custom layouts
    └── my_3bul_variant.json
```

Paste `%APPDATA%\unim` into the Explorer address bar to open it. (Usually `C:\Users\<you>\AppData\Roaming\unim`.)

### Backup

```powershell
Compress-Archive -Path "$env:APPDATA\unim" -DestinationPath "$env:USERPROFILE\Desktop\unim-backup.zip"
```

### Restore

```powershell
Expand-Archive -Path "$env:USERPROFILE\Desktop\unim-backup.zip" -DestinationPath "$env:APPDATA" -Force
```

> Unlike Linux, **there is no daemon to stop and start.** Input is handled by the TSF module loaded inside each application, and those all read the same files in this folder. So editing a file directly takes effect **after about 2 seconds**, and anything you change in the settings window applies immediately. If a change does not seem to land, click away to another window and come back.
>
> Uninstalling (Q27) does not delete this folder, so a reinstall picks your settings back up.
<!-- @endplatform -->

---

## Q7. What layouts exist, and can I add my own?

### Built-in Korean layouts

`ko_2bulstd` (Dubeolsik standard), `ko_2bul_noshift` (Dubeolsik without Shift), `ko_3bul390` (Sebeolsik 390), `ko_3bul391`, `ko_3bul_noshift`, `ko_3bul_anmatae` (Ahnmatae, chord/moachigi), `ko_3bul_p3` (3-P3), `ko_3bul_p2` (3-P2), `ko_3bul_sin3_p2` (Sin-Sebeolsik P2), `ko_3bul_87` (3-87), `ko_3bul_89` (3-89), `ko_3bul_sun1990` (Ahn Jong-hyeok No-shift), `ko_3bul_95` (3-95 (Kim Chang-yong)), `ko_3bul_2011` (3-2011), `ko_3bul_2012` (3-2012), `ko_3bul_314` (Hangul Munhwawon 314), `ko_3bul_2014` (3-2014), `ko_3bul_2015` (3-2015), `ko_3bul_2015m` (3-2015M), `ko_3bul_2015p` (3-2015P), `ko_3bul_18na` (3-18Na), `ko_3bul_sin3_1995` (Sin-Sebeolsik 1995), `ko_3bul_sin3_2003` (Sin-Sebeolsik 2003), `ko_3bul_sin3_2012` (Sin-Sebeolsik 2012), `ko_3bul_sin3_2015` (Sin-Sebeolsik 2015).

#### Dubeolsik no-shift (`ko_2bul_noshift`)

The 2-set layout without Shift. Keys are where the standard layout has them; only these rules are added.

| Keys | Result | Note |
|------|------|------|
| `ㄱㄱㅗ` | 꼬 | the same consonant twice makes a double consonant |
| `ㅕㅣ`, `ㅑㅣ` | ㅖ, ㅒ | |
| `ㅎㅏㄱㄱㅛ` | 학교 | next to a final consonant it splits like the standard layout |
| `ㅎㅏㄱㄱㅛㅛ` | 하꾜 | typing the last vowel once more pulls the final into a double initial. Backspace right after undoes it |
| `ㅎㅏㄱㄱㅛㅛㅛ` | 학교ㅛㅛ | the same vowel three times counts as stretching and undoes the pull. Turn this off with `unim-cli config set korean-vowel-pull-stretch-cancel false` |

In apps connected through IBus, and in legacy fields and IMM32 apps (other than terminals) on Windows, the already committed syllable cannot be rewritten, so nothing is pulled and the text stays as typed. In Windows terminals, moving or clicking the mouse while typing the word also stops the pull.

#### 3-P3, 3-P2 and Sin-Sebeolsik P2 (galma)

Three-set layouts made by [팥알](https://pat.im). One key types a vowel after an initial and a final consonant after a vowel, so you press Shift less. On all three, `h` `r` `d` gives `넣`.

| Layout | Notes | Chart |
|------|------|------|
| 3-P3 (`ko_3bul_p3`) | Based on the classic Sebeolsik. Digits are on three right-hand rows with Shift, like a numeric keypad | [pat.im/1128](https://pat.im/1128) |
| 3-P2 (`ko_3bul_p2`) | Hangul is the same as 3-P3. Digits are on two right-hand rows with Shift | [pat.im/1128](https://pat.im/1128) |
| Sin-Sebeolsik P2 (`ko_3bul_sin3_p2`) | Hangul needs neither the number row nor Shift | [pat.im/1136](https://pat.im/1136) |

Turn on the double-final option (`double_final_ext`) under Layout Options in the settings app to type a double final in one stroke with Shift after a vowel (`m` `f` `E` = `핥` on 3-P3). The symbol extension and old Hangul of the original layouts are not supported.

In Sebeolsik layouts, pressing the final ㄱ or ㅅ twice also makes ㄲ or ㅆ. Turn on the strict double-final option (`strict_double_final`) under Layout Options to type them only with their own keys. It appears only in layouts that have both keys (390, Final, 3-P3 and others) and is off by default.

#### Other Sebeolsik layouts

Three-set layouts made by various people. They were checked against the charts below, and each layout file names its author and source.

| Layout | Author | Notes | Chart |
|------|------|------|------|
| 3-87 (`ko_3bul_87`) | 공병우 (1980년대) | Sebeolsik made by Kong Byung-woo in the 1980s and first distributed by Hangul Munhwawon. Follows the version shipped in early versions of the Hangul word processor | [pat.im/1145](https://pat.im/1145) |
| 3-89 (`ko_3bul_89`) | 한글 문화원 (1989) | Sebeolsik distributed for the IBM PC by Hangul Munhwawon in 1989, the direct predecessor of Sebeolsik 390 | [pat.im/1363](https://pat.im/1363) |
| Ahn Jong-hyeok No-shift (`ko_3bul_sun1990`) | 안종혁 (1990) | No-shift layout made by Ahn Jong-hyeok in 1990 from Sebeolsik 390. Every final is typed without Shift | [pat.im/1365](https://pat.im/1365) |
| 3-95 (Kim Chang-yong) (`ko_3bul_95`) | 김창용 (1995) | Sebeolsik revision proposed by Kim Chang-yong in 1995. Hangul follows Sebeolsik 391, digits follow 390, and symbols follow QWERTY | [pat.im/1369](https://pat.im/1369) |
| 3-2011 (`ko_3bul_2011`) | 팥알 (pat.im) | Sebeolsik for prose, refined from Sebeolsik 391 by 팥알 (pat.im) | [pat.im/855](https://pat.im/855) |
| 3-2012 (`ko_3bul_2012`) | 팥알 (pat.im) | Sebeolsik refined from Sebeolsik 390 by 팥알 (pat.im). Digits are on two right-hand rows with Shift; symbols stay close to QWERTY | [pat.im/938](https://pat.im/938) |
| Hangul Munhwawon 314 (`ko_3bul_314`) | 한글문화원 (2014) | Sebeolsik proposed as a standard by Hangul Munhwawon in 2014 | [pat.im/1372](https://pat.im/1372) |
| 3-2014 (`ko_3bul_2014`) | 팥알 (pat.im) | Galma three-set layout by 팥알 (pat.im). Every single final is typed without Shift (k f d = 갇) | [pat.im/1088](https://pat.im/1088) |
| 3-2015 (`ko_3bul_2015`) | 소인배 (2015) | Galma three-set layout by 소인배, with single finals rearranged from 3-2014 (k f d = 갛). The extra tense-consonant and reversed double-final rules proposed with it are not included | [pat.im/1374](https://pat.im/1374) |
| 3-2015M (`ko_3bul_2015m`) | 메탈리쟈 (2015) | Galma three-set layout by 메탈리쟈: 3-2015 with ㅓ and ㅐ back where Sebeolsik 390 and 391 have them (k f d = 갛) | [pat.im/1374](https://pat.im/1374) |
| 3-2015P (`ko_3bul_2015p`) | 팥알 (pat.im) | Galma three-set layout by 팥알 (pat.im): 3-2015 with the double finals rearranged (k f d = 갛). 3-P2 is its successor | [pat.im/1090](https://pat.im/1090) |
| 3-18Na (`ko_3bul_18na`) | 나빌레라 (2018) | Three-set layout by 나빌레라 that keeps the Dubeolsik key positions. After a vowel the right-hand vowel keys type finals, and a second tap gives another final (r k n = 갈, r k n n = 갘) | [kldp.org/node/160815](https://kldp.org/node/160815) |
| Sin-Sebeolsik 1995 (`ko_3bul_sin3_1995`) | 신광조 (1995) | The original Sin-Sebeolsik published by Shin Kwang-jo in 1995, the first layout to put a vowel and a final on one key (k f a = 강) | [pat.im/1149](https://pat.im/1149) |
| Sin-Sebeolsik 2003 (`ko_3bul_sin3_2003`) | 박경남 (2003) | Sin-Sebeolsik revised by Park Kyung-nam in 2003, more widely used than the original in the 2000s (k f a = 강) | [pat.im/1149](https://pat.im/1149) |
| Sin-Sebeolsik 2012 (`ko_3bul_sin3_2012`) | 팥알 (pat.im) | Sin-Sebeolsik refined by 팥알 (pat.im) from the 2003 version to match 3-2012 (k f a = 강) | [pat.im/978](https://pat.im/978) |
| Sin-Sebeolsik 2015 (`ko_3bul_sin3_2015`) | 소인배 (2015) | Sin-Sebeolsik variant by 소인배 with vowels on the base level and finals on the Shift level (k f e = 강). The extra tense-consonant and reversed double-final rules proposed with it are not included | [pat.im/1104](https://pat.im/1104) |

A Shift position left blank in the chart types the same character as without Shift. The symbol extensions, old Hangul and arae-a of the original layouts are not supported. Typing a double final by tapping the same key twice in 3-2014 and 3-2015P is not included either. Keys in parentheses are QWERTY positions.

> Note: Qwerty Sebeolsik (`ko_3bul_qwerty`) is preserved as a research reference, not as a built-in.
> Copy `docs/references/keymaps/ko_3bul_qwerty_v2.json` to `~/.config/unim/layouts/ko_3bul_qwerty.json` to activate it as a user profile.

### English

`qwerty`, `dvorak`, `colemak`, `colemak_dh`, `workman`.

### User-defined

<!-- @platform:linux -->
**🐧 Linux**

Drop a layout JSON file into `~/.config/unim/layouts/<name>.json` and the daemon finds it by itself. Use `inherits: "ko_3bul390"` to override only what you need.

```bash
unim-cli layout validate ~/.config/unim/layouts/my.json
# activate
unim-cli config set korean-layout my
```
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows**

Drop a layout JSON file into `%APPDATA%\unim\layouts\<name>.json` and the engine scans it automatically. The schema, `inherits`, and `rule_sets` are the exact same file format as on Linux, so a layout JSON written on Linux can be copied over as-is.

```powershell
# Create the folder if it does not exist
New-Item -ItemType Directory -Force -Path "$env:APPDATA\unim\layouts"
# Open it in Explorer and drop your JSON in
explorer "$env:APPDATA\unim\layouts"
```

- Since 0.5.1 the `unim-cli` command-line tool ships in the Windows installer (added to PATH at install; use a new terminal). You can validate with `unim-cli layout validate` and choose with `set` as above.
- Pick a layout in **Settings window → Layout page**.
- Custom layouts are one of the less-exercised areas on the Windows side. If your layout does not appear in the list, a JSON syntax error is the likeliest cause — validating it first with `unim-cli layout validate` is the surest route.
<!-- @endplatform -->

Layout file specifications (in Korean): [v1](../../archive/plans/LAYOUT_PROFILE_V1.md) · [v2](../../archive/plans/LAYOUT_PROFILE_V2.md) · [v3](../../dev/architecture/LAYOUT_PROFILE_V3.md) · [v4](../../dev/architecture/LAYOUT_PROFILE_V4.md) · [v5](../../dev/architecture/LAYOUT_PROFILE_V5.md) · [v6](../../dev/architecture/LAYOUT_PROFILE_V6.md). Set `schema_version` in the file to the version (1–6) whose features you use.

> Use `rule_sets` to bundle optional toggles with a layout. E.g. `ko_3bul390`'s `sun_arae_batchim`. The settings GUI dynamically renders a SwitchRow.

---

<!-- @platform:linux -->
## Q8. How much memory does UNIM use?

In normal operation, `unim-daemon` RSS sits in 30–80 MB. UNIM 0.2.0 hardens this:

- `#[global_allocator] tikv_jemallocator::Jemalloc` blocks the glibc ptmalloc arena explosion.
- `Environment=MALLOC_ARENA_MAX=2` in systemd (belt-and-suspenders for the C path).
- 60-second `libc::malloc_trim(0)` task forces memory release back to the OS.

> A previous incident saw RSS balloon to 2 GB on 0.1.x. Regression on those items is forbidden. If you observe RSS > 500 MB, see [troubleshooting §14](../troubleshooting/README-en.md#14-daemon-eats-too-much-memory-rss-500-mb).

---
<!-- @endplatform -->

## Q9. Does UNIM intercept passwords?

**No.** Password fields are detected via `content_purpose` and forced to English. AutoTypeFix (both forward and reverse), hanja conversion, and the special-char popup are all disabled. Any keystroke-observation buffer and undo history already accumulated are cleared too, so a password typed like `dkssud` is never auto-corrected into Korean and corrupted. The input is not retained in daemon memory.

> Caveat: automatic detection only works when the app accurately reports `content_purpose=password` (Linux) or `InputScope` (Windows). Environments that do not report it — **legacy XIM apps, and some Wayland compositors/web forms that do not send content-purpose** — may fail to auto-detect; verify English mode manually via the toggle key there. (Environments that detect correctly: GTK3/4, Qt5/6, GNOME extension, Windows TSF — both 64-bit and 32-bit apps are detected the same way, via the `unim_tsf32.dll` TSF TIP's `InputScope`. If you've seen a claim that "Windows IMM32 apps are detected on a best-effort basis for standard ES_PASSWORD controls only," that describes the IMM32 fallback, which is not actually shipped in the release — see Q11.)

---

## Q9-1. Why doesn't AutoTypeFix work in password fields?

**This is intended.** AutoTypeFix is deliberately disabled in password and PIN fields (see Q9), because otherwise a password typed like `dkssud` would flip to Korean while being typed and break your login. It returns to normal the moment you leave the field, and any on/off toggle state you set manually is preserved.

> Conversely, if correction fails in a **non-password field**, the cause is different → [Troubleshooting](../troubleshooting/README-en.md) §8. In the undetectable environments above (XIM, some Wayland), a password field is treated as a normal field and correction may in fact fire — that limitation is documented in Troubleshooting §8-1.

---

<!-- @platform:linux -->
## Q9-2. Is the one-line `install.sh` safe?

`curl -fsSL .../install.sh | bash` is convenient, but it does mean "run an entire unseen script," which can be unnerving. The UNIM installer has four safety guards:

1. **Signature and checksum verification** — when installing from the UNIM repository, `apt` or `dnf` verifies the repository's GPG signature. When downloading without it, every package is verified against the per-distribution `SHA256SUMS-*` shipped in the release. On any mismatch it **aborts before the install step** (no partial install).
2. **Temp-directory isolation** — all downloads land in a `mktemp` working directory that a `trap` removes automatically on success, failure, or interrupt. Besides the packages, only the repository entry is left on your system (`/etc/apt/sources.list.d/unim.sources`, or `/etc/yum.repos.d/unim.repo` and the public key `/etc/pki/rpm-gpg/RPM-GPG-KEY-unim`); `--no-repo` skips that too.
3. **apt transaction** — installation uses `apt install`, not `dpkg -i`, so even external runtime dependencies are resolved inside apt's atomic transaction; a failure leaves no partial install.
4. **Fully public script** — the script is published verbatim on the [main branch](https://github.com/from104/unim/blob/main/install.sh). You can download it first with `curl ... -o install.sh` and read it before running.

> Limitation: the repository's public key is fetched over HTTPS from `unim.atit.dev` on first registration, so that first step relies on trusting the site's TLS. When downloading without the repository, `SHA256SUMS-*` lives at the **same origin (GitHub Releases)** as the packages, so origin authenticity relies on trusting GitHub's TLS. For minimal trust, use Method 2 (manual download) and verify each file yourself.

---
<!-- @endplatform -->

<!-- @platform:linux -->
## Q10. Migration notes from 0.1.x to 0.2.0?

Mostly automatic. Two normalizations:

- `korean.layout` written as an enum (`Dubeolsik`) is auto-converted to a string (`ko_2bulstd`).
- `english.layout` written as an enum is auto-converted (`qwerty`, etc.).
- `typefix-blacklist.json`'s old keys go through a serde compat layer.

C API: `UnimEnglishLayout` / `UnimKoreanLayout` enums removed → setters/getters now take/return C strings. Affects only C/C++ clients.

Full migration: [changelog 0.2.0](../../CHANGELOG-en.md#020-2026-04-26).

---
<!-- @endplatform -->

## Q11. Does UNIM run on macOS / Windows?

**Windows: yes. macOS: not yet.**

As of v0.4.0, Windows 10/11 (64-bit) is supported via `unim-tsf`, built on the Text Services Framework (TSF).

```powershell
irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
```

downloads and installs the MSI (see [user manual §2.1 Install](../user-guide/README-en.md#21-install)). 32-bit apps are handled by a separate 32-bit TSF TIP (`unim_tsf32.dll`) rather than the 64-bit TSF path. The IMM32 fallback explored earlier (the `unim-imm32` crate) remains only as diagnostic/research source that is **not included in the shipped MSI** — if you've seen documentation advertising an "IMM32 fallback" as a shipped feature, it's out of date.

The Windows side is in daily production use on the maintainer's machine and is refined from that use, but it has not been through the same breadth of machines and applications as Linux. If you hit a problem, please report it on [GitHub Issues](https://github.com/from104/unim/issues) with the app name and your Windows version (`winver`).

macOS is still not started (roadmap stage 5). Because the Rust core and C-API are separated, in principle an adapter for macOS's IMKit is feasible, but nobody has started it yet. Volunteers welcome.

---

## Q12. Why does the build need cargo 1.95?

`Cargo.lock` is in v4 format. cargo 1.83+ handles it safely (1.95 is the version we verify). Some distros ship `/usr/bin/cargo` as 1.75; explicitly use rustup:

```bash
rustup update stable
which cargo                  # should be ~/.cargo/bin/cargo
cargo --version              # 1.95.0+
```

The error `lock file version 4 requires '-Znext-lockfile-bump'` is always this issue.

---

## Q13. I'd like to contribute — where to start?

1. [`.github/CONTRIBUTING.md`](../../../.github/CONTRIBUTING.md) — branch/PR workflow.
2. [`AGENTS.md`](../../dev/architecture/AGENTS.md) — architecture and component map.
3. [`docs/dev/architecture/IME_BEHAVIOR.md`](../../dev/architecture/IME_BEHAVIOR.md) — behavior spec.
4. Per-crate `SPEC.md`.
5. Verify: `make build` warning-free + `cargo test --workspace` all pass.
6. Convention: commit messages in English, docs in Korean.

`good-first-issue` labels are the best entry point.

---

## Q14. Why "Universal" in the name?

**Universal Next-generation Input Method.** Although it is a Korean IME, "universal" stands for (a) bidirectional Korean ↔ English handling and (b) one core plugged into every toolkit. In the long term, also macOS/Windows (roadmap stage 5).

---

---

## Q15. What is the difference between Ahnmatae and Moachigi?

**Ahnmatae** (안마태) is a specific keyboard layout. Finalized in 2003, it is a three-beol (sebeolsik) style layout with fixed cho/jung/jong regions mapped to distinct keyboard zones. In UNIM it ships as the `ko_3bul_anmatae` built-in profile.

**Moachigi** (모아치기, "gather-and-strike") is an input method. Multiple jamo pressed simultaneously or within a short window are combined into a single syllable. Unlike ordinary dubeolsik/sebeolsik which process one key at a time, moachigi collects all keys within the chord window (default 60 ms) and resolves them at expiry.

In UNIM 0.3.0, Ahnmatae is the first built-in layout that supports moachigi. The moachigi settings group in the settings app appears only when the selected layout has `supports_moachigi=true`.

---

<!-- @platform:linux -->
## Q16. How do I diagnose a missing popup-service?

First check whether `unim-popup-service` is available on the bus:

```bash
busctl --user introspect org.atit.unim.PopupService /org/atit/unim/popup
```

No response means the package is not installed or the D-Bus service file is missing. See [troubleshooting §16](../troubleshooting/README-en.md#16-popup-service-debugging-030) for the full diagnosis flow.

---
<!-- @endplatform -->

<!-- @platform:linux -->
## Q17. Will my settings survive a deb to rpm (or rpm to deb) migration?

Yes. All user data lives under `~/.config/unim/` (Hanja bookmarks under `~/.local/share/unim/`) and is independent of the package format:

- `~/.config/unim/config.json` — main settings
- `~/.config/unim/layouts/*.json` — custom keyboard profiles
- `~/.config/unim/typefix-blacklist.json` — AutoTypeFix suppression dictionary
- `~/.config/unim/typefix-userdict.json` — auto-correction dictionary
- `~/.config/unim/snippets.toml` — snippets
- `~/.config/unim/hanja-userdict.json` — Hanja user dictionary
- `~/.local/share/unim/hanja-bookmarks.json` — Hanja bookmarks

Uninstalling one package format and installing the other leaves these files untouched. Note that the `unim-gui-qt` package was removed in 0.3.0 — the tray icon, settings window, and popup renderer are now split between `unim-desktop` (indicator + `unim-popup-service`, bundled together) and `unim-settings` (the Slint settings app). For the current full list of 13 packages, check `packaging/debian/control` or `dpkg -l 'unim*'`.

---
<!-- @endplatform -->

<!-- @platform:linux -->
## Q19. Is there a tool to view, edit, or practice keyboard layouts?

Two companion tools ship alongside UNIM.

- **`unim-keymap-studio` (Keymap Studio)**: view and edit Korean/English layouts visually.
  A three-stage header dropdown (language > source > layout) selects the target, and five tabs
  (Basic / Keymap / Combos / Extended / Try typing) show the content. The **Combos** and **Extended** tabs
  appear only for Korean layouts. The header's right side holds [Help] / [Settings] / [Menu].
  - **Built-in layouts** are read-only, so only "Save As" is available; **user layouts** support
    both "Save" and "Save As".
  - User layouts are written as JSON under `~/.config/unim/layouts/` (same location as the
    user-defined layouts in Q7).
- **`unim-typing-practice` (Typing Practice)**: practice typing with the currently active layout.
  It measures WPM/CPM, accuracy, and a typo heatmap so you can see which keys you mistype most.

Both tools share the same five-row keyboard widget, so the layout looks consistent across them.
For shortcuts see [user manual §5.12](../user-guide/README-en.md#512-keyboard-layout-tools-keymap-studio--typing-practice).

---
<!-- @endplatform -->

## Q18. What is the right chord_window_ms value?

Valid range: **10–200 ms**. Default: **60 ms** (tuned for experienced typists).

| Profile | Recommended range | Notes |
|---------|------------------|-------|
| Beginner | 100–150 ms | Chord timing still inconsistent; extra window prevents missed chords |
| General | 60–100 ms | Comfortable for most users |
| Expert | 10–60 ms | Minimize false positives, maximize responsiveness |

Set to `0` to disable moachigi entirely.

<!-- @platform:linux -->
**🐧 Linux** — adjust via the settings dialog slider or:

```bash
unim-cli config set korean-chord-window-ms 80
```
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows** — adjust with the slider under **Settings window → Layout page → Moachigi (chord input)**. Since 0.5.1 `unim-cli config set` works too, as does editing `%APPDATA%\unim\config.json` directly (takes effect after about 2 seconds).
<!-- @endplatform -->

## Q20. When I hold a key too long, the same letter is typed several times.

If you hold a key down (e.g. because of a tremor), the OS re-fires the same key rapidly (auto-repeat). UNIM has a **Suppress Composition Key Auto-repeat (accessibility)** option that makes the daemon ignore those repeats. Suppression applies to the **Korean/English toggle key and character keys in Korean mode**; repeats of editing keys (Backspace, arrows) and direct English typing are left alone. The default is off, so nothing changes until you enable it.

<!-- @platform:linux -->
**🐧 Linux**

To enable it — the **Accessibility → Suppress Composition Key Auto-repeat** switch in the settings app, or the CLI:

```bash
unim-cli config set ignore-key-repeat true
```

**Fallback limits**: Wayland, Qt5/6, and the GNOME extension detect repeats precisely. The GTK3/4, XIM, and ibus-compatible paths approximate with an 80 ms time window, so (1) the first repeat may slip through, and (2) if your system key-repeat interval is set longer than 80 ms, repeats may not be filtered. In either case, when in doubt it errs toward suppressing less (fail-safe). GNOME extension users: applies after re-login.
<!-- @endplatform -->

<!-- @platform:windows -->
**🪟 Windows**

To enable it — turn on Suppress Composition Key Auto-repeat in the **settings window**. If opening the settings window is awkward, editing `%APPDATA%\unim\config.json` works just as well (takes effect after about 2 seconds).

```json
{
  "engine": {
    "ignore_key_repeat": true
  }
}
```

(Just add the `"ignore_key_repeat": true` line inside the existing `"engine"` object.)

It behaves **the same way as on Linux** — only the Korean/English toggle key and character keys in Korean mode are covered; repeats of editing keys (Backspace, arrows) and direct English typing are left alone. The default is off.

> If repeats still get through with this on, also slow down Windows' own key repeat settings (**Control Panel → Keyboard → Repeat delay / Repeat rate**). The two settings are independent, so using both together is fine.
<!-- @endplatform -->

---

<!-- @platform:linux -->
## Q21. Password fields in Chrome/Chromium are not being auto-protected. Why?

**Chrome does not report input field types to the input method, so UNIM cannot auto-detect them.**

### Diagnosis by cause

#### 1. Wayland Chrome (native, `--enable-wayland-ime` not enabled)

By default, Chrome does not use the Wayland input method protocol (`input-method-v2`). You must enable the flag explicitly.

**Solutions:**

- **Option 1 — Command-line flag**
  ```bash
  google-chrome --enable-wayland-ime
  chromium --enable-wayland-ime
  ```

- **Option 2 — Flag file** (`~/.config/chrome-flags.conf`)
  ```
  --enable-wayland-ime
  ```

- **Option 3 — .desktop entry** (all users, persists across package upgrades)
  ```bash
  # Find /usr/share/applications/google-chrome.desktop or ~/.local/share/applications/google-chrome.desktop
  # Locate the Exec= line and append --enable-wayland-ime
  Exec=/opt/google/chrome/google-chrome --enable-wayland-ime %U
  ```

After enabling the flag and restarting Chrome, UNIM will detect password fields.

#### 2. X11 Chrome / Chromium

The Chromium engine **does not report input field types to the input method even on X11.** This is a design choice in Chromium that UNIM cannot override. Manually verify English mode by pressing the Hangul/Korean toggle key before entering the password.

> Alternative: Firefox reports field info to the input method, so detection works correctly.

---
<!-- @endplatform -->

<!-- @platform:linux -->
## Q22. XIM environments: why doesn't password-field auto-detection work?

**The XIM protocol itself has no way to convey input field semantics.**

XIM (X Input Method) is a legacy protocol from 1994 with no facility to signal field types like "password". Your options:

1. **Manual English mode check** — before entering a password field, press Hangul/Korean to verify English mode.
2. **Switch to GTK/Qt apps** — migrate from XIM-only legacy apps to modern GTK/Qt equivalents (e.g., gvim → vim-gtk / nvim-qt).
3. **Try an alternative input path** — for command-line use, also enable the ibus-compat path and test.

---
<!-- @endplatform -->

<!-- @platform:linux -->
## Q23. I removed UNIM and now Korean/English toggling doesn't work at all — how do I go back to another IME?

**Removing UNIM does not automatically restore the system IME setting.** If you removed IBus with `sudo apt remove ibus` while installing UNIM (as Q2 recommends), the "current IME = unim" setting made by `im-config -n unim` (or by enabling the GNOME+Wayland extension) survives even after you remove the UNIM package. Log back in after that and you're left with `run_im unim` pointing at a binary that no longer exists — **no IME starts at all, and Korean/English toggling stops working entirely.**

### Before removing UNIM (recommended)

Switch back to another IME **before** removing UNIM.

```bash
# Example: install ibus-hangul first if you want to go back to it
sudo apt install ibus ibus-hangul

# Point im-config back
im-config -n ibus
# Or let it auto-pick from what's installed
im-config -n auto

# Now remove UNIM (all packages at once — shell glob)
sudo apt remove 'unim*'
```

### If you already removed it and Korean input is completely broken

1. Run `im-config -n auto` to auto-reassign to whatever IME is installed. If nothing is installed, `sudo apt install ibus ibus-hangul` first, then rerun it.
2. Check `~/.xinputrc` directly — if `run_im unim` is still there, delete it or replace it with another IME's name (on a GNOME+Wayland session this file may not be used at all — see [user manual §2.2](../user-guide/README-en.md#22-environment-variables-any-desktop-without-gnome-extension)).
3. Log out and back in.

> This removal/rollback path is managed by Debian/Ubuntu's `im-config` framework, not by UNIM's package scripts, so UNIM cannot automatically revert it. The manual steps above are currently the only recovery path.
<!-- @endplatform -->

<!-- @platform:windows -->
## Q24. I installed UNIM but it does not appear in the input method list.

**🪟 Windows** — **Not appearing right after install is normal.** A TSF (Text Services Framework — Windows' input method architecture) input method is loaded by the OS when a session starts, so you have to **reboot, or sign out and sign back in**, before UNIM shows up in the list.

If it is still missing after signing back in, work down this list.

1. **Check that Korean is installed** — UNIM attaches underneath **Korean** in Settings → Time & language → Language & region. If Korean is not there, add it first.
2. **Add the keyboard manually** — Settings → Time & language → Language & region → **Korean → Keyboards → Add a keyboard** → `UNIM Korean IME`.
3. **Re-register the input method** — in the install folder (`C:\Program Files\UNIM\`), right-click `register-tsf.bat` and choose **Run as administrator**. To undo, use `unregister-tsf.bat` in the same folder. Both scripts touch input method registration only; they never delete files or settings.

> Once it is attached, the taskbar shows your current mode next to the clock — `한` for Korean, `A` for English. **Left-click toggles Korean/English**; **right-click opens the menu** (toggle Korean/English · Set as default IME · Open settings).

---

## Q25. Windows shows a "Windows protected your PC" warning during install.

**🪟 Windows** — The MSI we ship right now is **not code-signed**, so SmartScreen treats it as coming from an unknown publisher and warns you. To continue, click **More info → Run anyway**.

- Code signing is planned, but no certificate has been obtained yet. And note that signing does **not** make the warning disappear immediately — SmartScreen reputation accrues as downloads accumulate, so a new publisher keeps seeing the warning for an initial period.
- Until then, verify integrity by **comparing the SHA256 hash** against `SHA256SUMS-msi`, which is published alongside the MSI in the release.

  ```powershell
  Get-FileHash .\unim-0.5.3-x64.msi -Algorithm SHA256
  ```

- If you install with `install.ps1`, the script does this comparison for you — twice (Q26).

---

## Q26. Is the one-line `install.ps1` safe?

**🪟 Windows** — `irm ... | iex` raises exactly the same concern as `curl | bash` on Linux. The Windows installer script has these guards:

1. **SHA256 verified twice** — once right after download, against the release's `SHA256SUMS-msi`, and again **immediately before running the installer** after elevating to administrator. A mismatch at either point **aborts without installing anything**.
2. **Least privilege** — the script **starts non-elevated**, does the download and verification there, and elevates via UAC (the administrator consent prompt) only for the MSI execution step. You get exactly one UAC prompt.
3. **Unblocking happens after verification** — the mark-of-the-web (the "downloaded from the internet" block Windows attaches to files) is removed only from a file that already passed the first check.
4. **The script is fully public** — it lives verbatim on the [main branch](https://github.com/from104/unim/blob/main/install.ps1). You can download and read it before running, and you can pin the exact version you want.

   ```powershell
   # Inspect first, then run
   & ([scriptblock]::Create((Get-Content -Raw -Encoding UTF8 .\install.ps1))) -Check
   # Pin a specific version
   $env:UNIM_VERSION='v0.5.3'; irm https://raw.githubusercontent.com/from104/unim/main/install.ps1 | iex
   ```

`-Check` (report installed vs latest version, change nothing), `-Update`, and `-Force` are available.

> Limitations: the MSI itself is unsigned, so the SmartScreen warning still appears (Q25). And because `SHA256SUMS-msi` lives at the **same origin (GitHub Releases)** as the MSI, transfer integrity is guaranteed but origin authenticity relies on trusting GitHub's TLS — the same limitation as a Linux download without the repository.

---

## Q27. How do I completely uninstall UNIM on Windows?

**🪟 Windows** —

1. **Close every app you have been typing in first.** The input module is loaded inside any app where you typed Korean, and if those are open, file removal can get deferred to the next reboot.
2. **Settings → Apps → Installed apps** → remove `UNIM`. The Start menu shortcut **UNIM → Uninstall UNIM** does the same thing.
3. When it finishes, **sign out and back in, or reboot**.

Uninstalling removes the install folder (`C:\Program Files\UNIM\`), the input method registration, and the Start menu shortcuts. However, **your settings (`%APPDATA%\unim\`) stay** — reinstall and your config, suppression dictionary, and auto-correction dictionary carry over. Delete that folder by hand if you want a clean slate.

> There is no separate "restore the system IME assignment" step like on Linux (Q23), because on Windows UNIM was only **added** to the input method list and never displaced anything. If Korean input behaves oddly after removal, check the remaining entries under **Settings → Time & language → Korean → Keyboards**.

---

## Q28. The Hanja / special character / emoji popup does not appear.

**🪟 Windows** — On Windows the popup is drawn by a **separate program**, `unim-popup-win.exe`. If that is not running you get exactly this symptom: typing Korean works fine, only the popup is missing.

1. **Check the key first** — the `Hanja` key (or `F9`) branches depending on state:
   - while composing (the syllable or word just typed) → **Hanja** candidates
   - with a Hangul word already typed and selected with the mouse or Shift+arrows, if it is in the dictionary → **Hanja** candidates for that word
   - not composing and nothing selected, but the cursor is at the end of, inside, or at the start of a Hangul word → **Hanja** candidates for that word (longest first; press again for the next one)
   - after composing a single consonant (e.g. `ㅁ`) → **special characters**
   - otherwise, not composing, nothing selected and the cursor not touching a Hangul word → **emoji** (see Q33 for the cases)
2. **Check the program is running** — look for `unim-popup-win.exe` in Task Manager. If it is missing, run `unim-popup-win.exe` from the install folder (`C:\Program Files\UNIM\`) directly. Launching it twice by accident is harmless — the second copy exits on its own.
3. **Sign out and back in once** — the program is registered to start automatically at login, so a re-login is the surest fix right after installing.

> The popup key bindings (9×9 grid toggle `.`, bookmark `Space`, column jump `Q`–`O`, category `A`–`L`) are matched to the Linux behavior. If something behaves differently, please tell us on [GitHub Issues](https://github.com/from104/unim/issues).

---

## Q29. In MS Word, text commits by word instead of by character.

**🪟 Windows** — **This is intended.** Apps differ in how they handle in-progress composition, so in some apps UNIM commits **per word** rather than per character (smart commit unit). The only default target is `winword.exe` (MS Word).

- To use the same behavior in another app, add its executable name under **"Word mode apps"** in the settings window. This setting exists only on Windows.
- Conversely, remove `winword.exe` from that list if you prefer per-character composition in Word.

---

## Q30. Does it work in 32-bit apps like KakaoTalk and Hancom, or in WezTerm and Telegram?

**🪟 Windows** — Yes.

- **32-bit apps**: 64-bit apps are served by `unim_tsf.dll`, and 32-bit apps by a separate 32-bit input method, `unim_tsf32.dll`. The installer registers both, so Korean input works in 32-bit-only apps such as KakaoTalk and Hancom.
- **Console / IMM32-style apps**: apps where Hangul composition used to break — WezTerm, Telegram — were fixed in v0.4.0 to follow the CUAS (Windows' legacy input compatibility layer) contract, and now compose correctly.
- The **IMM32 `.ime` registration route explored earlier has been dropped.** If you have seen documentation advertising an "IMM32 fallback" as a shipped feature, it is out of date (see Q11).

If it fails in one specific app, include the **app name and whether it is 32- or 64-bit** in a [GitHub Issues](https://github.com/from104/unim/issues) report — that makes diagnosis far faster.

---

## Q31. Does the Windows build have the same features as the Linux build?

**🪟 Windows** — **The input core is identical; the surrounding tooling differs.** Hangul composition, layout selection, the Hanja / special character / emoji popups, AutoTypeFix (forward, reverse, and learning), suppressed words, and the auto-correction dictionary all run on the **same Rust core**. This table is the complete list of differences.

| Item | Linux | Windows |
|------|-------|---------|
| Settings window | settings app (`unim-settings`) | settings app (`unim-settings.exe`) — Layout / Input Behavior / Keys & Switching / Accessibility / Typo Correction / Suppressed Words / Auto-correction Dictionary / Hanja User Dictionary / Notifications / Snippets, 10 pages (11 with Voice Input in builds that support it) |
| Applying settings | daemon propagates immediately | immediate from the settings window; ~2 seconds when you edit the file directly |
| `unim-cli` command-line tool | yes | yes (since 0.5.1; daemon commands `trigger`, `commit-text`, `daemon`, `voice toggle/start/stop` are unsupported) |
| Keymap Studio · Typing Practice | yes | yes (since 0.5.1, Start menu) |
| Screen Keyboard | yes | yes (Start menu; does not open by itself in text fields) |
| GNOME extension | yes | not applicable |
| Current mode indicator | tray indicator | taskbar input indicator (`한` / `A`) |

- **The Windows edition has a shorter track record than the Linux one.** Fewer applications have been exercised, so with uncommon apps the documented behavior may differ from what you observe.
- The offline manual (this document) ships with the installer — open it any time from the **Help button in the settings window**.
- To carry settings over from Linux, copy the files in `~/.config/unim/` to `%APPDATA%\unim\`. The file formats are identical on both platforms (Q6 · Q7).

<!-- @endplatform -->

---

## Q32. Only one character changes instead of the whole word.

It is usually one of these four. The popup header `「…」` shows the text about to be replaced, so check that first.

1. **The word is not in the dictionary.** Words missing from the dictionary (proper nouns, new words) convert one character at a time. Convert them one character at a time.
2. **You already typed a particle or a space.** Pressing `Hanja` while typing targets only the tail that is still composing. Press it right after the word, **before adding a particle**. If you already did, put the cursor at the end of the word (before the particle) and press it.
3. **You kept pressing `Hanja` in the popup.** A popup opened while typing shrinks from the front on each press until one character is left (`대한민국` → `민국` → `국`). If you went past it, close with `Esc` and start over.
4. **You stepped past the word in the word-at-the-cursor cycle.** The first popup is the longest word and each further press moves to a shorter candidate (Q36).

Steps are in the "Step-by-step tutorial" of [user manual §4.2](../user-guide/README-en.md#42-hanja-conversion).

---

## Q33. I pressed `Hanja` and got the emoji popup instead of hanja.

**This is not an error.** There was nothing to convert, or converting risked losing text, so UNIM skipped hanja on purpose. Find your case below.

| Situation | What to do |
|---|---|
| Neither side of the cursor is Hangul (after a space, after punctuation, end of line) | Press `←` to the end of the word and press the key again |
| The cursor is at the very start of the field or paragraph | Move the cursor to the end of the word |
| The word is not in the dictionary | Convert one character at a time |
| You just selected with `Shift`+arrows, `Ctrl`+`A`, dragging or double-click (apps going through the GNOME extension) | Press an arrow key without `Shift`, or click, to clear the selection |
| You just switched windows or clicked (apps going through the GNOME extension) | Press an arrow key once, then press the key again |
| Terminal, XIM app, Chromium on X11, etc. | These environments cannot see text you already wrote. It works only right after typing the word (while composing) (Q37) |
| An old-input-method (IMM32) app on Windows (except Qt apps such as Telegram) | Same. It works only right after typing the word (while composing) (Q37) |
| You pressed `Hanja` past the last candidate in the hanja popup | By design. After the last candidate it moves on to the emoji popup |

If text was selected when the emoji popup opened, confirming an emoji replaces the selection with it. Press `Esc` to close the popup and keep the selection. The full table is in [user manual §4.2](../user-guide/README-en.md#when-the-emoji-popup-appears).

---

<!-- @platform:linux -->
## Q34. In LibreOffice, converting does nothing after I drag-select.

**LibreOffice drawn with GTK (the default build on most Linux distributions) does not tell the input method about the selection, so selection conversion does not work.** Converting while a selection may still exist could erase that selection too, so UNIM opens the emoji popup instead of hanja.

1. Clear the selection: press an arrow key without `Shift`, or click once.
2. Put the cursor anywhere on the word — **end, middle or start**.
3. Press `Hanja`. The longest word comes up first; press again for the next candidate.

- At the **very start** of the document or field this method does not work. Move the cursor to the end of the word.
- The cursor method above is for **GNOME (Wayland)**, where input goes through the extension. In an **X11 session** the document window of GTK-drawn LibreOffice does not support the cursor method either, and the emoji popup opens. There, press `Hanja` right after typing the word (while composing).
- LibreOffice drawn with Qt (the KDE build, for example) reports the selection accurately, so selection conversion works there.
- If the emoji popup opens and you confirm, the selected text becomes the emoji. Press `Esc` to keep the selection.
<!-- @endplatform -->

---

## Q35. How do I convert a word with a particle attached? (대한민국은)

For now, **put the cursor before the particle** and press `Hanja`. For example, pressing it at `대한민국|은` usually offers 「대한민국」 first. While typing, the fastest way is to press the key before adding the particle.

Automatic stripping of particles is **planned as a separate feature**. Until it arrives, use the method above.

---

## Q36. The word of the length I want is not the first candidate.

The first popup is the **longest word** the cursor touches. For a shorter word, press `Hanja` again to move to the next candidate.

- Order: longer words first → (at equal length) the word ending right at the cursor → the word starting right at the cursor → a word straddling the cursor.
- Example: `국어|교육` goes 국어교육 → 국어 → 교육 → 어교 → 어 → 교 (built-in dictionary; less familiar words such as `어교` (魚膠) can appear in between). To convert only "국어": `Hanja` twice, then a digit.
- After the last candidate the emoji popup opens. It does not loop back to the first one.
- The candidate list does not change while the popup is open.

The diagram and table are under "Pick the length you want in a compound word" in [user manual §4.2](../user-guide/README-en.md#42-hanja-conversion).

---

## Q37. Some apps cannot convert words I already typed.

**It is a limit of the input method protocol the app uses.** In these apps, press `Hanja` right after typing the word, before adding a particle or a space. Pressing it with the cursor on, or a selection over, a word you already typed opens the emoji popup. No text is deleted or changed.

Hanja word conversion comes in three forms, and they need different things.

| Form | What the input method needs |
|---|---|
| The word just typed | The characters the input method itself remembers you just typed. From the app it only needs "delete N characters and insert the hanja" |
| The word at the cursor, a selected range | The **text around the cursor and the selection** in the app's document. The app has to tell the input method |

Modern input method protocols (Windows TSF, the Linux GTK/Qt input-method modules, Wayland text-input) report the surrounding text. Old ones do not.

- **Windows IMM32**: the input method holds only the characters being composed and cannot see the document. It can look around the cursor only if the app answers a separate "reconversion" request; whether an app answers, and whether answering changes its selection, differs per app. UNIM uses this request only in **Qt apps (measured with Telegram)**, where that behaviour has been checked.
- **Linux XIM**: the protocol has no way to exchange the surrounding text.
- **Chromium/Electron apps on X11**: Chromium does not pass the surrounding text to the GTK input method.
- **Terminals**: the screen is not an editable document, so there is no surrounding text.
- **Pure Wayland (KDE, Sway, etc.)**: the surrounding text arrives, but the input method cannot see mouse selections, so the word-at-the-cursor method is still turned off.

**What to do**

1. Type the word and press `Hanja` **before adding a particle or a space**. It converts in one step.
2. For a word you already typed, delete it, retype it and press the key right after.
3. On Linux, check whether the app can be connected through a UNIM input-method module instead of XIM (GTK/Qt modules — [user manual §3](../user-guide/README-en.md#3-per-environment-setup)). With a module all three forms usually work (exceptions are in the §4.2 table).

What works in which app is tabulated in [user manual §4.2 "Differences by app"](../user-guide/README-en.md#differences-by-app). If you can help push past these limits (measuring other request methods, upstream patches, etc.), see [README — Known limitations and help wanted](https://github.com/from104/unim/blob/main/docs/README-en.md#known-limitations-and-help-wanted).

---

## Q38. Does voice input send my voice anywhere? Why is the model downloaded separately?

**It sends nothing.** Speech recognition runs only on your computer: neither your voice nor the recognized text goes out over the internet. No cloud recognition service is involved, so no account is needed. That is also why the model file (about 40 MB to 1.4 GB) has to live on your computer; it is not in the package, so you download it **once**. After that, voice input works offline.

- **Which model**: with a dedicated (non-integrated) graphics card, Cohere Transcribe 2.0 (about 1.4 GB, Apache-2.0); with only a CPU or integrated graphics, Qwen3-ASR 0.6B (about 850 MB, Apache-2.0). The settings app marks the better fit "Recommended".
- **From where**: official repositories on Hugging Face or GitHub. Before downloading, a consent dialog shows the source, license, size and destination folder, and nothing is downloaded without your consent. The file is verified against a checksum.

<!-- @platform:linux -->
- **How**: settings app, "Voice input", "Recognition model files", "Download…", or `unim-cli voice model download <id>`. If it stops midway it resumes, and `unim-cli voice model remove <id>` deletes it any time.

Step by step: [user guide: Getting a recognition model](../user-guide/README-en.md#getting-a-recognition-model). If something goes wrong: [troubleshooting 15-1](../troubleshooting/README-en.md#15-1-no-voice-model-yet-appears-or-the-model-download-fails).
<!-- @endplatform -->

<!-- @platform:windows -->
- **How**: settings app, Voice Input card, "Recognition model files", "Download…". If it stops midway it resumes, and the same card can delete a model any time. Files are stored in `%LOCALAPPDATA%\unim\models\`.

Step by step: [user guide: Voice input (Windows)](../user-guide/README-en.md#voice-input-windows). If something goes wrong: [troubleshooting 15-1](../troubleshooting/README-en.md#15-1-no-voice-model-yet-appears-or-the-model-download-fails).
<!-- @endplatform -->

<!-- @platform:windows -->
**Does it work on Windows?** Yes. Since 0.5.2 it is installed together with UNIM; download a recognition model in the settings app to start using it (until then the voice bar and hotkey do not appear). The default hotkey is `Ctrl+Shift+Insert`; change it in the settings app. It is for x64 (AMD64) Windows only. Apps that were already running when you installed or updated UNIM do not receive the text until you **restart them (or sign out and back in, or reboot)**. Recognition stays on this computer, as on Linux. It is intentionally not entered into password fields. If it does not work, see [Troubleshooting](../troubleshooting/README-en.md#15-2-windows--voice-input-does-not-work).
<!-- @endplatform -->

## Q39. How do I install voice input?

It is **optional** and not part of the default install. Install it separately as below, then download a recognition model once (Q38 above).

<!-- @platform:linux -->
- **Linux**: run `install.sh`, which asks whether to install voice input too (`--with-voice` installs it without asking, `--no-voice` skips it without asking), or download `unim-voice_*.deb` (or `unim-voice-*.rpm`) from the [releases page](https://github.com/from104/unim/releases) and install it with `sudo apt install ./unim-voice_*.deb` (`sudo dnf install ./unim-voice-*.rpm`). A graphics card is used through Vulkan.
<!-- @endplatform -->

<!-- @platform:windows -->
- **Windows**: nothing extra to install. It is part of UNIM (since 0.5.2), and upgrading UNIM removes the separate "UNIM Voice Input" of 0.5.1 or older.
<!-- @endplatform -->

After installing, download a model in the settings app's "Voice input" page and press `Ctrl+Shift+Insert` to start. On Linux, to remove it uninstall only the `unim-voice` package; UNIM itself is not affected. On Windows it is part of UNIM and is not removed separately; deleting the downloaded models makes the voice bar and hotkey disappear again.

---

## Q40. The voice input hotkey conflicts with another program.

Change the default `Ctrl+Shift+Insert` to another combination under the settings app's "Voice input", "Voice input toggle hotkey".

<!-- @platform:linux -->
On Linux you can also use the CLI. Give several keys separated by commas, or leave it empty to turn the hotkey off (the microphone button on the small voice bar still works).

```bash
unim-cli config set voice-toggle-keys "Ctrl+Shift+Insert,Super+F10"
```
<!-- @endplatform -->

<!-- @platform:windows -->
On Windows, if another program already holds the same key and registration fails, a notice appears; change it to another combination in the settings app. The checklist for when voice input does not work is in [Troubleshooting](../troubleshooting/README-en.md#15-2-windows--voice-input-does-not-work).
<!-- @endplatform -->

---

## Q41. What changes when I upgrade to 0.5.3?

**From 0.5.2**

- **Two new shortcuts.** `Ctrl+Shift+F12` shows and hides the screen keyboard, and `Ctrl+Shift+F11` turns typing with the numeric keypad on and off. If they clash with an app you use, change or clear them in the settings app.
- **Typing with the numeric keypad starts off.** Until you choose a keypad layout on the Layout page or press `Ctrl+Shift+F11`, the keypad types digits as before.
- Settings, your own layouts and dictionaries carry over. Galmadeuli layout files made with 0.5.3 cannot be read by 0.5.2 or older.

**From 0.5.1 or older, in addition**

- **Settings files become JSON.** On the first run UNIM converts the old YAML settings and user dictionaries once and keeps the old files. If you go back to 0.5.1 it reads the old settings, but not values changed in the meantime.
- **The voice model list changes.** Zipformer Korean and Dolphin small are gone, and Qwen3-ASR 0.6B is new. Old model files you downloaded stay on disk; delete them yourself if you no longer need them.
- **Check the recognition model.** The voice program of 0.5.1 reads the old YAML settings, and this version reads the JSON settings. If the model is not the one you used, choose it again under Voice Input in the settings app.
<!-- @platform:linux -->
- **Log out and back in once.** On GNOME this is the last time: updates after 0.5.2 switch by themselves without a re-login (see [Updating on GNOME](../user-guide/README-en.md#updating-on-gnome)).
- **On GNOME Wayland, the UNIM extension handles Korean input by default (`enable-ime`).** If you turned it off yourself, it stays off.
<!-- @endplatform -->
<!-- @platform:windows -->
- **The separate "UNIM Voice Input" is removed automatically**, because voice input is now part of UNIM. Downloaded models and settings stay.
- **Reboot or sign in again** after installing. Apps left open keep using the old input method until you restart them.
<!-- @endplatform -->

The full list is in the [changelog](../../CHANGELOG-en.md).

---

## Read more

- [User manual](../user-guide/README-en.md)
- [Troubleshooting](../troubleshooting/README-en.md)
- [Changelog](../../CHANGELOG-en.md) — every release in detail
- [Releases](https://github.com/from104/unim/releases)
- [`docs/dev/architecture/IME_BEHAVIOR.md`](../../dev/architecture/IME_BEHAVIOR.md)
- [`POPUP_SPEC.md`](../../dev/specs/POPUP_SPEC.md)
