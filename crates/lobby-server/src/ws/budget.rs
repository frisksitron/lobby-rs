//! The budgets of a WebSocket: unidentified sockets per client and in total (an RAII permit,
//! released once the socket identifies or ends), and the per-connection command budgets that live
//! on the reader's stack.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{client_ip::ClientIp, limits::SlidingWindow};

/// IDENTIFY, re-IDENTIFYs included: over budget ⇒ `RATE_LIMITED` and close 4029.
pub const IDENTIFY_BUDGET: (usize, Duration) = (5, Duration::from_secs(30));
/// `RTC_*` ⇒ `SIGNALING_RATE_LIMITED{retryAt}`, checked before anything reaches the SFU queue.
pub const RTC_BUDGET: (usize, Duration) = (300, Duration::from_secs(10));
/// All `SCREEN_SHARE_*` commands and `DRAWING_SET`, together, likewise.
pub const SHARE_BUDGET: (usize, Duration) = (40, Duration::from_secs(10));
/// Excess dropped (a `rid` gets `RATE_LIMITED`).
pub const PRESENCE_BUDGET: (usize, Duration) = (10, Duration::from_secs(10));
/// `TYPING`: excess dropped silently (the client sends one per 3 s while composing, and one at
/// once after a send). An accepted `MESSAGE_SEND` starts it afresh.
pub const TYPING_BUDGET: (usize, Duration) = (1, Duration::from_secs(2));

fn window((limit, window): (usize, Duration)) -> SlidingWindow {
    SlidingWindow::new(limit, window)
}

/// One connection's command budgets. A reconnect starts them afresh; what must survive one (the
/// send throttle, the voice cooldowns) is per Member, in the `Lobby`.
pub(crate) struct Budgets {
    pub identify: SlidingWindow,
    pub rtc: SlidingWindow,
    pub share: SlidingWindow,
    pub presence: SlidingWindow,
    pub typing: SlidingWindow,
}

impl Budgets {
    pub fn new() -> Self {
        Self {
            identify: window(IDENTIFY_BUDGET),
            rtc: window(RTC_BUDGET),
            share: window(SHARE_BUDGET),
            presence: window(PRESENCE_BUDGET),
            typing: window(TYPING_BUDGET),
        }
    }

    /// A `MESSAGE_SEND` was accepted: the Message ended the typing the others saw, so the client's
    /// next `TYPING` announces a new one and must not fall into the old one's 2 s.
    pub fn message_sent(&mut self) {
        self.typing = window(TYPING_BUDGET);
    }
}

#[derive(Clone)]
pub struct PreAuthBudget {
    inner: Arc<Mutex<PreAuth>>,
}

struct PreAuth {
    per_ip: usize,
    global: usize,
    by_ip: HashMap<IpAddr, usize>,
    total: usize,
}

pub struct PreAuthPermit {
    budget: PreAuthBudget,
    ip: IpAddr,
}

impl PreAuthBudget {
    pub fn new(per_ip: usize, global: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PreAuth {
                per_ip,
                global,
                by_ip: HashMap::new(),
                total: 0,
            })),
        }
    }

    pub fn try_acquire(&self, client: ClientIp) -> Option<PreAuthPermit> {
        let ip = client.key();
        let mut s = self.inner.lock().expect("pre-auth budget poisoned");
        let mine = s.by_ip.get(&ip).copied().unwrap_or(0);
        if (s.per_ip != 0 && mine >= s.per_ip) || (s.global != 0 && s.total >= s.global) {
            return None;
        }
        *s.by_ip.entry(ip).or_insert(0) += 1;
        s.total += 1;
        Some(PreAuthPermit {
            budget: self.clone(),
            ip,
        })
    }
}

impl Drop for PreAuthPermit {
    fn drop(&mut self) {
        let mut s = self.budget.inner.lock().expect("pre-auth budget poisoned");
        s.total -= 1;
        if let Some(n) = s.by_ip.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                s.by_ip.remove(&self.ip);
            }
        }
    }
}
