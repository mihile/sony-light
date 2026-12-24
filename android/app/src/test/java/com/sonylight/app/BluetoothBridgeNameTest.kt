package com.sonylight.app

import org.junit.Assert.assertEquals
import org.junit.Test

class BluetoothBridgeNameTest {
    @Test
    fun stripsLePrefixesAndLeAudioBudSuffixes() {
        assertEquals("WF-1000XM4", BluetoothBridge.normalizeSonyName("WF-1000XM4"))
        assertEquals("WF-1000XM4", BluetoothBridge.normalizeSonyName("WF-1000XM4(LE Audio)_L"))
        assertEquals("WF-1000XM4", BluetoothBridge.normalizeSonyName("WF-1000XM4(LE Audio)_R"))
        assertEquals("WF-1000XM4", BluetoothBridge.normalizeSonyName("WF-1000XM4 (LE Audio)"))
        assertEquals("WF-1000XM6", BluetoothBridge.normalizeSonyName("LE_WF-1000XM6"))
        assertEquals("WF-1000XM6", BluetoothBridge.normalizeSonyName("LE-WF-1000XM6"))
        assertEquals("LinkBuds S", BluetoothBridge.normalizeSonyName("LinkBuds S(LE Audio)_L"))
    }

    @Test
    fun xm4LeftPrimeActionLocksLeftCis0AndRetriesOnceIfRightWinsRace() {
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.PRIME_LEFT,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = true, rUp = false, routed = true, primedLeft = false, retriedLeftFirst = false
            )
        )
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.WAIT,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = true, rUp = false, routed = false, primedLeft = false, retriedLeftFirst = false
            )
        )
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.DISCONNECT_R_ONCE,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = false, rUp = true, routed = false, primedLeft = false, retriedLeftFirst = false
            )
        )
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.DISCONNECT_R_ONCE,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = true, rUp = true, routed = true, primedLeft = false, retriedLeftFirst = false
            )
        )
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.WAIT,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = true, rUp = true, routed = true, primedLeft = false, retriedLeftFirst = true
            )
        )
        assertEquals(
            BluetoothBridge.Xm4LeftPrimeAction.WAIT,
            BluetoothBridge.decideXm4LeftPrimeAction(
                lUp = true, rUp = false, routed = true, primedLeft = true, retriedLeftFirst = false
            )
        )
    }

    @Test
    fun xm4PrimeRequiresRightJoinAndBothAvailableChecks() {
        fun result(joined: Boolean, verify: Boolean, before: String?, after: String?) =
            BluetoothBridge.xm4PrimeSucceeded(joined, verify, before, after)
        assertEquals(true, result(true, true, "L", "L"))
        assertEquals(false, result(false, true, "L", "L"))
        assertEquals(false, result(true, true, null, "L"))
        assertEquals(false, result(true, true, "L", null))
        assertEquals(false, result(true, true, "L", "R"))
        assertEquals(false, result(true, true, "R", "L"))
        assertEquals(true, result(true, false, null, null))
        assertEquals(false, result(false, false, null, null))
    }
}
