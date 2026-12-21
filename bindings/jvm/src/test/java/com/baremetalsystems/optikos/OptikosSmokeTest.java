package com.baremetalsystems.optikos;

import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;

class OptikosSmokeTest {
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