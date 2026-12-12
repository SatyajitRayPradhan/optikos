use thiserror::Error;

/// Canonical result alias used across `optikos-core` and platform drivers.
pub type OptikosResult<T> = Result<T, OptikosError>;

/// Unified error taxonomy for perception, query evaluation, actuation,
/// security policy enforcement, and driver IPC boundaries (SPEC §5–§10).
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OptikosError {
    // --- Addressing & Query Resolution (§5.1, §5.3, §5.4) ---
    #[error("stale ephemeral reference @{ref_id} from snapshot {snapshot_id} (current snapshot is {current_snapshot_id})")]
    StaleRef {
        snapshot_id: u64,
        ref_id: u32,
        current_snapshot_id: u64,
    },

    #[error("target element not found: {target}")]
    ElementNotFound { target: String },

    #[error("ambiguous selector query '{query}' matched {match_count} elements (refs: {matched_refs:?})")]
    AmbiguousTarget {
        query: String,
        match_count: usize,
        matched_refs: Vec<u32>,
    },

    #[error("invalid selector query syntax at offset {offset}: {reason}")]
    InvalidSelector { offset: usize, reason: String },

    // --- Control State, Geometry & Actuation (§6.1, §6.2, §6.4) ---
    #[error("control @{ref_id} ({role}) is in an invalid state for action '{action}': {reason}")]
    InvalidControlState {
        ref_id: u32,
        role: String,
        action: String,
        reason: String,
    },

    #[error("target @{ref_id} is occluded at screen coordinates ({x}, {y}) by another window or modal")]
    TargetOccluded { ref_id: u32, x: i32, y: i32 },

    #[error("target @{ref_id} lies outside active display bounds")]
    TargetOffscreen { ref_id: u32 },

    #[error("post-action verification condition timed out after {timeout_ms} ms: {condition}")]
    PostConditionTimeout { condition: String, timeout_ms: u64 },

    // --- Security, Policy & Privilege Boundaries (§8.2, §8.3) ---
    #[error("action blocked by access control policy for process '{process_name}': {reason}")]
    ActionBlockedByPolicy {
        process_name: String,
        reason: String,
    },

    #[error("OS accessibility permission denied: {guidance}")]
    AccessibilityPermissionDenied { guidance: String },

    #[error("OS elevation/UIPI boundary denied interaction with higher-privilege window '{window_title}'")]
    ElevationBoundaryDenied { window_title: String },

    #[error("action rate limit exceeded ({max_per_sec} actions/sec)")]
    RateLimitExceeded { max_per_sec: u32 },

    #[error("identical action loop detected ({attempts} consecutive attempts on #{stable_hash:016x})")]
    ActionLoopDetected { stable_hash: u64, attempts: u32 },

    #[error("destructive action denied by confirmation hook: {reason}")]
    ConfirmationDenied { reason: String },

    #[error("execution aborted by emergency kill-switch: {reason}")]
    UserAborted { reason: String },

    // --- Driver, Timeout & Serialization Boundaries (§4.2, §9, §10) ---
    #[error("operation '{operation}' timed out after {timeout_ms} ms")]
    Timeout { operation: String, timeout_ms: u64 },

    #[error("operation '{operation}' is not supported on platform '{platform}': {reason}")]
    UnsupportedOnPlatform {
        platform: &'static str,
        operation: String,
        reason: String,
    },

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("serialization/wire codec error: {0}")]
    Codec(String),

    #[error("native OS driver error: {0}")]
    Driver(String),
}

impl OptikosError {
    /// Maps the error variant to a deterministic numeric status code suitable
    /// for C-ABI (`optikos-ffi`) and CLI process exit codes (SPEC §9.2, §9.3).
    #[must_use]
    pub const fn status_code(&self) -> i32 {
        match self {
            Self::InvalidSelector { .. } | Self::InvalidArgument(_) => 2,
            Self::StaleRef { .. }
            | Self::ElementNotFound { .. }
            | Self::AmbiguousTarget { .. } => 3,
            Self::InvalidControlState { .. }
            | Self::TargetOccluded { .. }
            | Self::TargetOffscreen { .. }
            | Self::PostConditionTimeout { .. } => 4,
            Self::ActionBlockedByPolicy { .. }
            | Self::AccessibilityPermissionDenied { .. }
            | Self::ElevationBoundaryDenied { .. }
            | Self::RateLimitExceeded { .. }
            | Self::ActionLoopDetected { .. }
            | Self::ConfirmationDenied { .. }
            | Self::UserAborted { .. } => 5,
            Self::Timeout { .. } => 6,
            Self::UnsupportedOnPlatform { .. } => 7,
            Self::Codec(_) | Self::Driver(_) => 10,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_categories_to_deterministic_status_codes() {
        let err_sel = OptikosError::InvalidSelector {
            offset: 4,
            reason: "unexpected token".into(),
        };
        assert_eq!(err_sel.status_code(), 2);

        let err_not_found = OptikosError::ElementNotFound {
            target: "@99".into(),
        };
        assert_eq!(err_not_found.status_code(), 3);

        let err_occluded = OptikosError::TargetOccluded {
            ref_id: 12,
            x: 100,
            y: 200,
        };
        assert_eq!(err_occluded.status_code(), 4);

        let err_policy = OptikosError::ElevationBoundaryDenied {
            window_title: "Task Manager".into(),
        };
        assert_eq!(err_policy.status_code(), 5);
    }
}