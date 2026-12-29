# Views and user interface

How the window can be arranged: keyboard shortcuts, the quick access toolbar and the ribbon.

[← Back to README](../README.md)

## Zoom of the interface, the left pane and the windows (issue #176)

Ctrl + mouse wheel and Ctrl + Plus / Minus / 0 zoom only the part **under the mouse pointer**:

| Pointer over | What is zoomed |
|--------------|----------------|
| the document | the document |
| the ribbon, tabs, bars, status bar | the interface |
| the left pane | the left pane (its width grows with it) |
| a separate window (Preferences, Properties, ...) | the content of all windows; nothing in the main window |

Preferences → Page Display → *Zoom* sets the zoom each part **starts with** (*Default* = 100 %); a zoom changed with the
wheel lasts until the program ends. The fourth setting is for **new documents**: the last zoom used, *Fit Page*, *Fit
Width* or a percentage. A document the program knows keeps the zoom it was closed with. A window too small for its zoomed
content scrolls.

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
A disabled button (or toolbar entry) tells in its tooltip why it is disabled.

The groups View → Zoom and Go To and Comment → Mark Text and Shapes show small icon buttons in two rows without
labels (the name is in the tooltip); the other groups have large buttons.

## Quick Launch (issue #209)

The box after the buttons of the quick access toolbar searches the commands. **Ctrl+.** (the command
*Help → Quick Launch*, so the shortcut can be changed in Keyboard Shortcuts) or a click puts the cursor into it.

- The list opens from 2 characters. Every word typed has to be in the tab, the name, the shortcut or the
  description of a command; case and diacritics do not matter (*tlacit* finds *Tlačiť*). Hits in the name come
  first, a name that starts with everything typed before all others.
- Every row has the icon, the name, the shortcut and a short description; the text found is highlighted.
- **Up / Down**, **Page Up / Page Down** select, **Enter** or a click runs the command. A disabled command is
  greyed and does nothing; its tooltip says why.
- **Esc** closes the list, empties the box and gives the keyboard back to the document; a click elsewhere
  closes the list.
- In a window too narrow for the box only the magnifier stays; a click or the shortcut opens the box under it.
- There is no box in full screen and presentation (the toolbar is not shown there).

The descriptions are the keys `desc.<command id>` of the language files.

## Minimised ribbon (issue #117)

Double click a ribbon tab, click the arrow at the right end of the tab row, press **Ctrl+F1** or use
View → *Minimise the Ribbon*: only the tab names stay and the document gets the room. A click on a tab
then shows its buttons over the document until a command is run, Esc is pressed or you click elsewhere.
Do the same again to bring the whole ribbon back.

## Scroll bar and mouse pointers

