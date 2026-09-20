//! Mutation lifetime belongs to the workspace, including after a view closes.
use super::Workspace;
use gpui::Context;
use molf_proto::{Call, CallResult, GitOperation, GitOperationKind, GitOutcome};
use std::sync::Arc;

fn accepts(current: Option<&GitOperation>, next: &GitOperation) -> bool {
    match current {
        Some(current) if current.operation_id == next.operation_id => {
            matches!(current.outcome, GitOutcome::Running | GitOutcome::Unknown)
        }
        _ => next.outcome == GitOutcome::Running,
    }
}

impl Workspace {
    pub fn git_operation_update(&mut self, operation: GitOperation, cx: &mut Context<Self>) {
        let root = operation.root.0.clone();
        if !accepts(self.git_operations.get(&root), &operation) { return; }
        match operation.outcome {
            GitOutcome::Succeeded { .. } => {
                if let Some(submitted) = self.git_commit_messages.remove(&operation.operation_id) {
                    if self.commit_drafts.get(&root) == Some(&submitted) {
                        self.commit_drafts.remove(&root);
                        let workspace = cx.weak_entity();
                        cx.defer(move |cx| { let _ = workspace.update(cx, |ws, cx| ws.save(cx)); });
                    }
                }
            }
            GitOutcome::Failed { .. } | GitOutcome::Cancelled => {
                self.git_commit_messages.remove(&operation.operation_id);
            }
            _ => {}
        }
        self.git_operations.insert(root, operation);
        cx.notify();
    }

    pub fn git_mutate(&mut self, call: Call, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let (operation_id, root, kind, submitted) = match &call {
            Call::GitStage { operation_id, root, .. } => (operation_id.clone(), root.clone(), GitOperationKind::Stage, None),
            Call::GitUnstage { operation_id, root, .. } => (operation_id.clone(), root.clone(), GitOperationKind::Unstage, None),
            Call::GitCommit { operation_id, root, message, .. } => (operation_id.clone(), root.clone(), GitOperationKind::Commit, Some(message.clone())),
            _ => return,
        };
        if self.git_operations.get(root.as_path()).is_some_and(|op| matches!(op.outcome, GitOutcome::Running | GitOutcome::Unknown)) {
            return;
        }
        if let Some(message) = submitted { self.git_commit_messages.insert(operation_id.clone(), message); }
        self.git_operations.insert(root.0.clone(), GitOperation {
            operation_id: operation_id.clone(), root: root.clone(), kind, outcome: GitOutcome::Running,
        });
        cx.notify();
        let reply = client.request(call);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |ws, cx| {
                if !ws.client(cx).is_some_and(|current| Arc::ptr_eq(&current, &client)) { return; }
                let Some(mut operation) = ws.git_operations.get(root.as_path()).cloned() else { return };
                if operation.operation_id != operation_id || operation.outcome != GitOutcome::Running { return; }
                operation.outcome = match result {
                    Ok(CallResult::Accepted { operation_id: accepted }) if accepted == operation_id => return,
                    Ok(CallResult::Error(error)) => GitOutcome::Failed { error },
                    _ => GitOutcome::Unknown,
                };
                ws.git_operation_update(operation, cx);
            });
        }).detach();
    }

    pub fn git_check_operations(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let pending: Vec<_> = self.git_operations.values()
            .filter(|op| op.outcome == GitOutcome::Unknown).cloned().collect();
        for operation in pending {
            let connection = client.clone();
            let reply = client.request(Call::GitOperationOutcome { operation_id: operation.operation_id.clone() });
            cx.spawn(async move |this, cx| {
                if let Ok(CallResult::GitOperation(result)) = reply.await {
                    let _ = this.update(cx, |ws, cx| {
                        if ws.client(cx).is_some_and(|current| Arc::ptr_eq(&current, &connection))
                            && result.operation_id == operation.operation_id && result.root == operation.root
                            && ws.git_operations.get(operation.root.as_path()).is_some_and(|current| current.operation_id == operation.operation_id)
                        {
                            ws.git_operation_update(result, cx);
                        }
                    });
                }
            }).detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::WirePath;

    #[test]
    fn late_running_cannot_regress_a_completed_operation() {
        let finished = GitOperation { operation_id: "one".into(), root: WirePath::new("/repo"),
            kind: GitOperationKind::Stage, outcome: GitOutcome::Cancelled };
        let mut running = finished.clone();
        running.outcome = GitOutcome::Running;
        assert!(!accepts(Some(&finished), &running));
        let mut unknown = finished.clone();
        unknown.outcome = GitOutcome::Unknown;
        assert!(accepts(Some(&unknown), &finished));
        running.operation_id = "two".into();
        assert!(accepts(Some(&finished), &running));
        assert!(!accepts(Some(&running), &finished));
    }
}
