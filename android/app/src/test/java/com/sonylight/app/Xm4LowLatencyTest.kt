package com.sonylight.app

import android.app.ActivityManager.RunningAppProcessInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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

    @Test fun decideArmActionPrioritizesHelperStateAndForeground() {
        assertEquals(
            Xm4LowLatency.ColdAction.HELPER_MISSING,
            Xm4LowLatency.decideArmAction(
                helperInstalled = false,
                keeperRunning = false,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_FOREGROUND,
                canDrawOverlays = true
            )
        )
        assertEquals(
            Xm4LowLatency.ColdAction.ALREADY_LOCKED,
            Xm4LowLatency.decideArmAction(
                helperInstalled = true,
                keeperRunning = true,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_CACHED,
                canDrawOverlays = false
            )
        )
        assertEquals(
            Xm4LowLatency.ColdAction.START_ACTIVITY_NOW,
            Xm4LowLatency.decideArmAction(
                helperInstalled = true,
                keeperRunning = false,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_FOREGROUND,
                canDrawOverlays = false
            )
        )
        assertEquals(
            Xm4LowLatency.ColdAction.START_ACTIVITY_NOW,
            Xm4LowLatency.decideArmAction(
                helperInstalled = true,
                keeperRunning = false,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_CACHED,
                canDrawOverlays = true
            )
        )
        assertEquals(
            Xm4LowLatency.ColdAction.POST_NOTIFICATION,
            Xm4LowLatency.decideArmAction(
                helperInstalled = true,
                keeperRunning = false,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_CACHED,
                canDrawOverlays = false
            )
        )
        assertEquals(
            Xm4LowLatency.ColdAction.POST_NOTIFICATION,
            Xm4LowLatency.decideArmAction(
                helperInstalled = true,
                keeperRunning = false,
                uidImportance = RunningAppProcessInfo.IMPORTANCE_GONE,
                canDrawOverlays = false
            )
        )
    }

    @Test fun debouncesDualBudAclConnectBursts() {
        assertTrue(Xm4LowLatency.shouldHandleAclBurst(nowMs = 10_000L, lastHandledMs = 0L))
        assertFalse(Xm4LowLatency.shouldHandleAclBurst(nowMs = 10_048L, lastHandledMs = 10_000L))
        assertFalse(Xm4LowLatency.shouldHandleAclBurst(nowMs = 12_999L, lastHandledMs = 10_000L))
        assertTrue(Xm4LowLatency.shouldHandleAclBurst(nowMs = 13_000L, lastHandledMs = 10_000L))
        assertTrue(Xm4LowLatency.shouldHandleAclBurst(nowMs = 500L, lastHandledMs = 10_000L))
    }
}
