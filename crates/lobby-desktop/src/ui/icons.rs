//! Self-owned icon catalogue and in-memory SVG [`AssetSource`].
//!
//! Standard UI icons come from `icondata_lu` (Lucide) and are wrapped in an `<svg>` envelope on
//! first load, then cached for the process lifetime so repeated loads do zero formatting work.
//! Window caption controls are inline 16x16 SVGs tailored for title bars.

use std::{borrow::Cow, sync::OnceLock};

use gpui::{AssetSource, Result, SharedString};

const WINDOW_CLOSE_SVG: &[u8] = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" "#,
    r#"stroke="currentColor" stroke-width="1.25" stroke-linecap="round">"#,
    r#"<path d="M4 4l8 8M12 4l-8 8"/></svg>"#,
)
.as_bytes();

const WINDOW_MINIMIZE_SVG: &[u8] = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" "#,
    r#"stroke="currentColor" stroke-width="1.25" stroke-linecap="round">"#,
    r#"<path d="M3 8.5h10"/></svg>"#,
)
.as_bytes();

const WINDOW_MAXIMIZE_SVG: &[u8] = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" "#,
    r#"stroke="currentColor" stroke-width="1.25">"#,
    r#"<rect x="3.5" y="3.5" width="9" height="9" rx="1"/></svg>"#,
)
.as_bytes();

const WINDOW_RESTORE_SVG: &[u8] = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" "#,
    r#"stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">"#,
    r#"<rect x="3" y="5" width="8" height="8" rx="1"/>"#,
    r#"<path d="M5.5 5V3.5a1 1 0 0 1 1-1H12a1 1 0 0 1 1 1V9a1 1 0 0 1-1 1h-1"/></svg>"#,
)
.as_bytes();

struct LucideSvg {
    view_box: &'static str,
    fill: &'static str,
    stroke: &'static str,
    stroke_width: &'static str,
    stroke_linecap: &'static str,
    stroke_linejoin: &'static str,
    data: &'static str,
}

enum IconSource {
    Lucide(LucideSvg),
    Raw(&'static [u8]),
}

macro_rules! lucide_source {
    ($lu:ident) => {{
        let icon = icondata_lu::$lu;
        IconSource::Lucide(LucideSvg {
            view_box: icon.view_box.unwrap_or("0 0 24 24"),
            fill: icon.fill.unwrap_or("none"),
            stroke: icon.stroke.unwrap_or("currentColor"),
            stroke_width: icon.stroke_width.unwrap_or("2"),
            stroke_linecap: icon.stroke_linecap.unwrap_or("round"),
            stroke_linejoin: icon.stroke_linejoin.unwrap_or("round"),
            data: icon.data,
        })
    }};
}

macro_rules! icon_source {
    (lucide $lu:ident) => {
        lucide_source!($lu)
    };
    (raw $bytes:ident) => {
        IconSource::Raw($bytes)
    };
}

macro_rules! define_icons {
    ($( $variant:ident => $path:literal : $kind:ident $source:ident ),* $(,)?) => {
        /// Every icon Lobby renders through [`LucideAssets`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum IconName {
            $( $variant, )*
        }

        impl IconName {
            /// Every variant in declaration order.
            pub const ALL: &'static [Self] = &[
                $( Self::$variant, )*
            ];

            /// Asset path passed to GPUI's `svg().path(...)`.
            pub const fn path(self) -> &'static str {
                match self {
                    $( Self::$variant => $path, )*
                }
            }

            /// Resolves an `"icons/<kebab>.svg"` asset path back to its [`IconName`].
            pub fn from_path(path: &str) -> Option<Self> {
                match path {
                    $( $path => Some(Self::$variant), )*
                    _ => None,
                }
            }

            fn source(self) -> IconSource {
                match self {
                    $( Self::$variant => icon_source!($kind $source), )*
                }
            }
        }
    };
}

