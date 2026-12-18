# Changelog

## 0.6.1 (2026-12-18)

### Fixed

- Update links and migrate app storage to lobby

## 0.6.0 (2026-12-16)

### Breaking

- Replace WebSockets with REST and SSE

### New

- Add standalone Pidgin 2.14 plugin for Lobby Protocol v1

## 0.5.2 (2026-12-15)

### New

- Guide friends through installing Lobby and joining from a browser

## 0.5.1 (2026-12-13)

### New

- Match desktop banners, emoji and 7TV picker, settings, and owner controls on Android

### Fixed

- Enable Voice audio processing and per-Member volume on Android
- Match spacing between author banner and messages

## 0.5.0 (2026-12-13)

### New

- Standardize 6:1 banners and seed a default banner for members
- Unify emoji and 7TV picker and refine banner and gpui-kit UI

### Fixed

- Enable platform render_to_image and beyond-window probe visibility
- Fix Select trigger layout, Dialog close placement, and Toast fade
- Scope PopupMenu a11y ids per entity and close prior context menus
- Clamp message hover actions inside narrow chat rows
- Match Lobby switcher selected and hover row bounds
- Prevent banner layout and image shift when opening Settings
- Prevent dragging the sidebar resize handle from moving the window

### Improved

- Use dynamic textures for Screen Share, sign updates, and isolate live UI work
- Shrink release binary with hybrid opt-level profile
- Cache parsed markdown, highlighting, and text layout across frames
- Virtualize large member lists across Voice and online groups

## 0.4.2 (2026-12-11)

### New

- Show full-bleed banners, open emotes as a popover, and unify popup look and motion

### Fixed

- Prevent radio switch label shift and widen section spacing

## 0.4.1 (2026-12-11)

### New

- Move Notifications to its own category and use radio switches
- Add first-time tray and Screen Share hints and unify edit banner

### Fixed

- Keep online status indicator green while in Voice
- Fix narrow-window Members sheet rendering

## 0.4.0 (2026-12-11)

### New

- Stay signed in on multiple devices and add per-Lobby notifications
- Refresh Android chat, Voice, emotes, icon, and push notifications

## 0.3.2 (2026-12-08)

### Fixed

- Keep monitors available if window enumeration fails
- Free evicted images, prune stale caches, and simplify ink strokes

## 0.3.1 (2026-12-07)

### Improved

- Stop blinking the text cursor after 10 seconds idle
- Listen for global Voice hotkeys only when bound or recording
- Pause animated emotes while unfocused
- Switch to demand-driven frame rendering to cut idle CPU
- Isolate animated emotes from chat layout and pause them while idle

## 0.3.0 (2026-12-07)

### Breaking

- Cache chat locally for instant startup and faster sync

### New

- Use post-quantum key exchange for app and server TLS

## 0.2.6 (2026-12-06)

### Fixed

- Show the profile banner immediately when Settings opens

## 0.2.5 (2026-12-06)

### Fixed

- Smooth Voice join and leave animations in the member list
- Place incoming Member names consistently above chat bubbles

## 0.2.4 (2026-12-06)

### New

- Widen default member sidebar on medium windows

### Fixed

- Keep update download progress inside rounded corners
- Require clicking or dragging the Settings banner before scroll-zooming
- Make window dragging from empty sidebar space reliable

## 0.2.3 (2026-12-06)

### Fixed

- Make Remove icon button in Lobby menu clickable
- Smooth Voice leave animation and keep Leave text clear of icon

## 0.2.2 (2026-12-05)

### Fixed

- Render emotes in reply quotes, unify reply bar, and polish reply jumps

## 0.2.1 (2026-12-05)

### New

- Add profile banners, smoother voice controls, and redesigned settings
- Add 7TV emotes, composer autocomplete, and emote reactions

## 0.2.0 (2026-12-05)

### New

- Redesign the Lobby window and add custom keys.json shortcuts
- Share screen and window audio with per-stream volume
- Add push-to-talk and global voice hotkeys on windows
- Add message replies and emoji reactions
- Search messages with full-text search

### Fixed

- Prevent typing bursts and large rooms from dropping connections
- Make keyboard navigation work and keep large lobbies fast

### Improved

- Speed up voice and screen share forwarding under load
- Speed up concurrent image uploads and cap upload threads
- Reduce cpu and memory use during busy chat

## 0.1.6 (2026-11-14)

### New

- Add a Strong setting to Reduce background noise, and call the old Strong Standard
- Call the gentler setting of Even out loud and quiet speech Standard
- Hold the speaking ring steady instead of pulsing
- Install and update Lobby on Linux desktops that run Wayland

### Fixed

- Keep a Screen Share's picture square where bars sit beside it
- Show a Lobby's kept feed as soon as you switch back to it, not an empty feed until it connects
- Keep what you were reading in sight after Load Older Messages, and count a new Message that arrives with the older page

## 0.1.5 (2026-11-12)

### New

- Move buttons, popups, dialogs, Messages and Voice with short, tight motion
- Make filled buttons low keys that press down

### Fixed

- Show the hover background on every chat Message and notification row
- Make Enter press the focused button in a dialog, so Enter on Cancel no longer leaves the Lobby
- Keep a Member signed in when a token refresh crosses a request that used the old token
- Stop asking a Lobby for a Vouch answer while it asks for a pause
- Keep the Lobby you switched to when a Sign Out or Leave finishes late
- Send a Screen Share's picture size again when it did not reach the Lobby
- Save attachments with a long emoji name, and ones named like the COM² device

## 0.1.4 (2026-11-09)

### New

- Link to the changelog from Updates

## 0.1.3 (2026-11-09)

### New

- Mention people with @name and @everyone, with autocomplete and a notification
- Open a Lobby's address in a browser for a page with Open in Lobby and a Windows download
- Open lobby:// links in the app with the address filled in
- Tell a Sharer once when exclusive fullscreen stalls their Screen Share

### Fixed

- Stop window drags and resizes from selecting chat text
