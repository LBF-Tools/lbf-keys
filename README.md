# LBF Keys

**Show keystrokes on screen** for presentations, tutorials and screen recordings — part of [LBF Tools](https://github.com/LBF-Tools).

[فارسی](README.fa.md)

- Shows **shortcuts and special keys** (`Ctrl + Shift + T`, `F5`, `↵ Enter`, arrows…) as bubbles near the bottom (or top) of
  the screen with the active window; they disappear after 2.5 s.
- Shortcuts have the names everybody uses (`Ctrl + C`, also with a Persian keyboard); typed text is shown as your **active
  keyboard layout** writes it.
- Optional: **typed text** and **mouse buttons** (right-click the tray icon). Typed text is shown only when Windows says that
  it does not go into a password field; for browsers and modern programs LBF Keys asks through the accessibility interface
  (UI Automation). In a browser the first letters may be missing until it answers. A program that shows passwords as
  ordinary text cannot be recognised, so better switch typed text off before you type one in front of others.
- Click-through, always on top, never steals focus.
- **Private:** keyboard/mouse hooks exist only while LBF Keys runs and is not paused, and nothing you type is stored or sent.
- **To end it** or to pause, right-click the tray icon. Keys typed into programs running as administrator are not seen.

## Install

Portable: download the zip from [Releases](https://github.com/LBF-Tools/lbf-keys/releases), extract it anywhere and run
`lbfkeys.exe`. The program is not signed yet, so Windows SmartScreen may warn on first start; `SHA256SUMS` on the release
page lets you check the download. Some antivirus programs are suspicious of every program that has a keyboard hook.

## Uninstall

1. Right-click the tray icon and choose **Exit**.
2. Delete the folder you extracted it to.
3. To delete your settings and data too, delete `%APPDATA%\LBF\keys` and `%LOCALAPPDATA%\LBF\keys`, as far as they exist.

With a file named `portable` next to the program, its data is in the `data` folder there instead. Preferences shared by all LBF
tools are in `%APPDATA%\LBF\common.toml`.

[Code signing policy](https://github.com/LBF-Tools/.github/blob/main/CODE_SIGNING.md) · [Privacy](https://github.com/LBF-Tools/.github/blob/main/PRIVACY.md)

MIT License.