define_icons! {
    Activity => "icons/activity.svg" : lucide LuActivity,
    AppWindow => "icons/app-window.svg" : lucide LuAppWindow,
    ArrowDown => "icons/arrow-down.svg" : lucide LuArrowDown,
    ArrowLeft => "icons/arrow-left.svg" : lucide LuArrowLeft,
    ArrowUp => "icons/arrow-up.svg" : lucide LuArrowUp,
    AudioLines => "icons/audio-lines.svg" : lucide LuAudioLines,
    Ban => "icons/ban.svg" : lucide LuBan,
    Bell => "icons/bell.svg" : lucide LuBell,
    BellOff => "icons/bell-off.svg" : lucide LuBellOff,
    Bold => "icons/bold.svg" : lucide LuBold,
    Check => "icons/check.svg" : lucide LuCheck,
    ChevronDown => "icons/chevron-down.svg" : lucide LuChevronDown,
    ChevronLeft => "icons/chevron-left.svg" : lucide LuChevronLeft,
    ChevronRight => "icons/chevron-right.svg" : lucide LuChevronRight,
    ChevronUp => "icons/chevron-up.svg" : lucide LuChevronUp,
    ChevronsUpDown => "icons/chevrons-up-down.svg" : lucide LuChevronsUpDown,
    CircleAlert => "icons/circle-alert.svg" : lucide LuCircleAlert,
    CircleCheck => "icons/circle-check.svg" : lucide LuCircleCheck,
    CircleDot => "icons/circle-dot.svg" : lucide LuCircleDot,
    CircleMinus => "icons/circle-minus.svg" : lucide LuCircleMinus,
    Clock => "icons/clock.svg" : lucide LuClock,
    Close => "icons/close.svg" : lucide LuX,
    CloudOff => "icons/cloud-off.svg" : lucide LuCloudOff,
    Code => "icons/code.svg" : lucide LuCode,
    Copy => "icons/copy.svg" : lucide LuCopy,
    Download => "icons/download.svg" : lucide LuDownload,
    Ellipsis => "icons/ellipsis.svg" : lucide LuEllipsis,
    ExternalLink => "icons/external-link.svg" : lucide LuExternalLink,
    Eye => "icons/eye.svg" : lucide LuEye,
    EyeOff => "icons/eye-off.svg" : lucide LuEyeOff,
    FaceGrinning => "icons/face-grinning.svg" : lucide LuLaugh,
    File => "icons/file.svg" : lucide LuFile,
    FileArchive => "icons/file-archive.svg" : lucide LuFileArchive,
    FileImage => "icons/file-image.svg" : lucide LuFileImage,
    FileMusic => "icons/file-music.svg" : lucide LuFileMusic,
    FilePlay => "icons/file-play.svg" : lucide LuFileVideo,
    FileText => "icons/file-text.svg" : lucide LuFileText,
    Flag => "icons/flag.svg" : lucide LuFlag,
    FlaskConical => "icons/flask-conical.svg" : lucide LuFlaskConical,
    FolderOpen => "icons/folder-open.svg" : lucide LuFolderOpen,
    Globe => "icons/globe.svg" : lucide LuGlobe,
    HardDrive => "icons/hard-drive.svg" : lucide LuHardDrive,
    HeadphoneOff => "icons/headphone-off.svg" : lucide LuHeadphoneOff,
    Headphones => "icons/headphones.svg" : lucide LuHeadphones,
    Hourglass => "icons/hourglass.svg" : lucide LuHourglass,
    Image => "icons/image.svg" : lucide LuImage,
    ImageOff => "icons/image-off.svg" : lucide LuImageOff,
    Info => "icons/info.svg" : lucide LuInfo,
    Italic => "icons/italic.svg" : lucide LuItalic,
    KeyRound => "icons/key-round.svg" : lucide LuKeyRound,
    Link => "icons/link.svg" : lucide LuLink,
    List => "icons/list.svg" : lucide LuList,
    ListOrdered => "icons/list-ordered.svg" : lucide LuListOrdered,
    Loader => "icons/loader.svg" : lucide LuLoader,
    LoaderCircle => "icons/loader-circle.svg" : lucide LuLoaderCircle,
    Lock => "icons/lock.svg" : lucide LuLock,
    LogOut => "icons/log-out.svg" : lucide LuLogOut,
    Mail => "icons/mail.svg" : lucide LuMail,
    Maximize => "icons/maximize.svg" : lucide LuMaximize,
    MessageCircle => "icons/message-circle.svg" : lucide LuMessageCircle,
    Mic => "icons/mic.svg" : lucide LuMic,
    MicOff => "icons/mic-off.svg" : lucide LuMicOff,
    Minimize => "icons/minimize.svg" : lucide LuMinimize,
    Minus => "icons/minus.svg" : lucide LuMinus,
    Monitor => "icons/monitor.svg" : lucide LuMonitor,
    MonitorSmartphone => "icons/monitor-smartphone.svg" : lucide LuMonitorSmartphone,
    Moon => "icons/moon.svg" : lucide LuMoon,
    PanelLeftClose => "icons/panel-left-close.svg" : lucide LuPanelLeftClose,
    PanelLeftOpen => "icons/panel-left-open.svg" : lucide LuPanelLeftOpen,
    Paperclip => "icons/paperclip.svg" : lucide LuPaperclip,
    Pencil => "icons/pencil.svg" : lucide LuPencil,
    Phone => "icons/phone.svg" : lucide LuPhone,
    PhoneOff => "icons/phone-off.svg" : lucide LuPhoneOff,
    Plug => "icons/plug.svg" : lucide LuPlug,
    Plus => "icons/plus.svg" : lucide LuPlus,
    RefreshCw => "icons/refresh-cw.svg" : lucide LuRefreshCw,
    Reply => "icons/reply.svg" : lucide LuReply,
    RotateCcw => "icons/rotate-ccw.svg" : lucide LuRotateCcw,
    RotateCw => "icons/rotate-cw.svg" : lucide LuRotateCw,
    ScreenShare => "icons/screen-share.svg" : lucide LuScreenShare,
    ScreenShareOff => "icons/screen-share-off.svg" : lucide LuScreenShareOff,
    Search => "icons/search.svg" : lucide LuSearch,
    Send => "icons/send.svg" : lucide LuSend,
    SendHorizontal => "icons/send-horizontal.svg" : lucide LuSendHorizontal,
    ServerCrash => "icons/server-crash.svg" : lucide LuServerCrash,
    Settings => "icons/settings.svg" : lucide LuSettings,
    Sparkles => "icons/sparkles.svg" : lucide LuSparkles,
    SquareCode => "icons/square-code.svg" : lucide LuSquareCode,
    Strikethrough => "icons/strikethrough.svg" : lucide LuStrikethrough,
    Sun => "icons/sun.svg" : lucide LuSun,
    TextQuote => "icons/text-quote.svg" : lucide LuTextQuote,
    Trash => "icons/trash.svg" : lucide LuTrash,
    TriangleAlert => "icons/triangle-alert.svg" : lucide LuTriangleAlert,
    Type => "icons/type.svg" : lucide LuType,
    Undo2 => "icons/undo-2.svg" : lucide LuUndo2,
    Unplug => "icons/unplug.svg" : lucide LuUnplug,
    User => "icons/user.svg" : lucide LuUser,
    UserCheck => "icons/user-check.svg" : lucide LuUserCheck,
    UserMinus => "icons/user-minus.svg" : lucide LuUserMinus,
    UserPen => "icons/user-pen.svg" : lucide LuUserPen,
    UserPlus => "icons/user-plus.svg" : lucide LuUserPlus,
    Users => "icons/users.svg" : lucide LuUsers,
    UserX => "icons/user-x.svg" : lucide LuUserX,
    Volume2 => "icons/volume-2.svg" : lucide LuVolume2,
    VolumeX => "icons/volume-x.svg" : lucide LuVolumeX,
    Wifi => "icons/wifi.svg" : lucide LuWifi,
    WifiOff => "icons/wifi-off.svg" : lucide LuWifiOff,
    WindowClose => "icons/window-close.svg" : raw WINDOW_CLOSE_SVG,
    WindowMaximize => "icons/window-maximize.svg" : raw WINDOW_MAXIMIZE_SVG,
    WindowMinimize => "icons/window-minimize.svg" : raw WINDOW_MINIMIZE_SVG,
    WindowRestore => "icons/window-restore.svg" : raw WINDOW_RESTORE_SVG,
    X => "icons/x.svg" : lucide LuX,
}

