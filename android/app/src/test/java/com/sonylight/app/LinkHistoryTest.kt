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

    @Test fun aclReturnsTwiceButAudioIsMissingUntilTheCisReturns() {
        val events = listOf(
            "12-30 13:21:05.701--LEASM-CONN CIS 2 to 0, contextType 4, handle 14, expected cis count 1 (XX:XX:XX:XX:AA:01)",
            "12-30 13:21:05.701--[BLE_STACK] BLE Link Disconnected. Device[xx:xx:xx:xx:aa:01] Reason[8]",
            "12-30 13:21:06.049--[BLE_STACK] LE Enhanced Connection Complete. status[SUCCESS(0x00)] PeerAddr[xx:xx:xx:xx:aa:01(3)]",
            "12-30 13:21:22.231--[BLE_STACK] BLE Link Disconnected. Device[xx:xx:xx:xx:aa:01] Reason[8]",
            "12-30 13:21:26.595--[BLE_STACK] LE Enhanced Connection Complete. status[SUCCESS(0x00)] PeerAddr[xx:xx:xx:xx:aa:01(3)]",
            "12-30 13:21:57.454--LEASM-CONN CIS 1 to 2, contextType 4, handle 14, expected cis count 1 (XX:XX:XX:XX:AA:01)")
        val h = LinkHistory(tmp.newFile())
        fun inspect(count: Int, stamp: String, lines: List<String> = events): String? {
            h.collect(lines.take(count).asSequence(), pair, 2, LocalDateTime.parse("2026-12-30T$stamp"))
            return h.rejoining
        }
        assertNull(inspect(2, "13:21:05.999"))
        assertEquals(pair.first, inspect(3, "13:21:09"))
        assertNull(inspect(4, "13:21:23"))
        assertEquals(pair.first, inspect(5, "13:21:34"))
        assertNull(inspect(6, "13:21:58"))
        assertNull(inspect(5, "13:22:30"))
        assertNull(inspect(5, "13:21:35", events.map { it.replace("Reason[8]", "Reason[22]") }))
        assertNull(inspect(5, "13:21:35", events.map { it.replace("CIS 2 to 0", "CIS 1 to 0") }))
        assertNull(inspect(5, "13:21:35", events.map { it.replace("13:21:05.701--LEASM", "13:21:04.001--LEASM") }))
        assertNull(inspect(0, "13:21:34"))
    }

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

    @Test fun tracksHarmonicIntervalDriftLateGmsAndDistinguishesSyncFailureFromTimeout() {
        val tNow = LocalDateTime.parse("2026-12-30T14:26:00")
        val h = LinkHistory(tmp.newFile())
        val base = listOf(
            "12-30 14:25:10.000--[BLE_STACK] Conn_param update evt (Intval:30.00ms, Tout:5000ms)",
            "12-30 14:25:20.000--BtGatt.GattService clientConnect(com.google.android.gms) -clientIf=55 device=XX:XX:XX:XX:AA:02, transport=LE, addressType=0, isDirect=false",
            "12-30 14:25:30.000--[BLE_STACK] BLE Link Disconnected. Device[xx:xx:xx:xx:aa:01] Reason[8]"
        )
        assertEquals(pair.first, h.collect(base.asSequence(), pair, 2, tNow))
        assertNull(h.syncFailed)
        assertEquals("2026-12-30 14:25:10.000", h.latestHarmonicParam)
        assertEquals(mapOf(pair.second to "2026-12-30 14:25:20.000"), h.latestGmsConnect)

        // Newer 50.00ms clears harmonic drift, while Reason[62] populates syncFailed.
        val resolved = base + listOf(
            "12-30 14:25:35.000--[BLE_STACK] Conn_param update evt (Intval:50.00ms, Tout:5000ms)",
            "12-30 14:25:40.000--[BLE_STACK] BLE Link Disconnected. Device[xx:xx:xx:xx:aa:01] Reason[62]"
        )
        assertEquals(pair.first, h.collect(resolved.asSequence(), pair, 2, tNow))
        assertEquals(pair.first, h.syncFailed)
        assertNull(h.latestHarmonicParam)
    }
}
