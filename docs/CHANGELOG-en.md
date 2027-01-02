# Changelog

All notable changes to the UNIM (Universal Next-generation Input Method) project are recorded in this file.

The format is based on [Keep a Changelog] and this project follows [Semantic Versioning].

## [Unreleased]

### Added

- Sebeolsik: an option (off by default) to type the finals `ㄲ` and `ㅆ` only with their own keys. When on, pressing the final `ㄱ` or `ㅅ` twice no longer makes them. It is under Layout Options and appears only in layouts that have both keys (390, Final, 3-P3 and others).
- Symbol tables for double consonants. Type one double consonant and press the Hanja key: ㄲ opens extended Latin, ㄸ hiragana, ㅃ katakana and ㅆ Cyrillic
- `€` in the ㄹ symbol table, and `®`, `▒` and `㉾` in the ㅁ table
- Signed apt and dnf repository at `unim.atit.dev/linux`. The one-line installer registers it, so new versions arrive with `apt upgrade` or `dnf upgrade`. On an existing installation, run `install.sh --update` once to register it. Distributions that cannot use the repository still get a direct download, which `--no-repo` also selects.
- Undo an automatic correction with `Backspace`. Delete back to the corrected spot and press it once more to get back what you typed and the Korean/English mode you were in. It works even if you typed a few more letters before noticing, for up to 15 presses. Holding the key down, or moving the cursor first, only deletes
- Typing without the Korean/English key. Each time you finish a word with Space, it is set to the likelier language. It works best with Dubeolsik; one-letter words and text that often mixes Korean and English can come out wrong. Turn it on under Typo Correction in the settings app or with `unim-cli config set auto-typefix-keyless true`. It is off by default
- Build provenance for every release file, showing it was built by GitHub Actions in this repository. Check it with `gh attestation verify <file> --repo from104/unim`. Files of a published release are locked and cannot be replaced

### Changed

- AutoTypeFix now decides between Korean and English with a small judging model. Correctly typed English such as `didn't` or `work.` is almost never turned into Korean any more, and it fixes more English typed in Korean mode, including commands and English words with a Korean particle such as `GUI는`. This "Model correction" runs only on this computer and never sends what you type. To go back to "Rule correction", turn off "Model correction" in the settings app or run `unim-cli config set auto-typefix-method rules`
- English typed by mistake in Korean mode is now corrected from 3 letters (it used to be 5). Short words that could be correct Korean (`the` = `솓`) are left alone. The value in an existing settings file does not change; you can change it in the advanced settings of the AutoTypeFix page
- Undoing a correction now adds the word to the suppressed words right away (before, you had to delete it and type it again). The whole word is remembered, so other words that start the same way are still corrected. Model correction uses these records to be more careful with the same word. They stay on this computer, and nothing typed in password fields is recorded. "Rollback Detection" in the settings app is now called "Personal learning"
- The shortest text that AutoTypeFix corrects can be lowered to 1 Korean syllable and 2 English letters. The "Aggressive" strength now uses these values. The lower they are, the more often correct text may be changed
- Voice input: after half a second of silence, what you have said so far is recognized ahead of time. Text appears sooner than when recognition started only after the full two-second pause, while the text and the places where sentences are cut stay the same. If you keep talking, the early result is thrown away
- Voice input: without a GPU, the number of computing threads now follows the number of physical cores (at most 8; 3 on PCs with 2 cores and 4 threads). PCs with 4 cores and 8 threads used to run 8 threads, which was slower
- Voice input: without a GPU, turning the microphone on after more than a minute of rest reads the model file ahead of time. This is meant to shorten the unusually long wait for the first sentence on PCs short of memory
- Smaller installation. The settings app, Keymap Studio, Typing Practice and the screen keyboard each carried their own copy of the drawing engine. They now share one library (the `unim-gui` package; `unim_gui.dll` on Windows). On Linux the four apps went from 140 MB to 37 MB
- The Hanja dictionary is stored compressed and unpacked once, at the first lookup. It takes no memory until Hanja is used
- On Linux the daemon, `unim-cli`, the XIM server and the Wayland frontend share one copy of the input engine, and the tray and popup share one copy of their code. The Hanja dictionary is also a single shared file. Together with the compression above, everything except the graphical apps went from 56 MB to 26 MB
- On Windows the Hanja dictionary is installed as one file (`hanja-1.dat`) and every application shares one copy of it in memory. Applications no longer unpack their own
- Release packages are built with a profile that favors size and speed (`dist`). To build it yourself: `make build PROFILE=dist`
- Snippets: the text is limited to 255 characters with no line breaks (previously several lines, up to 10,000 characters). This also settles the line breaks that went missing in Chrome on Windows
- Snippets: abbreviations accept only Hangul, English letters, digits and the symbols `- _ + = / : ; , ! ? @ # $ % ^ & * ~ |`; the trigger accepts only 1 to 4 ASCII symbols
- Snippets: existing entries that break the new rules are kept but do not expand. Select the ⚠ entries in the snippet list in Settings and fix them to use them again. A trigger that breaks the rules works as `..`
- Snippets: Enter in the text field saves, in both the add window and Settings

### Fixed

- Voice input (Linux): the speech engine in the deb and rpm packages was built without CPU acceleration (AVX2 and the like), so it was very slow without a GPU. The packages now carry computing libraries for each kind of CPU and pick the right one at run time. Older CPUs without AVX2 still work
- On Windows, password fields and the UNIM settings app typed with the Windows layout even when a non-QWERTY English layout (Dvorak, Colemak, one you made yourself and so on) was chosen. Both now use the chosen layout. What you type in a password field is never remembered or logged. The file that does this, `unim_charhook.dll`, is not loaded while you use QWERTY. If the first field you enter after starting an app is a password field, it may still use the Windows layout until you visit another text field
- GNOME Wayland: clicking a candidate after turning the page of the Hanja or special-character popup entered the one at the same place on the first page. Right-click favorites in the Hanja popup now also apply to the candidate you click
- Voice input (Linux): the small voice bar appeared even when the voice package (`unim-voice`) was not installed
- The daemon's `GetConfig` and `GetConfigJson` returned the old value right after you turned numeric keypad input or AutoTypeFix on or off with a shortcut, or changed a setting with `unim-cli`
- The Hanja dictionary had no `범용(汎用)`, and the Hanja for `범용전자계산기`, `희토류광물` and `희토류코발트자석` was partly left in Hangul
- `◇` was listed twice in the ㅎ symbol table. The first one is now `♢`, the pair of `♦`
- The symbol category table in the user guide did not match the actual contents for ㅅ, ㅈ and ㅊ
- Standard Dubeolsik: typing the same final consonant twice no longer makes `ㄲ` or `ㅆ`. Use Shift for them. Repeating a consonant works only in the no-shift Dubeolsik layout.
- Sebeolsik 390 and Final: five shifted keys typed the wrong character. In 390, `Shift+S` is ㄶ. In Final, `Shift+F` is ㄻ, `Shift+4` is ㄿ, `Shift+5` is ㄾ, and `Shift+=` is `+`. Both layout definitions are now version 1.2
- Ahnmatae keyboard guide: the order for tense consonants, the places of the double quotes and typography symbols, and the relation between moachigi and bidirectional combining did not match the actual behavior
- Settings app: if you deleted a suppressed word, a user dictionary word, a Hanja user dictionary entry or a text snippet and pressed [Undo], the deleted content was lost when the file could not be written. [Undo] now comes back so you can press it again
- Settings app: [Undo] could disappear as soon as it appeared after you deleted a text snippet
- English input on the numeric keypad: typing an abbreviation and `..`, then pressing `0` (space), did not expand the snippet
- Settings: when the settings app, `unim-cli`, the input method and the voice bar saved at the same moment, one of the changes was lost
- Windows: pressing the AutoTypeFix shortcut right after another program changed the settings, or saving from the fallback settings window inside the input method, put the changed settings back to their old values
- Windows: Backspace in the special character popup did not close it, and the initial consonant that was not deleted got mixed in before the next letter
- AutoTypeFix: with rule-based correction, if you typed Korean, paused for more than 5 seconds and then typed an English word without a space, the text from before the pause was deleted too. Now only that word is corrected, and it is left alone if its first key joined the previous syllable as a final consonant

## [0.5.3] 2027-01-01

### Added

#### Screen keyboard

- Screen keyboard (`unim-osk`). Keys pressed with a mouse or touch go to the app you are using, and Korean composition, Hanja, AutoTypeFix and snippets work as on a physical keyboard. There are four boards (Full size, Small, One hand, Numbers), and the keys show your current layout. A view-only mode shows the layout without typing. Open it from the app list (the Start menu on Windows), the Accessibility page of the settings app, or the tray or GNOME menu. It works on X11, KDE, wlroots compositors (Sway, labwc), GNOME (needs the extension) and Windows, but not on login and lock screens
- Accessibility settings of the screen keyboard: dwell click, minimum press time, ignoring repeated presses, scanning with one or two switches, gamepad buttons as switches, high contrast, text size, reduced motion, opening at login, and opening by itself in text fields (Linux only)
- Keys you press on the physical keyboard light up on the screen keyboard and in the numeric keypad window. This never happens in password fields, and "Show keys you press on the keyboard" in the screen keyboard's Settings turns it off
- Opacity of the screen keyboard and the numeric keypad window can be set from 50 to 100% (initially 100% for the screen keyboard and 70% for the keypad window). `Ctrl+Shift+F12` opens and closes the screen keyboard; change or clear the shortcut under "Screen keyboard shortcut" in the settings app or with `unim-cli config set screen-keyboard-keys`
- Drag any part of the screen keyboard's toolbar without a button, or the top row of the numeric keypad window except "−", to move the window

#### Hangul and English on the numeric keypad

- Type Hangul on the numeric keypad with a phone layout: Cheonjiin, Naratgul or Sky. Choose it in the settings app under Layout, "Numeric keypad layout", or with `unim-cli config set korean-keypad-layout ko_pad_cheonjiin`. It is off by default and works alongside the usual Korean layout while NumLock is on. `+` commits or types a space, `-` deletes, and `/` switches Korean/English. The top phone row can sit on 7 8 9 or on 1 2 3, and a pause of 0.5 to 3 seconds can start a new letter (off by default). In password fields the keypad types digits. Layout files of this kind use `"type": "keypad"` (schema_version 6), which UNIM 0.5.2 and older do not read
- `Ctrl+Shift+F11` turns typing on the numeric keypad on and off. The chosen keypad layout is kept while it is off, and Cheonjiin is used if none was chosen. The tray, GNOME panel and Windows language indicator menus can also turn it on and off. Change or clear the shortcut under "Numeric keypad typing shortcut" in the settings app or with `unim-cli config set keypad-keys`
- Type English on the numeric keypad. In English mode the keypad becomes a phone keypad (abc, def …) and repeated presses pick the letter. The digit comes last, `0` types a space, `*` switches case and `+` moves on to the next letter. It needs no setting of its own: it works whenever a numeric keypad layout is on
- Numeric keypad layout window. While you can type letters on the keypad, a see-through window in the corner shows the layout. Press Num Lock twice or "−" to fold it into a small button, drag it anywhere, or press its keys. Press the layout name in its top row to choose the Hangul layout. Turn it off with "Show the layout in a small window" in the settings app or `unim-cli config set korean-keypad-popup false`. On Linux it needs the screen keyboard package (`unim-osk`)

