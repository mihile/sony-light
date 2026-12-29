package com.sonylight.app

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.time.LocalDateTime

class LinkHistoryTest {
    @get:Rule val tmp = TemporaryFolder()
    private val pair = "AA:01" to "AA:02"
    private val now = LocalDateTime.parse("2026-12-28T09:41:33")
    private val loss = "12-28 09:41:18.431--[BLE_STACK] ### BLE Link Disconnected. Device[xx:xx:xx:xx:aa:02] Handle[0x1] Reason[62] ###"
    private val restored = "12-28 09:41:25.028--LEASM-CONN CIS 1 to 2, contextType 4, handle 17, expected cis count 1 (XX:XX:XX:XX:AA:02)"

    @Test fun controlPreferenceExpiresAndIgnoresDisk() {
        val f = tmp.newFile()
        val history = LinkHistory(f)
        assertEquals(pair.second, history.collect(sequenceOf(loss), pair, 2, now))
        assertNull(history.collect(sequenceOf(loss), pair, 2, now.plusMinutes(2)))
        assertNull(history.collect(sequenceOf(restored, loss), pair, 2, now))
        assertNull(LinkHistory(f).collect(emptySequence(), pair, 2, now))
        assertEquals(listOf("2026-12-28 09:41:18.431 R down 62", "2026-12-28 09:41:25.028 R cis 1>2"), f.readLines())
    }

    @Test fun restrictsGroupAddressAndFields() {
        val f = tmp.newFile()
        val timeout = "12-28 09:41:11.940--LEAC-SetStateTimeout group id 2, State: IDLE (0x00) -> Target: STREAMING (0x04)"
        val gms = "12-28 09:41:00.653--BtGatt.GattService clientConnect(com.google.android.gms) -clientIf=102 device=XX:XX:XX:XX:AA:01, transport=LE, addressType=0, isDirect=true"
        val rows = sequenceOf(timeout, timeout.replace("id 2", "id 3"), loss.replace("aa:02", "aa:04"),
            gms, gms.replace("isDirect=true", "isDirect=false"), "unrelated")
        assertNull(LinkHistory(f).collect(rows, pair, 2, now))
        assertEquals(listOf("2026-12-28 09:41:00.653 L direct gms", "2026-12-28 09:41:11.940 pair timeout"), f.readLines())
    }

    @Test fun avoidDirectGattAfterFailedReconnectButKeepOrdinaryDropoutRecovery() {
        val health = StreamHealth(pair.first, pair.second, true, false, true)
        assertFalse(allowTemporaryLink(pair.second, pair.second.lowercase(), null))
        assertFalse(allowTemporaryLink(pair.second, null, health.copy(detachedProfile = pair.second)))
        assertFalse(allowTemporaryLink(pair.second, null, health.copy(rightPlaying = true)))
        assertTrue(allowTemporaryLink(pair.second, null, health.copy(absentLink = pair.second)))
        assertTrue(allowTemporaryLink(pair.second, null, null))
    }

    @Test fun timeoutThenOneStreamBeforePeerConnectionPersistsAcrossPlayerRestarts() {
        val bad = listOf("21:56:52.915 pair timeout", "21:56:55.045 R up",
            "21:56:55.863 L up", "21:56:56.044 L down 62", "21:56:58.802 R cis 1>2",
            "21:56:59.973 L up", "21:57:03.225 L cis 1>2",
            "22:33:19.866 R cis 1>2", "22:33:20.086 L cis 1>2").map { "2026-12-29 $it" }
        assertEquals("L", lateJoin(bad))
        assertEquals("R", lateJoin(bad.map { it.replace(" L ", " T ").replace(" R ", " L ").replace(" T ", " R ") }))
        assertNull(lateJoin(bad.drop(1)))
        assertNull(lateJoin(bad.take(6)))
        assertNull(lateJoin(bad + "2026-12-29 22:35:20.774 R down 22"))
        val recovered = listOf("22:35:20.756 pair timeout", "22:35:23.322 R up",
            "22:35:23.734 L down 62", "22:35:29.210 L up",
            "22:35:36.399 R cis 1>2", "22:35:36.519 L cis 1>2").map { "2026-12-29 $it" }
        assertNull(lateJoin(bad + recovered))
    }

    @Test fun manualPairMustMatchBothCurrentAddressesAndLeftRightOrder() {
        val request = "pair|AA:01|AA:02"
        assertTrue(confirmedPair(request, pair, pair.toList().reversed()))
        assertFalse(confirmedPair(request, pair, listOf(pair.first)))
        assertFalse(confirmedPair(request, null, pair.toList()))
        assertFalse(confirmedPair(request, pair, listOf(pair.first, "AA:03")))
        assertFalse(confirmedPair("pair|AA:02|AA:01", pair, pair.toList()))
        assertFalse(confirmedPair(pair.first, pair, pair.toList()))
    }
}
