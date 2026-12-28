//! What the desktop and the server put in a [`orbit_core::flow::FlowView`] in the same way.

use orbit_core::agent_queue::AgentQueue;
use orbit_core::flow::{FlowAttentionItem, FlowQueueItem};
use orbit_core::remote::RemoteMessage;
use orbit_core::SessionId;

use crate::approvals::{request_message, Approvals};
use crate::queue::remote_state;

/// The open requests of the agents. `tab` gives the name of a tab.
pub fn asks(pending: &Approvals, tab: impl Fn(SessionId) -> String) -> Vec<FlowAttentionItem> {
    let item = |pending| match request_message(pending, &tab(pending.session)) {
        RemoteMessage::ApprovalRequest {
            id,
            session_id,
            summary,
            ask,
        } => Some(FlowAttentionItem {
            since_ms: u64::try_from(pending.since.timestamp_millis()).ok(),
            ..FlowAttentionItem::from_ask(&id, &session_id, &summary, ask.as_ref())
        }),
        _ => None,
    };
    pending.iter().filter_map(item).collect()
}

/// The prompts that are not finished yet.
pub fn queue(list: &AgentQueue) -> Vec<FlowQueueItem> {
    match remote_state(list, Vec::new()) {
        RemoteMessage::QueueState { tasks, .. } => {
            tasks.iter().filter_map(FlowQueueItem::from_task).collect()
        }
        _ => Vec::new(),
    }
}
