//! OS-wide Voice hotkeys on Windows using Raw Input (`RIDEV_INPUTSINK`) on a hidden message-only
//! window on the GPUI thread.
//!
//! Raw Input receives both key-down and key-up for keyboard keys and mouse buttons (Mouse 4/5,
//! Middle Click) even while Lobby is unfocused or hidden to tray, without consuming input from
//! games or risking low-level hook timeouts.
#![allow(unsafe_code)]

use std::sync::{Arc, Mutex, Once};

use lobby_client::{GlobalHotkey, GlobalHotkeys, HotkeyTrigger};
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, warn};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::{
                GetRawInputData, HRAWINPUT,
                KeyboardAndMouse::{
                    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
                    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
                },
                RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
                RIM_TYPEKEYBOARD, RIM_TYPEMOUSE, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
                HWND_MESSAGE, RI_KEY_BREAK, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP,
                RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP, RI_MOUSE_MIDDLE_BUTTON_DOWN,
                RI_MOUSE_MIDDLE_BUTTON_UP, RegisterClassW, SetWindowLongPtrW, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_INPUT, WNDCLASSW,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{HostEvent, HotkeyAction, HotkeyEvent};

const CLASS: PCWSTR = w!("LobbyHotkeyWindow");
/// HID Generic Desktop Page (`0x01`), Mouse (`0x02`) and Keyboard (`0x06`).
const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;
const RELEVANT_MOUSE_BUTTONS: u32 = RI_MOUSE_BUTTON_4_DOWN
    | RI_MOUSE_BUTTON_4_UP
    | RI_MOUSE_BUTTON_5_DOWN
    | RI_MOUSE_BUTTON_5_UP
    | RI_MOUSE_MIDDLE_BUTTON_DOWN
    | RI_MOUSE_MIDDLE_BUTTON_UP;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RawDevices {
    keyboard: bool,
    mouse: bool,
}

impl RawDevices {
    const NONE: Self = Self {
        keyboard: false,
        mouse: false,
    };
}

#[derive(Debug, Default)]
pub(super) struct HotkeyState {
    bindings: GlobalHotkeys,
    recording: Option<HotkeyAction>,
    held_mute: bool,
    held_deafen: bool,
    held_ptt: bool,
    registered: RawDevices,
}

impl HotkeyState {
    fn needed_devices(&self) -> RawDevices {
        if self.recording.is_some() {
            return RawDevices {
                keyboard: true,
                mouse: true,
            };
        }
        let mut needed = RawDevices::NONE;
        for binding in [self.bindings.mute, self.bindings.deafen, self.bindings.ptt]
            .into_iter()
            .flatten()
        {
            match binding.trigger {
                HotkeyTrigger::Key(_) => needed.keyboard = true,
                HotkeyTrigger::Mouse4 | HotkeyTrigger::Mouse5 | HotkeyTrigger::MouseMiddle => {
                    needed.mouse = true;
                }
            }
        }
        needed
    }

    fn sync_devices(&mut self, hwnd: HWND) -> bool {
        let want = self.needed_devices();
        sync_raw_input(hwnd, &mut self.registered, want)
    }

    pub(super) fn set_bindings(
        &mut self,
        bindings: GlobalHotkeys,
        events: &UnboundedSender<HostEvent>,
    ) {
        if self.held_ptt && self.bindings.ptt != bindings.ptt {
            self.held_ptt = false;
            let _ = events.send(HostEvent::Hotkey(HotkeyEvent::Ptt(false)));
        }
        self.held_mute = false;
        self.held_deafen = false;
        self.bindings = bindings;
    }

    pub(super) fn start_recording(
        &mut self,
        action: HotkeyAction,
        events: &UnboundedSender<HostEvent>,
    ) {
        if self.held_ptt {
            self.held_ptt = false;
            let _ = events.send(HostEvent::Hotkey(HotkeyEvent::Ptt(false)));
        }
        self.recording = Some(action);
    }

    pub(super) fn cancel_recording(&mut self) {
        self.recording = None;
    }

    fn on_input(
        &mut self,
        trigger: HotkeyTrigger,
        down: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        events: &UnboundedSender<HostEvent>,
    ) {
        if let Some(action) = self.recording {
            if !down {
                return;
            }
            if trigger == HotkeyTrigger::Key(VK_ESCAPE.0) {
                self.recording = None;
                let _ = events.send(HostEvent::HotkeyRecordingCancelled);
                return;
            }
            let hotkey = GlobalHotkey {
                ctrl,
                alt,
                shift,
                trigger,
            };
            self.recording = None;
            let _ = events.send(HostEvent::HotkeyRecorded { action, hotkey });
            return;
        }
        if let Some(b) = self.bindings.mute {
            if down {
                if matches_binding(b, trigger, ctrl, alt, shift) && !self.held_mute {
                    self.held_mute = true;
                    let _ = events.send(HostEvent::Hotkey(HotkeyEvent::ToggleMute));
                }
            } else if b.trigger == trigger {
                self.held_mute = false;
            }
        }
        if let Some(b) = self.bindings.deafen {
            if down {
                if matches_binding(b, trigger, ctrl, alt, shift) && !self.held_deafen {
                    self.held_deafen = true;
                    let _ = events.send(HostEvent::Hotkey(HotkeyEvent::ToggleDeafen));
                }
            } else if b.trigger == trigger {
                self.held_deafen = false;
            }
        }
        if let Some(b) = self.bindings.ptt {
            if down {
                if matches_binding(b, trigger, ctrl, alt, shift) && !self.held_ptt {
                    self.held_ptt = true;
                    let _ = events.send(HostEvent::Hotkey(HotkeyEvent::Ptt(true)));
                }
            } else if self.held_ptt && b.trigger == trigger {
                self.held_ptt = false;
                let _ = events.send(HostEvent::Hotkey(HotkeyEvent::Ptt(false)));
            }
        }
    }
}

fn matches_binding(
    binding: GlobalHotkey,
    trigger: HotkeyTrigger,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> bool {
    binding.trigger == trigger
        && binding.ctrl == ctrl
        && binding.alt == alt
        && binding.shift == shift
}

fn is_modifier_vk(vk: u16) -> bool {
    vk == 0
        || vk == 0xFF
        || vk == VK_SHIFT.0
        || vk == VK_LSHIFT.0
        || vk == VK_RSHIFT.0
        || vk == VK_CONTROL.0
        || vk == VK_LCONTROL.0
        || vk == VK_RCONTROL.0
        || vk == VK_MENU.0
        || vk == VK_LMENU.0
        || vk == VK_RMENU.0
        || vk == VK_LWIN.0
        || vk == VK_RWIN.0
}

fn modifiers_now() -> (bool, bool, bool) {
    // SAFETY: plain Win32 query with no pointer arguments.
    unsafe {
        let down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
            (GetAsyncKeyState(i32::from(vk.0)) as u16 & 0x8000) != 0
        };
        (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT))
    }
}

