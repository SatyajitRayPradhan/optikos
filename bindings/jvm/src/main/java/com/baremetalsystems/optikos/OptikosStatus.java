package com.baremetalsystems.optikos;

/**
 * C ABI integer status codes returned by native Optikos FFI calls.
 */
public enum OptikosStatus {
    OK(0),
    INVALID_ARGUMENT(2),
    TARGET_NOT_FOUND_OR_AMBIGUOUS(3),
    INVALID_CONTROL_STATE_OR_OCCLUDED(4),
    POLICY_OR_PERMISSION_DENIED(5),
    TIMEOUT(6),
    UNSUPPORTED_ON_PLATFORM(7),
    INTERNAL_ERROR(10),
    INTERNAL_PANIC(11);

    private final int code;

    OptikosStatus(int code) {
        this.code = code;
    }

    /**
     * Returns the raw integer status code expected by the Optikos C ABI.
     *
     * @return the numeric status code
     */
    public int code() {
        return code;
    }

    /**
     * Maps a raw C ABI status code to its corresponding {@link OptikosStatus} value.
     *
     * @param code raw integer status code returned from native code
     * @return the matching status enum constant, or {@link #INTERNAL_ERROR} if unrecognized
     */
    public static OptikosStatus fromCode(int code) {
        for (OptikosStatus status : values()) {
            if (status.code == code) {
                return status;
            }
        }
        return INTERNAL_ERROR;
    }
}