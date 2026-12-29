package com.sonylight.app

import org.junit.Assert.assertEquals
import org.junit.Test

class BluetoothBridgeNameTest {
    @Test
    fun discoveryRetryRequiresAFullFailedGroupAttempt() {
        assertEquals(true, BluetoothBridge.retryXm4Discovery(true, 3500, false, true))
        assertEquals(false, BluetoothBridge.retryXm4Discovery(true, 3499, false, true))
        assertEquals(false, BluetoothBridge.retryXm4Discovery(true, 3500, true, true))
        assertEquals(false, BluetoothBridge.retryXm4Discovery(true, 3500, false, false))
        assertEquals(false, BluetoothBridge.retryXm4Discovery(false, 3500, false, true))
    }

    @Test
    fun waitsForA2dpConnectingBeforeDroppingClassic() {
        assertEquals(true, BluetoothBridge.shouldWaitBeforeDroppingClassic(true, 0))
        assertEquals(true, BluetoothBridge.shouldWaitBeforeDroppingClassic(true, 3499))
        assertEquals(false, BluetoothBridge.shouldWaitBeforeDroppingClassic(true, 3500))
        assertEquals(false, BluetoothBridge.shouldWaitBeforeDroppingClassic(false, 0))
    }

    @Test
    fun xm4BothNotConnectedAllowsRetryWhileConnecting() {
        assertEquals(true, BluetoothBridge.xm4BothNotConnected(anyConnected = false, routed = false))
        assertEquals(false, BluetoothBridge.xm4BothNotConnected(anyConnected = true, routed = false))
        assertEquals(false, BluetoothBridge.xm4BothNotConnected(anyConnected = false, routed = true))
        assertEquals(false, BluetoothBridge.xm4BothNotConnected(anyConnected = true, routed = true))
    }

    @Test
    fun xm4SplitBrainRetriesOnlyWhenOneBudIsStuckMissing() {
        assertEquals(true, BluetoothBridge.retryXm4SplitBrain(true, 6000, 1))
        assertEquals(false, BluetoothBridge.retryXm4SplitBrain(true, 5999, 1))
        assertEquals(false, BluetoothBridge.retryXm4SplitBrain(true, 6000, 0))
        assertEquals(false, BluetoothBridge.retryXm4SplitBrain(true, 6000, 2))
        assertEquals(false, BluetoothBridge.retryXm4SplitBrain(false, 6000, 1))
    }

    @Test
    fun xm4ClassicBlockingReleasesLingeringAclWithoutA2dp() {
        assertEquals(true, BluetoothBridge.xm4ClassicBlocking(true, false, true, 5000))
        assertEquals(true, BluetoothBridge.xm4ClassicBlocking(false, true, true, 1199))
        assertEquals(false, BluetoothBridge.xm4ClassicBlocking(false, true, true, 1200))
        assertEquals(true, BluetoothBridge.xm4ClassicBlocking(false, true, false, 999))
        assertEquals(false, BluetoothBridge.xm4ClassicBlocking(false, true, false, 1000))
        assertEquals(false, BluetoothBridge.xm4ClassicBlocking(false, false, true, 0))
    }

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
    fun avoidsRedundantConnectWhileTargetBudIsConnecting() {
        assertEquals(true, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.CONNECT_RIGHT, null, 0, false))
        assertEquals(false, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.CONNECT_RIGHT, BluetoothBridge.Xm4Join.CONNECT_RIGHT, 4000, true))
        assertEquals(true, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.CONNECT_RIGHT, BluetoothBridge.Xm4Join.CONNECT_RIGHT, 12000, true))
        assertEquals(true, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.CONNECT_RIGHT, BluetoothBridge.Xm4Join.CONNECT_RIGHT, 4000, false))
        assertEquals(true, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.CONNECT_LEFT, BluetoothBridge.Xm4Join.CONNECT_RIGHT, 250, true))
        assertEquals(false, BluetoothBridge.shouldIssueXm4Request(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, null, 20000, false))
    }

    @Test
    fun classicJoinWaitsForBothLinksAndAudioRouteToClear() {
        assertEquals(BluetoothBridge.Xm4Join.DROP_LE, BluetoothBridge.nextXm4ClassicJoin(true, false, false))
        assertEquals(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, BluetoothBridge.nextXm4ClassicJoin(false, false, false))
        assertEquals(BluetoothBridge.Xm4Join.CONNECT_CLASSIC, BluetoothBridge.nextXm4ClassicJoin(false, true, false))
        assertEquals(BluetoothBridge.Xm4Join.WAIT_FOR_ROUTE, BluetoothBridge.nextXm4ClassicJoin(false, true, true))
    }
}
