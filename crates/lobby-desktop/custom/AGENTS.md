# Keys

Use this folder to change keyboard shortcuts in Lobby. In Settings, under Keys, choose Open
folder. Save your changes while Lobby is running and check the report it writes. Lobby also
writes this guide.

## The folders and files

```
custom/
  AGENTS.md              this guide
  keys.json              you write this to change shortcuts
  keys.checked.json      Lobby's check and every binding in force
```

## Keys and commands

`keys.json` changes shortcuts in this Lobby window. It adds to Lobby's defaults and overrides
the keys it names. A missing file or `{}` gives Lobby's own keys. Save while Lobby is running:
Lobby checks keys automatically on save, normally within a second. Delete the
file to restore all defaults. Keys work only in a focused Lobby window, never system-wide.

For "make Ctrl+Shift+M mute me", write:

```json
{
  "ctrl-shift-m": "voice.mute",
  "ctrl-1": { "command": "lobby.switch", "args": { "place": 1 } },
  "ctrl-alt-left": null
}
```

There are three value forms: a command name, an object with `command` and `args`, and `null`
to remove Lobby's own binding of that key. Leave other keys out to keep them. Arguments are
an object, with exactly the fields in the table. Command names are case-sensitive; a Member is
named by their current name, ignoring ASCII case as the Lobby does. A Lobby's `place` starts
at 1 in this device's Lobbies, or its `address`
is the exact saved address. A missing Member or Lobby is refused when the key is pressed.
For `request.vouch`, `request.decline` and `request.undo`, `member` is the requested name on
the Ask to Join. Several requests with that name are refused; use the Center to choose one.
For `draft.retry` and `draft.remove`, `place` starts at 1 in the composer's attachment strip.

Keys use one GPUI keystroke: modifiers and a key joined by hyphens, such as `ctrl-shift-m`,
`alt-m` or `cmd-m`. Chords of several keystrokes are not supported. Use Ctrl, Alt or Cmd;
bare letters, Enter, Escape, Tab, arrows, Space and their Shift forms belong to text fields
and menus. The ordinary Ctrl/Cmd editing keys (A, C, V, X, Y, Z, navigation and deletion) are
reserved too. Ctrl+Shift+C and Ctrl+Shift+X keep the composer's formatting meaning by default
and may be rebound. AltGr character input always goes to the text field.
Fn is accepted only on macOS, where GPUI reports it.

