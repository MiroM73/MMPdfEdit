# Several windows: move a tab into its own window (#130)

The request, the background and the acceptance criteria are in the GitHub issue. This is the plan.

## Implementation plan

### Decisions
1. **One process, one `App`.** Every further window is an egui **immediate viewport** drawn from `App::ui`. The single
   instance, `config.json`, `session.json`, the recovery copies and the PDF worker stay as they are, and a document
   moves with its unsaved changes because it never leaves the program.
2. **The tabs stay in one list, `App::tabs`.** A tab says which window it belongs to (`DocTab::window: WinId`).
   Everything that looks a document up by its `DocId` or path (answers of the worker, saving, recovery, closing, dialogs,
   *already open* checks) keeps working for all windows without a change.
3. **What belongs to one window is in `WindowState`** (`src/app/window_state.rs`). `App::win` is the *current* window,
   `App::others: Vec<WindowState>` the rest. To draw another window its state is swapped into `App::win`, the way Split
   View swaps the focused `ViewState` (#114), so the existing methods work on the right window unchanged.
4. **The active tab is a stable key, not an index**: `DocTab::key: TabKey` (a counter), `WindowState::active:
   Option<TabKey>`, `App::active() -> Option<usize>` looks the index up. Closing or moving a tab then cannot make the
   active tab of another window point to a wrong document.
5. **One set of tool windows and dialogs** for the program (one Print window, one Preferences ...). They work with the
   active document of the main window that had the focus last (`App::win` outside of the drawing of the others). A tool
   window that takes the focus does not change which one that is.
6. **The mouse tool, the style bars' settings, the side pane's visibility and width are of the program** (`Config`), the same
   in every window.
7. **Closing a window** asks about the unsaved documents of that window only and closes its tabs. *Exit* closes the
   program, all windows are asked about. The first window is the root viewport, whose end is the end of the program:
   when it is closed while others exist, the state, position and size of another window are taken into it and that
   window disappears instead.
8. A window that loses its last tab closes, except when it is the only one.

### Step 1: `WindowState`, one instance, no change of behaviour (`Refs #130`)
- Move into `WindowState`: `active`, `title`, `window_handle`, `full_screen`, `ribbon_popup`, `scroll_to_active_tab`,
  `tab_filter`, `tab_drag`, `tab_rects`, `recent_filter`, `recent_shown`, `page_input`, `find_open`, `find_focus`,
  `find_input`, `find_compiled`, `quick`. Check every other field of `App`: does it describe one window or the program? Jobs,
  dialogs, clipboard, tools and settings are of the program.
- `TabKey` and `App::active()`; about 90 places use `self.active`. Closing the active tab activates the same neighbour as
  before (the tab before it, for the first tab the next one).
- Split `App::ui` into the work of the program (answers of the worker, saves, share, session check), `window_frame(ui)` (keys,
  zoom, ribbon, strip, bars, panes, page) and the tool windows. The order inside a frame matters (comments in
  `App::ui`): keep it for one window exactly as it is.
- `src/app/mod.rs` is over 800 lines already: the new code goes into new files.

### Step 2: Move to New Window (`Refs #130`)
- `WinId` (the root is 0), `DocTab::window`, `App::others`; drawing in `src/app/windows.rs`: for each of the others swap, `show_viewport_immediate`,
  `window_frame`, swap back. Never leave with a swapped state (early return).
- Tab menu: *Move to New Window* (disabled for the only tab of a window and without native viewports,
  `ctx.embed_viewports()`), *Move to Window* with a submenu of the other windows (named by their active document). Also as a registry
  command (View, next to the tab commands), so it can be found by Quick Launch and get a shortcut.
- The strip, the sorted list, Ctrl+Tab, Close Other Tabs, Close Tabs to the Right and `tab_count` look at the tabs of
  their window only. A new tab opens in the current window. Opening a file that is open in another window shows it there
  and brings that window to the front (`activate_tab` for a tab of another window).
- `App::focused` = the window whose viewport had the focus last. Files of other processes open there.
- Position and size of a new window: next to the one it came from, inside the monitor.
- The session keeps all tabs as now (one list, the windows come in step 5).

### Traps
- **`Context::data` is shared by all viewports**, only focus, areas, popups and interaction are per viewport. Whatever is kept under a fixed
  id mixes the windows up: `uizoom` (`State::rects`, `target`, `capturing`), `embedded_focus` and `esc_flag` in
  `native_window.rs`, the wish in `cursors.rs`, the ids in `forms.rs`, scroll areas and panels whose id does not come from the
  id of the window's root `Ui`. Zooms stay common, rectangles and focus must not be.
- **`ctx.send_viewport_cmd` goes to the viewport drawn now.** *Exit*, `guard_window_close`, `advance_closing`, the restart
  after an update and `work_while_hidden` mean the root. `request_repaint_of(ROOT)` repaints everything (an immediate viewport is
  drawn with its parent); a repaint asked for inside a child has to reach the root too.
- `guard_window_close` reads `viewport().close_requested()` of the root in `logic`; the others are asked in their own frame.
- With `separate_windows` off the tool windows are drawn inside the focused window (its context), with it on from the root, so that
  their parent does not change.
- Full screen, presentation and the wake lock belong to one window; the others go on.
- `activate_tab` frees the textures of the tab left: only of the window where the tab changes.
- `advance_closing` activates the document it asks about: the tab may be in another window.
- `endsession` is installed on the root window only; it speaks for the whole program, that is right.
- Screen readers (#144): the further windows need a `WindowAccess` like the tool windows, made while the window is hidden.
- Idle CPU: a second window must not cause frames of its own. Two windows with vsync may each wait for the screen: measure scrolling.
- The non-Windows build has to keep working.

### Step 3: New Window for the same document
Planned after step 2: a further `ViewState` of the same `DocView` in another window, swapped like the other half of Split View.

### Step 4: drag a tab out and in
Planned after step 2: a drop outside the strips makes a window at the pointer, a drop on another strip attaches the tab; Esc or
leaving the program never loses the document.

### Step 5: session with windows
`Session` gets the windows (tabs, active tab, position, size) with serde defaults, so an old `session.json` loads as one window. Recovery
needs no change of its format.

### Review
A separate Opus agent with a clean context reviews steps 1 and 2, and steps 3 to 5 at the end (`CLAUDE.md` → Advisor and
independent review: process model).
