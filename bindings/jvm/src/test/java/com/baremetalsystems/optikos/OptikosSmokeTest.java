package com.baremetalsystems.optikos;

import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;

/**
 * Smoke tests verifying basic native FFI connectivity for the Java bindings.
 */
class OptikosSmokeTest {
    /**
     * Verifies library version, ABI version compatibility, perception capability flag,
     * and platform permission query response.
     */
    @Test
    void versionAndPermissionsWork() {
        try (Optikos optikos = new Optikos()) {
            assertEquals("0.1.0", optikos.version());
            assertEquals(Optikos.ABI_VERSION, optikos.abiVersion());
            assertTrue((optikos.capabilities() & Optikos.CAP_PERCEPTION) != 0);
            String perms = optikos.checkPermissions();
            System.out.println("permissions=" + perms);
            assertTrue(perms.contains("windows") || perms.contains("linux") || perms.contains("macos"));
        }
    }
}