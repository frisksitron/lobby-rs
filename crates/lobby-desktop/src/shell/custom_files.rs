use std::sync::Arc;

use futures_lite::future;
use gpui_kit::{Context, Window};
use lobby_client::{Issue, IssueKind};
use tokio::sync::Notify;
use tracing::warn;

use super::Shell;
use crate::{
    custom::watch::{CHECK_EVERY, FolderWatch, POLL_EVERY, SETTLE},
    in_window,
};

impl Shell {
    #[cfg(feature = "automation")]
    pub(crate) fn keys_report(&self) -> serde_json::Value {
        self.custom.keys().report_value(self.custom.keys_problem())
    }

    pub(super) fn watch_custom(&mut self, cx: &mut Context<Self>) {
        let wake = Arc::new(Notify::new());
        let dir = self.custom.dir();
        let watch = FolderWatch::start(dir, wake.clone())
            .inspect_err(
                |e| warn!(dir = %dir.display(), error = %e, "the custom folder cannot be watched"),
            )
            .ok();
        let every = if watch.is_some() {
            CHECK_EVERY
        } else {
            POLL_EVERY
        };
        // A save could have landed between opening the files and starting the watch.
        wake.notify_one();
        self.custom_watch = Some(cx.spawn(async move |this, cx| {
            let _watch = watch;
            loop {
                let timer = cx.background_executor().timer(every);
                let woken = future::or(
                    async {
                        wake.notified().await;
                        true
                    },
                    async {
                        timer.await;
                        false
                    },
                )
                .await;
                if woken {
                    cx.background_executor().timer(SETTLE).await;
                    // What came while it settled is in the pass about to be made.
                    future::poll_once(wake.notified()).await;
                }
                if this.upgrade().is_none() {
                    break;
                }
                in_window::update(&this, cx, |shell, window, cx| shell.sync_custom(window, cx));
            }
        }));
    }

    pub fn sync_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.custom.refresh();
        if self.keys != *self.custom.keys() {
            self.keys = self.custom.keys().clone();
            self.loaded_keys = self.keys.load(cx);
        }
        self.sync_custom_issues(window, cx);
    }

    pub(super) fn sync_custom_issues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let problem = self.custom.keys_problem().cloned();
        if problem != self.keys_issue {
            match &problem {
                Some(problem) => self.raise_issue(
                    Issue::new(IssueKind::KeysInvalid, problem.to_string()),
                    window,
                    cx,
                ),
                None => self.dismiss_issue(IssueKind::KeysInvalid, window, cx),
            }
            self.keys_issue = problem;
        }
    }

    /// What was told is over: in the Lobby view its toast goes too.
    fn dismiss_issue(&mut self, kind: IssueKind, window: &mut Window, cx: &mut Context<Self>) {
        match self.lobby_view().cloned() {
            Some(view) => view.update(cx, |v, cx| v.dismiss(kind, window, cx)),
            None => self.issues.update(cx, |c, cx| c.dismiss(kind, cx)),
        }
    }
}
