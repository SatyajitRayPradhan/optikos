//! Structured error taxonomy and result alias for `optikos-core`.
//!
//! Defines [`OptikosError`] and [`OptikosResult`] covering addressing and query
//! resolution, control state and geometry checks, security and policy enforcement, and
//! driver, timeout, and wire-codec boundaries, along with deterministic numeric status
//! code mapping for C-ABI and CLI exit codes.

use thiserror::Error;

/// Canonical [`Result`] type alias used across `optikos-core` and platform drivers.
pub type OptikosResult<T> = Result<T, OptikosError>;

/// Unified error taxonomy for perception, query evaluation, actuation, security policy
/// enforcement, and driver IPC boundaries.
///
/// Grouped into four operational categories that map deterministically to numeric status
/// codes via [`OptikosError::status_code`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OptikosError {
    // --- Addressing & Query Resolution ---
    /// An ephemeral `@ref` belonged to an older snapshot than the currently active one.
    #[error("stale ephemeral reference @{ref_id} from snapshot {snapshot_id} (current snapshot is {current_snapshot_id})")]
    StaleRef {
        /// Snapshot ID the caller expected `@ref` to belong to.
        snapshot_id: u64,
        /// Ephemeral reference ID that failed freshness validation.
        ref_id: u32,
        /// Latest active snapshot ID currently held by the driver.
        current_snapshot_id: u64,
    },

    /// No element matched the requested target descriptor.
    #[error("target element not found: {target}")]
    ElementNotFound {
        /// Human-readable representation of the unresolved target (`@ref`, `#hash`, or query).
        target: String
    },

    /// A selector query matched more than one node when disambiguation was disallowed.
    #[error("ambiguous selector query '{query}' matched {match_count} elements (refs: {matched_refs:?})")]
    AmbiguousTarget {
        /// Raw selector query string that produced multiple matches.
        query: String,
        /// Total number of nodes matching `query`.
        match_count: usize,
        /// Ephemeral `@ref` IDs of the matching nodes.
        matched_refs: Vec<u32>,
    },

    /// Selector query parsing failed due to invalid syntax.
    #[error("invalid selector query syntax at offset {offset}: {reason}")]
    InvalidSelector {
        /// Byte or character offset where parsing failed.
        offset: usize,
        /// Description of the syntax error encountered at `offset`.
        reason: String,
    },

    // --- Control State, Geometry & Actuation ---
    /// The target element cannot accept the requested action in its current state.
    #[error("control @{ref_id} ({role}) is in an invalid state for action '{action}': {reason}")]
    InvalidControlState {
        /// Ephemeral `@ref` ID of the target control.
        ref_id: u32,
        /// Semantic role name of the target control.
        role: String,
        /// Verb tag of the attempted action.
        action: String,
        /// Explanation of why the current control state rejects the action.
        reason: String,
    },

    /// The target element's hit-test point is covered by another window or modal dialog.
    #[error("target @{ref_id} is occluded at screen coordinates ({x}, {y}) by another window or modal")]
    TargetOccluded {
        /// Ephemeral `@ref` ID of the occluded target.
        ref_id: u32,
        /// Physical X coordinate tested for occlusion.
        x: i32,
        /// Physical Y coordinate tested for occlusion.
        y: i32,
    },

    /// The target element lies outside active display bounds.
    #[error("target @{ref_id} lies outside active display bounds")]
    TargetOffscreen {
        /// Ephemeral `@ref` ID of the offscreen target.
        ref_id: u32,
    },

    /// A post-action `SettlePolicy::VerifyCondition` query did not match before timing out.
    #[error("post-action verification condition timed out after {timeout_ms} ms: {condition}")]
    PostConditionTimeout {
        /// Raw selector condition that failed to become satisfied.
        condition: String,
        /// Timeout ceiling (in milliseconds) that elapsed.
        timeout_ms: u64,
    },

    // --- Security, Policy & Privilege Boundaries ---
    /// An action targeting `process_name` was denied by the active access control policy.
    #[error("action blocked by access control policy for process '{process_name}': {reason}")]
    ActionBlockedByPolicy {
        /// Name of the blocked target process.
        process_name: String,
        /// Policy rule or rationale explaining why the action was rejected.
        reason: String,
    },

    /// The host process lacks required OS accessibility permissions.
    #[error("OS accessibility permission denied: {guidance}")]
    AccessibilityPermissionDenied {
        /// Platform-specific remediation steps for granting access.
        guidance: String,
    },

    /// OS elevation or UIPI isolation blocked interaction with a higher-privilege window.
    #[error("OS elevation/UIPI boundary denied interaction with higher-privilege window '{window_title}'")]
    ElevationBoundaryDenied {
        /// Title of the elevated window that could not be interacted with.
        window_title: String,
    },

    /// Action dispatch exceeded the configured per-second rate limit.
    #[error("action rate limit exceeded ({max_per_sec} actions/sec)")]
    RateLimitExceeded {
        /// Configured maximum actions allowed per second.
        max_per_sec: u32,
    },

    /// Repeated identical actions on the same target triggered loop protection.
    #[error("identical action loop detected ({attempts} consecutive attempts on #{stable_hash:016x})")]
    ActionLoopDetected {
        /// Deterministic 64-bit `stable_hash` of the repeatedly targeted node.
        stable_hash: u64,
        /// Number of consecutive identical attempts recorded.
        attempts: u32,
    },

    /// A destructive action was rejected by the configured confirmation hook.
    #[error("destructive action denied by confirmation hook: {reason}")]
    ConfirmationDenied {
        /// Reason supplied by the confirmation hook or user prompt.
        reason: String,
    },

    /// Execution was halted by an emergency kill-switch or explicit user abort.
    #[error("execution aborted by emergency kill-switch: {reason}")]
    UserAborted {
        /// Reason associated with the abort signal.
        reason: String,
    },

    // --- Driver, Timeout & Serialization Boundaries ---
    /// A capture, query, or actuation operation exceeded its allotted timeout.
    #[error("operation '{operation}' timed out after {timeout_ms} ms")]
    Timeout {
        /// Name of the operation that timed out.
        operation: String,
        /// Elapsed timeout ceiling in milliseconds.
        timeout_ms: u64,
    },

    /// The requested operation is unsupported on the current platform backend.
    #[error("operation '{operation}' is not supported on platform '{platform}': {reason}")]
    UnsupportedOnPlatform {
        /// Static platform identifier (`"windows"`, `"linux"`, `"macos"`, or `"mock"`).
        platform: &'static str,
        /// Name of the unsupported operation.
        operation: String,
        /// Explanation of why the platform cannot satisfy the operation.
        reason: String,
    },

    /// A caller supplied an invalid or out-of-range argument.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// Wire framing, MessagePack, JSON, or CRC32 verification failed.
    #[error("serialization/wire codec error: {0}")]
    Codec(String),

    /// A native OS accessibility backend or IPC layer reported an error.
    #[error("native OS driver error: {0}")]
    Driver(String),
}

