//! Notification Center popover, notification entries and connection notices.

pub mod center;
pub mod connection_notice;
pub mod entry;

pub use center::{
    ActionContext, Decide, DecisionRow, FOLD_FOR, NotificationBell, NotificationRow, RowStage,
    SETTLE_FOR, Settled, action_button, decision_rows, notification_icon, notification_rows,
    row_action,
};
pub use connection_notice::{
    ConnectionAction, ConnectionNotice, ConnectionTone, connection_notice, tone_color,
};
pub use entry::{Detail, LEAD_SIZE, Lead, NotificationEntry};
