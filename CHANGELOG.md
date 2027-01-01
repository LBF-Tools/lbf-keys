# Changelog

## 0.1.0 — 2027-01-01

- Click-through overlay showing shortcuts/special keys (layout-localized names), optional typing (hidden in password fields) and mouse buttons; tray menu; top/bottom position.
- `LBF_KEYS_DRY=1`: no hooks, only what is posted to the window is shown (tests).
- Checked before the first release (2027-01-01), fixed:
  - with “Show typed text”, passwords typed into browsers, Electron, .NET and modern programs were shown; only the oldest kind
    of Windows password box was recognised. Now text is shown only when its field is known not to be one;
  - characters typed with AltGr or Alt codes were shown as shortcuts, also in password fields and with typed text off;
  - the bubbles stayed on the screen where LBF Keys was started; now they are on the one with the active window, also after
    a projector was connected;
  - shortcuts were built from the Ctrl, Alt and Shift keys held a moment later, not from those held when the key was pressed;
  - in the Persian user interface the bubbles were in reverse order and “Ctrl + ←” was turned around;
  - the hooks stayed while it was paused; the mouse hook is there only when it is needed;
  - long texts were cut off on small screens; a second start did nothing, now it says that LBF Keys is running;
  - the tray icon disappeared for good when Explorer was restarted; a click could open the menu twice.