struct WindowData {
    hwnd: HWND,
    state: Arc<Mutex<HotkeyState>>,
    events: UnboundedSender<HostEvent>,
}

struct AttachedHotkeys {
    // Raw HWND as integer so `WinHotkeyControl` stays `Send + Sync`; mutations run on the UI
    // thread that owns the window.
    hwnd: isize,
    state: Arc<Mutex<HotkeyState>>,
    events: UnboundedSender<HostEvent>,
}

impl AttachedHotkeys {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut core::ffi::c_void)
    }
}

fn sync_raw_input(hwnd: HWND, registered: &mut RawDevices, want: RawDevices) -> bool {
    let mut changes = Vec::with_capacity(2);
    if registered.keyboard != want.keyboard {
        changes.push(RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: if want.keyboard {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if want.keyboard { hwnd } else { HWND::default() },
        });
    }
    if registered.mouse != want.mouse {
        changes.push(RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_MOUSE,
            dwFlags: if want.mouse {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if want.mouse { hwnd } else { HWND::default() },
        });
    }
    if changes.is_empty() {
        return true;
    }
    // SAFETY: `changes` holds valid `RAWINPUTDEVICE` entries; `RIDEV_REMOVE` uses null hwndTarget.
    if let Err(e) = unsafe { RegisterRawInputDevices(&changes, size_of::<RAWINPUTDEVICE>() as u32) }
    {
        warn!(error = %e, "could not update Windows global Voice hotkeys");
        return false;
    }
    *registered = want;
    debug!(
        keyboard = want.keyboard,
        mouse = want.mouse,
        "Windows global Voice hotkeys updated"
    );
    true
}

/// Shared handle to update bindings or enter recording mode from the GPUI thread.
#[derive(Clone, Default)]
pub(super) struct WinHotkeyControl {
    shared: Arc<Mutex<Option<AttachedHotkeys>>>,
}

impl WinHotkeyControl {
    fn attach(
        &self,
        hwnd: HWND,
        state: Arc<Mutex<HotkeyState>>,
        events: UnboundedSender<HostEvent>,
    ) {
        if let Ok(mut g) = self.shared.lock() {
            *g = Some(AttachedHotkeys {
                hwnd: hwnd.0 as isize,
                state,
                events,
            });
        }
    }