#### Built-in layouts

- Built-in 3-P3 (`ko_3bul_p3`), 3-P2 (`ko_3bul_p2`) and Sin-Sebeolsik P2 (`ko_3bul_sin3_p2`) layouts. All three are galma layouts made by [팥알](https://pat.im) and are included with the author's permission. With the double-final option under Layout Options, Shift types a double final in one stroke. If you added a layout with the same name yourself, yours stays in use
- 16 more built-in Sebeolsik layouts: 3-87, 3-89, Ahn Jong-hyeok No-shift, 3-95, 3-2011, 3-2012, Hangul Munhwawon 314, 3-2014, 3-2015, 3-2015M, 3-2015P, 3-18Na, and Sin-Sebeolsik 1995, 2003, 2012 and 2015. They were checked against published charts; authors and sources are listed in the layout files, `NOTICE` and the FAQ

#### Choosing and making layouts

- Quick selection menus. Change the Korean layout, the English layout, the numeric keypad and the voice model right from the menu of the Linux tray icon, the GNOME panel or the Windows language indicator (`한`/`A`). Layouts you added are listed too, and only voice models you have downloaded are shown. A new voice model is used the next time you turn voice input on
- "Restart UNIM" in the menu of the Linux tray icon, the GNOME panel and the Windows language indicator. On Linux it starts the daemon, popup and voice service afresh without logging out, and on GNOME it restarts the extension too. If a new version is installed, UNIM switches to it. X11 apps and apps using UNIM's GTK or Qt module must be restarted afterwards. On Windows it starts afresh the program behind the popup, notices and voice input
- Settings app: the Korean Layout list is grouped into Dubeolsik, Sebeolsik, Sebeolsik galma and Sebeolsik moachigi. The group comes from the structure of the layout file, and at first only the group of the current layout is open. Layouts you added are marked "Mine", and the list follows changes in the layouts folder right away
- Settings app: an Edit button next to Korean Layout opens the chosen layout in Keymap Studio. For a built-in layout, Keymap Studio offers to make a copy. On the command line, use `unim-keymap-studio --edit NAME`. If the copy's display name is already taken by another layout, “copy” (or “사본” after a Korean name) is added so the list tells them apart
- Settings app: "Add a layout from a file" on the Layout page. Pick a layout file (`.json`) and it appears in the layout list of its language right away. If the file cannot be used, the reason is shown. If a layout with the same name exists, UNIM asks before replacing it and keeps the old file as `.bak`
- You can type with an English layout you made yourself. An English layout saved in Keymap Studio, or added with "Add a layout from a file", appears in the English Layout list of the settings app, with an Edit button next to it. AutoTypeFix, Korean typing, the key labels in the symbol and emoji popups, and `unim-cli` (`config set english-layout`, `convert -e`) follow the same layout. Keys left empty type their QWERTY character
- Keymap Studio: a "Try typing" tab. Type with your edits on your keyboard or the on-screen board without saving. Works for Korean and English layouts and does not change the layout your system uses
- Support for galma layouts (3-P3, Sin Sebeolsik and others), where one key types a vowel after an initial and a final consonant after a vowel. On 3-P3, `h` `r` `d` now gives `넣`. Layout files describe this with the `galma` field in `key_meta` (schema_version 5), and AutoTypeFix and typing practice follow the same rule. Keymap studio edits it on the Extended tab, and "Fill galma from the Shift row" fills all keys at once. UNIM 0.5.2 and older do not read schema_version 5 files

#### Voice input

- Voice input: voice keywords. Add words that are often misheard, such as names and technical terms, in the settings app under Voice keywords or with `unim-cli voice keyword add`, and the recognition model is told about them in advance. Used by the Qwen3-ASR, Whisper and TinyASR models; the Cohere models cannot take keywords. Turn it off per model with Use keywords under Model options
- Voice input: TinyASR, a small recognition model (about 40 MB to download, around 125 MB of memory, CPU only). Download it under "Recognition model files" in the settings app. It is less accurate than Qwen3-ASR 0.6B, the model recommended for CPUs. Its engine is GPL-3.0-or-later, so it runs as a separate program (`unim-voice-engine-tinyasr`), and it can only compute: it cannot reach your files, the network or other programs

#### Command line (`unim-cli`)

- `unim-cli --json`: every command prints its result as one JSON object. Failures carry an `error.code` that does not depend on the language, how to fix it and the accepted values, which suits scripts and AI agents
- New `unim-cli` commands: `config get`, `config unset`, `config keys` (accepted values and default of every key), `layout`, `snippet get`, `daemon status` and `convert --text`. A mistyped name gets a suggestion

### Changed

- `unim-cli` was rewritten. The commands and setting keys of 0.5.2 still work; the look of `config show` and of messages changed
- `unim-cli config reset`, and `clear` for the word and Hanja lists, need `-y` when not run in a terminal. `config reset` keeps the current file as `config.json.backup-…`
- `unim-cli config set` refuses unknown shortcuts and rule sets instead of warning and saving them. Commands that only show settings no longer create or change the settings file
- `unim-cli trigger` with an unknown action, and removing a voice model that is not there, now fail (the exit code used to be 0)
- `unim-cli dict` without a subcommand shows the help and exits with code 2 (it used to be 0). `unim-cli config` still shows the current settings
- `unim-cli dict blacklist remove` takes words as well as numbers
- Windows: after you correct a word typed in English mode with Backspace and the like, AutoTypeFix leaves that word alone, as it already does on Linux
- Linux packages: the screen keyboard is a new package, `unim-osk`. Installing or upgrading the full package `unim` brings it in

### Fixed

#### Installation and stability

- Windows: the MSI rolled back with error 1603 on PCs without the Visual C++ Redistributable, such as a fresh Windows 11. The installer now carries the runtime it needs, so nothing has to be installed first
- Linux: a single malformed D-Bus message (sent by any program running as you) could leave the daemon, XIM, pure Wayland, popup or voice process running but no longer answering, so Korean input stopped until you logged in again (zbus advisory RUSTSEC-2026-0724). The later advisories RUSTSEC-2026-0740 and 0741, and RUSTSEC-2026-0752 (the daemon could hang at the moment an input field connected through IBus was closed), are resolved by moving to zbus 5.19.3. Such a message no longer stops them, and if the connection is lost for another reason they restart within a few seconds (voice input starts again the next time you turn it on). X11 apps that were already open may need a restart to type Korean again
- Linux: when the tray icon started before the daemon was running, the icon never appeared and stayed stuck. The first request that woke the daemon got no reply
- `install.sh`: updating from 0.5.2 or later on GNOME no longer tells you to log out and back in

#### Settings and user data

- Hanja bookmarks (★) no longer disappear when you add them from two apps in turn, or when the bookmark file could not be read once. Each change now updates only that entry in the latest file, and bookmarks added in one app show up the next time the Hanja popup opens in another. If the file cannot be read or written, the star stays as it was. A damaged file is kept as `hanja-bookmarks.json.broken-…` instead of being overwritten
- Running several `unim-cli` commands at the same time could lose changes to settings, snippets, word lists and the Hanja dictionary
- Linux: changing one setting could bring back old values of settings changed just before with `unim-cli config`, an AutoTypeFix shortcut or by editing the file
- Settings: if you changed the voice model or device with `unim-cli` while the settings app was open, changing another voice setting in the app brought the old value back
- Settings: switches, drop-downs, sliders and presets no longer look applied when saving fails. They go back to the saved values and the reason is shown at the bottom. Text you typed in a field is kept and goes in with the next save
- Windows: saving in the fallback settings dialog no longer replaces a layout you added yourself with a built-in one
- GNOME extension: if the daemon could not hand over the settings at startup (for example when the settings file was briefly unreadable), shortcuts, automatic English switching and notification settings stayed inactive until a setting was changed. The extension now keeps asking until it gets them

#### AutoTypeFix and Korean/English conversion

- Linux: pressing `Ctrl+Z` right after an automatic correction now restores what you typed. Before, undoing a Korean-to-English correction lost the original text, undoing an English-to-Korean one could also delete the character before the word, and on GNOME Wayland the app's own undo ran instead. If UNIM cannot confirm that the corrected word is right before the cursor, it passes `Ctrl+Z` to the app
- Windows terminals: when the app stalled for a moment while AutoTypeFix was deleting the original text, keys typed meanwhile went in first and the start of the original stayed (`dkssud ` → `dk안녀`). Those keys now wait until the deletion is done, giving `안녕`
- Windows: after clearing English-mode text with Esc, Backspace and the like and typing again, AutoTypeFix also counted the keys of the cleared text and doubled characters (`wn` Esc `wnth` → `주주소`)
- Korean-to-English conversion with Ahnmatae and Sebeolsik 390 no longer drops or changes letters of some syllables, such as `카` and `왜`
- Korean-to-English conversion, both of selected text and with `unim-cli -d`, no longer deletes letters typed on their own such as `ㅠㅠ` and `ㅋㅋ`
- On Linux, turning a word such as `process` typed in Korean mode into English also deleted the character before the word
- On Linux, AutoTypeFix could delete other characters before the cursor if you clicked elsewhere in the middle of a word and kept typing, or did so after moving with the arrow keys in GTK apps (in GTK4 apps, also after Backspace in English mode)
- Linux: holding down a shortcut that turns AutoTypeFix on or off (such as `Shift+F8`) switched it back right away. GTK and XIM apps do not tell UNIM whether a key is being held, so there a second press within one second also counts as holding

#### Typing

- Windows: in apps that hide committed text from the input method, such as Notepad, moving the caret with the arrow keys or a click and then converting a Hanja word could join what you type now with syllables typed before the move, and delete a different character before the caret (type `대한민`, erase `민`, press ←, type `국` and press the Hanja key: `대` was lost). Only text typed after the move is converted now
- Choosing or cancelling a symbol with the Hanja key while a word is being composed (word mode) no longer drops the syllables before the initial consonant
- Windows: with AutoTypeFix (English→Korean) off, non-QWERTY English layouts such as Colemak and Dvorak still typed as QWERTY. Password fields and the UNIM settings app still follow the Windows layout
- Per-key rules of a Korean layout (`key_meta`) no longer land on the wrong keys when the English layout is not QWERTY. With Sebeolsik 390 and Dvorak, typing `ㅏ` after the `ㅗ` on the `v` position used to join into `과`. Key names now mean QWERTY positions
- Punctuation typed in Korean mode no longer turns into other characters when the English layout is not QWERTY. With Dubeolsik, the `.` position gave `v` on Dvorak, and the `;` position gave `o` on Colemak and `i` on Workman. Digits and symbols in Korean mode now follow QWERTY positions whatever the English layout is, including layouts you made, and AutoTypeFix and Korean/English text conversion (also in `unim-cli`) follow the same positions
- Typing `}` (Shift+`]`) on Colemak and Workman no longer enters a space
- Linux: digits typed on the numeric keypad did not appear in GTK apps that use the UNIM GTK module (mostly X11 sessions)
- Typing digits on the numeric keypad now stops voice input, like the other character keys

#### Command line and typing practice

- `unim-cli` text conversion emptied the file when input and output were the same file
- `unim-cli config interactive` crashed when not run in a terminal
- `unim-cli -k` (text conversion) refused every layout except five, including `anmatae`, which its help text listed. It now takes any built-in or user Korean layout by name, such as `-k ko_3bul_p3`
- Typing practice: the close button in the About window is now level with the title

### Known issues

#### Not fixed yet

- AutoTypeFix: in English mode, contractions (`didn't`), words with punctuation attached (`work.`) and names missing from the English dictionary (`American`) can be wrongly turned into Korean. Press `Ctrl+Z` right away to undo it, or turn correction off for a while with `Shift+F8` when typing a lot of English
- Snippets: in Chrome on Windows, a text with several lines loses its line breaks
- Voice input (Linux): the speech engine in the deb and rpm packages is built without CPU acceleration (AVX2 and the like), so recognition is slow with every model except TinyASR when no GPU is used. On one PC the Cohere model took on average 14 (8 threads) to 28 (4 threads) times as long as a build with the acceleration on. Windows is not affected. A fix is planned for the next version
- AutoTypeFix: in Telegram on Windows, correcting the first word right after switching between Korean and English can leave the last syllable unfinished (`dkssud` becomes `안녀ㅇ`). This was not rechecked in Telegram with the released build. It does not happen in Windows Terminal or WPF apps
- AutoTypeFix (Linux): if you pause for more than 5 seconds with a letter still being composed, or press Backspace, and then type an English word without a space, the character before the word can be deleted. Clicking elsewhere within 0.4 seconds of the last key and typing on can do the same
- Wayland other than GNOME (KDE Plasma 6, Sway, labwc, Hyprland and others): the Hanja, special-character and emoji popups and the voice bar cannot be relied on. The released packages lack the part that places a window next to the cursor there (`gtk4-layer-shell`), so the voice bar is not drawn, and on Sway the popup closes as soon as it opens (popups on other compositors were not checked). Typing Korean works. Use an X11 session or GNOME if you need the popups
- GNOME Wayland: after moving to another page of the Hanja popup, clicking a candidate inserts the one at the same place on the first page instead (for example, on page two of 「하」 clicking `厦` inserts `夏`). Bookmarking by right-click also lands on the first page's candidate. Choosing with the keyboard works correctly
- Voice input (GNOME): the small voice bar appears on the screen even when the voice package (`unim-voice`) is not installed. Turn it off with `unim-cli config set voice-bar-visible false`
- Settings: if `unim-cli` and the daemon (or the settings app) save at exactly the same moment, one of the changes can be lost. Also, a settings app that is already open does not show a layout picked in the quick selection menu right away; the saved value is correct

#### Known limits

- The new default shortcuts `Ctrl+Shift+F12` (screen keyboard) and `Ctrl+Shift+F11` (typing with the numeric keypad) act before anything an app does with the same keys, such as printing in Word or hiding tool windows in JetBrains IDEs (both `Ctrl+Shift+F12`). If they clash, change or clear them in the settings app. On Windows, the screen keyboard shortcut does not work while another program holds `Ctrl+Shift+F12` as a global hotkey
- Voice input: if you upgrade while still using the voice program of 0.5.1, the recognition model may have changed. Version 0.5.1 reads the old settings file (`config.yaml`), and 0.5.2 and later read `config.json`. If it differs, choose your model again under Voice Input in the settings app
- Snippets: Windows apps that never show committed text to the input method (IMM32 apps such as KakaoTalk, Hancom Hangul and Telegram) are handled by remembering what you just typed. The two dots of `..` must follow each other within 0.25 seconds, and moving or pressing the mouse while typing the abbreviation cancels it. Texts with line breaks or tabs, or longer than 500 characters, do not expand there. Standard legacy fields (WinForms and others) do not expand at all. When nothing expands, the abbreviation you typed stays as is. KakaoTalk has not been tested yet (Telegram and Hancom Hangul have)
- Dubeolsik no-shift: where the previous, already committed syllable cannot be rewritten (apps connected through IBus, legacy fields and IMM32 apps other than terminals on Windows), typing the vowel once more does not pull the final consonant and leaves the text as typed. In Windows terminals, moving or clicking the mouse while typing the word also stops the pull
- Ahnmatae chord input: the chord window is measured from the first key. Slowly overlapped chords of many keys can split into two syllables; widen the window in settings if that happens
- GNOME 48 and later: opening the overview with the Super key, or another window coming to the front by itself, during composition drops the composing text — upstream mutter bug (mutter#4293). Switching with Alt+Tab, Alt+Esc or Super+Tab keeps it (checked on GNOME 48.7 and 50.1)
- On `input-method-v2` compositors such as sway and labwc, moving to another window during composition drops the composing text — protocol limitation
- In an X11 session, Flatpak Qt apps get no automatic setup and cannot type Korean — set a per-app `QT_IM_MODULE=ibus` override (user guide §3.1)
- XIM: `unim-xim` does not start inside a container that sees only the X server's abstract socket and not its file socket (`/tmp/.X11-unix/X<N>`). Normal desktops are not affected
- Windows: apps that take input through the legacy IMM32 path, such as KakaoTalk, Hancom Hangul and Telegram, compose one syllable at a time even when the commit unit is "word" (that path handles only one composing character)
- Screen keyboard: in Windows apps that do not show the text before the caret, such as console windows, snippets typed by clicking on-screen keys may not expand, and AutoTypeFix may not act in terminals
- TinyASR (Windows): the empty app profile (AppContainer) that confines the engine is created once per user and stays after UNIM is removed
- Showing keys you press: when a program such as `sudo` asks for a password in a terminal, UNIM cannot tell it is a password, so the keys light up. Turn off "Show keys you press on the keyboard" when others can see your screen

## [0.5.2] 2026-12-27

### Added

- GNOME: upgrading the package now takes effect without logging out. When you pause typing, the extension, daemon, popup and voice service switch together, and the focused field and Korean/English mode carry over. If an app is open that could not type Korean again until restarted once the daemon changes (X11 apps, apps using UNIM's GTK or Qt module), nothing switches and a notification offers "Switch now". This works for upgrades from 0.5.2 on; going from 0.5.1 or older to 0.5.2 still needs one re-login
- Text snippets: type a registered abbreviation followed by `..` and it turns into the registered text (`mail..` becomes your e-mail address). `Shift+Backspace` right after restores what you typed, and `Ctrl+Shift+F8` opens a window for adding a snippet (selected text fills the abbreviation field). The new Snippets page in the settings app adds, edits, searches, sorts, imports and exports entries; `unim-cli snippet` (`list`, `add`, `edit`, `remove`, `import`, `export`, `path`) does the same. Snippets act only when at least one is registered and take priority over AutoTypeFix. They are off in password fields, and abbreviations and texts are never logged. They are stored in `snippets.toml` in the settings folder.
- Dubeolsik no-shift layout (`ko_2bul_noshift`): type 2-set Korean without Shift. The same consonant twice makes a double consonant (`ㄱㄱㅗ` gives `꼬`), `ㅕㅣ` gives `ㅖ` and `ㅑㅣ` gives `ㅒ`. Where a final consonant meets the next initial, it splits like the standard layout (`ㅎㅏㄱㄱㅛ` gives `학교`), and typing the last vowel once more pulls the final over into a double initial (`ㅎㅏㄱㄱㅛㅛ` gives `하꾜`). Backspace right after, or the same vowel again, undoes the pull (the latter can be turned off with `korean-vowel-pull-stretch-cancel`). Layout files turn this on with the `supports_vowel_pull` field of `schema_version` 4.
- Splitting a lone double consonant: when only a double initial made by tapping the same consonant twice is being composed (no vowel, no earlier letter in the word), Space commits two single consonants (`ㄱ`,`ㄱ`,Space gives `ㄱㄱ `). It works on Sebeolsik layouts and on 2-set no-shift. The layout spec gets a `unpack_lone_double_on_space` field (schema_version 4, default off; `ko_2bul_noshift` and `ko_3bul_noshift` write `false`), and the setting `engine.korean.unpack_lone_double` (`layout`, `on`, `off`; default `layout`) overrides it. Available in the settings app, `unim-cli config set korean-unpack-lone-double`, D-Bus `korean_unpack_lone_double`, the Windows fallback settings dialog and keymap studio. `ko_3bul_noshift` moves to schema_version 4 (version 1.1) with no other change.
- Per-model voice options: punctuation (keep, remove at sentence end, remove all), transcription language (Korean, English, auto-detect) and number conversion (ITN). Only options the model supports are shown. Set them in the settings app under Voice input, Model options, or with `unim-cli voice model option`. They take effect the next time voice input starts. `unim-voice --wav` accepts `--language`, `--itn` and `--punctuation` for testing.
- GNOME extension: the indicator menu gains an AutoTypeFix check item, reconnect-to-daemon, Keymap Studio, Typing Practice and voice on/off entries. With no daemon connection, a left click on the panel opens the menu, and the panel button's accessible name follows the state.
- GNOME extension: the shortcut rows in preferences open a key-capture dialog (Esc cancels, Backspace disables). An empty value disables the shortcut.
- Settings app, keymap studio and typing practice: an About window shows the version and the Slint attribution.

### Changed

- Settings and user files are now stored as JSON: `config.json`, `typefix-userdict.json`, `typefix-blacklist.json`, `hanja-userdict.json` and `emoji-recent.json` replace the `.yaml` files. On the first start after upgrading, each existing YAML file from 0.5.1 or earlier is converted once and the old file is left in place, so going back to 0.5.1 still reads it (settings changed after the upgrade are not written to the old file). A YAML file that cannot be read is not converted and is left untouched; UNIM then starts with defaults for that file. On D-Bus, `GetConfigYaml` and `SetConfigYaml` are replaced by `GetConfigJson` and `SetConfigJson`. `examples/config/example.json` replaces `example.yaml`.
- AutoTypeFix settings: the four on/off options that tune when a correction is held back are grouped. `skip_on_english_word`, `skip_on_complete_syllable` and `rollback_detection` become `engine.auto_typefix.suppress.english_word`, `.complete_syllable` and `.rollback`, and `user_dict_enabled` becomes `engine.auto_typefix.user_dict.enabled`. Old keys in an existing settings file are read and moved on load, and the next save writes only the new keys. The CLI key names (`auto-typefix-skip-english-word` and so on) and the D-Bus key names (`auto_typefix_skip_on_english_word` and so on) are unchanged.
- The settings app, keymap studio and typing practice have a new design. The three apps and the GNOME extension's menu and preferences share one set of colours and sizes and follow dark and light mode. Keymap studio edits the selected key directly in a side card, marks changed keys and lists them before saving. Typing practice widens the on-screen keyboard to the window and shows WPM per line and the most-missed keys in the results.
- GNOME extension: `enable-ime` now defaults to on. It applies only in a GNOME Wayland session; X11 skips the IME path regardless of the value. Wayland users who never stored a value (and so ran on the old default of off) get it turned on after upgrading; only a value explicitly set to off is kept. Once on, the extension handles Korean input instead of IBus. With IME off, the panel icon and menu header show daemon connection and mode, and the conversion shortcuts report that IME is off instead of "conversion complete". `<Super>e` can clash with the stock GNOME home-folder shortcut and can be changed in preferences (default unchanged).
- Windows: voice input is now part of the main MSI. The separate `unim-voice-<ver>-x64.msi` and `SHA256SUMS-voice-msi` are no longer published. Upgrading UNIM removes the "UNIM Voice Input" of 0.5.1 or older and keeps downloaded models and settings. The voice bar, hotkey and `unim-voice` process do not appear until a recognition model is downloaded. The MSI grew from about 44 MB to about 71 MB. The voice question and `UNIM_VOICE` in `install.ps1` only apply when pinning 0.5.1 or older
- Trimmed the speech model catalog to five models: Cohere Transcribe 2.0, Nano, Qwen3-ASR 0.6B (new, Q8_0, about 850 MB), Qwen3 dysarthria and Whisper dysarthria. Zipformer Korean and Dolphin small were removed after low accuracy on real speech. Files already downloaded for those two (the `zipformer-korean-2024-06-24/` and `dolphin-small-ctc-multi-lang-int8-2025-04-02/` folders under the model folder) stay; delete them by hand if not needed.
- Changed the automatic model order: Cohere 2.0, Qwen3-ASR 0.6B, Whisper dysarthria, then Nano on a GPU; Qwen3-ASR 0.6B, Nano, then Cohere 2.0 on a CPU. The recommended CPU model is now Qwen3-ASR 0.6B instead of Nano.
- Speech engines with no model to choose (currently sherpa-onnx) are hidden from the engine lists in the settings app and the CLI. The engine itself stays.
- On Windows, the settings app now uses its own gear icon (`installer/assets/unim-settings.ico`) for the exe, taskbar, window and Start menu shortcut instead of the product logo, matching Linux.
- Slint for the settings app, keymap studio, and typing practice moves from 1.12.1 to 1.19.1. Building UNIM now needs Rust 1.95 or later (workspace `rust-version` and the deb/rpm build checks).
- Moved the speech engine registry, model catalog, VAD, post-processing and model download into a new crate, `unim-asr`. It does not depend on UNIM config, D-Bus or the IME, so other apps can use the same engines and catalog. The core `unim::config` and `unim::voice_models` paths, config values and `unim-voice` behavior are unchanged.
- Added extensions to `unim-asr` for other apps: per-call language, cancel and word timestamps (`recognize_with`), error classes (`AsrError`, keeping the text of a truncated output), VAD segment positions (`Span`, `Cut`, `prime`), a resampler, transcript hallucination rules and per-language suspicion checks, model download with progress events and cancel (`download`), and device selection (`decide_device`). `unim-voice` behavior is unchanged.
- Added language identification to `unim-asr` (`LangId`, VoxLingua107 ECAPA Q8_0, 27 MB, listed in a separate `LANGID_CATALOG` so it never shows up as a speech model) and microphone support (`capture` feature: `list_mics`, recorder fallback, `MicEvent::Lost` when the recorder dies). The settings app and voice bar read the microphone list with the same parser.
- Development: dependency versions shared by several crates live in `[workspace.dependencies]`. Linux CI runs clippy (any warning fails) and `cargo deny` (security advisories, licenses, sources; `deny.toml`), and Windows CI runs clippy on the Windows crates (not blocking yet). Local targets: `make clippy`, `make clippy-windows`, `make deny`. Dependencies with security advisories were updated (tokio 1.51.6, serde_json 1.0.157, bytes, url, crossbeam-epoch, pulldown-cmark, zip). `once_cell` was replaced by `std::sync::LazyLock`.
- Development: the workspace turns on clippy's strict `pedantic` group for every crate (exceptions are allowed one item at a time with a written reason), and long functions are split. A new internal crate `unim-num` holds the float-integer conversions. Integer narrowing now saturates instead of wrapping.
- Development: major dependency upgrades (zbus 5, gtk4 0.11 and libadwaita 0.9, xim fork 0.6 with x11rb 0.14) and a move to Rust edition 2024. `chrono` is replaced by `jiff` and `daemonize` by in-tree code. Large source files are split into modules by role, with no change in behavior.

### Fixed

- Ahnmatae layout chord input (with the chord window on): a chord holding only an initial and a final consonant at a window boundary no longer vanishes from the screen (e.g. fast overlapped `안녕` gave `아ㅕㅇ`), and a syllable split as [initial] then [medial+final], or [initial+medial] then [final], now merges into the previous syllable instead of scattering jamo at normal typing speed (`한글` gave `ㅎㅏㄴㄱㅡㄹ`). Also fixed: jamo dropped from chords mixed with non-jamo keys or right after a reversed bidirectional combination, ⌫ after a three-key final cluster (ㄾ etc.) erasing the whole syllable, and a pending chord left behind (to be flushed later) on entering a password field, input-category sync, auto-English switch or shortcuts
- Rewriting committed text (AutoTypeFix, hanja word conversion) could delete the wrong characters or lose the next keys when it overlapped with fast typing or a focus change (GTK 3/4, Qt 5/6, XIM, pure Wayland, GNOME extension).
- Three tray icon problems on non-GNOME desktops (KDE, Xfce, sway, …): the icon never appeared when the indicator started before the panel (it now appears as soon as the panel is up); the fixed white icon was invisible on light panels (new tray icons `unim-korean-symbolic` and `unim-english-symbolic` follow the theme's text colour; panels that do not recolour icons, such as waybar, still show them white); the Korean/English marks in the menu were a "✓" character plus spaces and lined up badly (now radio items). The Settings item also gets an icon
- The Qt5/Qt6 input method modules took keys even when no text field had focus, so app shortcuts went into the composition in Korean mode. Keys now pass to the app when the focused widget takes no input method (`inputMethodAccepted()` is false), the same rule as the ibus Qt module. The Korean/English toggle key also goes to the app in that case.
- Linux voice input no longer fails to start when the first recorder (`pw-record`) exits without sending audio. It falls back to `parecord`, then `arecord`.
- GNOME: the voice bar showed English text on Korean systems whose language list has English after Korean, because 17 strings were missing from the Korean translation.
- The settings app, keymap studio, and typing practice no longer abort at startup with an `accesskit_unix` panic when the accessibility (AT-SPI) bus socket is missing. They start without the accessibility connection.
- Typing practice: composing Korean in the middle of the input field appended the text at the end, and a passage could not be renamed when only letter case changed.
- `unim-cli` printed internal message names instead of text when the system language was neither Korean nor English (including `C.UTF-8`). It now falls back to English.
- Windows: the file descriptions of the UNIM programs had a garbled dash (`UNIM Korean IME â€” Settings`), which also showed in the installer's "files in use" window.
- Windows: pressing `Ctrl+Z` right after an automatic typo correction now restores what you typed. Before, Chrome could delete the corrected word together with the text before it (the deletion keys were sent while Ctrl was still held; they are now sent once Ctrl is released), Chrome with word-by-word commit could duplicate the text on the next key, apps such as WPF ran their own undo instead, and undoing a Korean-to-English correction only removed the word. If the text before the caret is no longer the corrected word, `Ctrl+Z` goes to the app untouched
- Settings could be reset to defaults when the settings file could not be read for a moment (locked by another program, access denied). UNIM now leaves the file alone, runs on defaults without saving them, and picks the settings up again once the file is readable. The same goes for the old `config.yaml` and user dictionaries during the upgrade to JSON, and a damaged settings file is replaced only after it has been backed up.
- Windows: symbols, digits and spaces typed in Korean mode, and emoji, did not reach the text fields of the settings app, keymap studio and typing practice; letters typed in English mode did not reach the keymap studio and typing practice either.
- Text snippets: in Linux apps that do not report the text before the cursor, such as terminals, an abbreviation typed as the first word after switching windows, clicking, or using an arrow key or a Ctrl shortcut now expands. So does one typed right after pressing Enter or Tab while a Hangul syllable was being composed. Clicking elsewhere in the middle of an abbreviation and typing on can no longer delete text at the new place
- Text snippets: in Windows terminals (Windows Terminal and Command Prompt windows), an abbreviation now expands even if you pause before typing the trigger. A word that AutoTypeFix has just corrected (`wnth` to `주소`) now also expands when you type the trigger right after it
- In apps that use XIM on GNOME Wayland, such as xterm, using snippets, AutoTypeFix or hanja word conversion, or pressing Enter while composing Korean, opened the "Remote Interaction" permission window, and the text did not change until you allowed it. No permission is needed any more. Typing on quickly after pressing Enter during composition also no longer puts the line break in the wrong place
- The snippet trigger is now saved when you press Enter or leave the field, not while you type (before, deleting `..` could save a single `.`, which left a `.` behind after a snippet expanded)
- A setting changed elsewhere (CLI, tray menu, shortcut) while the settings app was open was put back by the second save in the app. On Windows, the AutoTypeFix shortcut in apps such as KakaoTalk also put back settings changed after the app had started.

### Known issues

#### Not fixed yet

- Snippets: in Chrome on Windows, a text with several lines loses its line breaks.
- AutoTypeFix: in Telegram on Windows, correcting the first word right after switching between Korean and English can leave the last syllable unfinished (`dkssud` becomes `안녀ㅇ`). This was not rechecked in Telegram with the released build. It does not happen in Windows Terminal or WPF apps.
- AutoTypeFix: in Windows terminals, clearing text typed in English mode with Esc and typing another word right away (within 5 seconds by default) makes the correction count the keys typed before Esc as well (clear `wn`, type `wnth`: `주주소`). Clearing while a Korean syllable is being composed is not affected. Switching between Korean and English after clearing, or waiting more than 5 seconds, avoids it.
- AutoTypeFix: on Linux, `Ctrl+Z` right after an automatic correction is not reliable yet. On GNOME Wayland the app's own undo runs instead; elsewhere the original text may not come back, or the character before the word may be deleted too. Delete the wrong word and type it again.

#### Known limits

- Snippets: Windows apps that never show committed text to the input method (IMM32 apps such as KakaoTalk, Hancom Hangul and Telegram) are handled by remembering what you just typed. The two dots of `..` must follow each other within 0.25 seconds, and moving or pressing the mouse while typing the abbreviation cancels it. Texts with line breaks or tabs, or longer than 500 characters, do not expand there. Standard legacy fields (WinForms and others) do not expand at all. When nothing expands, the abbreviation you typed stays as is. KakaoTalk has not been tested yet (Telegram and Hancom Hangul have).
- Dubeolsik no-shift: where the previous, already committed syllable cannot be rewritten (apps connected through IBus, legacy fields and IMM32 apps other than terminals on Windows), typing the vowel once more does not pull the final consonant and leaves the text as typed. In Windows terminals, moving or clicking the mouse while typing the word also stops the pull.
- Ahnmatae chord input: the chord window is measured from the first key. Slowly overlapped chords of many keys can split into two syllables; widen the window in settings if that happens.
- GNOME 48 and later: opening the overview with the Super key, or another window coming to the front by itself, during composition drops the composing text — upstream mutter bug (mutter#4293). Switching with Alt+Tab, Alt+Esc or Super+Tab keeps it (checked on GNOME 48.7 and 50.1)
- On `input-method-v2` compositors such as sway and labwc, moving to another window during composition drops the composing text — protocol limitation
- In an X11 session, Flatpak Qt apps get no automatic setup and cannot type Korean — set a per-app `QT_IM_MODULE=ibus` override (user guide §3.1)
- XIM: `unim-xim` does not start inside a container that sees only the X server's abstract socket and not its file socket (`/tmp/.X11-unix/X<N>`). Normal desktops are not affected.
- Windows: apps that take input through the legacy IMM32 path, such as KakaoTalk, Hancom Hangul and Telegram, compose one syllable at a time even when the commit unit is "word" (that path handles only one composing character)

## [0.5.1] 2026-12-16

### Added

- Windows: typing practice (`unim-typing-practice.exe`) ships in the MSI with a "UNIM Typing Practice" Start menu shortcut. The layout is read from the UNIM config file; corpus files are picked with the standard Windows open dialog
- KDE Plasma 6 Wayland input — an `input-method-v1` backend for KWin and a desktop file (`io.github.from104.unim.Wayland.desktop`) that lets KWin start the input method. Select UNIM under System Settings → Keyboard → Virtual Keyboard
- Windows command-line tool `unim-cli.exe` in the MSI (install folder, added to the system PATH). Config read/write, dictionaries, Korean/English conversion and `voice model` commands work; commands that need the daemon (`trigger`, `commit-text`, `daemon`, `voice toggle/start/stop`) print a Windows-unsupported notice and exit. Output language follows `LC_ALL`/`LANG`, else the OS display language
- Windows per-app forced mode (`app_rules`): case-insensitive substring match on the executable name, applied once the first time the app enters a text field. Same order as Linux (after adopting the shared global mode, only for an app seen for the first time)
- Keymap Studio (`unim-keymap-studio.exe`) in the Windows MSI, with a Start menu shortcut
- Voice input engine choice: new setting `engine.voice.engine` (`auto`, `transcribe-cpp`, `sherpa-onnx`) in the settings app, `unim-cli config set voice-engine` and D-Bus. Choosing an engine narrows the model list; choosing a model of another engine switches the engine
- sherpa-onnx speech engine (CPU, ONNX Runtime linked statically) in the deb, rpm and Windows voice MSI builds of `unim-voice`. The prebuilt static library is downloaded by `scripts/fetch-sherpa-onnx.sh` and checked against a pinned sha256
- Voice models: Dolphin small (sherpa-onnx, 40 languages), Zipformer Korean (sherpa-onnx), and the PL-HFT dysarthric-speech models (Qwen3-ASR, Whisper turbo; consent and attribution notice before download, input split at 29.5 s). Multi-file models download into their own folder under one lock

### Changed

- Sebeolsik 390/391 Sun-arae batchim: ㄵ is now typed as ㄴ+ㄴ+ㅅ (ㄴ+ㅎ+ㅅ no longer produces ㄵ), and ㄿ is now typed as ㄹ+ㅂ+ㅎ (ㄹ+ㅎ+ㅂ no longer produces ㄿ); ㄹ+ㅎ+ㄴ→ㄾ is the only remaining ㅎ-reinterpretation combo. Both layout definitions are now version 1.1
- Split each speech engine into its own crate (`unim-voice-engines/transcribe-cpp`, `sherpa-onnx`). Engines depend only on the shared contract crate `unim-voice-api` and know nothing of each other or of the state machine. A new engine is one crate, one registry line and catalog rows
- Engine names are string ids instead of a code enum. Config values (`auto`, `transcribe-cpp`, `sherpa-onnx`) and the unknown-to-`auto` rule are unchanged. The CLI fills its allowed-value message and help from the engine table
- The transcribe.cpp engine is now a build feature (`transcribe-cpp`, on by default). A build without engines prints `engine\tnone` in `--list-devices` so it is not mistaken for 0.5.0
- Voice input now runs as four stages joined only by channels: capture, speech segmenting, recognition, text input. Stop and cancel are taken while recognition runs, and stop closes the microphone first so speech after the press is not taken
- Building the deb and rpm packages now requires Rust 1.88 or newer (sherpa-onnx engine). A plain `make build` still builds with 1.82
- Keymap Studio (`unim-keymap-studio`) rewritten from GTK4/libadwaita to Slint, using the same winit + Skia backend as the settings app. Features (four tabs, key editing, combinations, rule sets, key metadata, new/duplicate/import/export, shortcuts, unsaved-changes prompt) are unchanged. File dialogs go through xdg-desktop-portal
- Keymap Studio `--version` option
- AutoTypeFix suppression words in the Inactive state are removed 30 days after they last triggered (they no longer pile up in the list and file)
- Typing practice (`unim-typing-practice`) UI rewritten from GTK4/libadwaita to Slint. Existing features, shortcuts and layout kept. Corpus file picking uses the XDG Desktop Portal (zenity as fallback); the app draws its own window frame
- Typing practice: header buttons, corpus list, menu and dialogs work from the keyboard alone (`Shift+Tab`, `F4`, `F10`, visible focus ring); `--help` and `--version` options added
- Typing practice: shortcuts and paste blocking read the layout's logical key, so paste is no longer let through on Dvorak and similar layouts
- Typing practice: long target lines shrink to fit the card instead of being clipped; picking a special file (`/dev/zero`, FIFO) as a corpus no longer hangs the app
- Settings app: the crowded General page is split into five topic pages (Layout, Input Behavior, Keys & Switching, Accessibility, Voice Input). The sidebar has ten items (Voice Input only in builds with voice support), a page opens scrolled to the top, and the minimum window height is 600 px so the sidebar is not cut off
- Settings search now looks through every settings page, not only the current one. Cards with no matching row and plain notes fold away while searching (dictionary lists are not searched)
- App icon background changed from black to beige, with a thin outline so the tile stays visible on light taskbars (installer, settings)
- Linux app icons (indicator, settings, Keymap Studio, typing practice) also use the beige background. On Windows, Keymap Studio and typing practice now use their own icons, as on Linux, instead of the product logo (exe, Start menu shortcut, window)

### Fixed

- Settings app: English translations were never bundled, so the settings window stayed in Korean in an English locale (through 0.5.0). Six missing English strings (Windows Explorer restart notice) added
- Voice input: a config-change restart (`Quit`) could commit the segment being heard or play the end beep. A `Quit` that arrives while stopping now commits what was said and drops a deferred start
- Voice input: a dedicated GPU could drop out of the device list when several engines reported GPUs with the same kind name
- deb and rpm builds compiled transcribe.cpp twice
- XIM: in ON-THE-SPOT clients a composed jamo did not appear until the next key. libX11 queues preedit callbacks that arrive while the client waits for a SetICValues or ResetIC reply; the server now resends SetEventMask after those replies to flush the queue
- XIM: messages sent through a window property were read four times too long and deleted, losing the next message appended to the same property
- XIM: the floating preedit window was not redrawn on Expose and did not follow the cursor
- XIM: with CapsLock on, pressing a modifier such as Shift cleared the preedit
- Windows: switching to another input method left the voice input bar on screen and kept listening. Switching away now stops listening and hides the small bar; it returns once UNIM is active again
- Voice input: with no field to type into (nothing focused, or a password field) the small bar shows a red "unavailable" microphone (slashed on Linux, prohibited sign on Windows). The mic button and the Windows voice hotkey then do not start listening and show "No text field to type into" (Linux and Windows)
- Composing text was lost when focus moved to another window on Wayland (a special-character cancel request sent on focus-out cleared the composition)
- Flatpak and Snap apps could not connect to UNIM through the IBus portal (the portal object now lives at `/org/freedesktop/IBus`, as in ibus)
- The Flatpak IM environment override now applies to every Wayland session, not only GNOME (Korean input failed in Flatpak Qt apps on KDE and Sway)
- XIM server leaked a D-Bus signal subscription task and match rule per closed input context, and leaked the input context, its window and its engine state when a client was killed without disconnecting
- GTK 3/4 IM modules: AutoTypeFix idle callback could run after the context was freed; three D-Bus reply leaks
- Qt IM modules: signal receiver objects were never freed
- GNOME extension: one-shot timeouts are removed when the extension is disabled
- Daemon forked after the tokio runtime started (now forks first); working directory is `/` instead of `/tmp`
- Daemon: per-app mode memory is capped, focus events for already destroyed contexts no longer leave entries behind, a context is rolled back when its D-Bus object cannot be registered
- Tray and settings GUI started one more D-Bus watcher task every time the daemon restarted
- Windows TSF: COM range leaks (six places), display attribute enumerator wrote into an uninitialized out array, the DLL could be unloaded while its threads still ran, the popup pipe handle could be used after it was closed and reused, the settings dialog used its state after freeing it, a NULL DACL on `%APPDATA%\unim` was replaced by a read-only one, and HWND sets now drop destroyed windows
- Windows popup renderer: crash on Direct2D device loss (double `RefCell` borrow), reverse-channel writes to a closed and reused pipe handle, the log file now rotates while running
- Follow-up review of the fixes above:
  - Windows popup renderer: reverse-channel writes are keyed by connection id instead of the pipe handle value, so a reused handle number no longer receives text meant for a closed connection
  - Windows TSF: the popup reverse-channel reader no longer blocks forever when the connection closes just before a read starts
  - Windows TSF settings dialog: closing it while a message box from a button is open no longer frees the dialog state under that button's handler
  - Windows TSF: when the same instance is reactivated, a password-field mode left from a previous activation is reset, and the language bar indicator follows the forced English mode
  - Daemon: a late focus event for a destroyed context no longer replaces the last focused context
  - XIM server: a client that dies right after connecting no longer leaves its connection and window behind, and one failed cleanup no longer skips the rest
- Windows voice: microphone capture thread and event handle are released even when the capture is dropped without `stop`, log handle closed when redirecting stderr fails; COM initialization is balanced in the setup wizard and volume slider

### Security

- Daemon crash when an app reported a selection past the end of its surrounding text and then asked to register the selection to the user dictionary (any process on the session bus could stop the daemon this way)
- Input contexts now answer only the connection that created them (and the popup service); another process on the session bus can no longer read or drive someone else's input context. Same for the IBus-compatible contexts
- Password and PIN fields: surrounding text is no longer cached or sent over D-Bus (GTK 3/4, GNOME extension), the Hanja key no longer opens the emoji or Hanja popup, and Windows now applies password mode when UNIM is activated while a password field already has focus
- Debug logs no longer record which key was typed (only control keys are named); the log directory is created 0700 and log files 0600
- Windows popup and voice pipe clients check that the pipe server runs in the same session and connect at identification level
- Daemon PID file and settings lock no longer fall back to the shared `/tmp` before the user's cache folder; `--replace` only stops a process named `unim-daemon` owned by the same user
- `SetConfigYaml` rejects documents over 1 MiB; microphone names starting with `-` are not passed to `pactl`
- IBus address file name can no longer leave `~/.config/ibus/bus/` through `WAYLAND_DISPLAY` or `DISPLAY`, and an address file without the UNIM marker is not deleted
- Windows help opens only from the install folder or a UNIM executable folder, not from the host app folder; `taskkill.exe` and `explorer.exe` are run by absolute path
- Windows popup renderer: a window message carrying a raw pointer (microphone list) replaced, render messages with more than 256 rows or columns ignored
- Windows: UWP (AppContainer) apps can still read `%APPDATA%\unim` settings and layouts, but no longer the Hanja and AutoTypeFix user dictionaries, Hanja bookmarks, suppression words, recent emoji or crash markers. Inside UWP apps UNIM works without those records
- Follow-up review of the fixes above:
  - IBus portal (Flatpak) input contexts now also answer only the connection that created them; an engine context is rolled back when registering its IBus object fails
  - The popup service may call another app's input context only for popup methods (Hanja/special-character candidates, select, cancel, page, bookmark) and only when it runs from the UNIM install; its own `org.atit.unim.Popup` interface answers only its popup windows and GNOME Shell, and stops relaying to a context after its popup hides
  - Wayland frontend: surrounding text in password and PIN fields is no longer sent over D-Bus
  - Debug logs no longer record Unicode keysyms, keypad characters or Qt scan codes; the Qt IM modules create the log folder and files readable only by the user; the GNOME extension's development probe no longer logs the length of password-field text
  - Windows: the UWP read restriction is applied to a private file before its contents are written, and the crash-record folder is created and protected at startup
  - Daemon `--replace` ignores PID files that point to another user's process and no longer stops daemons on other session buses
- C API: `unim_popup_new_hanja` and `unim_popup_new_special` return NULL on NULL pointers, invalid UTF-8 or more than 65536 items instead of undefined behavior

### Known issues

- On GNOME 48 and later, switching windows with the keyboard (Alt+Tab and similar) during composition drops the composing text — upstream mutter bug (mutter#4293). Switching with a mouse click works
- On `input-method-v2` compositors such as sway and labwc, moving to another window during composition drops the composing text — protocol limitation
- In an X11 session, Flatpak Qt apps get no automatic setup and cannot type Korean — set a per-app `QT_IM_MODULE=ibus` override (user guide §3.1)
- Windows: apps that take input through the legacy IMM32 path, such as KakaoTalk, Hancom Hangul and Telegram, compose one syllable at a time even when the commit unit is "word" (that path handles only one composing character)

## [0.5.0] 2026-12-14

### Added

- Voice input (Linux and Windows) — speech is recognized on this computer only and typed into the focused field; audio is never sent to the internet. Optional package `unim-voice` (uses the GPU through Vulkan)
  - Toggle with a hotkey (default `Ctrl+Shift+Insert` on both Linux and Windows; changeable in Settings), stop with `Esc` while listening (Linux: `unim-cli voice toggle|start|stop`; `unim-cli` is not shipped on Windows)
  - An always-on small voice bar (microphone and gear buttons) that grows into a large bar with the sound level and the recognized text while listening. Drawn by the GNOME extension on GNOME, by the popup service on other X11/Wayland desktops, and by the popup renderer (`unim-popup-win`) on Windows with the same layout
  - The gear window switches the microphone, microphone volume, start/stop beep and compute device right away
  - Recognition models — Cohere Transcribe 2.0 (Q4_K_M, about 1.4 GB, for a graphics card) and Cohere Transcribe 2.0 Nano (Q4_K_M, about 335 MB, for the CPU), both Apache-2.0. Download from Settings › Voice input (or `unim-cli voice model download` on Linux), after you review the source, license and size and agree. The model that fits this computer is recommended. Numbers are written as digits
  - Recognition model choice (Linux: `unim-cli config set voice-model`; on Windows use the settings app. Values: auto, `cohere-transcribe-2.0`, `cohere-transcribe-2.0-nano`; an unknown or old value is read as auto) and compute device choice (auto, GPU, CPU; `voice-backend`) — auto runs on the CPU when only integrated graphics are present
  - Typing or moving to another field while listening stops voice input and drops the segment still being processed (the "When you type during voice input" setting, or `voice-key-interrupt continue` on Linux, keeps listening). If you stop with Esc or the hotkey and then move to another field while the last segment is still being recognized, that segment is dropped instead of landing in the new field
  - Looks at the character before the cursor so dictated text is not glued to the previous word
  - Does not work in password and PIN fields (including Chromium password fields on Windows)
  - On Windows it ships as a separate optional installer, `unim-voice-<ver>-x64.msi` (Vulkan build); the main UNIM MSI must be installed first, and the checksum is `SHA256SUMS-voice-msi`. `install.ps1` installs both with `$env:UNIM_VOICE='1'`
  - The one-line install scripts ask whether to also install voice input before installing (default No; `--with-voice` / `--no-voice` on Linux and `UNIM_VOICE=1|0` on Windows skip the question)
  - On Windows, when the microphone is blocked by Windows privacy settings, the voice bar shows a notice, and clicking it opens the Windows microphone privacy settings
- Voice input runs on transcribe.cpp 0.6.0; building `unim-voice` needs Rust 1.82 or newer (the rest of the workspace still builds with 1.78)
- D-Bus method `CommitExternalText` for external input sources (commits the composing syllable first)

### Removed

- The legacy GTK settings app `unim-settings-gtk` is removed. `unim-settings` (Slint) is now the only settings app on Linux and Windows.

### Fixed

- Windows: In Notepad and other standard apps, the syllable being composed showed no underline (a selection-like highlight in WPF)
- Windows: In WPF apps, the composition underline stayed under a syllable after it was committed by switching windows
- XIM: composing text was invisible in apps with transparent windows
- XIM: pressing Shift on its own mid-composition broke the syllable (e.g. "갔" came out as "가ㅆ")
- Shortcuts such as Ctrl+C, Ctrl+V and Ctrl+A pressed mid-composition committed the syllable but never reached the app; they now commit and then run (Linux)
- Wayland (input-method protocol): the syllable being composed vanished when Enter or a shortcut was pressed
- GNOME: composing text was invisible in Chromium-based apps when the same jamo was repeated (ㅋㅋ, ㅠㅠ)
- GNOME 50: the panel icon logged an error on every event, and a left click to switch Korean/English also opened the menu
- Running `unim-daemon --replace` on a different session bus stopped the real session's daemon
- Custom layouts (`~/.config/unim/layouts/`) typed with 2-beolsik keys instead of their own key map; the key map, per-key rules and 3-beolsik flag now come from the layout file (including `inherits`)
- Space, Enter, language switch and focus changes dropped part of an uncombinable run of standalone jamo being composed (e.g. "ㅋㅋ", or "ㅏㄱ" on 3-beolsik); the whole run is now committed as shown. Applies to every layout, in both syllable and word modes
- 2-beolsik: standalone consonants typed after a final consonant were shown and committed in reverse order and the next vowel attached to the wrong one (`gksfx␣` gave "한ㅌㄹ", and `gksfxk` gave "한탈" instead of "한ㄹ타"); they now appear in typed order
- 3-beolsik: an uncombinable vowel+final run (e.g. "ㅏㅅ") was silently dropped when the next key started a new syllable; it is now kept
- Auto-correct switched English words to Korean while they were still being typed (e.g. "auth" of "author"); it now waits for the next key when the input looks like the start of an English word, and corrects it when you press Space if it still reads as Korean (e.g. `thro␣` → `소개 `). Complete English words are left alone, and Enter/Tab do not trigger a correction
- Turning off a layout rule set (such as vowel_strict) in the settings did not affect per-key rules; the engine now also follows a layout's `/` key replacement (`context_alt.to`)
- GTK3/GTK4: apps logged a Pango warning every time a composing syllable was committed
- Windows: settings changed while in English mode did not apply until a later key
- Windows: changing the settings or a layout file switched the current Korean mode back to English
- Windows: with "all windows share Korean/English state" (the default `mode_sharing: Global`), newly opened and other apps did not follow the last Korean/English switch; each app kept its own
- Auto-correct failed with 3-beolsik extended combinations (layout rule sets such as two-key final consonants); auto-correct now uses the same composition rules as typing
- Keymap Studio: saved layouts apply immediately without restarting the daemon; it no longer overwrites other or built-in layout names, and asks before closing or switching with unsaved edits
- Typing practice: correct keystroke counts for 3-beolsik Shift finals, Anmatae, 390 compound vowels (과 = `k/f`) and Latin letters; it no longer quits silently when the daemon is off, the clock stops when a session ends, and Tab no longer drops the syllable being composed

### Known issues

- Windows: "all windows share Korean/English state" (the default) does not apply to sandboxed Microsoft Store (UWP) apps; they keep their own Korean/English state
- Windows: apps that were already running when you first installed the voice MSI do not receive dictated text (they remember "voice not installed" until restarted), and after updating the main UNIM MSI, running apps keep the old TSF DLL. Restart those apps, or sign out and back in, or reboot
- The recognition model can only be changed in Settings and the CLI (not in the tray menu, the GNOME extension's gear window, or the Windows voice bar's gear panel; on Windows use the settings app's Voice Input card)


## [0.4.5] 2026-11-20

### Added

- Hanja conversion of the word just typed (e.g. 대한민국) and of a Hangul word selected in the app, in one step (selection conversion on GTK4, Qt, GNOME, Wayland and Windows)
- Hanja output format setting — choose 漢字, 한자(漢字) or 漢字(한자) ([Settings] › [Hanja Output Format], `unim-cli config set hanja-output-format`)
- Per-character meanings shown for multi-syllable hanja candidates
- Hanja conversion of the word under the cursor — put the cursor anywhere in an already typed Hangul word (start, middle or end) and press the hanja key, no selection needed (GTK and Qt apps connected through the UNIM input method modules; GTK, Qt, Chromium-based apps and LibreOffice through the GNOME (Wayland) extension; Windows TSF apps. Firefox on GNOME falls back to the emoji popup)
- Windows: hanja conversion in legacy (IMM32) apps — the word just typed converts as a whole word, and in Qt apps such as Telegram the word under the cursor or a selection converts too (whole space-separated chunks found in the dictionary)
- Hanja user dictionary — register names, organisations and technical terms missing from the built-in dictionary as "Hangul → Hanja (+ meaning)"; they come first among the hanja candidates (after favourites) and work for the word just typed, selections and the word under the cursor. Edits apply from the next hanja key ([Settings] › [Hanja User Dictionary], `unim-cli dict hanja add 서기현 徐基鉉`)
- Status notifications (toasts) for easy-to-miss input method events such as an automatic correction, entering a password field or a blocked Korean/English toggle (Linux and Windows, [Settings] › [Notifications], `unim-cli config set notify-enabled` and friends)

### Changed

- The Korean/English and auto-correction toggle beeps now differ in pitch and count — Korean/on plays two high beeps, English/off one low beep
- Logs no longer record the text you type (lengths only)
- The auto-correction "User Dictionary" is now called "Auto-correction Dictionary" to tell it apart from the Hanja User Dictionary (file and `unim-cli dict user-dict` unchanged)
- Hanja conversion of the word under the cursor is now on by default on GNOME
- Windows: legacy (IMM32) apps always commit per syllable, even with word-unit commit turned on — word-unit commit broke the app's first composition there

### Fixed

- Fixed syllables composed before the target being lost when cancelling the hanja popup or converting only the last syllable in word commit mode
- Fixed the selection being erased when pressing the hanja key or the Korean/English toggle with text selected on GTK4 and Qt apps
- Windows: fixed the next keystroke being handled as popup navigation after focus briefly moved away while the hanja popup was open
- Fixed password fields losing their password status after an input method reset (e.g. clicking in the field), which re-enabled automatic correction and dropped the forced English mode
- GNOME: fixed selected text being erased in GTK4 apps (Text Editor and others) when the hanja key opened the emoji popup over a selection
- Fixed Korean/English toggling stalling and keys leaking to the app after long sessions with the global mode share (input contexts of closed apps are now reclaimed too)
- Fixed the daemon loading a fresh copy of the hanja dictionary for every input field, which made its memory use grow sharply
- Fixed the auto-correction dictionary and suppression-word files being wiped when a hand edit broke their format: they were read as empty lists and the next save (settings, CLI or the automatic suppression learning) overwrote them. A broken file is now left untouched and reported with its path, and can be archived to start fresh
- Fixed deleting an auto-correction dictionary or suppression word in the settings window removing a different word when the CLI had changed the list in the meantime
- Windows: fixed the last composed Hangul syllable being committed again when moving the cursor with the mouse in Chrome
- Fixed letter keys on the home row being swallowed while the hanja or symbol popup was open — like other keys the popup does not use, they now close it and are typed
- Windows: fixed text being duplicated when clicking inside the same field during composition in word commit mode (Chrome, Notepad, Word)
- Windows: fixed the first characters typed being garbled or lost in Telegram and similar legacy apps and in the UNIM settings window
- Windows Word: fixed the space typed right after an English word being lost, and English auto-correction missing words typed with layout keys such as the 3-beolsik number row
- Windows: fixed a hanja key changed in the settings (e.g. to `F3`) not working in apps that check keys in advance, such as the UNIM settings window

### Known limitations

- Converting a word you already wrote (word under the cursor, selection) needs the app to report the surrounding text. Legacy input method protocols do not, so there only the word just typed converts and the hanja key otherwise opens the emoji popup (no text changes): Windows legacy (IMM32) apps other than Qt apps, Linux XIM apps, terminals and Chromium/Electron apps on X11. Pure Wayland compositors (KDE, Sway, …) do not support the word under the cursor yet. Help is wanted — see "Known limitations and help wanted" in the README
- Windows Qt apps (Telegram, etc.): only a whole space-separated chunk converts (not `학교에서`), the cursor ends up at the end of the word, the word is retyped once to clear the selection (it appears in the app's undo history), the retyped word takes the formatting the app gives new input, nothing converts with the cursor after a space, and closing the popup by clicking elsewhere can leave the word selected. Only Telegram has been measured
- Windows: 32-bit apps (Hancom Office, KakaoTalk), Electron apps and consoles have not been checked yet

## [0.4.4] 2026-09-21

### Fixed

- GNOME: fixed Hangul input stopping after the daemon restarts (package update, `unim-daemon --replace`), which previously required toggling the extension off and on

## [0.4.3] 2026-09-10

### Fixed

- Windows: the installer no longer launches the popup renderer during silent installs (`/qn`, winget), as required by winget automated validation; the install script still starts it itself

## [0.4.2] 2026-09-09

### Added

- Per-distribution release builds for six distributions (Ubuntu 24.04/26.04, Debian 13, Fedora 43/44, RHEL 10 family) with automatic detection and install in the install script (RHEL 10 family newly supported, requires the EPEL repository)
- Static and dynamic build-time checks that the GNOME extension still works on a new Shell version (`make check-compat`)
- Post-install verification that IM modules actually load and accept keystrokes on every per-distribution build (GTK3/4, Qt5/6, XIM, Windows MSI)
- Removed the causes of antivirus false positives on the Windows build — embedded file version info, a CI pre-scan with Defender, and a code-signing pipeline
- CI pre-builds and tests on the next Ubuntu LTS container ahead of its release

### Changed

- Moved `unim-cli config user-dict` and `config blacklist` to the top-level `unim-cli dict user-dict` and `dict blacklist` (old paths still work for now, with a notice)
- `unim-cli dict` add/remove now accept several words at once, with a confirmation prompt when removing more than one (`-y` to skip)

### Fixed

- Fixed Hangul input not working on GNOME Shell 50 (Ubuntu 26.04)
- Fixed in-progress Hangul being invisible in sandboxed apps (Flatpak, Snap)
- Fixed composition stalling in environments that fall back to GTK's `im-xim`, in-progress text now shown in a small window next to the caret instead
- Fixed the composed syllable being lost or the composition breaking the instant settings are saved
- Fixed the XIM server dying when an app closes, which used to block XIM input in every app afterward
- Windows: fixed composite keys such as `Ctrl`+`B` not working while auto-English switching is active
- Windows: added a one-click Explorer-restart fix for a missing tray menu after an update
- Windows: fixed character keys not reaching browser shortcuts in Chrome and others when no editable field has focus

### Known issues

- The modifier combination that would not hold its latch mid-composition — resolved from GNOME 50 (Ubuntu 26.04) on, still present on earlier versions
- Windows: the tray menu may not appear until you log in again right after a fresh install

## [0.4.1] 2026-08-16

### Fixed

- Republished the rpm packages — fixed a `MAKEFLAGS` handling bug in the jemalloc build script and a missing explicit `GuiPrivate` request on Qt 6.8+, verified with a build on Fedora 43
- Fixed Sticky Keys combinations (`Ctrl`→`A`, etc.) failing intermittently on GNOME Wayland, along with selection commands like `Shift`+`Home` (fix lives in the GNOME extension, log out and back in to apply)

### Known issues

- A modifier combination pressed mid-composition does not hold its latch, the composed text is committed first
- In-progress Hangul is invisible in sandboxed apps (Flatpak, Snap)
- Composition stalls in environments that go through GTK's `im-xim`
- Windows: composite keys such as `Ctrl`+`B` do not fire while auto-English switching is active
- Windows: the tray right-click menu does not appear after a fresh install or an update

## [0.4.0] 2026-08-10

Windows support on the same core as Linux, one-line install, and a shared settings window on both platforms

v0.4.0 tag published on 2026-07-19 withdrawn over an MSI release-gate failure (`guids.wxi` version mismatch, fixed in `65c66f8`); this entry is the valid v0.4.0

### Added

- One-line install (`curl … | bash` on Linux, `irm … | iex` on Windows) with automatic distribution detection, SHA256 verification, and version pinning via `UNIM_VERSION`
- First-run wizard that walks through setting the default input method on first login after install
- Settings app rewritten from GTK4 to Slint, giving Linux and Windows the same window
- Word-unit composition commit, selectable instead of syllable-unit (terminals, XIM, and chord layouts fall back to syllable units automatically)
- Independent toggle shortcuts for AutoTypeFix all/forward/reverse (all-toggle defaults to `Shift+F8`)
- Automatic password-field protection that switches to English mode and keeps keystrokes out of buffers, undo, and the learning dictionary
- Modifier-combination triggers such as `Ctrl+B` for auto-English switching, with the trigger key still passed through to the app
- Mode-switch beep on Korean/English toggle, can be turned off in settings
- Auto-repeat suppression for the Korean/English toggle key and Korean-mode character keys, off by default
- Keymap Studio and Typing Practice tools added (Linux)
- Distinct icons and cleaned-up app IDs for the indicator, settings, Keymap Studio, and Typing Practice, plus an icon embedded in the Windows executable

### Changed

- Settings app split in two — the new Slint app takes over the `unim-settings` name, the previous GTK4 app is renamed `unim-settings-gtk` and ships alongside it
- Reorganized into 11 deb packages — `unim-settings`, Keymap Studio, and Typing Practice split into new packages, the indicator, popup service, and legacy GTK dialog bundled into `unim-desktop`
- Keymap Studio UI redesigned — the sidebar + two-tab layout became a header dropdown (Language › Source › Layout) plus four tabs
- Layout list now enumerates registered profiles, so Ahnmatae and user layouts appear by name and the chord UI activates with them
- GNOME extension tray and panel icons replaced with a monochrome SVG set, with a dedicated disabled-state icon
- Invalid-shortcut save warnings extended from the AutoTypeFix toggle to the Korean/English toggle, hanja, and auto-English trigger keys, with save rejected when every entry is invalid

### Fixed

- Fixed Help opening in an IDE instead of the default browser (bypassing the text/html default handler)
- Fixed Right Alt Korean/English toggle not working, decision now made solely by the daemon
- Fixed `Super` combinations (e.g. `Super+X`) not being recognized in the GTK/Qt input modules
- Fixed every key being misread on pure Wayland (Sway, standalone Hyprland, etc.)
- Fixed password-field auto-protection not working on GNOME Wayland
- Fixed the next character showing up one keystroke late after a commit in XIM apps
- Fixed clicking elsewhere in the field mid-composition committing the text at the click position (GNOME Wayland, XIM, Qt)
- Fixed Enter mid-composition breaking the line before the character in XIM apps
- Fixed shortcut fields suggesting keys that do not exist (`ScrollLock`, `Hangul`), replaced with working specs (`F10`, `Korean`, `Hanja`)
- Logged and documented the reason word-mode falls back to syllable units in terminals

### Windows

- Consolidated the language bar, composition/candidate popups, and AutoTypeFix UI into a single `unim_tsf.dll`, removing the separate helper executable
- Restored Hangul composition in inline-composition apps such as WezTerm and Telegram (CUAS-compliant)
- Registered a 32-bit TSF (`unim_tsf32.dll`) for 32-bit apps such as KakaoTalk and Hancom, dropped the unnecessary IMM32 `.ime` registration
- Exposed composition and candidate windows via TSF UIA/UILess, added auto-repeat suppression and screen-reader mode-switch notification
- Tidied up the WiX 3.x MSI build chain (may reach the release a few minutes after the deb and rpm packages)

---

### Known issues

- This release carries no rpm packages, one-line install unavailable on Fedora and RHEL-family systems (fixed in [0.4.1](https://github.com/from104/unim/releases/tag/v0.4.1))

## [0.3.0] 2026-05-19

Chord (simultaneous keystroke) input, a mouse-driven popup overhaul with bookmarks, a unified settings dialog, and Ahnmatae as the first built-in chord layout

### Added

- Built-in one-hand chord three-beol keyboard Ahnmatae (Ahnmatae 2003)
- Chord (simultaneous keystroke) input engine v4, chord window (ms) adjustable via slider in Settings → Keyboard (default 60 ms, 0 disables it)
- Bidirectional jamo combine option added (off by default) — combines regardless of key-press order
- Click-outside-to-close for hanja/special-character/emoji popups on GNOME
- Mouse page navigation (◀/▶) buttons added to hanja/special-character/emoji popups
- Hanja candidate bookmarks (★/☆), starred candidates surface at the top of the list on conversion
- 9×9 expanded grid mode added to the hanja popup (toggled via ⊞/⊟ icon)
- Vertical category tabs and shortcuts (A/S/D/F, etc.) added to the emoji popup
- AutoTypeFix mis-correction learning blacklist added, register via right-click and manage in Settings → Suppression Words
- rpm package build support added for Fedora, openSUSE, and RHEL-based distributions

### Changed

- Merged the separate GTK and Qt settings windows into a single GTK4 + libadwaita settings window (`unim-settings`)
- Split the tray icon into its own process (`unim-indicator`), independent from the settings window
- Split hanja/special-character/emoji popup rendering into a separate background service (`unim-popup-service`), auto-starts on first use
- Changed numeric settings inputs to sliders with tick marks
- Added clearer descriptions and recommended values to every settings item
- Removed the emoji-popup enable/disable setting, now always available via the hanja key while not composing Hangul
- Changed the chord window's upper bound to 200 ms and its default to 60 ms

### Fixed

- Fixed the next jamo's preedit showing up one frame late right after committing a syllable in XIM environments (XTerm, WezTerm, and other OVER-THE-SPOT apps)

### Removed

- Removed the Qwerty Sebeolsik (`ko_3bul_qwerty`) built-in layout, a reference JSON can still be registered as a user layout if needed
- Removed the Qt settings window (`unim-gui-qt`), GTK4 `unim-settings` is now the single settings window

### Upgrade notes

- Upgrading from 0.2.0 keeps your settings file and user layouts as-is, no manual migration needed
- `unim-gui-qt` users need to switch to `unim-settings` and `unim-popup-service`
- `ko_3bul_qwerty` users need to reselect a layout in Settings → Keyboard (no automatic migration)
- User layout JSON created in 0.1.x (v0 format) needs converting to the v1 format

### Known issues

- Hanja/special-character/emoji popups do not appear on KDE Plasma 5.x Wayland (missing `gtk4-layer-shell` library, use an X11 session or GNOME instead)
- Insufficient verification on KDE Plasma 6 Wayland, Sway, Hyprland, river, and other standalone Wayland compositors, popup placement and focus handover may regress
- Some rare ON-THE-SPOT XIM apps may miss one frame of the next jamo's preedit right after committing a syllable

## [0.2.0] 2026-04-26

### Added

- Custom keyboard layout profiles (JSON) added, with live hot-reload
- Layout profile inheritance (`inherits`) and rule-set options added, rule sets individually toggleable in the settings screen
- `unim-cli config layout` subcommand added (`list`/`describe`/`validate`)
- Added the Qwerty Sebeolsik (`ko_3bul_qwerty`) built-in layout
- Automatic detection and learning suppression (blacklist) for AutoTypeFix mis-corrections, confirm/deactivate/manage in Settings → Suppression Words
- 9×9 expanded grid mode added to the hanja popup (toggled with the Period key, ⊞/⊟ icon)
- Hanja candidate bookmarks (☆/★) added, synced live across open popups
- Reverse AutoTypeFix user dictionary registration added (register selected text via shortcut, manage in the GUI)
- Auto Korean → English switching on configurable trigger characters (e.g. `:`, `/`) added
- Emoji popup (`Super`+`.`) added — category tabs, search, and recent-use favorites

### Changed

- Korean layout setting changed from a fixed enum to a free-form string, existing `config.yaml` values auto-normalized
- English layout setting changed the same way, existing values auto-normalized
- Relaxed the reverse-AutoTypeFix mis-correction suppression detection condition for more accurate results
- Fixed how the reverse-AutoTypeFix suppression list stores its key, so intended words are suppressed correctly
- Moved AutoTypeFix blacklist registration from rollback-detection time to retrigger time, reducing false positives
- Unified the config CLI under `unim-cli config`

### Fixed

- Fixed Space being dropped in English mode (e.g. in gedit)
- Fixed characters being committed twice on input-field focus-out (e.g. "늘" typed twice)
- Changed the AutoTypeFix suppression expiry unit from days to hours (1–12 hours)
- Added reverse-AutoTypeFix support for gedit and gnome-text-editor
- Fixed keystrokes locking up in GTK3/4 apps (including terminals) when composition ended
- Reimplemented XIM AutoTypeFix so multi-character corrections work correctly (a Chrome mid-composition edge case remains)

## [0.1.0] 2026-04-21 — Initial Release

First official release of UNIM (Universal Next-generation Input Method) — a Korean IME engine redesigned from scratch in Rust; components listed below

### Added — Engine Core

- Pure Rust Hangul engine added (2-bul / 3-bul 390 / 3-bul 391 composition and decomposition, zero UI/platform dependencies)
- DBus daemon architecture added (`unim-daemon` + `unim-dbus`, service name `org.atit.unim.InputMethod`)
- C API wrapper (`unim-capi` / `libunim_capi`) added for C/C++ frontends
- Unified CLI (`unim-cli`) added (Korean↔English converter plus a `config` subcommand)

### Added — Frontends

- GTK3/GTK4 input method modules added
- Qt5/Qt6 platform input context plugins added
- XIM frontend added (Over-The-Spot Preedit support, verified against the X11R7.6 XIM specification)
- Wayland frontend added (`input-method-v2` + `virtual-keyboard-v1`, foundational KDE Plasma support, hanja/special-character popup integration)
- GNOME Shell extension added (layout conversion shortcuts, terminal-aware paste mode, etc.)

### Added — GUI

- GTK4/libadwaita settings dialog (`unim-gui-gtk`) added (tray icon, hanja/special-character popups included)
- Qt6 alternative settings GUI (`unim-gui-qt`) added
- System im-config tool integration added

### Added — Features

- Korean layouts: 2-bul and 3-bul (390/391/no-shift) built-ins
- AutoTypeFix (automatic Korean↔English typo correction), forward and reverse, supported on XIM/GTK/Qt/GNOME
- Hanja conversion popup added (search, pagination, index-key navigation)
- Special-character/emoji search popup added
- Per-application input-mode auto-switching rules added

### Added — Packaging & Documentation

- Debian packaging split into 9 binary packages (`unim-common`, `unim-im-gtk`, `unim-im-qt`, `unim-xim`, `unim-wayland`, `unim-gui-gtk`, `unim-gui-qt`, `unim-gnome`, and the full-stack meta-package `unim`)
- Comprehensive documentation provided: 12 component `SPEC.md` files plus `IME_BEHAVIOR.md` and `POPUP_SPEC.md`

[Keep a Changelog]: https://keepachangelog.com/en/1.0.0/
[Semantic Versioning]: https://semver.org/spec/v2.0.0.html