type RenderedIconCache = Box<[OnceLock<Box<[u8]>>]>;

static RENDERED_CACHE: OnceLock<RenderedIconCache> = OnceLock::new();

fn cached_svg(icon: IconName) -> &'static [u8] {
    match icon.source() {
        IconSource::Raw(bytes) => bytes,
        IconSource::Lucide(svg) => {
            let slots = RENDERED_CACHE.get_or_init(|| {
                (0..IconName::ALL.len())
                    .map(|_| OnceLock::new())
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            });
            slots[icon as usize]
                .get_or_init(|| render_lucide(svg).into_bytes().into_boxed_slice())
                .as_ref()
        }
    }
}

fn render_lucide(svg: LucideSvg) -> String {
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{}" fill="{}" stroke="{}" "#,
            r#"stroke-width="{}" stroke-linecap="{}" stroke-linejoin="{}">{}</svg>"#,
        ),
        svg.view_box,
        svg.fill,
        svg.stroke,
        svg.stroke_width,
        svg.stroke_linecap,
        svg.stroke_linejoin,
        svg.data,
    )
}

/// GPUI [`AssetSource`] serving Lobby's Lucide and window-control SVGs from memory.
#[derive(Debug, Clone, Copy, Default)]
pub struct LucideAssets;

impl AssetSource for LucideAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(IconName::from_path(path).map(|icon| Cow::Borrowed(cached_svg(icon))))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(IconName::ALL
            .iter()
            .map(|icon| icon.path())
            .filter(|name| name.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use gpui::AssetSource as _;

    use super::{IconName, LucideAssets};

    #[test]
    fn every_variant_loads_valid_svg() {
        for &icon in IconName::ALL {
            let path = icon.path();
            assert_eq!(IconName::from_path(path), Some(icon), "{path}");

            let loaded = LucideAssets
                .load(path)
                .expect("load never errors")
                .expect(path);
            let Cow::Borrowed(bytes) = loaded else {
                panic!("{path} should be borrowed from static cache");
            };
            assert!(!bytes.is_empty(), "{path}");
            let text = std::str::from_utf8(bytes).expect(path);
            assert!(text.contains("<svg"), "{path}");
            assert!(text.contains("</svg>"), "{path}");

            // A second load reuses the cached slice without reformatting.
            let again = LucideAssets.load(path).unwrap().unwrap();
            assert_eq!(again.as_ptr(), bytes.as_ptr(), "{path}");
        }
    }

    #[test]
    fn every_lobby_view_path_loads() {
        for path in [
            "icons/mic-off.svg",
            "icons/minus.svg",
            "icons/rotate-ccw.svg",
            "icons/loader-circle.svg",
            "icons/phone-off.svg",
            "icons/screen-share.svg",
            "icons/monitor.svg",
            "icons/app-window.svg",
            "icons/check.svg",
            "icons/cloud-off.svg",
            "icons/wifi-off.svg",
            "icons/server-crash.svg",
            "icons/circle-check.svg",
            "icons/plug.svg",
            "icons/rotate-cw.svg",
            "icons/monitor-smartphone.svg",
            "icons/triangle-alert.svg",
            "icons/unplug.svg",
            "icons/message-circle.svg",
            "icons/bold.svg",
            "icons/italic.svg",
            "icons/strikethrough.svg",
            "icons/code.svg",
            "icons/link.svg",
            "icons/list.svg",
            "icons/list-ordered.svg",
            "icons/text-quote.svg",
            "icons/square-code.svg",
            "icons/flag.svg",
            "icons/arrow-down.svg",
            "icons/arrow-up.svg",
            "icons/circle-dot.svg",
            "icons/chevrons-up-down.svg",
            "icons/bell.svg",
            "icons/bell-off.svg",
            "icons/wifi.svg",
            "icons/users.svg",
            "icons/moon.svg",
            "icons/circle-minus.svg",
            "icons/window-close.svg",
            "icons/window-minimize.svg",
            "icons/window-maximize.svg",
            "icons/window-restore.svg",
            "icons/headphones.svg",
            "icons/globe.svg",
            "icons/circle-alert.svg",
            "icons/audio-lines.svg",
            "icons/plus.svg",
            "icons/hard-drive.svg",
            "icons/activity.svg",
            "icons/pencil.svg",
            "icons/user-pen.svg",
            "icons/panel-left-open.svg",
            "icons/panel-left-close.svg",
            "icons/volume-2.svg",
            "icons/volume-x.svg",
            "icons/reply.svg",
            "icons/search.svg",
            "icons/image.svg",
            "icons/user.svg",
            "icons/face-grinning.svg",
            "icons/sparkles.svg",
            "icons/trash.svg",
        ] {
            let bytes = LucideAssets
                .load(path)
                .expect("load never errors")
                .expect(path);
            let text = std::str::from_utf8(&bytes).expect(path);
            assert!(text.contains("<svg"), "{path}");
            assert!(text.contains("</svg>"), "{path}");
        }
    }

    #[test]
    fn unknown_path_returns_none() {
        for missing in ["", "icons/does-not-exist.svg", "images/logo.png"] {
            assert!(
                LucideAssets
                    .load(missing)
                    .expect("load never errors")
                    .is_none(),
                "{missing}"
            );
        }
    }

    #[test]
    fn list_filters_by_prefix() {
        let all = LucideAssets.list("icons/").expect("list never errors");
        assert_eq!(all.len(), IconName::ALL.len());

        let window = LucideAssets
            .list("icons/window-")
            .expect("list never errors");
        assert_eq!(window.len(), 4);
    }
}