    fn detach(&self) {
        if let Ok(mut g) = self.shared.lock() {
            *g = None;
        }
    }

    pub(super) fn set_bindings(&self, bindings: GlobalHotkeys) {
        if let Ok(g) = self.shared.lock()
            && let Some(attached) = g.as_ref()
            && let Ok(mut s) = attached.state.lock()
        {
            s.set_bindings(bindings, &attached.events);
            s.sync_devices(attached.hwnd());
        }
    }

    pub(super) fn start_recording(&self, action: HotkeyAction) {
        if let Ok(g) = self.shared.lock()
            && let Some(attached) = g.as_ref()
            && let Ok(mut s) = attached.state.lock()
        {
            s.start_recording(action, &attached.events);
            s.sync_devices(attached.hwnd());
        }
    }

    pub(super) fn cancel_recording(&self) {
        if let Ok(g) = self.shared.lock()
            && let Some(attached) = g.as_ref()
            && let Ok(mut s) = attached.state.lock()
        {
            s.cancel_recording();
            s.sync_devices(attached.hwnd());
        }
    }
}

/// Hidden message-only window receiving global Raw Input events. Dropping it destroys the window.
pub(super) struct WinHotkeyListener {
    hwnd: HWND,
    state: Arc<Mutex<HotkeyState>>,
    data: *mut WindowData,
    control: WinHotkeyControl,
}

impl WinHotkeyListener {
    pub(super) fn start(
        bindings: GlobalHotkeys,
        events: UnboundedSender<HostEvent>,
        control: WinHotkeyControl,
    ) -> Option<Self> {
        register_class();
        let state = Arc::new(Mutex::new(HotkeyState {
            bindings,
            ..HotkeyState::default()
        }));
        // SAFETY: class is registered; `HWND_MESSAGE` makes a message-only window.
        let created = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("Lobby hotkeys"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                module(),
                None,
            )
        };
        let Ok(hwnd) = created else {
            warn!("cannot create the global hotkey window");
            return None;
        };
        let data = Box::into_raw(Box::new(WindowData {
            hwnd,
            state: state.clone(),
            events: events.clone(),
        }));
        // SAFETY: window belongs to this thread; `data` outlives it until `Drop`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, data as isize);
        }
        if let Ok(mut s) = state.lock()
            && !s.sync_devices(hwnd)
        {
            drop(s);
            // SAFETY: clears GWLP_USERDATA before destroying the window and freeing `data`.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
                drop(Box::from_raw(data));
            }
            return None;
        }
        control.attach(hwnd, state.clone(), events);
        Some(Self {
            hwnd,
            state,
            data,
            control,
        })
    }
}

impl Drop for WinHotkeyListener {
    fn drop(&mut self) {
        self.control.detach();
        if let Ok(mut s) = self.state.lock() {
            sync_raw_input(self.hwnd, &mut s.registered, RawDevices::NONE);
        }
        // SAFETY: clears GWLP_USERDATA before destroying the window and freeing `self.data`.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.data));
        }
    }
}

fn module() -> Option<HINSTANCE> {
    // SAFETY: passing `None` returns this module's handle.
    unsafe { GetModuleHandleW(None) }.ok().map(Into::into)
}

