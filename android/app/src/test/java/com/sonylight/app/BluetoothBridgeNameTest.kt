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
    fun xm4JoinPreservesAnAlreadyConnectedEarbud() {
        assertEquals(BluetoothBridge.Xm4Join.CONNECT_LEFT, BluetoothBridge.nextXm4Join(false, false, true))
        assertEquals(BluetoothBridge.Xm4Join.CONNECT_RIGHT, BluetoothBridge.nextXm4Join(false, true, false))
        assertEquals(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, BluetoothBridge.nextXm4Join(false, true, true))
    }

    @Test
    fun xm4JoinWaitsForClassicToDropBeforeConnectingEitherBud() {
        for (left in listOf(true, false)) for (right in listOf(true, false)) {
            assertEquals(BluetoothBridge.Xm4Join.DROP_CLASSIC, BluetoothBridge.nextXm4Join(true, left, right))
        }
        assertEquals(BluetoothBridge.Xm4Join.CONNECT_RIGHT, BluetoothBridge.nextXm4Join(false, false, false))
    }

    @Test
    fun classicJoinWaitsForBothLinksAndAudioRouteToClear() {
        assertEquals(BluetoothBridge.Xm4Join.DROP_LE, BluetoothBridge.nextXm4ClassicJoin(true, false, false))
        assertEquals(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, BluetoothBridge.nextXm4ClassicJoin(false, false, false))
        assertEquals(BluetoothBridge.Xm4Join.CONNECT_CLASSIC, BluetoothBridge.nextXm4ClassicJoin(false, true, false))
        assertEquals(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, BluetoothBridge.nextXm4ClassicJoin(false, true, true))
    }
}
