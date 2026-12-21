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
}