A click on the vertical scroll bar above or below the handle moves one page back or forward (issue #174), two pages
in the two-page modes; hold the button to go on. Drag the handle to move to any place.

The hand, the cross and the magnifier are as large as the other pointers of Windows. Preferences → Page Display →
*Size of the hand, cross and magnifier pointers* makes them smaller or larger (75 % to 300 %, issue #178). The other pointers
(arrow, text, links) are set in Windows: Settings → Accessibility → Mouse pointer.

## Dark pages

View → *Dark Pages* (Ctrl+Shift+D) turns the paper black and the text light. Dark colours such as blue are made
lighter, so they stay readable. With *Keep Pictures* (issue #177) photos and colourful pictures keep their
own colours and the white paper around them turns dark; line drawings, screenshots of text and pale
backgrounds are inverted with the page. A scan stored as several strips or tiles is judged as one picture (issue #179).
Pages with several hundred pictures keep each picture with its white box.

## Two pages (issue #112)

View → *Two Pages* shows a spread of two pages side by side, *Two Pages Continuous* all spreads one
below the other. A row is as high as its higher page; the lower one is centred in it. *Fit Page* and
*Fit Width* fit the whole spread. With *Show Cover Page in Two-Page View* the first page stands alone on
the right, like the cover of a book, and the pairs are (2, 3), (4, 5) … A last page without a partner
stands on the left.

Next / Previous Page, Page Down / Up and pushing the wheel past the end of a spread move by a spread.
Typing a page number shows the spread that contains it. Every document keeps its own mode (also in the
session); the mode chosen last is the default for documents opened next (Preferences → Page display).
Shortcuts for the modes can be set in Help → Keyboard Shortcuts.

The button left of the zoom controls in the status bar (issue #157) shows the icon of the current mode;
its menu switches between the four modes and the cover page option.

*Right-to-Left Spreads* (issue #158, View → Page Display and the same status bar menu) puts the earlier
page of a spread on the right, for Japanese, Arabic or Hebrew books: page 1 right, page 2 left; with the
cover option the cover stands alone on the left. A document that asks for it
(`/ViewerPreferences /Direction /R2L`) opens that way; the choice made per document is kept in the session.

## Split View (issue #114)

View → Split View → *Split Horizontally* (one above the other) or *Split Vertically* (side by side) shows
the document twice; *Remove Split* (or choosing the checked one again) goes back to one view. Each half
scrolls and zooms on its own; the divider can be dragged. The half last clicked or scrolled with the pointer
over it is the focused one (thin accent outline): page navigation, the page box and zoom in the status bar,
Find, links, Back / Forward, bookmarks and thumbnails act on it. Both halves show the same document, so a
comment drawn in one appears in the other at once. A click into a form field of the other half moves the focus
and acts on the field with the same click; text being typed in the first half is kept (issue #170). Full screen and presentation show the focused half.
The split is not kept when the program is closed.

## Rotate View (issue #113)

View → Rotate View → *Rotate View Clockwise* (Ctrl+Shift+Plus) / *Counterclockwise* (Ctrl+Shift+Minus)
turns the display of the document by 90° (the keypad keys and the main-row `+` / `-` keys work, also on layouts such as Slovak where those need no Shift), for a sideways scan; *Reset View Rotation* turns it back. Only
the view turns: the file, printing, the thumbnails and Organize → Rotate Pages are not affected. Every
document keeps its own turn (also in the session); a new document starts upright. All tools, the text
selection, Find, links, comments, Snapshot, the Zoom tool and the loupe work on the turned pages; in the
two-page views each page turns in its place.

Text is typed only in the upright view: a click into a form text field or typing in a text box of a turned
page shows a message in the status bar instead. Check boxes, radio buttons and lists work turned too.

On keyboard layouts where `+` and `-` are typed without Shift (Slovak, Czech, German …) use the `+` / `-`
of the numeric keypad for the shortcuts (issue #162).

## Snapshot, Zoom tool and loupe (issue #115)

- **Snapshot** (View → Tools, also in the page menu): drag a rectangle on a page; the area goes to the
  clipboard as a picture at the chosen resolution (right click: 72 / 96 / 150 / 300 / 600 dpi, default
  150) and a message tells its size. *Save as PNG…* in the same menu saves the last snapshot (the file carries the resolution). A very large
  area is made at a lower resolution (the message says which). The picture shows the real colours of the
  page, also in Dark Pages mode. On Windows the text of the page inside the rectangle goes to the clipboard
  with the picture (issue #161): Ctrl+V gives the text in Notepad or Word and the picture in Paint.
  Characters count when their centre is inside the rectangle, in reading order with the line breaks of
  Copy. A page without text gives the picture only. The
  text of a page that has not been read yet is waited for up to 3 seconds. Other systems copy the
  picture only. A document whose permissions forbid copying gives **no snapshot** (issue #169): the button is
  disabled and its tooltip says why.
- **Zoom Tool**: drag a rectangle to zoom so that it fills the window; a click zooms in one step, Alt+click
  zooms out one step (the clicked point stays under the pointer). Right click opens the page menu as usual.
  The pointer is a magnifier with a plus; while Alt is held it shows a minus (issue #161).
- **Loupe**: a small window with the area under the pointer magnified 2× – 6×. It enlarges what the view
  has already drawn (soft at high magnifications), and when the pointer rests for about 0.15 s on a place the
  program renders that part of the page at the magnified zoom and draws it over, so it becomes sharp
  (issue #161). Moving a little keeps the sharp picture; leaving it asks for a new one. Only one such
  render is under way at a time, at low priority. A very large page at 6× is rendered at a lower zoom.

## Full screen and presentation (issue #116)

View → *Full Screen* (F11) shows the document on the whole screen: the ribbon, the tabs, the bars,
the side panes and the status bar are not shown (no setting is changed, so leaving restores the
layout exactly). A mouse move shows a thin toolbar (first / previous / page n / next / last, Fit
Page, Fit Width, Presentation, Exit Full Screen); it hides ~2 s after the last move. Esc leaves,
unless a menu, a text field or a dialog uses it. Closing the last document leaves too.

View → *Presentation* (F5) is a full screen with one page at a time, fitted to the screen, on
black, the mouse cursor hides after ~2 s, and the screen saver / sleep do not start. The tab's own
view mode and zoom are not changed (nothing to restore, nothing saved). A click on the page does
not use the tool.

| Key | Action |
| --- | --- |
| Right, Down, Page Down, Space, Enter, N, left click, wheel down | next page |
| Left, Up, Page Up, Backspace, P, Shift+Space, right click, wheel up | previous page |
| Home / End | first / last page |
| B / W | black / white screen (a page key brings the page back) |
| Esc, F5 | leave (F5 from a presentation started in full screen returns to the full screen) |

In a presentation the thin toolbar is centred at the top edge (as wide as its content) and the
zoom and view commands (Zoom In / Out, Actual Size, Fit Page / Width, the four view modes, cover
page, right-to-left, split view, Ctrl + wheel, the Zoom tool) do nothing: neither the tab nor the
settings change (Rotate View only turns the tab's view, no setting). Preferences stay editable.
Every wheel notch turns one page (a touchpad adds its movement up); Ctrl + wheel does nothing. A
tool window or a dialog shown inside the main window (*Open windows separately* off) keeps the
keys (typing, Space, Esc) for itself – Esc closes it first, the next Esc leaves; the loupe leaves
the page keys to the presentation, only Esc closes it first. A click or the wheel on the page still turns it.

Preferences → Page Display: *Presentation turns the page every N seconds* (0 = off; stops at the
last page).

## Several windows

A document can be moved into a window of its own, or shown in two windows at once. All windows belong to one program:
the settings, the clipboard and the unsaved changes are common.

| What | How |
|------|-----|
| move a tab to a new window | right-click the tab → *Move Tab to New Window*, *View → Move Tab to New Window*, or drag the tab out of the strip |
| move it to another window | right-click → *Move to Window*, or drag it onto the strip of that window; the gap shows where it goes |
| give up dragging | Esc |
| the same document in two windows | *View → New Window*; the tabs say `:1` and `:2` |

- **Two views of one document** have their own page, zoom, page display, rotation, dark pages and Split View. A change made in one
  is seen in the other at once, and there is one Undo. Closing one of them asks nothing; the last one asks about unsaved changes.
  A window has at most one view of a document: a view moved to the window of the other one joins it.
- **Closing a window** (×, Alt+F4) asks about the unsaved documents of that window only. *Home → Exit* closes the whole program.
- **A dialog belongs to the window it was opened from** (Print, Insert Pages, Sign …), also when another window is clicked meanwhile,
  and it follows its document when the tab is moved. With another document shown its button does nothing and says why.
- The mouse tool, the left pane's width and the zoom of the interface are the same in all windows; the find bar, the full screen
  and the presentation are of one window.
- At the next start all windows come back with their tabs, places and sizes (*Preferences → Documents → restore the last session*). The first window
  comes back to its place also without a document or with that setting off. Of two views of a document one comes back. A window whose monitor is gone is moved to one that is there.
