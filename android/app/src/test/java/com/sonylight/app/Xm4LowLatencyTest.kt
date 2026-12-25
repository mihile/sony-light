package com.sonylight.app

import android.app.ActivityManager.RunningAppProcessInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class Xm4LowLatencyTest {
    @Test fun matchesOnlyXm4LeAudioBudNames() {
        assertTrue(Xm4LowLatency.isXm4LeName("WF-1000XM4(LE Audio)_L"))
        assertTrue(Xm4LowLatency.isXm4LeName("WF-1000XM4(LE Audio)_R"))
        assertTrue(Xm4LowLatency.isXm4LeName("wf-1000xm4 (le audio)_l"))
        assertFalse(Xm4LowLatency.isXm4LeName("WF-1000XM4"))
        assertFalse(Xm4LowLatency.isXm4LeName("LE_WF-1000XM4"))
        assertFalse(Xm4LowLatency.isXm4LeName("WF-1000XM6"))
        assertFalse(Xm4LowLatency.isXm4LeName(null))
    }

    @Test fun releaseReasonGuardsBluetoothXm6AndGraceWindow() {
        assertEquals("bluetooth_off", Xm4LowLatency.releaseReason(false, true, false, 0, 15_000))
        assertNull(Xm4LowLatency.releaseReason(true, true, false, 99_000, 15_000))
        assertEquals("xm6_active", Xm4LowLatency.releaseReason(true, false, true, 0, 15_000))
        assertNull(Xm4LowLatency.releaseReason(true, false, false, 14_999, 15_000))
        assertEquals("xm4_disconnected", Xm4LowLatency.releaseReason(true, false, false, 15_000, 15_000))
    }

    @Test fun decideArmActionRespectsCutpoint200Rule() {
        assertEquals(
            Xm4LowLatency.ColdAction.ALREADY_LOCKED,
            Xm4LowLatency.decideArmAction(true, RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE, false)
        )
        assertEquals(
            Xm4LowLatency.ColdAction.START_SERVICE_NOW,
            Xm4LowLatency.decideArmAction(false, RunningAppProcessInfo.IMPORTANCE_FOREGROUND, false)
        )
        assertEquals(
            Xm4LowLatency.ColdAction.START_SERVICE_NOW,
            Xm4LowLatency.decideArmAction(false, RunningAppProcessInfo.IMPORTANCE_VISIBLE, false)
        )
        assertEquals(
            Xm4LowLatency.ColdAction.LAUNCH_ARM_ACTIVITY,
            Xm4LowLatency.decideArmAction(false, RunningAppProcessInfo.IMPORTANCE_CACHED, true)
        )
        assertEquals(
            Xm4LowLatency.ColdAction.POST_NOTIFICATION,
            Xm4LowLatency.decideArmAction(false, RunningAppProcessInfo.IMPORTANCE_GONE, false)
        )
    }

    @Test fun notificationReleaseRequiresConfirmationWithout75ms() {
        assertEquals(Xm4LowLatency.ReleaseStep.ASK_CONFIRM,
            Xm4LowLatency.nextReleaseStep(Xm4LowLatency.ACTION_REQUEST_RELEASE, false))
        assertEquals(Xm4LowLatency.ReleaseStep.KEEP_NORMAL,
            Xm4LowLatency.nextReleaseStep(Xm4LowLatency.ACTION_CANCEL_RELEASE, false))
        assertEquals(Xm4LowLatency.ReleaseStep.RELEASE_NOW,
            Xm4LowLatency.nextReleaseStep(Xm4LowLatency.ACTION_CONFIRM_RELEASE, false))
    }

    @Test fun staleNotificationCannotDropLowLatencyWith75ms() {
        for (action in listOf(Xm4LowLatency.ACTION_REQUEST_RELEASE, Xm4LowLatency.ACTION_CONFIRM_RELEASE, null)) {
            assertEquals(Xm4LowLatency.ReleaseStep.KEEP_NORMAL, Xm4LowLatency.nextReleaseStep(action, true))
        }
    }

    @Test fun switchingToClassicAlwaysReleasesKeeper() {
        for (codec75ms in listOf(true, false)) {
            assertEquals(Xm4LowLatency.ReleaseStep.RELEASE_NOW,
                Xm4LowLatency.nextReleaseStep(Xm4LowLatency.ACTION_RELEASE, codec75ms))
        }
    }
}
