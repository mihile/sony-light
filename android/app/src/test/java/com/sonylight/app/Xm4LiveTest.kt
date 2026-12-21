package com.sonylight.app

import android.media.AudioDeviceInfo
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class Xm4LiveTest {
    private val buds = listOf("AA:BB:CC:DD:EE:01", "AA:BB:CC:DD:EE:02")

    @Test fun eitherBudCanBeTheLeMediaRoute() {
        for (bud in buds) {
            assertTrue(Xm4Live.matchesRoute(AudioDeviceInfo.TYPE_BLE_HEADSET, bud.lowercase(), buds))
        }
    }

    @Test fun classicOrUnrelatedOutputDoesNotCountAsLeAudio() {
        assertFalse(Xm4Live.matchesRoute(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, buds.first(), buds))
        assertFalse(Xm4Live.matchesRoute(AudioDeviceInfo.TYPE_BLE_HEADSET, "AA:BB:CC:DD:EE:03", buds))
        assertFalse(Xm4Live.matchesRoute(AudioDeviceInfo.TYPE_BLE_HEADSET, "", buds))
    }
}
