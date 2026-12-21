package com.baremetalsystems.optikos;

public class OptikosException extends RuntimeException {
    private final OptikosStatus status;

    public OptikosException(OptikosStatus status, String message) {
        super("[" + status + "] " + message);
        this.status = status;
    }

    public OptikosStatus getStatus() {
        return status;
    }
}