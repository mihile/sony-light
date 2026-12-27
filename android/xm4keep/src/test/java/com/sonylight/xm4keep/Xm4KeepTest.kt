package com.sonylight.xm4keep

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class Xm4KeepTest {
    @Test fun matchesOnlyXm4LeAudioBudNamesOrPassedMacs() {
        assertTrue(KeepContract.isXm4LeName("WF-1000XM4(LE Audio)_L"))
        assertTrue(KeepContract.isXm4LeName("WF-1000XM4(LE Audio)_R"))
        assertFalse(KeepContract.isXm4LeName("WF-1000XM4"))
        assertFalse(KeepContract.isXm4LeName("WF-1000XM6"))
        assertTrue(KeepContract.matchesXm4Bud(null, "cb:8e:47:2a:5d:69", setOf("CB:8E:47:2A:5D:69")))
        assertFalse(KeepContract.matchesXm4Bud(null, "58:18:62:A7:77:30", setOf("CB:8E:47:2A:5D:69")))
        assertTrue(KeepContract.isXm6Name("LE_WF-1000XM6"))
        assertTrue(KeepContract.isXm6Name("WF-1000XM6"))
    }

    @Test fun releaseReasonGuardsBluetoothXm6AndGraceWindow() {
        assertEquals("bluetooth_off", KeepContract.releaseReason(false, true, false, 0, 15_000))
        assertNull(KeepContract.releaseReason(true, true, false, 99_000, 15_000))
        assertEquals("xm6_active", KeepContract.releaseReason(true, false, true, 0, 15_000))
        assertNull(KeepContract.releaseReason(true, false, false, 14_999, 15_000))
        assertEquals("xm4_disconnected", KeepContract.releaseReason(true, false, false, 15_000, 15_000))
    }

    @Test fun notificationReleaseRequiresConfirmationWithout75ms() {
        assertEquals(
            KeepContract.ReleaseStep.ASK_CONFIRM,
            KeepContract.nextReleaseStep(KeepContract.ACTION_REQUEST_RELEASE, false)
        )
        assertEquals(
            KeepContract.ReleaseStep.KEEP_NORMAL,
            KeepContract.nextReleaseStep(KeepContract.ACTION_CANCEL_RELEASE, false)
        )
        assertEquals(
            KeepContract.ReleaseStep.RELEASE_NOW,
            KeepContract.nextReleaseStep(KeepContract.ACTION_CONFIRM_RELEASE, false)
        )
    }

    @Test fun staleNotificationCannotDropLowLatencyWith75ms() {
        for (action in listOf(KeepContract.ACTION_REQUEST_RELEASE, KeepContract.ACTION_CONFIRM_RELEASE, null)) {
            assertEquals(KeepContract.ReleaseStep.KEEP_NORMAL, KeepContract.nextReleaseStep(action, true))
        }
    }

    @Test fun switchingToClassicAlwaysReleasesKeeper() {
        for (codec75ms in listOf(true, false)) {
            assertEquals(
                KeepContract.ReleaseStep.RELEASE_NOW,
                KeepContract.nextReleaseStep(KeepContract.ACTION_RELEASE, codec75ms)
            )
        }
        assertEquals("xm4_disconnected", KeepContract.resolveReleaseReason(KeepContract.ACTION_RELEASE, "xm4_disconnected"))
        assertEquals("auto_release", KeepContract.resolveReleaseReason(KeepContract.ACTION_RELEASE, ""))
        assertEquals("manual_release", KeepContract.resolveReleaseReason(KeepContract.ACTION_CONFIRM_RELEASE, "xm4_disconnected"))
    }

    @Test fun steadyStateUsesSlowCheckAndDisconnectTracksGraceWindow() {
        assertEquals(60_000L, KeepContract.nextCheckDelayMs(true, 0L, 15_000L))
        assertEquals(5_000L, KeepContract.nextCheckDelayMs(false, 0L, 15_000L))
        assertEquals(2_000L, KeepContract.nextCheckDelayMs(false, 13_000L, 15_000L))
        assertEquals(500L, KeepContract.nextCheckDelayMs(false, 14_900L, 15_000L))
    }
}
