package com.baremetalsystems.optikos;

/**
 * Unchecked exception thrown when a native Optikos FFI call returns a non-{@link OptikosStatus#OK} status.
 */
public class OptikosException extends RuntimeException {
    private final OptikosStatus status;

    /**
     * Creates a new exception formatted with the given status code and error message.
     *
     * @param status  the {@link OptikosStatus} returned by the native call
     * @param message descriptive error message from the native library
     */
    public OptikosException(OptikosStatus status, String message) {
        super("[" + status + "] " + message);
        this.status = status;
    }

    /**
     * Returns the {@link OptikosStatus} associated with this failure.
     *
     * @return the failure status code
     */
    public OptikosStatus getStatus() {
        return status;
    }
}