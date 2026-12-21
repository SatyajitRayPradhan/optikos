package com.baremetalsystems.optikos;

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

    public int code() {
        return code;
    }

    public static OptikosStatus fromCode(int code) {
        for (OptikosStatus status : values()) {
            if (status.code == code) {
                return status;
            }
        }
        return INTERNAL_ERROR;
    }
}