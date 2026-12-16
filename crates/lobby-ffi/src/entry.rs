use std::sync::{Arc, Mutex};

use lobby_client::{
    ChipAt, Client, ClientStore, Closed, EntryHandle, EntryIntent, EntryStep, EntryView, Fill,
    NamePath, Resend, Said, Stage,
};
use tokio::runtime::Handle;
use tokio_util::task::AbortOnDropHandle;

use crate::lock;

#[uniffi::export(with_foreign)]
pub trait EntryListener: Send + Sync {
    fn on_update(&self, view: MobileEntryView);
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum MobileEntryStep {
    Address,
    Email,
    Code {
        email: String,
    },
    Name {
        email: String,
        is_create_lobby: bool,
    },
    AwaitingVouch {
        email: String,
        name: Option<String>,
    },
    Closed {
        reason: String,
        email: String,
    },
    SignedIn,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobileSaidKind {
    Error,
    Info,
    Notice,
    Hint,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileSaid {
    pub kind: MobileSaidKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MobileResend {
    Ready,
    Wait,
    Capped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MobileStage {
    Lobby,
    Email,
    Code,
    Name,
}

impl From<Stage> for MobileStage {
    fn from(stage: Stage) -> Self {
        match stage {
            Stage::Lobby => Self::Lobby,
            Stage::Email => Self::Email,
            Stage::Code => Self::Code,
            Stage::Name => Self::Name,
        }
    }
}

impl From<MobileStage> for Stage {
    fn from(stage: MobileStage) -> Self {
        match stage {
            MobileStage::Lobby => Self::Lobby,
            MobileStage::Email => Self::Email,
            MobileStage::Code => Self::Code,
            MobileStage::Name => Self::Name,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MobileChipState {
    Done,
    Current,
    Ahead,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileChip {
    pub stage: MobileStage,
    pub state: MobileChipState,
    pub value: Option<String>,
    pub can_go_back: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MobileEntryView {
    pub epoch: u64,
    pub step: MobileEntryStep,
    pub rail: Vec<MobileChip>,
    pub origin: Option<String>,
    pub lobby_name: Option<String>,
    pub lobby_icon_blob_id: Option<String>,
    pub busy: bool,
    pub held: bool,
    pub code_label: Option<String>,
    pub said: Option<MobileSaid>,
    pub resend: MobileResend,
    pub wrong_codes: u64,
    pub fill_email: Option<String>,
    pub fill_username: Option<String>,
}

#[derive(uniffi::Object)]
pub struct MobileEntry {
    handle: Mutex<EntryHandle>,
    latest: Arc<Mutex<MobileEntryView>>,
    _watcher: AbortOnDropHandle<()>,
}

pub(crate) fn start(
    rt: &Handle,
    client: &Client,
    store: ClientStore,
    listener: Arc<dyn EntryListener>,
) -> Arc<MobileEntry> {
    let (handle, mut updates) = client.entry(None);
    let initial = project(&updates.view());
    let latest = Arc::new(Mutex::new(initial.clone()));
    listener.on_update(initial);
    let latest_bg = latest.clone();
    let watcher = rt.spawn(async move {
        while updates.changed().await {
            let raw = updates.view();
            if matches!(raw.step, EntryStep::SignedIn)
                && let (Some(origin), Some(info)) = (raw.origin.as_ref(), raw.info.as_ref())
            {
                let _ = store.upsert_and_activate_lobby(origin, info);
            }
            let view = project(&raw);
            *lock(&latest_bg) = view.clone();
            listener.on_update(view);
        }
    });
    Arc::new(MobileEntry {
        handle: Mutex::new(handle),
        latest,
        _watcher: AbortOnDropHandle::new(watcher),
    })
}

#[uniffi::export]
impl MobileEntry {
    pub fn current_view(&self) -> MobileEntryView {
        lock(&self.latest).clone()
    }

    pub fn connect_address(&self, address: String) {
        lock(&self.handle).dispatch(EntryIntent::Connect(address));
    }

    pub fn edited(&self) {
        lock(&self.handle).dispatch(EntryIntent::Edited);
    }

    pub fn send_code(&self, email: String) {
        lock(&self.handle).dispatch(EntryIntent::SendCode(email));
    }

    pub fn resend_code(&self) {
        lock(&self.handle).dispatch(EntryIntent::Resend);
    }

    pub fn submit_code(&self, code: String) {
        lock(&self.handle).dispatch(EntryIntent::SubmitCode(code));
    }

    pub fn pick_name(&self, name: String) {
        lock(&self.handle).dispatch(EntryIntent::PickName(name));
    }

    pub fn check_now(&self) {
        lock(&self.handle).dispatch(EntryIntent::CheckNow);
    }

    pub fn window_active(&self) {
        lock(&self.handle).dispatch(EntryIntent::WindowActive);
    }

    pub fn go_to(&self, stage: MobileStage) {
        lock(&self.handle).dispatch(EntryIntent::GoTo(stage.into()));
    }

    pub fn back(&self) {
        lock(&self.handle).dispatch(EntryIntent::Back);
    }
}

fn project(view: &EntryView) -> MobileEntryView {
    let step = match &view.step {
        EntryStep::Address => MobileEntryStep::Address,
        EntryStep::Email => MobileEntryStep::Email,
        EntryStep::Code { email } => MobileEntryStep::Code {
            email: email.as_str().to_owned(),
        },
        EntryStep::Name { email, path, .. } => MobileEntryStep::Name {
            email: email.as_str().to_owned(),
            is_create_lobby: matches!(path, NamePath::CreateLobby),
        },
        EntryStep::AwaitingVouch { email, name, .. } => MobileEntryStep::AwaitingVouch {
            email: email.as_str().to_owned(),
            name: name.as_ref().map(|n| n.as_str().to_owned()),
        },
        EntryStep::Closed { why, email, .. } => MobileEntryStep::Closed {
            reason: match why {
                Closed::NotOpenYet => "This Lobby is not set up yet.".to_owned(),
                Closed::Locked => "This Lobby is not taking new requests right now.".to_owned(),
                Closed::Declined => "Your request to join was declined.".to_owned(),
            },
            email: email.as_str().to_owned(),
        },
        EntryStep::SignedIn => MobileEntryStep::SignedIn,
    };

    let said = view.said.as_ref().map(|s| match s {
        Said::Error(m) => MobileSaid {
            kind: MobileSaidKind::Error,
            message: m.clone(),
        },
        Said::Info(m) => MobileSaid {
            kind: MobileSaidKind::Info,
            message: m.clone(),
        },
        Said::Notice(m) => MobileSaid {
            kind: MobileSaidKind::Notice,
            message: m.clone(),
        },
        Said::Hint(m) => MobileSaid {
            kind: MobileSaidKind::Hint,
            message: m.clone(),
        },
    });

    let resend = match view.resend {
        Resend::Ready => MobileResend::Ready,
        Resend::Wait => MobileResend::Wait,
        Resend::Capped => MobileResend::Capped,
    };

    let (fill_email, fill_username) = match &view.fill {
        Some(Fill::Email(email)) => (Some(email.as_str().to_owned()), None),
        Some(Fill::Username(name)) => (None, Some(name.clone())),
        None => (None, None),
    };

    let rail = view
        .rail
        .iter()
        .map(|chip| match &chip.at {
            ChipAt::Done { value, back } => MobileChip {
                stage: chip.stage.into(),
                state: MobileChipState::Done,
                value: value.clone(),
                can_go_back: *back,
            },
            ChipAt::Current => MobileChip {
                stage: chip.stage.into(),
                state: MobileChipState::Current,
                value: None,
                can_go_back: false,
            },
            ChipAt::Ahead => MobileChip {
                stage: chip.stage.into(),
                state: MobileChipState::Ahead,
                value: None,
                can_go_back: false,
            },
        })
        .collect();

    MobileEntryView {
        epoch: view.epoch,
        step,
        rail,
        origin: view.origin.as_ref().map(|o| o.as_str().to_owned()),
        lobby_name: view.info.as_ref().map(|i| i.name.as_str().to_owned()),
        lobby_icon_blob_id: view
            .info
            .as_ref()
            .and_then(|i| i.icon.as_ref())
            .map(|id| id.as_str().to_owned()),
        busy: view.busy,
        held: view.held,
        code_label: view.code_label.as_ref().map(|l| l.as_str().to_owned()),
        said,
        resend,
        wrong_codes: view.wrong,
        fill_email,
        fill_username,
    }
}