fn register_class() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: module().unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: static class name and valid `wnd_proc`.
        unsafe {
            RegisterClassW(&raw const class);
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        // SAFETY: `GWLP_USERDATA` holds our `WindowData` pointer while the window is alive.
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowData;
        if let Some(data) = unsafe { ptr.as_ref() } {
            handle_raw_input(HRAWINPUT(lparam.0 as *mut core::ffi::c_void), data);
        }
        return LRESULT(0);
    }
    // SAFETY: forward all other messages to Win32 default handler.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn handle_raw_input(handle: HRAWINPUT, data: &WindowData) {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: `raw` is sized to `size_of::<RAWINPUT>()`; header size matches `RAWINPUTHEADER`.
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &raw mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX {
        return;
    }
    match raw.header.dwType {
        t if t == RIM_TYPEKEYBOARD.0 => {
            // SAFETY: `dwType == RIM_TYPEKEYBOARD` selects the `keyboard` union field.
            let kb = unsafe { raw.data.keyboard };
            let vk = kb.VKey;
            if is_modifier_vk(vk) {
                return;
            }
            let (ctrl, alt, shift) = modifiers_now();
            let Ok(mut state) = data.state.lock() else {
                return;
            };
            let was_recording = state.recording.is_some();
            let down = (u32::from(kb.Flags) & RI_KEY_BREAK) == 0;
            state.on_input(HotkeyTrigger::Key(vk), down, ctrl, alt, shift, &data.events);
            if was_recording && state.recording.is_none() {
                state.sync_devices(data.hwnd);
            }
        }
        t if t == RIM_TYPEMOUSE.0 => {
            // SAFETY: `dwType == RIM_TYPEMOUSE` selects the `mouse` union field.
            let flags = u32::from(unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags });
            if (flags & RELEVANT_MOUSE_BUTTONS) == 0 {
                return;
            }
            let (ctrl, alt, shift) = modifiers_now();
            let Ok(mut state) = data.state.lock() else {
                return;
            };
            let was_recording = state.recording.is_some();
            if (flags & RI_MOUSE_BUTTON_4_DOWN) != 0 {
                state.on_input(HotkeyTrigger::Mouse4, true, ctrl, alt, shift, &data.events);
            }
            if (flags & RI_MOUSE_BUTTON_4_UP) != 0 {
                state.on_input(HotkeyTrigger::Mouse4, false, ctrl, alt, shift, &data.events);
            }
            if (flags & RI_MOUSE_BUTTON_5_DOWN) != 0 {
                state.on_input(HotkeyTrigger::Mouse5, true, ctrl, alt, shift, &data.events);
            }
            if (flags & RI_MOUSE_BUTTON_5_UP) != 0 {
                state.on_input(HotkeyTrigger::Mouse5, false, ctrl, alt, shift, &data.events);
            }
            if (flags & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0 {
                state.on_input(
                    HotkeyTrigger::MouseMiddle,
                    true,
                    ctrl,
                    alt,
                    shift,
                    &data.events,
                );
            }
            if (flags & RI_MOUSE_MIDDLE_BUTTON_UP) != 0 {
                state.on_input(
                    HotkeyTrigger::MouseMiddle,
                    false,
                    ctrl,
                    alt,
                    shift,
                    &data.events,
                );
            }
            if was_recording && state.recording.is_none() {
                state.sync_devices(data.hwnd);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_ignores_key_repeat_and_ptt_tracks_hold_and_release() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = HotkeyState {
            bindings: GlobalHotkeys {
                mute: Some(GlobalHotkey {
                    ctrl: true,
                    alt: false,
                    shift: true,
                    trigger: HotkeyTrigger::Key(0x4D),
                }),
                deafen: None,
                ptt: Some(GlobalHotkey {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    trigger: HotkeyTrigger::Mouse4,
                }),
            },
            ..HotkeyState::default()
        };
        // Repeated key-down while held fires ToggleMute only once.
        state.on_input(HotkeyTrigger::Key(0x4D), true, true, false, true, &tx);
        state.on_input(HotkeyTrigger::Key(0x4D), true, true, false, true, &tx);
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::Hotkey(HotkeyEvent::ToggleMute))
        );
        assert!(rx.try_recv().is_err());
        // Key-up resets so next press fires again.
        state.on_input(HotkeyTrigger::Key(0x4D), false, true, false, true, &tx);
        state.on_input(HotkeyTrigger::Key(0x4D), true, true, false, true, &tx);
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::Hotkey(HotkeyEvent::ToggleMute))
        );

        // PTT fires pressed once and released on button up even if a modifier changed meanwhile.
        state.on_input(HotkeyTrigger::Mouse4, true, false, false, false, &tx);
        state.on_input(HotkeyTrigger::Mouse4, true, false, false, false, &tx);
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::Hotkey(HotkeyEvent::Ptt(true)))
        );
        assert!(rx.try_recv().is_err());
        state.on_input(HotkeyTrigger::Mouse4, false, true, false, false, &tx);
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::Hotkey(HotkeyEvent::Ptt(false)))
        );
    }

    #[test]
    fn recording_captures_next_trigger_and_cancels_on_escape() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = HotkeyState::default();
        state.start_recording(HotkeyAction::Ptt, &tx);
        state.on_input(
            HotkeyTrigger::Key(VK_ESCAPE.0),
            true,
            false,
            false,
            false,
            &tx,
        );
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::HotkeyRecordingCancelled)
        );

        state.start_recording(HotkeyAction::Deafen, &tx);
        state.on_input(HotkeyTrigger::Mouse5, true, false, false, false, &tx);
        assert_eq!(
            rx.try_recv().ok(),
            Some(HostEvent::HotkeyRecorded {
                action: HotkeyAction::Deafen,
                hotkey: GlobalHotkey {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    trigger: HotkeyTrigger::Mouse5,
                },
            })
        );
    }
}
