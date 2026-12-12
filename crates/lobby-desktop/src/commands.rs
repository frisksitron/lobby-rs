//! The window's commands. Keys and controls name the same operation; the Session still owns
//! every domain decision.

pub(crate) mod keys;

#[allow(unused_imports)]
pub(crate) use keys::parse_keybinding;

use lobby_client::compose::Format;

pub(crate) fn dispatch(id: Id, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    if let Some(shell) = window
        .root::<gpui_kit::base::Root>()
        .flatten()
        .and_then(|root| root.read(cx).view().clone().downcast::<crate::Shell>().ok())
    {
        shell.update(cx, |shell, cx| {
            shell.command(Call::new(id, Args::None), window, cx)
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Args {
    None,
    #[allow(dead_code)]
    Member(String),
    #[allow(dead_code)]
    MemberVolume(String, u16),
    Place(usize),
    #[allow(dead_code)]
    Address(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Window,
    Composer,
}

pub(crate) struct Command {
    pub(crate) id: Id,
    pub(crate) repeats: bool,
    pub(crate) keys: &'static [&'static str],
    pub(crate) scope: Scope,
}

macro_rules! table {
    ($( $id:ident, $name:literal, $arguments:ident, $line:literal, $reach:ident,
        $scope:ident, [$($key:literal),*] $(, $repeats:literal)?; )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[allow(dead_code)]
        pub(crate) enum Id { $($id),* }

        pub(crate) static COMMANDS: &[Command] = &[$(Command {
            id: Id::$id, repeats: false $(|| $repeats)?,
            keys: &[$($key),*], scope: Scope::$scope,
        }),*];
    };
}

table! {
    Quit, "app.quit", None, "Quit Lobby after leaving Voice.", Others, Window, ["ctrl-q"];
    Close, "window.close", None, "Close the window using the Close to tray setting.", Others,
        Window, [];
    Minimize, "window.minimize", None, "Minimize the Lobby window.", Window, Window, [];
    Maximize, "window.maximize", None, "Maximize or restore the Lobby window.", Window, Window, [];
    SettingsOpen, "settings.open", None, "Open Settings.", Window, Window, ["ctrl-,"];
    SettingsClose, "settings.close", None, "Return from Settings.", Window, Window, [];
    SettingsToggle, "settings.toggle", None, "Open or close Settings.", Window, Window, [];
    Sounds, "settings.sounds", None, "Toggle UI sounds on this device.", Window, Window, [];
    Echo, "settings.echo", None, "Toggle microphone echo cancellation.", Me, Window, [];
    CloseToTray, "settings.close-to-tray", None, "Toggle Close to tray on this device.", Window,
        Window, [];
    Monitor, "settings.monitor", None, "Toggle Hear yourself while Settings is open.", Window,
        Window, [];
    ZoomIn, "zoom.in", None, "Increase the UI size one step.", Window, Window,
        ["ctrl-=", "ctrl-+", "ctrl-shift-="], true;
    ZoomOut, "zoom.out", None, "Decrease the UI size one step.", Window, Window, ["ctrl--"], true;
    ZoomReset, "zoom.reset", None, "Restore the UI size to 100%.", Window, Window, ["ctrl-0"];
    LobbySwitch, "lobby.switch", Lobby, "Switch to a saved Lobby, asking before leaving Voice.",
        Others, Window, [];
    LobbyNext, "lobby.next", None, "Switch to the next saved Lobby.", Others, Window, [];
    LobbyPrevious, "lobby.previous", None, "Switch to the previous saved Lobby.", Others, Window, [];
    LobbyAdd, "lobby.add", None, "Open Add Lobby.", Window, Window, [];
    LobbyChange, "lobby.change", None, "Return to the Lobby address step.", Others, Window, [];
    LobbyLeave, "lobby.leave", Lobby, "Ask to leave a saved Lobby, handing ownership on if needed.",
        Others, Window, [];
    IconChange, "lobby.icon-change", Lobby, "Choose a picture for a saved Lobby's icon.", Others,
        Window, [];
    IconRemove, "lobby.icon-remove", Lobby, "Remove a saved Lobby's icon.", Others, Window, [];
    VoiceJoin, "voice.join", None, "Join Voice using this device's settings.", Me, Window, [];
    VoiceLeave, "voice.leave", None, "Leave Voice and stop Screen Share and Watch.", Me, Window, [];
    VoiceMute, "voice.mute", None, "Mute or unmute your microphone.", Me, Window, [];
    VoiceDeafen, "voice.deafen", None, "Deafen or undeafen yourself.", Me, Window, [];
    VoiceStats, "voice.stats", None, "Open Voice stats.", Window, Window, [];
    ShareStart, "share.start", None, "Open the Screen Share source picker.", Me, Window, [];
    ShareStop, "share.stop", None, "Stop your Screen Share.", Me, Window, [];
    SharePreview, "share.preview", None, "Show your own Screen Share.", Me, Window, [];
    Watch, "watch.start", Member, "Watch a Member's Screen Share.", Me, Window, [];
    Unwatch, "watch.stop", None, "Close the viewer and stop Watch.", Me, Window, [];
    Fullscreen, "viewer.fullscreen", None, "Toggle the viewer between its panel and fullscreen.",
        Window, Window, [];
    Drawing, "share.drawing", None, "Toggle whether others may draw on your Screen Share.", Others,
        Window, [];
    Pen, "viewer.pen", None, "Toggle the pen on the Screen Share you watch.", Me, Window, [];
    MembersToggle, "members.toggle", None, "Put away or bring back the member list or its sheet.",
        Window, Window, [];
    MembersLeft, "members.edge-left", None, "Move the member list's inner edge left one step.",
        Window, Window, ["ctrl-alt-left"], true;
    MembersRight, "members.edge-right", None, "Move the member list's inner edge right one step.",
        Window, Window, ["ctrl-alt-right"], true;
    Dnd, "presence.dnd", None, "Toggle Do Not Disturb.", Me, Window, [];
    MemberRemove, "member.remove", Member, "Ask to remove a Member from this Lobby.", Others,
        Window, [];
    MemberTransfer, "member.transfer", Member, "Ask to hand ownership to a Member.", Others,
        Window, [];
    MemberVolume, "member.volume", MemberVolume, "Set a Member's volume on this device.", Window,
        Window, [];
    Vouch, "request.vouch", Member, "Vouch for an Ask to Join by the requested name.", Others,
        Window, [];
    Decline, "request.decline", Member, "Decline an Ask to Join with the usual Undo period.", Others,
        Window, [];
    UndoDecline, "request.undo", Member, "Undo a pending Decline by the requested name.", Others,
        Window, [];
    Rename, "account.rename", None, "Edit your name in Settings.", Me, Window, [];
    PictureChange, "account.picture-change", None, "Choose a banner picture in Settings.", Me,
        Window, [];
    PictureRemove, "account.picture-remove", None, "Remove your banner picture in Settings.",
        Others, Window, [];
    SignOut, "account.sign-out", None, "Sign out of the current Lobby on this device.", Others,
        Window, [];
    ComposerFocus, "composer.focus", None, "Focus the message composer.", Window, Window, [];
    ComposerAttach, "composer.attach", None, "Choose files to attach to the next Message.", Me,
        Window, [];
    ComposerResend, "composer.resend", None, "Send the failed Message again.", Others, Window, [];
    DraftRetry, "draft.retry", Place, "Retry an attachment in the composer by its place.", Me,
        Window, [];
    DraftRemove, "draft.remove", Place, "Remove an attachment from the composer by its place.",
        Window, Window, [];
    Bold, "composer.bold", None, "Toggle bold at the composer's selection.", Window,
        Composer, ["ctrl-b"];
    Italic, "composer.italic", None, "Toggle italic at the composer's selection.", Window,
        Composer, ["ctrl-i"];
    Strike, "composer.strike", None, "Toggle strikethrough at the composer's selection.", Window,
        Composer, ["ctrl-shift-x"];
    Code, "composer.code", None, "Toggle inline code at the composer's selection.", Window,
        Composer, ["ctrl-e"];
    CodeBlock, "composer.code-block", None, "Toggle a code block at the composer's selection.",
        Window, Composer, ["ctrl-shift-c"];
    BulletList, "composer.bullet-list", None, "Toggle a bulleted list at the composer's selection.",
        Window, Composer, ["ctrl-shift-8"];
    NumberedList, "composer.numbered-list", None,
        "Toggle a numbered list at the composer's selection.", Window, Composer, ["ctrl-shift-7"];
    Quote, "composer.quote", None, "Toggle a quote at the composer's selection.", Window,
        Composer, ["ctrl-shift-9"];
    Link, "composer.link", None, "Insert a link at the composer's selection.", Window,
        Composer, ["ctrl-k"];
    FeedOlder, "feed.older", None, "Load older Messages.", Window, Window, [];
    FeedLatest, "feed.latest", None, "Jump to the newest Messages.", Window, Window, [];
    FeedSearch, "feed.search", None, "Search Messages in this Lobby.", Window, Window, ["ctrl-f"];
    NotificationsToggle, "notifications.toggle", None, "Open or close the Notification Center.",
        Window, Window, [];
    NotificationsClear, "notifications.clear", None, "Clear the Notification Center's Issues.",
        Window, Window, [];
    ConnectionRetry, "connection.retry", None, "Try connecting to the Lobby now.", Me, Window, [];
    StateReveal, "state.reveal", None, "Show the saved state file that was moved aside.", Window,
        Window, [];
    UpdatesCheck, "updates.check", None, "Check for a Lobby update now.", Window, Window, [];
    UpdatesRestart, "updates.restart", None, "Restart Lobby to install a downloaded update.", Others,
        Window, [];
    UpdatesNotes, "updates.notes", None, "Open Lobby's release notes in the browser.", Window,
        Window, [];
    AuthBack, "auth.back", None, "Go back one Sign In step.", Me, Window, [];
    AuthResend, "auth.resend", None, "Request another Magic Code.", Me, Window, [];
    AuthCheck, "auth.check", None, "Check the waiting Ask to Join now.", Me, Window, [];
}

impl Id {
    pub(crate) fn command(self) -> &'static Command {
        COMMANDS
            .iter()
            .find(|c| c.id == self)
            .expect("every Id is in the table")
    }

    pub(crate) fn format(self) -> Option<Format> {
        Some(match self {
            Self::Bold => Format::Bold,
            Self::Italic => Format::Italic,
            Self::Strike => Format::Strike,
            Self::Code => Format::Code,
            Self::CodeBlock => Format::CodeBlock,
            Self::BulletList => Format::BulletList,
            Self::NumberedList => Format::NumberedList,
            Self::Quote => Format::Quote,
            Self::Link => Format::Link,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) id: Id,
    pub(crate) args: Args,
}

impl Call {
    pub(crate) fn new(id: Id, args: Args) -> Self {
        Self { id, args }
    }
}

pub(crate) fn setting(
    id: Id,
    on: Option<bool>,
    lobbies: &gpui_kit::Entity<crate::lobbies::Lobbies>,
    cx: &mut gpui_kit::App,
) {
    lobbies.update(cx, |lobbies, cx| {
        lobbies.update_settings(
            |settings| match id {
                Id::Sounds => settings.sounds = on.unwrap_or(!settings.sounds),
                Id::Echo => settings.echo_cancellation = on.unwrap_or(!settings.echo_cancellation),
                Id::CloseToTray => settings.close_to_tray = on.unwrap_or(!settings.close_to_tray),
                _ => {}
            },
            cx,
        )
    });
}
