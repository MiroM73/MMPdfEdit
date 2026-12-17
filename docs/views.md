# Views and user interface

How the window can be arranged: keyboard shortcuts, the quick access toolbar and the ribbon.

[← Back to README](../README.md)

## Keyboard shortcuts (issue #117)

**Help → Keyboard Shortcuts…** lists every command of the ribbon with its tab and shortcut. The search box
filters by the command, the tab or the shortcut (e.g. `ctrl+shift`).

- **Change…**: select a row, press *Change…* and then the new key combination (e.g. Ctrl+Shift+H). Esc
  cancels. A combination another command already uses is refused with the name of that command – remove
  it there first. Esc and a lone Ctrl / Shift / Alt cannot be a shortcut.
- **Remove** takes the shortcut away, **Reset** gives the selected command its original shortcut back,
  **Reset All** all of them.
- **Copy** puts the (filtered) table on the clipboard as tab-separated text, ready to paste into a
  spreadsheet.

Changes work at once and are kept in `config.json` (`shortcuts`). A key a text field uses itself
(arrows, Home, Ctrl+A …) works as a shortcut only while no text field has the focus.

## Quick access toolbar (issue #117)

The small buttons above the ribbon tabs: Open, Save, Undo and Print at first. Right click any ribbon
button → *Add to Quick Access Toolbar*; right click a toolbar button → *Remove from Quick Access Toolbar*.

## Minimised ribbon (issue #117)

Double click a ribbon tab, click the arrow at the right end of the tab row, press **Ctrl+F1** or use
View → *Minimise the Ribbon*: only the tab names stay and the document gets the room. A click on a tab
then shows its buttons over the document until a command is run, Esc is pressed or you click elsewhere.
Do the same again to bring the whole ribbon back.