impl OptikosError {
    /// Maps this [`OptikosError`] variant to a deterministic numeric status code suitable for
    /// C-ABI (`optikos-ffi`) return values and CLI process exit codes.
    ///
    /// Status code categories:
    /// - `2`: Invalid selector syntax or caller argument (`InvalidSelector`,
    ///   `InvalidArgument`).
    /// - `3`: Addressing or lookup failure (`StaleRef`, `ElementNotFound`,
    ///   `AmbiguousTarget`).
    /// - `4`: Control state, geometry, or settlement failure (`InvalidControlState`,
    ///   `TargetOccluded`, `TargetOffscreen`, `PostConditionTimeout`).
    /// - `5`: Security policy, permission, rate-limit, loop, or abort rejection
    ///   (`ActionBlockedByPolicy`, `AccessibilityPermissionDenied`,
    ///   `ElevationBoundaryDenied`, `RateLimitExceeded`, `ActionLoopDetected`,
    ///   `ConfirmationDenied`, `UserAborted`).
    /// - `6`: Operation timeout (`Timeout`).
    /// - `7`: Unsupported operation on the current platform (`UnsupportedOnPlatform`).
    /// - `10`: Serialization/codec or native driver failure (`Codec`, `Driver`).
    ///
    /// # Inputs
    /// - `&self`: The [`OptikosError`] instance to classify.
    ///
    /// # Returns
    /// - A non-zero `i32` status code corresponding to the error category.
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

/// Unit tests verifying deterministic status code mapping across [`OptikosError`]
/// categories.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that representative [`OptikosError`] variants from the argument, addressing,
    /// geometry, and security categories return their expected numeric status codes (`2`, `3`,
    /// `4`, and `5`, respectively).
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