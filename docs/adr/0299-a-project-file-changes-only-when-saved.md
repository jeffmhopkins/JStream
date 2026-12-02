<!-- @doc
id = "ADR-0299"
title = "A project file changes only when it is saved"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0299: A project file changes only when it is saved

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
The engine replaced the open project's file after every applied batch, undo and redo
([ADR-0121](0121-projects-open-new-and-save-as.md), [ARCHITECTURE › Persistence](../ARCHITECTURE.md#persistence)).
Nothing a person or an agent tried could be taken back by closing without saving, and
an experiment on a project overwrote the project. The maintainer asked for projects to
work the way documents do: the file changes only when the person saves it, and the work
in between is still kept somewhere, so a crash loses nothing.

Three things make this more than dropping the save after each change:

- Clients and agents need to know that there are unsaved changes, and to say Save,
  Don't save or Cancel before something drops them.
- A crash, a killed daemon or a power cut must not lose the unsaved work.
- Agents drive the same engine over MCP ([ADR-0006](0006-mcp-full-access.md)), and an
  agent's edits are as unsaved as a person's.

<a id="decision"></a>
## Decision
1. **The project file holds what was saved.** Edits change the engine's collection and
   mark it unsaved. Only `collection.save`, `collection.save_as` and `collection.new`
   write a project file, plus the host creating a missing file at start. An open reads
   the file and never writes it.
2. **Unsaved means a different collection.** The engine compares the collection's JSON,
   `rev` left out, with what the file holds. An undo back to the saved collection is
   saved again, and a change that moves only `rev` (a project switch) changes nothing.
   The show scene marker ([ADR-0210](0210-shows-a-run-order-with-bookmarks.md)) is part of the
   collection, so setting it is a change too.
3. **Unsaved changes are kept beside the file.** When the host names a recovery folder
   (`recovery` in the data folder, for the desktop app and the daemon), every change that
   leaves the collection unsaved writes it, atomically, to a file there named by the
   project's key scope, the hash of its path ([ADR-0121](0121-projects-open-new-and-save-as.md) §5). A save, a revert or a
   change back to the saved collection removes it. When a project opens (at start, or by
   `collection.open` of another project) and its file is there, loads and differs, the
   engine restores it in place of the file's collection, unsaved and *recovered*. Without
   a recovery folder, unsaved changes live in memory only.
4. **Protocol 0.220 adds:**
   - `collection.save`: writes the collection over the open project's file.
   - `collection.revert`: drops the unsaved changes and loads the file again, as an open
     of the same file does (outputs stop, undo clears), never restoring kept changes.
   - `discard_unsaved` on `collection.open` and `collection.new`. Without it, either one
     is refused with `action_failed` while there are unsaved changes, so neither a person
     nor an agent drops work by accident.
   - `unsaved` and `recovered` in `collection.info`, and the `collection.unsaved_changed`
     event when `unsaved` changes. A revert's `collection.file_changed` has the cause
     `open`, since a cause an older client can't parse would end its session.
   - `collection.save_as` is unchanged. It writes the collection, unsaved changes
     included, to the new file. That file is the open project from then on, and the old
     file keeps what it last saved.
5. **The UI asks.** The File menu marks the project unsaved and gains Save project
   (Ctrl+S, ⌘S on macOS). New, Open and Open recent ask Save, Don't save or Cancel first.
   A project that opens recovered says so once, offering Keep them or Discard changes
   (`collection.revert`).
6. **The desktop app asks before it closes.** Closing the main window with unsaved
   changes holds the close and asks the page. Don't save drops the recovery file, so the
   next start doesn't restore what the person chose to drop. A second close while the
   page is asked goes ahead and keeps the recovery file, so an unresponsive page never
   traps anyone. A quit the app can't hold (macOS's Quit, a shutdown) keeps the recovery
   file, and the next start restores it.
7. **Agents save when asked.** The MCP instructions say that edits stay unsaved until
   `collection.save`, to save only when the user asks, and to ask the user before passing
   `discard_unsaved`. The `collection` tool keeps `destructiveHint`
   ([ADR-0098](0098-mcp-destructive-hint-for-what-undo-cant-take-back.md)): a save writes
   over the project file. Hotkeys, bindings and plugins still can't run collection
   actions ([ADR-0121](0121-projects-open-new-and-save-as.md) §7).

This amends [ADR-0121](0121-projects-open-new-and-save-as.md) decisions 1 to 3, where
the engine "saves there from then on" after each change.

<a id="consequences"></a>
## Consequences
- Closing without saving now drops work, which is the point. The prompts and the
  recovery file make it a choice, not an accident.
- A client older than 0.220 sees no unsaved state and can't save. Its open or new is
  refused while there are unsaved changes, with a reason that says how to proceed.
- The project file's `rev` is the one it was saved at. Edits after it raise `rev` in
  memory and in the recovery file only, so a start that drops unsaved changes can reuse
  revisions the last run handed out. Clients reconnect after a restart and read the
  state again, so no `expected_rev` from before the restart is in flight.
- A stream key is still stored or removed in the OS credential store as its output is
  edited ([ADR-0121](0121-projects-open-new-and-save-as.md) §5). An output deleted and
  then dropped by Don't save or a revert comes back without its key, as after an undo.
- Each change writes the recovery file where it wrote the project file before, so the
  cost per change is the same, plus a hash of the collection's JSON.
- Daemon users and scripts that relied on every change reaching `--collection`'s file
  now call `collection.save` (`jstream collection save` in the CLI).
