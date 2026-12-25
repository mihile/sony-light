package com.sonylight.app

import android.bluetooth.BluetoothLeAudioCodecConfig
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ShizukuCodecTest {
    @Test
    fun snapshot_isReady_requires_all_gates() {
        val base = ShizukuCodec.Snapshot(
            supported = true,
            userEnabled = true,
            installed = true,
            binderAlive = true,
            permissionGranted = true,
            xm4Codec75ms = true,
            xm4Live75ms = true
        )
        assertTrue(base.isReady)
        assertEquals("1|1|1|1|1|1|1", base.encode())

        assertFalse(base.copy(supported = false).isReady)
        assertFalse(base.copy(userEnabled = false).isReady)
        assertFalse(base.copy(binderAlive = false).isReady)
        assertFalse(base.copy(permissionGranted = false).isReady)
        assertEquals("1|0|1|1|0|0|0", base.copy(
            userEnabled = false,
            permissionGranted = false,
            xm4Codec75ms = false,
            xm4Live75ms = false
        ).encode())
    }

    @Test
    fun high_reliability_requires_a_successful_reset_only_for_75ms() {
        val ready = ShizukuCodec.Snapshot(
            supported = true, installed = true, userEnabled = true,
            binderAlive = true, permissionGranted = true, xm4Codec75ms = true
        )
        val unavailable = listOf(
            ready.copy(userEnabled = false),
            ready.copy(binderAlive = false),
            ready.copy(permissionGranted = false)
        )
        for (state in unavailable) {
            assertFalse(state.canSwitchToHighReliability { error("unexpected privileged request") })
            assertTrue(state.copy(xm4Codec75ms = false).canSwitchToHighReliability {
                error("ordinary profiles must work without Shizuku")
            })
        }
        assertFalse(ready.canSwitchToHighReliability { false })
        assertFalse(ready.copy(xm4Codec75ms = false, xm4Live75ms = true)
            .canSwitchToHighReliability { false })
        assertTrue(ready.canSwitchToHighReliability { true })
    }

    @Test
    fun detects_48khz_75ms_90b_output_config() {
        assertTrue(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                90
            )
        )
        assertFalse(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_48000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_10000,
                100
            )
        )
        assertFalse(
            ShizukuCodec.is48k75msOutput(
                BluetoothLeAudioCodecConfig.SAMPLE_RATE_16000,
                BluetoothLeAudioCodecConfig.FRAME_DURATION_7500,
                30
            )
        )
    }

    @Test
    fun maps_shizuku_uid_to_attribution_package() {
        assertEquals("root", ShizukuCodec.attributionPackageForUid(0))
        assertEquals("com.android.shell", ShizukuCodec.attributionPackageForUid(2000))
    }
}
