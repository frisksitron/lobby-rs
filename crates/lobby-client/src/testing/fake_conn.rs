use std::sync::{Arc, atomic::AtomicU64};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    ApiError, CmdId, CommandOk, ConnCommand, ConnEvent, Connection, SessionEvent,
    connection::{Command, Signals, SocketId},
};

/// Room for a test to emit events before anything drains them.
const FAKE_EVENT_QUEUE: usize = 4 * crate::connection::EVENT_QUEUE;

pub struct FakeConn {
    events_tx: mpsc::Sender<SessionEvent>,
    events_rx: Option<mpsc::Receiver<SessionEvent>>,
    sent: mpsc::Receiver<Command>,
    cancel: CancellationToken,
}

pub fn fake_connection() -> (Connection, FakeConn) {
    let (cmds_tx, cmds_rx) = mpsc::channel(64);
    let (events_tx, events_rx) = mpsc::channel(FAKE_EVENT_QUEUE);
    let socket: SocketId = Arc::new(AtomicU64::new(1));
    let cancel = CancellationToken::new();
    let signals = Arc::new(Signals::default());
    let conn = Connection::detached(cmds_tx, socket, cancel.clone(), signals);
    let fake = FakeConn {
        events_tx,
        events_rx: Some(events_rx),
        sent: cmds_rx,
        cancel,
    };
    (conn, fake)
}

impl FakeConn {
    pub fn take_events(&mut self) -> mpsc::Receiver<SessionEvent> {
        self.events_rx.take().expect("events taken once")
    }

    /// The Session's event channel, for a test that sends from a task of its own.
    pub fn sender(&self) -> mpsc::Sender<SessionEvent> {
        self.events_tx.clone()
    }

    pub fn emit(&self, ev: ConnEvent) {
        self.events_tx
            .try_send(SessionEvent::Conn(ev))
            .expect("event queue has room");
    }

    pub fn emit_ok(&self, id: CmdId, ok: CommandOk) {
        self.emit(ConnEvent::CommandResult { id, result: Ok(ok) });
    }

    pub fn emit_err(&self, id: CmdId, err: ApiError) {
        self.emit(ConnEvent::CommandResult {
            id,
            result: Err(err),
        });
    }

    pub fn push(&self, ev: SessionEvent) {
        self.events_tx.try_send(ev).expect("event queue has room");
    }

    /// The commands the Session sent.
    pub fn sent(&mut self) -> Vec<(CmdId, ConnCommand)> {
        let mut cmds = Vec::new();
        while let Ok(cmd) = self.sent.try_recv() {
            cmds.push((cmd.id, cmd.cmd));
        }
        cmds
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}