Lobby's defaults are Ctrl+Q (Quit), Ctrl+, (Settings), Ctrl+F (search Messages), Ctrl+=, Ctrl++,
Ctrl+Shift+= (bigger), Ctrl+- (smaller), Ctrl+0 (100%), Ctrl+1 through Ctrl+9 (switch Lobby), and
Ctrl+Alt+Left/Right (member list's edge). In the focused composer only: Ctrl+B (bold), Ctrl+I (italic),
Ctrl+Shift+X (strikethrough), Ctrl+E (code), Ctrl+Shift+C (code block), Ctrl+Shift+8 (bullets),
Ctrl+Shift+7 (numbers), Ctrl+Shift+9 (quote), Ctrl+K (link). A custom binding works anywhere in
the window; commands that need the composer act on its current selection and focus it.
Dialog decisions keep their own keys; finish a dialog before using other commands. Zoom and
Quit still work over a dialog.
Holding a key runs its command once. Zoom in/out and the member edge steps repeat while held.
Keys that cannot apply now do nothing quietly. Voice refusals still use the Voice Issue.

`keys.checked.json` has `problem` (null when good) and `resolved`, every binding in force,
including defaults. Each entry says `command`, `args` and `scope` (`window` or `composer`).
Read this report after every edit. A bad file keeps the last good bindings, says "Keys not
applied" as the `keys.invalid` Issue, and names the key and what it may be. Problems include
invalid JSON, an unknown command (with a nearby real name where possible), wrong or missing
arguments, extra fields, a keystroke GPUI cannot parse, a reserved editing key, and two
spellings of the same key (both are named), including an exact JSON key written twice.
Overrides and null compare keys after GPUI's platform and keyboard-layout mapping. For example,
`ctrl-shift-=` maps to `ctrl-+` on a US Windows layout, but to `ctrl-=` on a Norwegian layout.
Either spelling of the mapped key replaces or removes that default; different physical keys
stay distinct. The report uses the mapped spelling. Fixing or deleting the file takes the
Issue back. At a new start
with a bad file, the last good bindings are Lobby's defaults.
The Session decides Voice, admission and owner permissions.
Commands that ask a question still ask it when run from a key.

The last column says what a command reaches: **the window** changes only this person's view
or device; **me** changes this person's own state and what others see or hear of it, such as
Voice, presence and their own Screen Share; **others** acts on another Member, ends shared
access or the session, or lands on others at once and cannot be taken back, as a Message that
is sent and a picture that is removed are. Keys may bind any command.
There is no palette or external command interface. Message editing and deletion stay in the
Message menu until a shipped surface lets a key name a Message.

<!-- commands:start -->
| Command | Arguments | What it does | Reach |
| --- | --- | --- | --- |
| `app.quit` | none | Quit Lobby after leaving Voice. | others |
| `window.close` | none | Close the window using the Close to tray setting. | others |
| `window.minimize` | none | Minimize the Lobby window. | the window |
| `window.maximize` | none | Maximize or restore the Lobby window. | the window |
| `settings.open` | none | Open Settings. | the window |
| `settings.close` | none | Return from Settings. | the window |
| `settings.toggle` | none | Open or close Settings. | the window |
| `settings.sounds` | none | Toggle UI sounds on this device. | the window |
| `settings.echo` | none | Toggle microphone echo cancellation. | me |
| `settings.close-to-tray` | none | Toggle Close to tray on this device. | the window |
| `settings.monitor` | none | Toggle Hear yourself while Settings is open. | the window |
| `zoom.in` | none | Increase the UI size one step. | the window |
| `zoom.out` | none | Decrease the UI size one step. | the window |
| `zoom.reset` | none | Restore the UI size to 100%. | the window |
| `lobby.switch` | place: positive integer OR address: saved Lobby address | Switch to a saved Lobby, asking before leaving Voice. | others |
| `lobby.next` | none | Switch to the next saved Lobby. | others |
| `lobby.previous` | none | Switch to the previous saved Lobby. | others |
| `lobby.add` | none | Open Add Lobby. | the window |
| `lobby.change` | none | Return to the Lobby address step. | others |
| `lobby.leave` | place: positive integer OR address: saved Lobby address | Ask to leave a saved Lobby, handing ownership on if needed. | others |
| `lobby.icon-change` | place: positive integer OR address: saved Lobby address | Choose a picture for a saved Lobby's icon. | others |
| `lobby.icon-remove` | place: positive integer OR address: saved Lobby address | Remove a saved Lobby's icon. | others |
| `voice.join` | none | Join Voice using this device's settings. | me |
| `voice.leave` | none | Leave Voice and stop Screen Share and Watch. | me |
| `voice.mute` | none | Mute or unmute your microphone. | me |
| `voice.deafen` | none | Deafen or undeafen yourself. | me |
| `voice.stats` | none | Open Voice stats. | the window |
| `share.start` | none | Open the Screen Share source picker. | me |
| `share.stop` | none | Stop your Screen Share. | me |
| `share.preview` | none | Show your own Screen Share. | me |
| `watch.start` | member: name | Watch a Member's Screen Share. | me |
| `watch.stop` | none | Close the viewer and stop Watch. | me |
| `viewer.fullscreen` | none | Toggle the viewer between its panel and fullscreen. | the window |
| `share.drawing` | none | Toggle whether others may draw on your Screen Share. | others |
| `viewer.pen` | none | Toggle the pen on the Screen Share you watch. | me |
| `members.toggle` | none | Put away or bring back the member list or its sheet. | the window |
| `members.edge-left` | none | Move the member list's inner edge left one step. | the window |
| `members.edge-right` | none | Move the member list's inner edge right one step. | the window |
| `presence.dnd` | none | Toggle Do Not Disturb. | me |
| `member.remove` | member: name | Ask to remove a Member from this Lobby. | others |
| `member.transfer` | member: name | Ask to hand ownership to a Member. | others |
| `member.volume` | member: name, percent: 0 to 200 | Set a Member's volume on this device. | the window |
| `request.vouch` | member: name | Vouch for an Ask to Join by the requested name. | others |
| `request.decline` | member: name | Decline an Ask to Join with the usual Undo period. | others |
| `request.undo` | member: name | Undo a pending Decline by the requested name. | others |
| `account.rename` | none | Open your Member Card's name field. | me |
| `account.picture-change` | none | Choose a picture for your Member Card. | me |
| `account.picture-remove` | none | Remove your Member Card's picture. | others |
| `account.sign-out` | none | Sign out of the current Lobby on this device. | others |
| `composer.focus` | none | Focus the message composer. | the window |
| `composer.attach` | none | Choose files to attach to the next Message. | me |
| `composer.resend` | none | Send the failed Message again. | others |
| `draft.retry` | place: positive integer | Retry an attachment in the composer by its place. | me |
| `draft.remove` | place: positive integer | Remove an attachment from the composer by its place. | the window |
| `composer.bold` | none | Toggle bold at the composer's selection. | the window |
| `composer.italic` | none | Toggle italic at the composer's selection. | the window |
| `composer.strike` | none | Toggle strikethrough at the composer's selection. | the window |
| `composer.code` | none | Toggle inline code at the composer's selection. | the window |
| `composer.code-block` | none | Toggle a code block at the composer's selection. | the window |
| `composer.bullet-list` | none | Toggle a bulleted list at the composer's selection. | the window |
| `composer.numbered-list` | none | Toggle a numbered list at the composer's selection. | the window |
| `composer.quote` | none | Toggle a quote at the composer's selection. | the window |
| `composer.link` | none | Insert a link at the composer's selection. | the window |
| `feed.older` | none | Load older Messages. | the window |
| `feed.latest` | none | Jump to the newest Messages. | the window |
| `feed.search` | none | Search Messages in this Lobby. | the window |
| `notifications.toggle` | none | Open or close the Notification Center. | the window |
| `notifications.clear` | none | Clear the Notification Center's Issues. | the window |
| `connection.retry` | none | Try connecting to the Lobby now. | me |
| `custom.open` | none | Open this device's custom folder. | the window |
| `state.reveal` | none | Show the saved state file that was moved aside. | the window |
| `updates.check` | none | Check for a Lobby update now. | the window |
| `updates.restart` | none | Restart Lobby to install a downloaded update. | others |
| `updates.notes` | none | Open Lobby's release notes in the browser. | the window |
| `auth.back` | none | Go back one Sign In step. | me |
| `auth.resend` | none | Request another Magic Code. | me |
| `auth.check` | none | Check the waiting Ask to Join now. | me |
<!-- commands:end -->
